//! Everything the app remembers lives in one SQLite database (`library.db`):
//! settings, the job queue, the history, the hashes of downloaded files (to
//! skip duplicates), the watchlist and favorites.

pub mod carry;
pub mod outside;
pub mod records;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Serialize};

use crate::gallery::fold_path;
use crate::jobs::extract::is_there;
use crate::jobs::model::{Item, ItemStatus, Job, PostRef};
use records::{Favorite, HistoryEntry, WatchEntry};

/// The post a file name belongs to, as `of` knows the names.
fn owner(path: &Path, of: impl Fn(&str) -> Option<String>) -> Option<String> {
    let key = fold_path(path);
    let owner = of(&key);
    // A share can list a name in another spelling than it was saved with
    // (see jobs/unicode_path.rs).
    #[cfg(target_os = "macos")]
    if owner.is_none() && !key.is_ascii() {
        use unicode_normalization::UnicodeNormalization;
        return of(&key.nfc().collect::<String>());
    }
    owner
}

pub struct Store {
    conn: Mutex<Connection>,
    /// What can be read again, in a file of its own.
    pub index: crate::index::Index,
    /// Rows of the queue and the watchlist that were read or written here, as
    /// `table:id`. Only these are deleted when they are no longer in a list that
    /// is saved: others could not be read (written by a newer version, or
    /// the disk failed just then) and stay.
    read: Mutex<HashSet<String>>,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub files: u64,
    pub posts: u64,
    pub history: u64,
    pub watch: u64,
    pub favorites: u64,
}

pub type Result<T> = std::result::Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS jobs (id TEXT PRIMARY KEY, position INTEGER NOT NULL, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS files (hash TEXT PRIMARY KEY, post TEXT NOT NULL, path TEXT NOT NULL, at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS names (path TEXT PRIMARY KEY, post TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS file_copies (hash TEXT NOT NULL, post TEXT NOT NULL, path TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY (hash, post, path)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS posts (key TEXT PRIMARY KEY, title TEXT NOT NULL, at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS history (id TEXT PRIMARY KEY, finished_at INTEGER NOT NULL, data TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS history_finished ON history (finished_at);
CREATE TABLE IF NOT EXISTS watch (key TEXT PRIMARY KEY, position INTEGER NOT NULL, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS favorites (key TEXT PRIMARY KEY, added_at INTEGER NOT NULL, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS seen (key TEXT PRIMARY KEY, at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS gone (hash TEXT PRIMARY KEY, at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS texts (post TEXT PRIMARY KEY, kinds TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS job_items (n INTEGER PRIMARY KEY AUTOINCREMENT, job TEXT NOT NULL, item TEXT NOT NULL, data TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS job_items_job ON job_items (job);
CREATE TABLE IF NOT EXISTS outside (post TEXT NOT NULL, file TEXT NOT NULL, path TEXT NOT NULL, size INTEGER NOT NULL, at INTEGER NOT NULL, mark TEXT NOT NULL DEFAULT '', until INTEGER NOT NULL DEFAULT 0, link TEXT NOT NULL DEFAULT '', PRIMARY KEY (post, file)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS outside_file ON outside (file);
CREATE INDEX IF NOT EXISTS outside_path ON outside (path COLLATE NOCASE);
";

/// So that whether a creator has files is not asked of every file: the window
/// asks it for each creator picture.
const INDEX: &str = "CREATE INDEX IF NOT EXISTS files_post ON files (post)";

const HAS_FILES_OF: &str = "SELECT 1 FROM files WHERE post >= ?1 AND post < ?2 LIMIT 1";

/// What can be saved with the files of a post.
pub const TEXT_KINDS: [&str; 6] = ["text", "html", "metadata", "links", "comments", "outside"];

const OWN: &str = "INSERT INTO names (path, post) VALUES (?1, ?2) ON CONFLICT(path) DO UPDATE SET post = excluded.post";

/// The kinds of text saved with a post (see `Store::texts_of`).
fn texts_in(conn: &Connection, post: &str) -> rusqlite::Result<HashSet<String>> {
    let kinds = conn
        .prepare_cached("SELECT kinds FROM texts WHERE post = ?1")
        .and_then(|mut s| s.query_row([post], |r| r.get::<_, String>(0)).optional())?;
    if let Some(kinds) = kinds {
        return Ok(kinds.split_whitespace().map(str::to_string).collect());
    }
    let before = conn
        .prepare_cached("SELECT 1 FROM posts WHERE key = ?1")
        .and_then(|mut s| s.exists([post]))?;
    let all = TEXT_KINDS.iter().filter(|_| before);
    Ok(all.map(|k| k.to_string()).collect())
}

fn write_texts(conn: &Connection, post: &str, kinds: &HashSet<String>) -> rusqlite::Result<()> {
    let mut kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
    kinds.sort_unstable();
    conn.prepare_cached("INSERT OR REPLACE INTO texts (post, kinds) VALUES (?1, ?2)")
        .and_then(|mut s| s.execute([post, &kinds.join(" ")]))
        .map(|_| ())
}

/// A downloaded file the library remembers.
#[derive(Debug, Clone, PartialEq)]
pub struct KnownFile {
    pub hash: String,
    /// `service:creator:post`.
    pub post: String,
    pub path: String,
}

/// Items by their job's id.
pub type Noted = HashMap<String, Vec<Item>>;

/// The end of the year 9999, in milliseconds.
pub const LAST_TIME: i64 = 253_402_300_799_999;

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        let conn = Connection::open(path).map_err(err)?;
        Ok(Self::init(conn)?.beside(path))
    }

    /// With the index that lies beside the library.
    fn beside(mut self, path: &Path) -> Self {
        self.index = crate::index::Index::open(&path.with_file_name("words.db"));
        self
    }

    /// Opens the library; when the file is not a database SQLite can read
    /// (damaged on disk, or a part of it), it and its journal are moved aside,
    /// renamed with the time, and a new library is started with what can still
    /// be read of it. Returns where they went.
    /// Anything else (a locked or unreadable file) is an error as before:
    /// only a file that cannot be read at all is set aside.
    pub fn open_or_set_aside(path: &Path) -> Result<(Self, Option<PathBuf>)> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(err)?;
        }
        match Connection::open(path).and_then(Self::init_raw) {
            Ok(store) if store.is_whole() => return Ok((store.beside(path), None)),
            // Read on, a list would seem empty, and the settings (the proxy, too)
            // as if none had ever been made.
            Ok(_) => {}
            Err(e) => {
                let damaged = matches!(
                    e.sqlite_error_code(),
                    Some(rusqlite::ErrorCode::NotADatabase | rusqlite::ErrorCode::DatabaseCorrupt)
                );
                if !damaged {
                    return Err(err(e));
                }
            }
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let aside = path.with_file_name(format!("{name}.damaged-{stamp}"));
        std::fs::rename(path, &aside).map_err(err)?;
        for journal in ["-wal", "-shm", "-journal"] {
            let from = path.with_file_name(format!("{name}{journal}"));
            if from.exists() {
                let _ = std::fs::rename(
                    &from,
                    aside.with_file_name(format!("{name}.damaged-{stamp}{journal}")),
                );
            }
        }
        seam!("set-aside", path.display());
        let store = Self::open(path)?;
        store.take_over(&aside);
        Ok((store, Some(aside)))
    }

    /// Whether every page of the file can be read.
    fn is_whole(&self) -> bool {
        let sql = "PRAGMA quick_check(1)";
        let said = self
            .conn
            .lock()
            .query_row(sql, [], |r| r.get::<_, String>(0));
        said.is_ok_and(|s| s == "ok")
    }

    /// Copies the tables of a damaged library that can still be read, each whole
    /// or not at all.
    fn take_over(&self, damaged: &Path) {
        let conn = self.conn.lock();
        let path = damaged.to_string_lossy();
        if conn.execute("ATTACH ?1 AS old", [path]).is_err() {
            return;
        }
        let take = |table: &str| {
            let sql = format!("INSERT OR IGNORE INTO {table} SELECT * FROM old.{table}");
            conn.execute(&sql, []).is_ok()
        };
        // Without the settings nothing goes on by itself: it could go around
        // the proxy.
        if take("kv") && take("jobs") {
            take("job_items");
        }
        for table in [
            "files",
            "names",
            "file_copies",
            "posts",
            "history",
            "watch",
            "favorites",
            "seen",
            "gone",
            "texts",
            "outside",
        ] {
            take(table);
        }
        let _ = conn.execute("DETACH old", []);
    }

    pub fn in_memory() -> Self {
        Self::init(Connection::open_in_memory().unwrap()).unwrap()
    }

    fn init(conn: Connection) -> Result<Self> {
        Self::init_raw(conn).map_err(err)
    }

    fn init_raw(conn: Connection) -> rusqlite::Result<Self> {
        conn.pragma_update(None, "journal_mode", "WAL").ok();
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.execute_batch(SCHEMA)?;
        // (Only for speed: a disk too full for it must not keep the app shut.)
        let _ = conn.execute_batch(INDEX);
        Ok(Self {
            conn: Mutex::new(conn),
            index: crate::index::Index::in_memory(),
            read: Mutex::new(HashSet::new()),
        })
    }

    // ------------------------------------------------------------ key/value

    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.read_value(key).ok().flatten()
    }

    /// Like `get`, but an error when it cannot be read now, so nobody takes
    /// that for a value never set.
    pub fn read_value<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let sql = "SELECT value FROM kv WHERE key = ?1";
        let conn = self.conn.lock();
        let text = conn.query_row(sql, [key], |r| r.get::<_, String>(0));
        let text = text.optional().map_err(err)?;
        Ok(text.and_then(|t| serde_json::from_str(&t).ok()))
    }

    pub fn get_raw(&self, key: &str) -> Option<serde_json::Value> {
        self.get::<serde_json::Value>(key)
    }

    pub fn set<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let text = serde_json::to_string(value).map_err(err)?;
        self.conn
            .lock()
            .execute("INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, text])
            .map(|_| ())
            .map_err(err)
    }

    /// Reads a value, changes it and keeps it, with nobody in between. A
    /// value that cannot be read is left as it is.
    pub fn change<T: Serialize + DeserializeOwned + Default, R>(
        &self,
        key: &str,
        change: impl FnOnce(&mut T) -> R,
    ) -> Result<R> {
        let conn = self.conn.lock();
        let sql = "SELECT value FROM kv WHERE key = ?1";
        let text = conn.query_row(sql, [key], |r| r.get::<_, String>(0));
        let text = text.optional().map_err(err)?;
        let value = text.map(|t| serde_json::from_str::<T>(&t).map_err(err));
        let mut value = value.transpose()?.unwrap_or_default();
        let result = change(&mut value);
        let kept = serde_json::to_string(&value).map_err(err).and_then(|text| {
            conn.execute("INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, text])
                .map_err(err)
        });
        kept.map(|_| result)
    }

    // ----------------------------------------------------------------- jobs

    pub fn load_jobs(&self) -> Vec<Job> {
        self.read_jobs().map(|(jobs, _)| jobs).unwrap_or_default()
    }

    /// The saved queue, with what was noted of its items since, and the items
    /// noted that are not in their job (it was still being looked up).
    pub fn read_jobs(&self) -> Result<(Vec<Job>, Noted)> {
        let mut jobs: Vec<Job> =
            self.list_keyed("jobs", "SELECT id, data FROM jobs ORDER BY position")?;
        let mut noted: HashMap<String, HashMap<String, Item>> = HashMap::new();
        for (job, data) in self.rows("SELECT job, data FROM job_items ORDER BY n")? {
            if let Ok(item) = serde_json::from_str::<Item>(&data) {
                noted.entry(job).or_default().insert(item.id.clone(), item);
            }
        }
        let mut left = HashMap::new();
        for job in &mut jobs {
            let Some(mut noted) = noted.remove(&job.id) else {
                continue;
            };
            for item in &mut job.items {
                if let Some(now) = noted.remove(&item.id) {
                    *item = now;
                }
            }
            left.insert(job.id.clone(), noted.into_values().collect());
        }
        Ok((jobs, left))
    }

    /// Notes how an item of a job is now, without the rest of the job. Gives
    /// the number of the note.
    pub fn note_item(&self, job: &str, item: &Item) -> Result<i64> {
        let data = serde_json::to_string(item).map_err(err)?;
        let conn = self.conn.lock();
        conn.prepare_cached("INSERT INTO job_items (job, item, data) VALUES (?1, ?2, ?3)")
            .and_then(|mut s| s.insert(params![job, item.id, data]))
            .map_err(err)
    }

    /// The number of the last note there is.
    pub fn last_note(&self) -> i64 {
        let sql = "SELECT COALESCE(MAX(n), 0) FROM job_items";
        let conn = self.conn.lock();
        conn.query_row(sql, [], |r| r.get(0)).unwrap_or_default()
    }

    /// Replaces the saved queue in one transaction.
    pub fn save_jobs(&self, jobs: &[Job]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(err)?;
        tx.execute("DELETE FROM jobs", []).map_err(err)?;
        for (i, job) in jobs.iter().enumerate() {
            let data = serde_json::to_string(job).map_err(err)?;
            tx.execute(
                "INSERT INTO jobs (id, position, data) VALUES (?1, ?2, ?3)",
                params![job.id, i as i64, data],
            )
            .map_err(err)?;
            self.read.lock().insert(format!("jobs:{}", job.id));
        }
        tx.commit().map_err(err)
    }

    /// Writes only the jobs that changed, keeps the order and drops the
    /// jobs no longer in the queue, in one transaction. The notes up to `noted`
    /// are in the jobs written.
    pub fn sync_jobs(
        &self,
        order: &[String],
        changed: &[(String, String)],
        noted: i64,
    ) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(err)?;
        {
            let mut upsert = tx
                .prepare_cached(
                    "INSERT INTO jobs (id, position, data) VALUES (?1, 0, ?2) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
                )
                .map_err(err)?;
            let mut over = tx
                .prepare_cached("DELETE FROM job_items WHERE job = ?1 AND n <= ?2")
                .map_err(err)?;
            let mut read = self.read.lock();
            for (id, json) in changed {
                upsert.execute(params![id, json]).map_err(err)?;
                over.execute(params![id, noted]).map_err(err)?;
                read.insert(format!("jobs:{id}"));
            }
            // (Where it changes: the whole job would be written with it.)
            let mut position = tx
                .prepare_cached("UPDATE jobs SET position = ?2 WHERE id = ?1 AND position <> ?2")
                .map_err(err)?;
            for (i, id) in order.iter().enumerate() {
                position.execute(params![id, i as i64]).map_err(err)?;
            }
            let existing: Vec<String> = {
                let mut stmt = tx.prepare("SELECT id FROM jobs").map_err(err)?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(err)?;
                rows.filter_map(|r| r.ok()).collect()
            };
            let keep: HashSet<&String> = order.iter().collect();
            for id in existing
                .iter()
                .filter(|id| !keep.contains(id) && read.contains(&format!("jobs:{id}")))
            {
                for gone in ["jobs WHERE id", "job_items WHERE job"] {
                    tx.execute(&format!("DELETE FROM {gone} = ?1"), [id])
                        .map_err(err)?;
                }
            }
        }
        tx.commit().map_err(err)
    }

    // ------------------------------------------------------- known files

    /// Which of these files were downloaded before and are still where they
    /// were saved. A file deleted, moved or replaced since counts as not downloaded, so
    /// it is fetched again; its record stays (a drive that is only unplugged
    /// keeps its library) and is updated when the file is saved anew.
    pub fn known_hashes(&self, hashes: &[String]) -> HashSet<String> {
        let conn = self.conn.lock();
        let mut found = HashSet::new();
        let (Ok(mut files), Ok(mut names)) = (
            conn.prepare_cached("SELECT path, post FROM files WHERE hash = ?1"),
            conn.prepare_cached("SELECT post FROM names WHERE path = ?1"),
        ) else {
            return found;
        };
        for hash in hashes {
            let of = |r: &rusqlite::Row| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?));
            let Ok((path, post)) = files.query_row([hash], of) else {
                continue;
            };
            let path = Path::new(&path);
            // A file of another post may have the name by now.
            let owner = names.query_row([fold_path(path)], |r| r.get::<_, String>(0));
            if is_there(path) && owner.map_or(true, |o| o == post) {
                found.insert(hash.clone());
            }
        }
        found
    }

    /// The files among these that a post has itself, not only another one.
    pub fn known_in(&self, post: &str, hashes: &[String]) -> HashSet<String> {
        let conn = self.conn.lock();
        let (Ok(mut saved), Ok(mut names)) = (
            conn.prepare_cached(
                "SELECT path FROM files WHERE hash = ?1 AND post = ?2
                 UNION ALL SELECT path FROM file_copies WHERE hash = ?1 AND post = ?2",
            ),
            conn.prepare_cached("SELECT post FROM names WHERE path = ?1"),
        ) else {
            return HashSet::new();
        };
        // (A file of another post may have the name by now.)
        let mut here = |path: String| {
            let path = Path::new(&path);
            let owner = names.query_row([fold_path(path)], |r| r.get::<_, String>(0));
            is_there(path) && owner.map_or(true, |o| o == post)
        };
        let mut there = |hash: &&String| {
            let paths = saved.query_map([hash.as_str(), post], |r| r.get::<_, String>(0));
            paths.is_ok_and(|mut paths| paths.any(|p| p.is_ok_and(&mut here)))
        };
        hashes.iter().filter(|h| there(h)).cloned().collect()
    }

    /// Remembers that a post has a copy of a file, by itself or in an
    /// archive. The library goes on showing it where it was saved first.
    pub fn record_copy(&self, hash: &str, post: &str, path: &str, at: i64) -> Result<()> {
        let path = &native(path);
        self.conn
            .lock()
            .execute(
                "INSERT OR REPLACE INTO file_copies (hash, post, path, at) VALUES (?1, ?2, ?3, ?4)",
                params![hash, post, path, at],
            )
            .map_err(err)?;
        self.own(Path::new(path), post)
    }

    /// A copy goes by its new place once it was moved.
    pub fn move_copy(&self, from: &Path, to: &Path) -> Result<()> {
        let conn = self.conn.lock();
        let paths = [from, to].map(|p| native(&p.to_string_lossy()));
        let update = "UPDATE OR REPLACE file_copies SET path = ?2 WHERE path = ?1";
        conn.execute(update, paths.clone()).map_err(err)?;
        // An outside file may be noted in another spelling: where case does
        // not tell files apart, that is this one too.
        let [from, to] = paths;
        let sql = "SELECT DISTINCT path FROM outside WHERE path = ?1 COLLATE NOCASE";
        let noted = conn.prepare_cached(sql).and_then(|mut s| {
            let rows = s.query_map([&from], |r| r.get::<_, String>(0));
            rows.map(|rows| rows.filter_map(|r| r.ok()).collect::<Vec<_>>())
        });
        let same = |p: &&String| fold_path(Path::new(p)) == fold_path(Path::new(&from));
        for noted in noted.map_err(err)?.iter().filter(same) {
            let update = "UPDATE OR REPLACE outside SET path = ?2 WHERE path = ?1";
            conn.execute(update, [noted, &to]).map_err(err)?;
        }
        Ok(())
    }

    /// Remembers that a site does not have a file any more (`file` names
    /// both). What was said before `until` counts no longer and is forgotten.
    pub fn mark_gone(&self, file: &str, at: i64, until: i64) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM gone WHERE at < ?1", [until])
            .and_then(|_| {
                conn.execute(
                    "INSERT OR REPLACE INTO gone (hash, at) VALUES (?1, ?2)",
                    params![file, at],
                )
            })
            .map(|_| ())
            .map_err(err)
    }

    /// Whether the site said so since then.
    pub fn is_gone(&self, file: &str, since: i64) -> bool {
        self.conn
            .lock()
            .prepare_cached("SELECT 1 FROM gone WHERE hash = ?1 AND at >= ?2")
            .and_then(|mut s| s.exists(params![file, since]))
            .unwrap_or(false)
    }

    /// It is asked for again.
    pub fn forget_gone(&self, file: &str) -> Result<()> {
        self.conn
            .lock()
            .execute("DELETE FROM gone WHERE hash = ?1", [file])
            .map(|_| ())
            .map_err(err)
    }

    pub fn known_posts(&self, keys: &[String]) -> HashSet<String> {
        let conn = self.conn.lock();
        let mut found = HashSet::new();
        let Ok(mut stmt) = conn.prepare_cached("SELECT 1 FROM posts WHERE key = ?1") else {
            return found;
        };
        for key in keys {
            if stmt.exists([key]).unwrap_or(false) {
                found.insert(key.clone());
            }
        }
        found
    }

    pub fn record_file(&self, hash: &str, post: &str, path: &str, at: i64) -> Result<()> {
        self.conn
            .lock()
            .execute(
                "INSERT INTO files (hash, post, path, at) VALUES (?1, ?2, ?3, ?4) ON CONFLICT(hash) DO UPDATE SET post = excluded.post, path = excluded.path, at = excluded.at",
                params![hash, post, path, at],
            )
            .map_err(err)?;
        self.own(Path::new(path), post)
    }

    /// Forgets what was saved at `path`: it is not there any more.
    pub fn forget_files_at(&self, path: &Path) -> Result<()> {
        let conn = self.conn.lock();
        let path = path.to_string_lossy();
        // (A link with a file that is not noted any more is not through.)
        let links = "DELETE FROM outside WHERE (post, file) IN
                     (SELECT post, link FROM outside WHERE path IN (?1, ?2))";
        conn.execute(links, [&*path, &native(&path)]).map_err(err)?;
        for table in ["files", "file_copies", "outside"] {
            let forget = format!("DELETE FROM {table} WHERE path IN (?1, ?2)");
            conn.execute(&forget, [&*path, &native(&path)])
                .map_err(err)?;
        }
        Ok(())
    }

    /// Whether a file at `path` is remembered, by any post.
    pub fn has_saved(&self, path: &Path) -> bool {
        let sql = "SELECT 1 FROM files WHERE path IN (?1, ?2)
                   UNION ALL SELECT 1 FROM file_copies WHERE path IN (?1, ?2)";
        let path = path.to_string_lossy();
        let conn = self.conn.lock();
        conn.prepare_cached(sql)
            .and_then(|mut s| s.exists([&*path, &native(&path)]))
            .unwrap_or(false)
    }

    /// The post a file name belongs to: the one that took it last. Whether
    /// the file is still there is for the caller to see.
    pub fn owner_of(&self, path: &Path) -> Option<String> {
        let conn = self.conn.lock();
        owner(path, |path| {
            conn.prepare_cached("SELECT post FROM names WHERE path = ?1")
                .and_then(|mut s| s.query_row([path], |r| r.get(0)))
                .ok()
        })
    }

    /// `owner_of` for many files at once: the names are read once, as asking
    /// for each of tens of thousands takes much longer.
    pub fn owners(&self) -> impl Fn(&Path) -> Option<String> {
        let mut names = HashMap::new();
        let conn = self.conn.lock();
        if let Ok(mut stmt) = conn.prepare("SELECT path, post FROM names") {
            let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)));
            names.extend(rows.into_iter().flatten().flatten());
        }
        move |path: &Path| owner(path, |path| names.get(path).cloned())
    }

    /// Remembers that a file name belongs to a post now.
    pub fn own(&self, path: &Path, post: &str) -> Result<()> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare_cached(OWN).map_err(err)?;
        stmt.execute([&fold_path(path), post])
            .map(|_| ())
            .map_err(err)
    }

    /// Libraries of earlier versions did not say which names belong to which
    /// posts: it is read from the known files and the download list, once.
    pub fn learn_names(&self, jobs: &[Job]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(err)?;
        {
            let known = tx.query_row("SELECT EXISTS (SELECT 1 FROM names)", [], |r| r.get(0));
            if known.map_err(err)? {
                return Ok(());
            }
            let mut own = tx.prepare(OWN).map_err(err)?;
            let mut files = tx
                .prepare("SELECT path, post FROM files ORDER BY at, rowid")
                .map_err(err)?;
            let mut rows = files.query([]).map_err(err)?;
            while let Some(row) = rows.next().map_err(err)? {
                let (path, post): (String, String) =
                    (row.get(0).map_err(err)?, row.get(1).map_err(err)?);
                own.execute([fold_path(Path::new(&path)), post])
                    .map_err(err)?;
            }
            // The list does not say when: where it names another post than
            // the files do, the name is nobody's, and what is there is looked
            // at when it matters.
            let mut other = tx
                .prepare("DELETE FROM names WHERE path = ?1 AND post <> ?2")
                .map_err(err)?;
            let mut add = tx
                .prepare(
                    "INSERT INTO names (path, post) VALUES (?1, ?2) ON CONFLICT(path) DO NOTHING",
                )
                .map_err(err)?;
            let mut unsure = HashSet::new();
            let saved = |i: &&Item| i.status == ItemStatus::Done;
            let items = || jobs.iter().flat_map(|j| &j.items);
            // (Files that are done first, then those on their way.)
            for item in items().filter(saved).chain(items().filter(|i| !saved(i))) {
                let Some(path) = &item.target else { continue };
                let (path, post) = (fold_path(Path::new(path)), item.post.key());
                if saved(&item) && other.execute([&path, &post]).map_err(err)? > 0 {
                    unsure.insert(path);
                } else if !unsure.contains(&path) {
                    add.execute([&path, &post]).map_err(err)?;
                }
            }
        }
        tx.commit().map_err(err)
    }

    /// Remembers that a post was opened (read markers).
    pub fn mark_seen(&self, key: &str, at: i64) -> Result<()> {
        self.conn
            .lock()
            .execute(
                "INSERT INTO seen (key, at) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET at = excluded.at",
                params![key, at],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// Which of these posts were opened before.
    pub fn seen_posts(&self, keys: &[String]) -> HashSet<String> {
        let conn = self.conn.lock();
        let mut found = HashSet::new();
        let Ok(mut stmt) = conn.prepare_cached("SELECT 1 FROM seen WHERE key = ?1") else {
            return found;
        };
        for key in keys {
            if stmt.exists([key]).unwrap_or(false) {
                found.insert(key.clone());
            }
        }
        found
    }

    pub fn record_post(&self, key: &str, title: &str, at: i64) -> Result<()> {
        self.conn
            .lock()
            .execute(
                "INSERT INTO posts (key, title, at) VALUES (?1, ?2, ?3) ON CONFLICT(key) DO UPDATE SET title = excluded.title, at = excluded.at",
                params![key, title, at],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// The kinds of text saved with a post. Before 2.5.0 nobody wrote them down:
    /// a post downloaded then counts as having all of them.
    pub fn texts_of(&self, post: &str) -> HashSet<String> {
        texts_in(&self.conn.lock(), post).unwrap_or_default()
    }

    /// Remembers that these kinds are saved with a post, with those it has.
    pub fn record_texts(&self, post: &str, kinds: &[&str]) -> Result<()> {
        let conn = self.conn.lock();
        let mut all = texts_in(&conn, post).map_err(err)?;
        all.extend(kinds.iter().map(|k| k.to_string()));
        write_texts(&conn, post, &all).map_err(err)
    }

    /// What is known of a creator's posts, downloaded or opened, counts for
    /// the same creator on another site as well.
    pub fn copy_marks(&self, creator: &str, to: &str) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(err)?;
        // (The keys that start with `creator:` are those before `creator;`.)
        for (table, key, more) in [
            ("posts", "key", "title, at"),
            ("seen", "key", "at"),
            ("texts", "post", "kinds"),
            ("outside", "post", "file, path, size, at, mark, until, link"),
        ] {
            let copy = format!(
                "INSERT OR IGNORE INTO {table} ({key}, {more})
                 SELECT ?2 || substr({key}, length(?1) + 1), {more} FROM {table}
                 WHERE {key} > ?1 || ':' AND {key} < ?1 || ';'"
            );
            tx.execute(&copy, params![creator, to]).map_err(err)?;
        }
        tx.commit().map_err(err)
    }

    /// Every remembered file.
    pub fn list_known_files(&self) -> Vec<KnownFile> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare("SELECT hash, post, path FROM files") else {
            return vec![];
        };
        stmt.query_map([], |r| {
            Ok(KnownFile {
                hash: r.get(0)?,
                post: r.get(1)?,
                path: r.get(2)?,
            })
        })
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
    }

    /// Every remembered file, with when it was saved (epoch ms).
    pub fn list_known_files_with_time(&self) -> Vec<(KnownFile, i64)> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare("SELECT hash, post, path, at FROM files") else {
            return vec![];
        };
        stmt.query_map([], |r| {
            Ok((
                KnownFile {
                    hash: r.get(0)?,
                    post: r.get(1)?,
                    path: r.get(2)?,
                },
                r.get(3)?,
            ))
        })
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
    }

    /// Every file that was saved and when, with the copies that are there.
    pub fn list_saved_files(&self) -> Vec<(KnownFile, i64)> {
        let mut all = self.list_known_files_with_time();
        let mut copies: Vec<(KnownFile, i64)> = Vec::new();
        if let Ok(mut stmt) =
            (self.conn.lock()).prepare("SELECT hash, post, path, at FROM file_copies")
        {
            let rows = stmt.query_map([], |r| {
                let (hash, post, path) = (r.get(0)?, r.get(1)?, r.get(2)?);
                Ok((KnownFile { hash, post, path }, r.get(3)?))
            });
            copies.extend(rows.into_iter().flatten().flatten());
        }
        // (A disk that sleeps takes its time: nobody waits for the library.)
        copies.retain(|(f, _)| Path::new(&f.path).exists());
        all.append(&mut copies);
        all
    }

    /// Whether there are files of a creator here.
    pub fn has_files_of(&self, service: &str, creator_id: &str) -> bool {
        // (Their posts' keys, which begin so; `;` is the sign after `:`.)
        let from = format!("{service}:{creator_id}:");
        let to = format!("{service}:{creator_id};");
        let conn = self.conn.lock();
        conn.prepare_cached(HAS_FILES_OF)
            .and_then(|mut s| s.exists([&from, &to]))
            .unwrap_or(false)
    }

    /// Where a remembered file was saved.
    pub fn path_of(&self, hash: &str) -> Option<String> {
        self.conn
            .lock()
            .query_row("SELECT path FROM files WHERE hash = ?1", [hash], |r| {
                r.get(0)
            })
            .ok()
    }

    /// A remembered file: its post, where it was saved and when.
    pub fn file_record(&self, hash: &str) -> Option<(String, String, i64)> {
        self.conn
            .lock()
            .query_row(
                "SELECT post, path, at FROM files WHERE hash = ?1",
                [hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok()
    }

    /// Forgets some files and the "downloaded" mark of their posts. Nothing of
    /// their creators counts as complete then.
    pub fn forget_files(&self, hashes: &[String], posts: &[String]) -> Result<()> {
        let hashes = hashes.iter().map(String::as_str);
        let what = ["DELETE FROM files WHERE hash = ?1"];
        self.forget(&what, hashes, posts, false, true)
    }

    /// Takes back the "downloaded" mark of some posts (an Organize run was
    /// undone). What is noted of their outside files still holds.
    pub fn unmark_posts(&self, posts: &[String]) -> Result<()> {
        self.forget(&[], [], posts, false, false)
    }

    /// The same for all that is saved at a path (as it was written down, maybe
    /// in more than one way), and only there.
    pub fn forget_saved(&self, paths: &[String], posts: &[String]) -> Result<()> {
        let all = [
            "DELETE FROM file_copies WHERE path = ?1",
            "DELETE FROM files WHERE path = ?1",
        ];
        // (Texts are in an archive, but beside a file, where they stay.)
        let archive = |p: &String| p.ends_with(".zip") || p.ends_with(".cbz");
        let texts_stay = !paths.iter().any(archive);
        // (One file of a post says nothing of those behind its links.)
        let paths = paths.iter().map(String::as_str);
        self.forget(&all, paths, posts, texts_stay, false)
    }

    /// All of it or nothing.
    fn forget<'a>(
        &self,
        what: &[&str],
        of: impl IntoIterator<Item = &'a str>,
        posts: &[String],
        texts_stay: bool,
        links_too: bool,
    ) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(err)?;
        {
            for one in of {
                for what in what {
                    tx.execute(what, [one]).map_err(err)?;
                }
            }
            // The texts of a post are taken to be gone with the last of its files.
            // Of one that has some left they are noted now, as nothing says any
            // more that it was downloaded.
            let mut having: HashSet<String> = HashSet::new();
            if !posts.is_empty() {
                let sql = "SELECT post FROM files UNION SELECT post FROM file_copies";
                let mut stmt = tx.prepare(sql).map_err(err)?;
                let rows = stmt.query_map([], |r| r.get(0));
                having.extend(rows.into_iter().flatten().flatten());
            }
            for post in posts {
                let texts = match texts_stay || having.contains(post) {
                    true => texts_in(&tx, post).and_then(|t| write_texts(&tx, post, &t)),
                    false => tx
                        .execute("DELETE FROM texts WHERE post = ?1", [post])
                        .map(|_| ()),
                };
                texts.map_err(err)?;
            }
            let mut marks = tx
                .prepare("DELETE FROM posts WHERE key = ?1")
                .map_err(err)?;
            let mut whole = tx
                .prepare("DELETE FROM kv WHERE substr(key, 1, length(?1)) = ?1")
                .map_err(err)?;
            for k in posts {
                marks.execute([k]).map_err(err)?;
                if links_too {
                    tx.execute("DELETE FROM outside WHERE post = ?1", [k])
                        .map_err(err)?;
                }
                if let Some(p) = PostRef::from_key(k) {
                    let of = serde_json::json!([p.service, p.creator_id]).to_string();
                    let of = format!("whole:{},", of.trim_end_matches(']'));
                    whole.execute([of]).map_err(err)?;
                }
            }
        }
        tx.commit().map_err(err)
    }

    pub fn forget_known(&self) -> Result<()> {
        self.conn
            .lock()
            .execute_batch(
                "DELETE FROM files; DELETE FROM file_copies; DELETE FROM posts; DELETE FROM names; DELETE FROM gone; DELETE FROM texts; DELETE FROM outside; DELETE FROM kv WHERE key LIKE 'whole:%';",
            )
            .map_err(err)?;
        self.index.clear()
    }

    // -------------------------------------------------------------- history

    pub fn add_history(&self, entry: &HistoryEntry) -> Result<()> {
        let data = serde_json::to_string(entry).map_err(err)?;
        self.conn
            .lock()
            .execute(
                "INSERT INTO history (id, finished_at, data) VALUES (?1, ?2, ?3) ON CONFLICT(id) DO UPDATE SET finished_at = excluded.finished_at, data = excluded.data",
                params![entry.id, entry.finished_at, data],
            )
            .map(|_| ())
            .map_err(err)
    }

    pub fn list_history(&self) -> Vec<HistoryEntry> {
        let mut all: Vec<HistoryEntry> =
            self.list_json("SELECT data FROM history ORDER BY finished_at DESC");
        for entry in &mut all {
            // (A damaged backup can hold a time no calendar has.)
            entry.finished_at = entry.finished_at.clamp(0, LAST_TIME);
        }
        all
    }

    pub fn get_history(&self, id: &str) -> Option<HistoryEntry> {
        let conn = self.conn.lock();
        conn.query_row("SELECT data FROM history WHERE id = ?1", [id], |r| {
            r.get::<_, String>(0)
        })
        .optional()
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str(&t).ok())
    }

    pub fn remove_history(&self, ids: &[String]) -> Result<()> {
        let conn = self.conn.lock();
        for id in ids {
            conn.execute("DELETE FROM history WHERE id = ?1", [id])
                .map_err(err)?;
        }
        Ok(())
    }

    pub fn clear_history(&self, also_known_files: bool) -> Result<()> {
        self.conn
            .lock()
            .execute("DELETE FROM history", [])
            .map_err(err)?;
        if also_known_files {
            self.forget_known()?;
        }
        Ok(())
    }

    // ------------------------------------------------------------ watchlist

    pub fn list_watch(&self) -> Vec<WatchEntry> {
        self.read_watch().unwrap_or_default()
    }

    /// The watchlist, to be changed: an error when it cannot be read now, so
    /// nobody takes that for an empty one.
    pub fn read_watch(&self) -> Result<Vec<WatchEntry>> {
        self.list_keyed("watch", "SELECT key, data FROM watch ORDER BY position")
    }

    pub fn save_watch(&self, entries: &[WatchEntry]) -> Result<()> {
        // Always the database first, then `read` (as `sync_jobs`).
        let mut conn = self.conn.lock();
        let mut read = self.read.lock();
        let tx = conn.transaction().map_err(err)?;
        let existing: Vec<String> = {
            let mut stmt = tx.prepare("SELECT key FROM watch").map_err(err)?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0)).map_err(err)?;
            rows.filter_map(|r| r.ok()).collect()
        };
        for key in existing
            .iter()
            .filter(|k| read.contains(&format!("watch:{k}")))
        {
            tx.execute("DELETE FROM watch WHERE key = ?1", [key])
                .map_err(err)?;
        }
        for (i, e) in entries.iter().enumerate() {
            let data = serde_json::to_string(e).map_err(err)?;
            tx.execute(
                "INSERT OR REPLACE INTO watch (key, position, data) VALUES (?1, ?2, ?3)",
                params![e.key, i as i64, data],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)?;
        for e in entries {
            read.insert(format!("watch:{}", e.key));
        }
        Ok(())
    }

    // ------------------------------------------------------------ favorites

    pub fn list_favorites(&self) -> Vec<Favorite> {
        self.list_json("SELECT data FROM favorites ORDER BY added_at DESC")
    }

    pub fn put_favorite(&self, fav: &Favorite) -> Result<()> {
        let data = serde_json::to_string(fav).map_err(err)?;
        self.conn
            .lock()
            .execute(
                "INSERT INTO favorites (key, added_at, data) VALUES (?1, ?2, ?3) ON CONFLICT(key) DO UPDATE SET data = excluded.data",
                params![fav.key, fav.added_at, data],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// Changes one favorite where it is stored, read and written in one
    /// transaction: a note edited meanwhile is not overwritten with an older
    /// copy, and a favorite removed meanwhile does not come back.
    pub fn edit_favorite(
        &self,
        key: &str,
        change: impl FnOnce(&mut Favorite),
    ) -> Result<Option<Favorite>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(err)?;
        let data: Option<String> = tx
            .query_row("SELECT data FROM favorites WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()
            .map_err(err)?;
        let Some(mut fav) = data.and_then(|d| serde_json::from_str::<Favorite>(&d).ok()) else {
            return Ok(None);
        };
        change(&mut fav);
        let data = serde_json::to_string(&fav).map_err(err)?;
        tx.execute(
            "UPDATE favorites SET data = ?2 WHERE key = ?1",
            params![key, data],
        )
        .map_err(err)?;
        tx.commit().map_err(err)?;
        Ok(Some(fav))
    }

    /// Adds a favorite unless one with its key is there; returns the stored one.
    pub fn add_favorite(&self, fav: &Favorite) -> Result<Favorite> {
        let data = serde_json::to_string(fav).map_err(err)?;
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO favorites (key, added_at, data) VALUES (?1, ?2, ?3) ON CONFLICT(key) DO NOTHING",
            params![fav.key, fav.added_at, data],
        )
        .map_err(err)?;
        let stored: Option<String> = conn
            .query_row(
                "SELECT data FROM favorites WHERE key = ?1",
                [&fav.key],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)?;
        Ok(stored
            .and_then(|d| serde_json::from_str(&d).ok())
            .unwrap_or_else(|| fav.clone()))
    }

    /// Adds those of these favorites that are not there yet, all or none, and
    /// says how many that were. The ones there are not touched.
    pub fn add_favorites(&self, favorites: &[Favorite]) -> Result<usize> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(err)?;
        let mut added = 0;
        for fav in favorites {
            let data = serde_json::to_string(fav).map_err(err)?;
            added += tx.execute(
                "INSERT INTO favorites (key, added_at, data) VALUES (?1, ?2, ?3) ON CONFLICT(key) DO NOTHING",
                params![fav.key, fav.added_at, data],
            )
            .map_err(err)?;
        }
        tx.commit().map_err(err)?;
        Ok(added)
    }

    pub fn remove_favorites(&self, keys: &[String]) -> Result<()> {
        let conn = self.conn.lock();
        for key in keys {
            conn.execute("DELETE FROM favorites WHERE key = ?1", [key])
                .map_err(err)?;
        }
        Ok(())
    }

    // --------------------------------------------------------------- misc

    pub fn counts(&self) -> Counts {
        let conn = self.conn.lock();
        let count = |table: &str| -> u64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0) as u64
        };
        Counts {
            files: count("files"),
            posts: count("posts"),
            history: count("history"),
            watch: count("watch"),
            favorites: count("favorites"),
        }
    }

    /// The rows of `SELECT id, data`; an error when the disk fails.
    fn rows(&self, sql: &str) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock();
        let mut stmt = conn.prepare(sql).map_err(err)?;
        let text = |r: &rusqlite::Row, i| r.get::<_, String>(i).unwrap_or_default();
        let rows = stmt.query_map([], |r| Ok((text(r, 0), text(r, 1))));
        rows.and_then(|rows| rows.collect()).map_err(err)
    }

    /// Rows of `table` (`SELECT id, data`) that can be read. They are noted:
    /// saving the table removes no others.
    fn list_keyed<T: DeserializeOwned>(&self, table: &str, sql: &str) -> Result<Vec<T>> {
        let rows = self.rows(sql)?;
        let mut read = self.read.lock();
        Ok(rows
            .into_iter()
            .filter_map(|(id, data)| {
                let value = serde_json::from_str(&data).ok()?;
                read.insert(format!("{table}:{id}"));
                Some(value)
            })
            .collect())
    }

    fn list_json<T: DeserializeOwned>(&self, sql: &str) -> Vec<T> {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(sql) else {
            return vec![];
        };
        stmt.query_map([], |r| r.get::<_, String>(0))
            .map(|rows| {
                rows.filter_map(|r| r.ok())
                    .filter_map(|t| serde_json::from_str(&t).ok())
                    .collect()
            })
            .unwrap_or_default()
    }
}

/// A path with the slashes of this system, as it is looked for later.
fn native(path: &str) -> String {
    path.replace('/', std::path::MAIN_SEPARATOR_STR)
}

#[cfg(test)]
mod tests {
    use super::records::*;
    use super::*;

    #[test]
    fn whether_a_creator_has_files_is_not_asked_of_every_file() {
        let store = Store::in_memory();
        let conn = store.conn.lock();
        let sql = format!("EXPLAIN QUERY PLAN {HAS_FILES_OF}");
        let plan: String = conn
            .query_row(&sql, ["a", "b"], |r| r.get("detail"))
            .unwrap();
        assert!(plan.contains("USING COVERING INDEX files_post"), "{plan}");
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn a_name_in_another_spelling_is_the_same_posts() {
        let store = Store::in_memory();
        store.own(Path::new("/d/が.zip"), "p:1:1").unwrap();
        let listed = Path::new("/d/か\u{3099}.zip");
        assert_eq!(store.owner_of(listed).as_deref(), Some("p:1:1"));
        assert_eq!(store.owners()(listed).as_deref(), Some("p:1:1"));
        assert_eq!(store.owner_of(Path::new("/d/き.zip")), None);
    }
    #[test]
    fn a_name_that_cannot_be_read_leaves_the_others() {
        let store = Store::in_memory();
        store.own(Path::new("/d/a.zip"), "p:1:1").unwrap();
        // Read first: rows that are not text.
        store.sql("INSERT INTO names (path, post) VALUES ('', x'00'), (x'00', 'p')");
        let owner = store.owners()(Path::new("/d/a.zip"));
        assert_eq!(owner.as_deref(), Some("p:1:1"));
    }

    impl Store {
        /// Runs SQL on the library, to damage it for a test.
        pub(crate) fn sql(&self, sql: &str) {
            self.conn.lock().execute_batch(sql).unwrap();
        }

        /// Makes reading `table` fail, as a failing disk does, or work again.
        pub(crate) fn break_reads(&self, table: &str, broken: bool) {
            let away = format!("{table}_away");
            let (from, to) = match broken {
                true => (table, &away[..]),
                false => (&away[..], table),
            };
            self.sql(&format!("ALTER TABLE {from} RENAME TO {to}"));
        }

        /// Leaves no room for more in `table`, or makes some again.
        pub(crate) fn fill(&self, table: &str, full: bool) {
            self.sql(&match full {
                true => format!(
                    "CREATE TRIGGER full_{table} BEFORE INSERT ON {table}
                     BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END"
                ),
                false => format!("DROP TRIGGER full_{table}"),
            });
        }

        /// Refuses to change or delete the rows of `table`, not to add some.
        pub(crate) fn refuse_updates(&self, table: &str) {
            for what in ["UPDATE", "DELETE"] {
                self.sql(&format!(
                    "DROP TRIGGER IF EXISTS no_{what}_{table};
                     CREATE TRIGGER no_{what}_{table} BEFORE {what} ON {table}
                     BEGIN SELECT RAISE(ABORT, 'refused'); END"
                ));
            }
        }

        /// Refuses every change to `table`.
        pub(crate) fn refuse(&self, table: &str) {
            for what in ["INSERT", "UPDATE", "DELETE"] {
                self.sql(&format!(
                    "CREATE TRIGGER no_{what}_{table} BEFORE {what} ON {table}
                     BEGIN SELECT RAISE(ABORT, 'refused'); END"
                ));
            }
        }
    }

    /// Libraries of earlier versions: the newest file at a place counts, and
    /// it is read only once.
    #[test]
    fn learns_whose_files_are_from_an_older_library() {
        let store = Store::in_memory();
        for (hash, post, path, at) in [
            ("h2", "patreon:7:2", "C:/d/A.png", 2),
            ("h1", "patreon:7:1", "C:\\d\\A.png", 1),
        ] {
            store.record_file(hash, post, path, at).unwrap();
        }
        store.conn.lock().execute("DELETE FROM names", []).unwrap();
        assert_eq!(store.owner_of(Path::new("C:/d/A.png")), None);
        store.learn_names(&[]).unwrap();
        let owner = || store.owner_of(Path::new("C:/d/A.png"));
        assert_eq!(owner().as_deref(), Some("patreon:7:2"));
        store.own(Path::new("C:/d/A.png"), "patreon:7:3").unwrap();
        store.learn_names(&[]).unwrap();
        assert_eq!(owner().as_deref(), Some("patreon:7:3"));
        store.forget_known().unwrap();
        assert_eq!(owner(), None);
    }

    fn kinds(store: &Store, post: &str) -> Vec<String> {
        let mut kinds: Vec<_> = store.texts_of(post).into_iter().collect();
        kinds.sort();
        kinds
    }

    #[test]
    fn the_texts_saved_with_a_post_are_remembered() {
        let store = Store::in_memory();
        let (old, new) = ("patreon:7:1", "patreon:7:2");
        let mut all = TEXT_KINDS;
        all.sort();
        // Downloaded before it was noted: all of them count as saved.
        store.record_post(old, "Old", 1).unwrap();
        assert_eq!(kinds(&store, old), all);
        assert!(kinds(&store, new).is_empty());
        store.record_texts(new, &["text"]).unwrap();
        store.record_texts(new, &[]).unwrap();
        store.record_texts(new, &["links"]).unwrap();
        store.record_post(new, "New", 1).unwrap();
        assert_eq!(kinds(&store, new), ["links", "text"]);
        // On another site it has what it has here.
        store.copy_marks("patreon:7", "patreon@kemono:7").unwrap();
        assert_eq!(kinds(&store, "patreon@kemono:7:1"), all);
        assert_eq!(kinds(&store, "patreon@kemono:7:2"), ["links", "text"]);
        // One file is forgotten: the texts are beside those that are left.
        for (hash, post) in [("a", old), ("b", old), ("c", new)] {
            store
                .record_file(hash, post, &format!("/{hash}"), 1)
                .unwrap();
        }
        store.record_copy("a", new, "/copy", 1).unwrap();
        let posts = [old.to_string(), new.to_string()];
        store
            .forget_files(&["a".into(), "c".into()], &posts)
            .unwrap();
        assert!(store.known_posts(&posts).is_empty());
        assert_eq!(kinds(&store, old), all);
        assert_eq!(kinds(&store, new), ["links", "text"]);
        // The last one: they went with it.
        store.forget_files(&["b".into()], &posts[..1]).unwrap();
        assert!(kinds(&store, old).is_empty());
        // A damaged file leaves the texts beside it, an archive takes them along.
        for (path, left) in [("/a.png", 2), ("/a.zip", 0)] {
            store.forget_files(&["a".into(), "b".into()], &[]).unwrap();
            store.sql("DELETE FROM file_copies");
            store.record_file("d", new, path, 1).unwrap();
            store.forget_saved(&[path.into()], &posts[1..]).unwrap();
            assert_eq!(kinds(&store, new).len(), left, "{path}");
        }
        store.record_texts(new, &["text"]).unwrap();
        store.forget_known().unwrap();
        assert!(kinds(&store, new).is_empty());
        store.sql("DROP TABLE posts");
        assert!(store.record_texts("patreon:7:3", &[]).is_err());
        store.sql("DROP TABLE texts");
        assert!(kinds(&store, new).is_empty());
        assert!(store.record_texts(new, &[]).is_err());
        assert!(store.forget_files(&[], &posts).is_err());
    }

    #[test]
    fn a_value_that_cannot_be_read_is_no_missing_one() {
        let store = Store::in_memory();
        store.set("a", &1).unwrap();
        assert_eq!(store.read_value("a"), Ok(Some(1)));
        assert_eq!(store.read_value::<i32>("b"), Ok(None));
        assert_eq!(store.read_value::<String>("a"), Ok(None));
        store.break_reads("kv", true);
        assert!(store.read_value::<i32>("a").is_err());
        assert_eq!(store.get::<i32>("a"), None);
    }

    #[test]
    fn a_zip_that_was_unpacked_and_deleted_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::in_memory();
        let zip = dir.path().join("pack.zip");
        let path = zip.to_string_lossy();
        store.record_file("a", "s:c:p", &path, 1).unwrap();
        assert!(store.has_saved(&zip) && !store.has_saved(dir.path()));
        let known = || {
            let hashes = ["a".to_string()];
            let known = store.known_hashes(&hashes).len();
            assert_eq!(store.known_in("s:c:p", &hashes).len(), known);
            known
        };
        assert_eq!(known(), 0);
        std::fs::create_dir(dir.path().join("pack")).unwrap();
        assert_eq!(known(), 1);
    }

    /// One page of the file is garbage, and the rest is fine: SQLite opens it.
    #[test]
    fn what_can_be_read_of_a_damaged_library_is_kept() {
        for (table, lost) in [("history", 1), ("kv", 2)] {
            let dir = tempfile::tempdir().unwrap();
            let db = dir.path().join("library.db");
            let store = Store::open(&db).unwrap();
            store.set("settings", &"mine").unwrap();
            store
                .sync_jobs(&["j".into()], &[("j".into(), "{}".into())], 0)
                .unwrap();
            store.add_history(&HistoryEntry::sample("h", 1)).unwrap();
            store
                .put_favorite(&Favorite::creator("patreon", "1", "Cat", 5))
                .unwrap();
            store.sql("PRAGMA wal_checkpoint(TRUNCATE)");
            let number = |sql: &str| -> usize {
                let conn = store.conn.lock();
                conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap() as usize
            };
            let size = number("PRAGMA page_size");
            let sql = format!("SELECT rootpage FROM sqlite_master WHERE name = '{table}'");
            let at = (number(&sql) - 1) * size;
            drop(store);
            let mut bytes = std::fs::read(&db).unwrap();
            bytes[at..at + size].fill(0xa5);
            std::fs::write(&db, &bytes).unwrap();

            let (store, aside) = Store::open_or_set_aside(&db).unwrap();
            assert_eq!(std::fs::read(aside.unwrap()).unwrap().len(), bytes.len());
            assert_eq!(store.list_favorites().len(), 1);
            let count = |table: &str| -> usize {
                let sql = format!("SELECT COUNT(*) FROM {table}");
                let conn = store.conn.lock();
                conn.query_row(&sql, [], |r| r.get::<_, i64>(0)).unwrap() as usize
            };
            // Without the settings no download goes on by itself.
            let kept = [count("history"), count("kv"), count("jobs")];
            assert_eq!(kept.iter().filter(|n| **n == 0).count(), lost, "{kept:?}");
            assert_eq!(count(table), 0);
        }
    }

    #[test]
    fn a_damaged_library_is_set_aside() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        std::fs::write(&db, "not a database ".repeat(400)).unwrap();
        // What belongs to it goes with it.
        std::fs::write(dir.path().join("library.db-shm"), "its own").unwrap();
        let (store, aside) = Store::open_or_set_aside(&db).unwrap();
        let aside = aside.expect("the damaged file is moved");
        let with_it = format!("{}-shm", aside.display());
        assert_eq!(std::fs::read(with_it).unwrap(), b"its own");
        assert!(aside.exists());
        assert!(aside.to_string_lossy().contains("library.db.damaged-"));
        store.set("k", &1).unwrap();
        assert_eq!(store.get::<i32>("k"), Some(1));
        drop(store);
        // A good library opens as it is.
        let (_store, aside) = Store::open_or_set_aside(&db).unwrap();
        assert!(aside.is_none());
    }

    #[test]
    fn remembers_files_posts_and_kv() {
        let store = Store::in_memory();
        let dir = tempfile::tempdir().unwrap();
        let saved = dir.path().join("b.png");
        std::fs::write(&saved, b"x").unwrap();
        store
            .record_file("h1", "p", &saved.to_string_lossy(), 1)
            .unwrap();
        store.record_post("s:c:p", "Title", 1).unwrap();
        assert_eq!(
            store.known_hashes(&["h1".into(), "h2".into()]),
            ["h1".to_string()].into()
        );
        // Deleted from disk: no longer counts, but the record stays.
        std::fs::remove_file(&saved).unwrap();
        assert!(store.known_hashes(&["h1".into()]).is_empty());
        assert_eq!(store.counts().files, 1);
        std::fs::write(&saved, b"x").unwrap();
        assert_eq!(store.known_hashes(&["h1".into()]).len(), 1);
        assert_eq!(store.known_posts(&["s:c:p".into()]).len(), 1);
        store.set("answer", &42).unwrap();
        assert_eq!(store.get::<i32>("answer"), Some(42));
        assert_eq!(store.get::<i32>("missing"), None);
        assert_eq!(store.counts().files, 1);
        store.forget_known().unwrap();
        assert!(store.known_hashes(&["h1".into()]).is_empty());
    }

    #[test]
    fn keeps_history_watch_and_favorites() {
        let store = Store::in_memory();
        let mut e = HistoryEntry::sample("a", 10);
        store.add_history(&e).unwrap();
        e.id = "b".into();
        e.finished_at = 20;
        store.add_history(&e).unwrap();
        let list = store.list_history();
        assert_eq!(
            list.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            ["b", "a"]
        );
        // A time no calendar has (a damaged backup) can still be shown.
        for (id, at, shown) in [("late", i64::MAX, LAST_TIME), ("early", i64::MIN, 0)] {
            e.id = id.into();
            e.finished_at = at;
            store.add_history(&e).unwrap();
            let all = store.list_history();
            let found = all.iter().find(|e| e.id == id).unwrap();
            assert_eq!(found.finished_at, shown);
            store.remove_history(std::slice::from_ref(&e.id)).unwrap();
        }
        assert!(store.get_history("a").is_some());
        store.remove_history(&["a".into()]).unwrap();
        assert_eq!(store.list_history().len(), 1);
        store.clear_history(false).unwrap();
        assert!(store.list_history().is_empty());

        let w = WatchEntry::new("patreon", "1", None, "Cat", 0);
        store.save_watch(std::slice::from_ref(&w)).unwrap();
        assert_eq!(store.list_watch(), vec![w]);

        let f = Favorite::creator("patreon", "1", "Cat", 5);
        store.put_favorite(&f).unwrap();
        assert_eq!(store.list_favorites().len(), 1);
        store
            .remove_favorites(std::slice::from_ref(&f.key))
            .unwrap();
        assert_eq!(store.counts().favorites, 0);
    }
}

#[cfg(test)]
mod hardening_tests {
    use super::records::*;
    use super::*;

    #[test]
    fn a_removed_favorite_does_not_come_back_and_a_second_add_keeps_the_first() {
        let store = Store::in_memory();
        let fav = Favorite::creator("patreon", "7", "Aster", 1);
        store.add_favorite(&fav).unwrap();
        store
            .edit_favorite(&fav.key, |f| f.note = "keep me".into())
            .unwrap()
            .unwrap();
        // A second add (a double click) does not reset the note.
        let again = store
            .add_favorite(&Favorite::creator("patreon", "7", "Aster", 2))
            .unwrap();
        assert_eq!(again.note, "keep me");
        assert_eq!(again.added_at, 1);
        // One that cannot be read reads as it was asked for.
        store
            .conn
            .lock()
            .execute("UPDATE favorites SET data = 'damaged'", [])
            .unwrap();
        assert_eq!(store.add_favorite(&fav).unwrap().added_at, 1);
        store
            .remove_favorites(std::slice::from_ref(&fav.key))
            .unwrap();
        // A download that finishes later only marks a favorite still there.
        let marked = store
            .edit_favorite(&fav.key, |f| f.last_downloaded_at = Some(9))
            .unwrap();
        assert!(marked.is_none());
        assert!(store.list_favorites().is_empty());
    }

    /// The disk fails while the queue is read at the start: what was not seen
    /// is not taken for removed when the queue is saved.
    #[test]
    fn what_could_not_be_read_is_not_deleted_later() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        let watched = WatchEntry::new("patreon", "1", None, "Cat", 0);
        let store = Store::open(&path).unwrap();
        store
            .sync_jobs(&["old".into()], &[("old".into(), "{}".into())], 0)
            .unwrap();
        store.save_watch(std::slice::from_ref(&watched)).unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        for table in ["jobs", "watch"] {
            store.break_reads(table, true);
        }
        assert!(store.load_jobs().is_empty() && store.read_watch().is_err());
        // It fails between two rows.
        let fault = "abs(-9223372036854775807 - 1)";
        store.sql(&format!(
            "CREATE VIEW watch AS SELECT 'a' AS key, {fault} AS data, 0 AS position"
        ));
        assert!(store.read_watch().is_err());
        store.sql("DROP VIEW watch");
        for table in ["jobs", "watch"] {
            store.break_reads(table, false);
        }
        store.sync_jobs(&[], &[], 0).unwrap();
        store.save_watch(&[]).unwrap();
        let counts = |table: &str| -> i64 {
            let sql = format!("SELECT COUNT(*) FROM {table}");
            let conn = store.conn.lock();
            conn.query_row(&sql, [], |r| r.get(0)).unwrap()
        };
        assert_eq!((counts("jobs"), counts("watch")), (1, 1));
        // Read again, it can be removed.
        assert_eq!(store.list_watch(), [watched]);
        store.save_watch(&[]).unwrap();
        assert_eq!(counts("watch"), 0);
    }

    #[test]
    fn a_saved_job_that_cannot_be_read_is_kept_not_deleted() {
        let store = Store::in_memory();
        store
            .conn
            .lock()
            .execute(
                "INSERT INTO jobs (id, position, data) VALUES ('old', 0, '{\"from\": \"a newer version\"}')",
                [],
            )
            .unwrap();
        assert!(store.load_jobs().is_empty());
        store.sync_jobs(&[], &[], 0).unwrap();
        let left: i64 = store
            .conn
            .lock()
            .query_row("SELECT COUNT(*) FROM jobs WHERE id = 'old'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(left, 1);
    }
}

#[cfg(test)]
mod failure_tests {
    use super::records::*;
    use super::*;

    fn job(id: &str) -> Job {
        let options = crate::jobs::model::JobOptions::from_settings(
            &crate::settings::Settings::default(),
            &Default::default(),
        );
        serde_json::from_value(serde_json::json!({
            "id": id, "createdAt": 0, "title": id, "subtitle": "", "creator": null,
            "status": "queued", "options": options, "postCount": 0, "items": [], "refs": [],
        }))
        .unwrap()
    }

    /// Items are noted one by one while their job is not written.
    #[test]
    fn what_was_noted_of_a_job_counts() {
        let store = Store::in_memory();
        let item = |id: &str, bytes: u64| -> Item {
            serde_json::from_value(serde_json::json!({
                "id": id, "post": { "service": "s", "creatorId": "c", "postId": "1" },
                "label": id, "path": id, "status": "done", "attempts": 0,
                "bytes": bytes, "totalBytes": 0, "kind": "text", "text": "",
            }))
            .unwrap()
        };
        let mut whole = job("j");
        whole.items = vec![item("a", 0)];
        let text = serde_json::to_string(&whole).unwrap();
        let order = ["j".to_string()];
        let write = |noted| store.sync_jobs(&order, &[("j".into(), text.clone())], noted);
        write(0).unwrap();
        store.note_item("j", &item("a", 1)).unwrap();
        let noted = store.note_item("j", &item("a", 2)).unwrap();
        assert_eq!((noted, store.last_note()), (2, 2));
        store.sql("INSERT INTO job_items (job, item, data) VALUES ('j', 'x', 'not an item')");
        let bytes = || store.load_jobs()[0].items[0].bytes;
        assert_eq!(bytes(), 2);
        // Of a post that was still being looked up.
        store.note_item("j", &item("b", 3)).unwrap();
        let (jobs, left) = store.read_jobs().unwrap();
        assert_eq!((jobs.len(), &left["j"]), (1, &vec![item("b", 3)]));
        // The job is written: what came after that still counts.
        write(noted).unwrap();
        assert_eq!(bytes(), 0);
        assert_eq!(store.read_jobs().unwrap().1["j"].len(), 1);
        store.sync_jobs(&[], &[], 0).unwrap();
        write(0).unwrap();
        assert!(store.read_jobs().unwrap().1.is_empty());
        // A number is never given again: it could be of one that is written.
        assert_eq!(store.last_note(), 0);
        assert!(store.note_item("j", &item("a", 1)).unwrap() > 2);
        store.sql("DROP TABLE job_items");
        assert!(store.read_jobs().is_err() && store.note_item("j", &item("a", 1)).is_err());
        assert!(write(0).is_err());
        let empty = Store::in_memory();
        empty.sql("DROP TABLE job_items");
        assert!(empty.sync_jobs(&[], &[], 0).is_err());
    }

    /// The files say who wrote last, the list does not: where they disagree
    /// a name is nobody's. A file on its way keeps its name.
    #[test]
    fn an_older_list_does_not_overrule_the_files() {
        let store = Store::in_memory();
        store
            .record_file("h", "patreon:7:22", "/d/a.png", 1)
            .unwrap();
        store
            .record_file("k", "patreon:7:11", "/d/k.png", 1)
            .unwrap();
        store.conn.lock().execute("DELETE FROM names", []).unwrap();
        let mut job = job("j");
        let options = job.options.clone();
        let of = |path: Option<&str>, status: ItemStatus| {
            let creator = crate::jobs::model::CreatorInfo {
                service: "patreon".into(),
                id: "7".into(),
                name: "Aster".into(),
            };
            let mut i = crate::jobs::plan::announcements_item(&options, &creator, 0);
            i.post.post_id = "1".into();
            i.target = path.map(str::to_string);
            i.status = status;
            i
        };
        job.items = vec![
            of(Some("/d/wait.png"), ItemStatus::Pending),
            of(Some("/d/k.png"), ItemStatus::Failed),
            of(Some("/d/a.png"), ItemStatus::Done),
            of(Some("/d/a.png"), ItemStatus::Done),
            of(Some("/d/text.txt"), ItemStatus::Done),
            of(None, ItemStatus::Done),
        ];
        store.learn_names(&[job]).unwrap();
        let owner = |path: &str| store.owner_of(Path::new(path));
        assert_eq!(owner("/d/a.png"), None);
        assert_eq!(owner("/d/k.png").as_deref(), Some("patreon:7:11"));
        for path in ["/d/wait.png", "/d/text.txt"] {
            assert_eq!(owner(path).as_deref(), Some("patreon:7:1"), "{path}");
        }
    }

    #[test]
    fn saved_jobs_replace_the_ones_before_in_their_order() {
        let store = Store::in_memory();
        store.save_jobs(&[job("a"), job("b")]).unwrap();
        store.save_jobs(&[job("c"), job("a")]).unwrap();
        let ids: Vec<String> = store.load_jobs().into_iter().map(|j| j.id).collect();
        assert_eq!(ids, ["c", "a"]);
    }

    /// A library whose tables are gone (another program, a broken disk):
    /// reads find nothing and writes say that they failed.
    #[test]
    fn a_library_that_lost_its_tables_reads_empty_and_refuses_writes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        let store = Store::open(&path).unwrap();
        Connection::open(&path)
            .unwrap()
            .execute_batch(
                "DROP TABLE kv; DROP TABLE jobs; DROP TABLE files; DROP TABLE posts;
                 DROP TABLE history; DROP TABLE watch; DROP TABLE favorites;
                 DROP TABLE seen; DROP TABLE file_copies;",
            )
            .unwrap();
        let one = ["x".to_string()];
        let entry = HistoryEntry::sample("h", 1);
        let watched = WatchEntry::new("patreon", "1", None, "Cat", 0);
        let favorite = Favorite::creator("patreon", "1", "Cat", 5);

        assert_eq!(store.get::<i32>("k"), None);
        assert!(store.load_jobs().is_empty());
        assert!(store.known_hashes(&one).is_empty());
        assert!(store.known_posts(&one).is_empty());
        assert!(store.known_in("p", &one).is_empty());
        assert!(store.seen_posts(&one).is_empty());
        assert!(store.list_known_files().is_empty());
        assert!(store.list_known_files_with_time().is_empty());
        assert_eq!(store.path_of("x"), None);
        assert_eq!(store.file_record("x"), None);
        assert!(store.list_history().is_empty());
        assert!(store.get_history("h").is_none());
        assert!(store.list_watch().is_empty());
        assert!(store.list_favorites().is_empty());
        assert_eq!((store.counts().files, store.counts().favorites), (0, 0));

        let writes = [
            store.set("k", &1),
            store.save_jobs(&[job("a")]),
            store.sync_jobs(&one, &[("x".into(), "{}".into())], 0),
            store.record_file("h", "p", "f", 1),
            store.mark_seen("p", 1),
            store.copy_marks("a:1", "b:1"),
            store.record_post("p", "t", 1),
            store.forget_files(&one, &one),
            store.forget_known(),
            {
                store.index.break_it();
                store.forget_known()
            },
            store.add_history(&entry),
            store.remove_history(&one),
            store.clear_history(true),
            store.save_watch(std::slice::from_ref(&watched)),
            store.put_favorite(&favorite),
            store.add_favorite(&favorite).map(|_| ()),
            store.edit_favorite("x", |_| {}).map(|_| ()),
            store.remove_favorites(&one),
        ];
        for (i, write) in writes.into_iter().enumerate() {
            let error = write.expect_err(&format!("write {i}"));
            assert!(error.contains("no such table"), "{i}: {error}");
        }
    }

    #[test]
    fn a_library_that_cannot_be_opened_is_left_where_it_is() {
        let dir = tempfile::tempdir().unwrap();
        // A folder in the place of the file: not damaged, just not openable.
        let folder = dir.path().join("library.db");
        std::fs::create_dir(&folder).unwrap();
        assert!(Store::open(&folder).is_err());
        assert!(Store::open_or_set_aside(&folder).is_err());
        assert!(folder.is_dir());
        // And where its folder cannot be made.
        std::fs::write(dir.path().join("file"), "x").unwrap();
        let below = dir.path().join("file").join("sub").join("library.db");
        assert!(Store::open(&below).is_err());
        assert!(Store::open_or_set_aside(&below).is_err());
    }

    /// A change the library refuses, at any step of it, is an error and
    /// leaves what was there.
    #[test]
    fn a_change_the_library_refuses_is_an_error_and_changes_nothing() {
        let store = Store::in_memory();
        let one = ["a".to_string()];
        let watched = [WatchEntry::new("patreon", "1", None, "Cat", 0)];
        let favorite = Favorite::creator("patreon", "1", "Cat", 5);
        store.save_jobs(&[job("a")]).unwrap();
        store.add_history(&HistoryEntry::sample("a", 1)).unwrap();
        store.record_file("a", "a", "/a.png", 1).unwrap();
        store.record_post("a", "A", 1).unwrap();
        store.save_watch(&watched).unwrap();
        store.put_favorite(&favorite).unwrap();
        let refused = |result: Result<()>| {
            let error = result.unwrap_err();
            assert!(error.contains("refused"), "{error}");
        };

        store.refuse("jobs");
        refused(store.save_jobs(&[job("b")]));
        refused(store.sync_jobs(&[], &[("b".into(), "{}".into())], 0));
        refused(store.sync_jobs(&["b".into(), "a".into()], &[], 0));
        refused(store.sync_jobs(&[], &[], 0));
        assert_eq!(store.load_jobs().len(), 1);

        store.refuse("history");
        refused(store.remove_history(&one));
        refused(store.clear_history(false));

        store.refuse("watch");
        refused(store.save_watch(&watched));
        assert_eq!(store.list_watch(), watched);

        store.refuse("favorites");
        refused(
            store
                .edit_favorite(&favorite.key, |f| f.note = "n".into())
                .map(drop),
        );
        refused(store.remove_favorites(std::slice::from_ref(&favorite.key)));
        assert_eq!(store.list_favorites(), std::slice::from_ref(&favorite));

        let files = ["a".to_string()];
        store.set("whole:[\"s\",\"1\",null]", &1).unwrap();
        store.refuse("kv");
        refused(store.forget_files(&[], &["s:1:2".into()]));
        store.refuse("posts");
        refused(store.forget_files(&[], &files));
        store.refuse("files");
        refused(store.forget_files(&files, &[]));
        assert_eq!(store.counts().files, 1);
        store.sql("DROP TRIGGER no_DELETE_history");
        refused(store.clear_history(true));
        store.sql("DROP TABLE posts");
        // With files left, and with none.
        for post in [&files[0][..], "b"] {
            let error = store.forget_files(&[], &[post.into()]).unwrap_err();
            assert!(error.contains("no such table"), "{error}");
        }
        for table in ["files", "file_copies"] {
            let empty = Store::in_memory();
            empty.sql(&format!("DROP TABLE {table}"));
            assert!(empty.forget_files(&[], &files).is_err());
        }
        let empty = Store::in_memory();
        empty.sql("DROP TABLE kv");
        assert!(empty.forget_files(&[], &files).is_err());
        // With nothing to delete first, it is the writing that is refused.
        let empty = Store::in_memory();
        empty.refuse("jobs");
        refused(empty.save_jobs(&[job("a")]));
    }

    /// Where the change cannot even be started, or cannot be kept at its end.
    #[test]
    fn a_change_that_cannot_be_started_or_kept_is_an_error() {
        let store = Store::in_memory();
        let watched = [WatchEntry::new("patreon", "1", None, "Cat", 0)];
        let favorite = Favorite::creator("patreon", "1", "Cat", 5);
        store.put_favorite(&favorite).unwrap();
        let failed = |result: Result<()>, because: &str| {
            let error = result.unwrap_err();
            assert!(error.contains(because), "{error}");
        };

        store.sql("BEGIN");
        failed(store.save_jobs(&[]), "within a transaction");
        failed(store.sync_jobs(&[], &[], 0), "within a transaction");
        failed(store.forget_files(&[], &[]), "within a transaction");
        failed(store.save_watch(&watched), "within a transaction");
        failed(store.copy_marks("a:1", "b:1"), "within a transaction");
        failed(
            store.edit_favorite(&favorite.key, |_| {}).map(drop),
            "within a transaction",
        );
        let new = [Favorite::creator("patreon", "2", "Dog", 6)];
        failed(store.add_favorites(&new).map(drop), "within a transaction");
        store.sql("ROLLBACK");

        // A rule that is only looked at as the change is kept.
        store.sql(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE parent (id INTEGER PRIMARY KEY);
             CREATE TABLE child (of INTEGER REFERENCES parent DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER late_watch AFTER INSERT ON watch BEGIN INSERT INTO child VALUES (1); END;
             CREATE TRIGGER late_favorite AFTER UPDATE ON favorites BEGIN INSERT INTO child VALUES (1); END;
             CREATE TRIGGER late_added AFTER INSERT ON favorites BEGIN INSERT INTO child VALUES (1); END;",
        );
        failed(store.add_favorites(&new).map(drop), "FOREIGN KEY");
        failed(store.save_watch(&watched), "FOREIGN KEY");
        failed(
            store
                .edit_favorite(&favorite.key, |f| f.note = "n".into())
                .map(drop),
            "FOREIGN KEY",
        );
        assert!(store.list_watch().is_empty());
        assert_eq!(store.list_favorites(), [favorite]);
    }

    /// Values of the wrong kind (another program wrote them): those rows are
    /// left out, the others are read.
    #[test]
    fn rows_with_values_of_the_wrong_kind_are_left_out() {
        let store = Store::in_memory();
        store.record_file("good", "p", "/good.png", 1).unwrap();
        store.sql(
            "INSERT INTO files VALUES (x'01', 'p', '/1', 1);
             INSERT INTO files VALUES ('post', x'00', '/2', 1);
             INSERT INTO files VALUES ('path', 'p', x'00', 1);
             INSERT INTO files VALUES ('at', 'p', '/4', x'00');
             INSERT INTO jobs VALUES (x'00', 0, '{}');
             INSERT INTO jobs VALUES ('data', 1, x'00');",
        );
        let paths: Vec<String> = store
            .list_known_files()
            .into_iter()
            .map(|k| k.path)
            .collect();
        assert_eq!(paths, ["/good.png", "/4"]);
        let with_time = store.list_known_files_with_time();
        assert_eq!(with_time.len(), 1);
        assert_eq!(with_time[0].0.hash, "good");
        for bad in ["post", "path", "at"] {
            assert_eq!(store.file_record(bad), None, "{bad}");
        }
        assert!(store.load_jobs().is_empty());

        // What was added cannot be read back.
        store.sql(
            "CREATE TRIGGER spoil AFTER INSERT ON favorites
             BEGIN UPDATE favorites SET data = x'00'; END",
        );
        let favorite = Favorite::creator("patreon", "1", "Cat", 5);
        assert!(store.add_favorite(&favorite).is_err());
    }

    #[test]
    fn a_value_that_cannot_be_written_down_is_not_stored() {
        let store = Store::in_memory();
        let pairs = std::collections::HashMap::from([((1, 2), 3)]);
        assert!(store.set("pairs", &pairs).is_err());
        assert_eq!(store.get_raw("pairs"), None);
    }

    /// A table of the same name that is something else.
    #[test]
    fn a_library_with_other_tables_is_not_opened_or_moved() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        rusqlite::Connection::open(&db)
            .unwrap()
            .execute_batch("CREATE TABLE history (other TEXT)")
            .unwrap();
        assert!(Store::open(&db).is_err());
        assert!(Store::open_or_set_aside(&db).is_err());
        assert!(db.is_file());
    }

    /// The damaged file is held open by another program, or something takes
    /// its place the moment it is moved.
    #[cfg(windows)]
    #[test]
    fn a_damaged_library_that_cannot_be_replaced_stops_the_opening() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        std::fs::write(&db, "not a database ".repeat(400)).unwrap();
        {
            // Read and written by others, but not renamed.
            let _held = std::fs::File::options()
                .read(true)
                .share_mode(0x1 | 0x2)
                .open(&db)
                .unwrap();
            assert!(Store::open_or_set_aside(&db).is_err());
            assert!(db.is_file());
        }
        let _taken = crate::seam::testing::at("set-aside", db.display(), |path| {
            std::fs::create_dir(path).unwrap();
        });
        assert!(Store::open_or_set_aside(&db).is_err());
        assert!(db.is_dir());
    }

    #[test]
    fn a_known_file_with_a_damaged_record_is_not_known() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        std::fs::write(&file, "x").unwrap();
        for column in ["path", "post"] {
            let store = Store::in_memory();
            store
                .record_file("h", "patreon:7:1", &file.to_string_lossy(), 1)
                .unwrap();
            assert_eq!(store.known_hashes(&["h".into()]).len(), 1);
            store.sql(&format!("UPDATE files SET {column} = x'00'"));
            assert!(store.known_hashes(&["h".into()]).is_empty(), "{column}");
        }
    }

    #[test]
    fn a_post_has_its_own_files_and_its_copies() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::in_memory();
        let put = |name: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, "x").unwrap();
            path.to_string_lossy().into_owned()
        };
        let (first, copy) = (put("a.png"), put("b.png"));
        store.record_file("h", "patreon:7:1", &first, 1).unwrap();
        store.record_copy("h", "patreon:7:2", &copy, 2).unwrap();
        let has = |post: &str| store.known_in(post, &["h".into(), "other".into()]).len();
        let all = || ["1", "2", "3"].map(|id| has(&format!("patreon:7:{id}")));
        assert_eq!(all(), [1, 1, 0]);
        assert_eq!(store.path_of("h"), Some(first));
        assert_eq!(
            store.owner_of(Path::new(&copy)).as_deref(),
            Some("patreon:7:2")
        );
        std::fs::remove_file(&copy).unwrap();
        assert_eq!(all(), [1, 0, 0]);
        let copy = put("b.png");
        assert_eq!(all(), [1, 1, 0]);
        // Another post's file took the name.
        store.own(Path::new(&copy), "patreon:7:9").unwrap();
        assert_eq!(all(), [1, 0, 0]);
        store.own(Path::new(&copy), "patreon:7:2").unwrap();
        // What cannot be forgotten whole is not forgotten in part.
        store.sql("CREATE TRIGGER t BEFORE DELETE ON files BEGIN SELECT RAISE(ABORT, 'no'); END");
        store.record_file("k", "patreon:7:3", &copy, 3).unwrap();
        store.own(Path::new(&copy), "patreon:7:2").unwrap();
        assert!(store
            .forget_saved(std::slice::from_ref(&copy), &[])
            .is_err());
        assert_eq!(all(), [1, 1, 0]);
        store.sql("DROP TRIGGER t");
        store.forget_known().unwrap();
        assert_eq!(all(), [0, 0, 0]);
        // A damaged library knows nothing and says so.
        store.sql("DROP TABLE file_copies");
        assert_eq!(all(), [0, 0, 0]);
        assert!(store.record_copy("h", "patreon:7:2", &copy, 2).is_err());
        assert!(store.forget_files_at(Path::new(&copy)).is_err());
        assert!(store
            .forget_saved(std::slice::from_ref(&copy), &[])
            .is_err());
    }

    #[test]
    fn a_damaged_line_about_a_copy_is_left_out() {
        for broken in [
            "x'00', 'p', 'c', 1",
            "'h', x'00', 'c', 1",
            "'h', 'p', x'00', 1",
            "'h', 'p', 'c', 'x'",
        ] {
            let store = Store::in_memory();
            store.sql(&format!("INSERT INTO file_copies VALUES ({broken})"));
            assert!(store.list_saved_files().is_empty(), "{broken}");
        }
    }

    #[test]
    fn a_name_that_cannot_be_written_down_is_an_error() {
        let store = Store::in_memory();
        store.sql("DROP TABLE names");
        assert!(store.own(Path::new("a.png"), "patreon:7:1").is_err());
    }

    /// Names are learned all at once or not at all.
    #[test]
    fn a_damaged_library_learns_no_names() {
        let saved = |path: &str| {
            let creator = crate::jobs::model::CreatorInfo {
                service: "patreon".into(),
                id: "7".into(),
                name: "Aster".into(),
            };
            let options = job("j").options;
            let mut item = crate::jobs::plan::announcements_item(&options, &creator, 0);
            item.post.post_id = "9".into();
            item.target = Some(path.into());
            item.status = crate::jobs::model::ItemStatus::Done;
            item
        };
        let mut list = job("j");
        list.items = vec![saved("/d/a.png"), saved("/d/b.png")];
        let refused = "BEGIN SELECT RAISE(ABORT, 'refused'); END";
        for damage in [
            // Another change is under way.
            "BEGIN".to_string(),
            "DROP TABLE names".into(),
            "DROP TABLE names; CREATE TABLE names (path TEXT)".into(),
            "DROP TABLE files".into(),
            // The files cannot be read through, or not as text.
            "DROP TABLE files; CREATE VIEW files AS SELECT
             abs(-9223372036854775808) AS path, 'p' AS post, 1 AS at, 1 AS rowid"
                .into(),
            "UPDATE files SET path = x'00'".into(),
            "UPDATE files SET post = x'00'".into(),
            format!("CREATE TRIGGER t BEFORE INSERT ON names {refused}"),
            "CREATE TRIGGER t BEFORE DELETE ON names
             BEGIN SELECT * FROM nowhere; END"
                .into(),
            format!("CREATE TRIGGER t BEFORE DELETE ON names {refused}"),
            format!(
                "CREATE TRIGGER t BEFORE INSERT ON names
                 WHEN NEW.post = 'patreon:7:9' {refused}"
            ),
        ] {
            let store = Store::in_memory();
            store
                .record_file("h", "patreon:7:1", "/d/a.png", 1)
                .unwrap();
            store.sql("DELETE FROM names");
            store.sql(&damage);
            assert!(
                store.learn_names(std::slice::from_ref(&list)).is_err(),
                "{damage}"
            );
            assert_eq!(store.owner_of(Path::new("/d/a.png")), None, "{damage}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn forgetting_a_path_forgets_its_copies_too() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("A")).unwrap();
        // The engine spells a target like this on Windows: root.join("A/z.zip").
        let target = dir.path().join("A/z.zip");
        std::fs::write(&target, b"z").unwrap();
        let spelled = target.to_string_lossy().into_owned();
        let store = Store::in_memory();
        store.record_copy("h", "patreon:7:2", &spelled, 1).unwrap();
        assert_eq!(store.known_in("patreon:7:2", &["h".into()]).len(), 1);
        // (engine.rs: a damaged archive set aside, or a name taken anew.)
        store.forget_files_at(&target).unwrap();
        assert!(
            store.known_in("patreon:7:2", &["h".into()]).is_empty(),
            "the copy is still recorded at a path that was forgotten"
        );
    }
}
