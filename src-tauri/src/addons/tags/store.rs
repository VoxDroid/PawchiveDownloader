//! aitags.db, beside the library: which pictures were looked at and the tags
//! they got. A file of its own, so hours of work are not lost with words.db
//! and are removed by deleting it. It is never kept in memory only: when it
//! cannot be opened nothing is tagged.
//!
//! Tags hang on a picture's content (its SHA-256), so a picture that is moved
//! or saved twice is looked at once. `pictures` says which file of which post
//! has that content, with a mark that changes when the file does. Rows of
//! other rules than today's are not shown; they are replaced when the picture
//! is looked at again.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::types::FromSql;
use rusqlite::{params, params_from_iter, Connection, ErrorCode, Params, Row};

use super::filter::{self, Tags};

const NAME: &str = "aitags.db";

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS pictures (id TEXT, post TEXT, mark TEXT NOT NULL, content TEXT NOT NULL, PRIMARY KEY (id, post)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS pictures_post ON pictures (post);
CREATE INDEX IF NOT EXISTS pictures_content ON pictures (content);
CREATE TABLE IF NOT EXISTS looked (content TEXT, model TEXT, failed INTEGER NOT NULL, PRIMARY KEY (content, model)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS tags (content TEXT, model TEXT, tag TEXT, PRIMARY KEY (content, model, tag)) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS tags_tag ON tags (tag, model);
";

/// Who made a tag: the model and the rules.
pub(super) fn model_key() -> String {
    format!("wd-vit-tagger-v3/{}", filter::RULES)
}

pub(super) type Result<T> = rusqlite::Result<T>;

/// A file of a post: its id, its post and its mark.
pub(super) type Place<'a> = (&'a str, &'a str, &'a str);

pub(super) struct Store {
    dir: PathBuf,
    conn: Option<Connection>,
}

impl Store {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_path_buf(),
            conn: None,
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.join(NAME)
    }

    /// The open file, made when it is not there. A damaged one is set aside
    /// and a new one begun; any other trouble leaves the file alone.
    pub fn conn(&mut self) -> Result<&mut Connection> {
        let conn = match self.conn.take() {
            Some(conn) => conn,
            None => self.open()?,
        };
        Ok(self.conn.insert(conn))
    }

    fn open(&self) -> Result<Connection> {
        let path = self.path();
        let damaged = |e: &rusqlite::Error| {
            matches!(
                e.sqlite_error_code(),
                Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
            )
        };
        match at(&path) {
            Err(e) if damaged(&e) => {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_millis());
                let aside = self.dir.join(format!("{NAME}.damaged-{stamp}"));
                if std::fs::rename(&path, aside).is_err() {
                    return Err(e);
                }
                for journal in ["-wal", "-shm"] {
                    let _ = std::fs::remove_file(self.dir.join(format!("{NAME}{journal}")));
                }
                at(&path)
            }
            opened => opened,
        }
    }

    /// Lets go of the file; it is opened again when it is needed.
    pub fn close(&mut self) {
        self.conn = None;
    }

    /// The open file, when there is one: reading never makes it.
    fn existing(&mut self) -> Option<&mut Connection> {
        if self.conn.is_none() && !self.path().exists() {
            return None;
        }
        self.conn().ok()
    }

    /// Every file that was noted, by its id: its mark and its content.
    pub fn known(&mut self) -> Result<HashMap<String, (String, String)>> {
        let found = noted(self.conn()?)?.into_iter();
        Ok(found
            .map(|[id, _, mark, content]| (id, (mark, content)))
            .collect())
    }

    /// The contents these rules have looked at, and whether that failed.
    pub fn looked(&mut self) -> Result<HashMap<String, bool>> {
        let sql = "SELECT content, failed FROM looked WHERE model = ?1";
        Ok(rows(self.conn()?, sql, [model_key()])?
            .into_iter()
            .collect())
    }

    /// Forgets the files that `posts` do not have any more, that changed or
    /// that are in another post now.
    /// Those of other posts stay: their drive may only be away, and what is
    /// not in the Library is not shown. The tags stay by content.
    pub fn prune(&mut self, listed: &HashSet<Place>, posts: &HashSet<String>) -> Result<()> {
        let ids: HashSet<&str> = listed.iter().map(|(id, _, _)| *id).collect();
        let tx = self.conn()?.transaction()?;
        for [id, post, mark, _] in noted(&tx)? {
            let there = listed.contains(&(id.as_str(), post.as_str(), mark.as_str()));
            if !there && (posts.contains(&post) || ids.contains(id.as_str())) {
                tx.execute(
                    "DELETE FROM pictures WHERE id = ?1 AND post = ?2",
                    [id, post],
                )?;
            }
        }
        tx.commit()
    }

    /// Notes files that were looked at before, with their contents.
    pub fn note(&mut self, files: &[(Place, &str)]) -> Result<()> {
        let tx = self.conn()?.transaction()?;
        for (place, content) in files {
            note(&tx, *place, content)?;
        }
        tx.commit()
    }

    /// Keeps what was found in a content, in place of what any rules found
    /// before, and notes the file it was read from.
    pub fn record(&mut self, place: Place, content: &str, tags: &Tags, failed: bool) -> Result<()> {
        let model = model_key();
        let tx = self.conn()?.transaction()?;
        note(&tx, place, content)?;
        tx.execute("DELETE FROM tags WHERE content = ?1", [content])?;
        tx.execute("DELETE FROM looked WHERE content = ?1", [content])?;
        tx.execute(
            "INSERT INTO looked (content, model, failed) VALUES (?1, ?2, ?3)",
            params![content, model, failed],
        )?;
        for tag in tags.ids() {
            tx.execute(
                "INSERT INTO tags (content, model, tag) VALUES (?1, ?2, ?3)",
                params![content, model, tag],
            )?;
        }
        tx.commit()
    }

    /// Forgets which files and posts there were.
    pub fn forget_places(&mut self) {
        if let Some(conn) = self.existing() {
            let _ = conn.execute("DELETE FROM pictures", []);
        }
    }

    /// Pairs of two columns for the values of a question's lists. Nothing
    /// when the file cannot be read.
    fn pairs(&mut self, sql: impl Fn(&str, &str) -> String, a: &[&str], b: &[&str]) -> Pairs {
        let mut out = Vec::new();
        let Some(conn) = self.existing() else {
            return out;
        };
        let model = model_key();
        let marks = |n: usize| vec!["?"; n].join(",");
        // (A question holds only so many values.)
        for a in a.chunks(500) {
            let sql = sql(&marks(a.len()), &marks(b.len()));
            let values = std::iter::once(model.as_str()).chain(a.iter().chain(b).copied());
            // (What cannot be read answers nothing.)
            out.extend(rows(conn, &sql, params_from_iter(values)).unwrap_or_default());
        }
        out
    }

    /// The posts with a picture that has one of these tags.
    pub fn posts_with(&mut self, tags: &[&str]) -> HashSet<String> {
        let sql = |a: &str, _: &str| {
            format!(
                "SELECT DISTINCT p.post, t.tag FROM tags t JOIN pictures p USING (content) \
                 WHERE t.model = ?1 AND t.tag IN ({a})"
            )
        };
        self.pairs(sql, tags, &[])
            .into_iter()
            .map(|(post, _)| post)
            .collect()
    }

    /// The tags of these files, by their ids.
    pub fn of_files(&mut self, ids: &[&str]) -> HashMap<String, Vec<String>> {
        let sql = |a: &str, _: &str| {
            format!(
                "SELECT DISTINCT p.id, t.tag FROM pictures p JOIN tags t USING (content) \
                 WHERE t.model = ?1 AND p.id IN ({a}) ORDER BY t.tag"
            )
        };
        grouped(self.pairs(sql, ids, &[]))
    }

    /// Which of these tags the pictures of these posts have, by post.
    pub fn of_posts(&mut self, posts: &[&str], tags: &[&str]) -> HashMap<String, Vec<String>> {
        if tags.is_empty() {
            return HashMap::new();
        }
        let sql = |a: &str, b: &str| {
            format!(
                "SELECT DISTINCT p.post, t.tag FROM pictures p JOIN tags t USING (content) \
                 WHERE t.model = ?1 AND p.post IN ({a}) AND t.tag IN ({b}) ORDER BY t.tag"
            )
        };
        grouped(self.pairs(sql, posts, tags))
    }

    /// Whether any tag is kept, of any rules.
    pub fn has_tags(&mut self) -> bool {
        let Some(conn) = self.existing() else {
            return false;
        };
        let sql = "SELECT EXISTS (SELECT 1 FROM tags)";
        conn.query_row(sql, [], |r| r.get(0)).unwrap_or(false)
    }

    /// The store's files that are there, the damaged ones too.
    fn files(&self) -> Vec<PathBuf> {
        let ours = |name: &str| name.starts_with(NAME);
        std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| ours(&e.file_name().to_string_lossy()))
            .map(|e| e.path())
            .collect()
    }

    pub fn size(&self) -> u64 {
        let size = |p: PathBuf| std::fs::metadata(p).map_or(0, |m| m.len());
        self.files().into_iter().map(size).sum()
    }

    /// Closes and deletes everything. One that another program holds is tried
    /// for a second.
    pub fn remove(&mut self) -> std::io::Result<()> {
        self.conn = None;
        let mut tries = 0;
        loop {
            let mut left = Ok(());
            for file in self.files() {
                if let Err(e) = std::fs::remove_file(file) {
                    left = Err(e);
                }
            }
            tries += 1;
            if left.is_ok() || tries == 5 {
                return left;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

type Pairs = Vec<(String, String)>;

/// The rows of a question, each read by `row`.
fn read<T>(
    conn: &Connection,
    sql: &str,
    values: impl Params,
    row: impl FnMut(&Row) -> Result<T>,
) -> Result<Vec<T>> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map(values, row)?;
    rows.collect()
}

/// Those of a question of two columns, the first a text.
fn rows<T: FromSql>(conn: &Connection, sql: &str, values: impl Params) -> Result<Vec<(String, T)>> {
    read(conn, sql, values, |r| Ok((r.get(0)?, r.get(1)?)))
}

fn grouped(pairs: Pairs) -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (key, tag) in pairs {
        // (A tag that is not in today's table is never shown.)
        if filter::known(&tag).is_some() {
            out.entry(key).or_default().push(tag);
        }
    }
    out
}

fn note(conn: &Connection, (id, post, mark): Place, content: &str) -> Result<()> {
    let sql = "INSERT OR REPLACE INTO pictures (id, post, mark, content) VALUES (?1, ?2, ?3, ?4)";
    conn.execute(sql, [id, post, mark, content]).map(drop)
}

/// The files that were noted: id, post, mark and content.
fn noted(conn: &Connection) -> Result<Vec<[String; 4]>> {
    let sql = "SELECT id, post, mark, content FROM pictures";
    read(conn, sql, [], |r| {
        let mut file = <[String; 4]>::default();
        for (column, cell) in file.iter_mut().enumerate() {
            *cell = r.get(column)?;
        }
        Ok(file)
    })
}

fn at(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
    conn.execute_batch(SCHEMA)?;
    // (Damaged further on: found out now, not in the middle of a round.)
    conn.query_row("PRAGMA quick_check(1)", [], |r| r.get::<_, String>(0))
        .and_then(|said| match said == "ok" {
            true => Ok(()),
            false => {
                let damaged = rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CORRUPT);
                Err(rusqlite::Error::SqliteFailure(damaged, Some(said)))
            }
        })?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::super::filter::OUTPUTS;
    use super::super::tables::TABLE;
    use super::*;

    /// The tags of the first `n` entries of the table, through the filter.
    pub(in super::super) fn tags(n: usize) -> Tags {
        let mut scores = vec![0.0; OUTPUTS];
        scores[0] = 1.0;
        for (i, _) in &TABLE[..n] {
            scores[usize::from(*i)] = 1.0;
        }
        filter::filter(&scores)
    }

    fn id(n: usize) -> &'static str {
        TABLE[n].1
    }

    #[test]
    fn keeps_tags_by_content_for_every_file_that_has_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::new(dir.path());
        // Reading makes no file.
        assert!(store.posts_with(&[id(0)]).is_empty());
        assert!(!store.has_tags());
        store.forget_places();
        assert_eq!(store.size(), 0);
        assert!(!dir.path().join(NAME).exists());

        store
            .record(("a", "p1", "m"), "c1", &tags(2), false)
            .unwrap();
        store
            .record(("b", "p2", "m"), "c2", &tags(0), true)
            .unwrap();
        store.note(&[(("a2", "p2", "m"), "c1")]).unwrap();
        assert!(store.has_tags() && store.size() > 0);
        assert_eq!(store.known().unwrap().len(), 3);
        assert!(!store.looked().unwrap()["c1"]);
        assert!(store.looked().unwrap()["c2"]);
        let both: HashSet<String> = ["p1", "p2"].map(String::from).into();
        assert_eq!(store.posts_with(&[id(0), id(1)]), both);
        assert!(store.posts_with(&[id(5)]).is_empty());
        assert!(store.posts_with(&[]).is_empty());
        let found = store.of_files(&["a", "a2", "b", "zz"]);
        assert_eq!(found.len(), 2);
        let mut expected = vec![id(0).to_string(), id(1).to_string()];
        expected.sort();
        assert_eq!(found["a"], expected);
        let found = store.of_posts(&["p1", "p2"], &[id(1), id(5)]);
        assert_eq!(found["p1"], [id(1)]);
        assert_eq!(found["p2"], [id(1)]);
        assert!(store.of_posts(&["p1"], &[]).is_empty());

        // More ids than one question holds.
        let many: Vec<String> = (0..1500).map(|n| format!("x{n}")).collect();
        let mut many: Vec<&str> = many.iter().map(String::as_str).collect();
        many.push("a");
        assert_eq!(store.of_files(&many).len(), 1);

        // Gone files are forgotten; what was found stays with the content.
        // Those of a post that is not there stay.
        let listed = HashSet::from([("a2", "p2", "m")]);
        store.prune(&listed, &HashSet::from(["p2".into()])).unwrap();
        assert_eq!(store.known().unwrap().len(), 2);
        assert_eq!(store.of_files(&["a", "b"]).len(), 1);
        store.prune(&listed, &both).unwrap();
        let left = ("m".to_string(), "c1".to_string());
        assert_eq!(
            store.known().unwrap(),
            HashMap::from([("a2".to_string(), left)])
        );
        assert!(store.of_files(&["a"]).is_empty());
        // One that is in another post now is not in this one, listed or not.
        store.note(&[(("a2", "p9", "l"), "c2")]).unwrap();
        store.prune(&listed, &both).unwrap();
        assert_eq!(store.known().unwrap()["a2"].1, "c1");
        // One that changed is no longer the one that was looked at.
        store
            .prune(&HashSet::from([("a2", "p2", "n")]), &both)
            .unwrap();
        assert!(store.of_files(&["a2"]).is_empty());
        store.forget_places();
        assert!(store.known().unwrap().is_empty());
        assert!(store.has_tags());
        assert_eq!(store.looked().unwrap().len(), 2);
    }

    #[test]
    fn tags_of_other_rules_are_hidden_until_the_picture_is_looked_at_again() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::new(dir.path());
        store.record(("a", "p", "m"), "c", &tags(1), false).unwrap();
        let conn = store.conn().unwrap();
        conn.execute_batch(
            "UPDATE tags SET model = 'older'; UPDATE looked SET model = 'older';
             INSERT INTO tags VALUES ('c', 'older', 'no_such_tag');",
        )
        .unwrap();
        assert!(store.of_files(&["a"]).is_empty());
        assert!(store.posts_with(&[id(0)]).is_empty());
        assert!(store.looked().unwrap().is_empty());
        assert!(store.has_tags(), "still there to be removed");
        store.record(("a", "p", "m"), "c", &tags(2), false).unwrap();
        assert_eq!(store.of_files(&["a"])["a"].len(), 2);
        let conn = store.conn().unwrap();
        let older = "SELECT count(*) FROM tags WHERE model = 'older'";
        assert_eq!(
            conn.query_row(older, [], |r| r.get::<_, i64>(0)).unwrap(),
            0
        );
        // An id the table has no more is not shown.
        conn.execute(
            "INSERT INTO tags VALUES ('c', ?1, 'no_such_tag')",
            [model_key()],
        )
        .unwrap();
        assert_eq!(store.of_files(&["a"])["a"].len(), 2);
    }

    #[test]
    fn a_damaged_file_is_set_aside_and_one_that_cannot_be_opened_is_left() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(NAME);
        std::fs::write(
            &path,
            "not a database, but long enough to be read as one".repeat(99),
        )
        .unwrap();
        let mut store = Store::new(dir.path());
        assert!(!store.has_tags());
        store.record(("a", "p", "m"), "c", &tags(1), false).unwrap();
        let aside = |name: &str| name.starts_with("aitags.db.damaged-");
        let names = || {
            let files = std::fs::read_dir(dir.path()).unwrap();
            files
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(names().iter().filter(|n| aside(n)).count(), 1);
        assert!(store.size() > std::fs::metadata(&path).unwrap().len());

        // A whole header with a broken page behind it: found by the check.
        store.conn = None;
        let mut bytes = std::fs::read(&path).unwrap();
        for byte in &mut bytes[4096..8192] {
            *byte = 0xa5;
        }
        std::fs::write(&path, bytes).unwrap();
        store.conn().unwrap();
        assert_eq!(names().iter().filter(|n| aside(n)).count(), 2);

        // Removing takes all of them.
        store.remove().unwrap();
        assert!(names().is_empty());
        store.remove().unwrap();

        // Where no file can be, nothing is kept in memory instead.
        std::fs::create_dir(&path).unwrap();
        assert!(store.conn().is_err());
        assert!(store.known().is_err());
        assert!(store.looked().is_err());
        assert!(store.prune(&HashSet::new(), &HashSet::new()).is_err());
        assert!(store.note(&[(("a", "p", "m"), "c")]).is_err());
        assert!(store.record(("a", "p", "m"), "c", &tags(1), false).is_err());
        assert!(path.is_dir());
        assert!(!store.has_tags());
        assert!(store.of_files(&["a"]).is_empty());
        // A folder is no file to delete.
        assert!(store.remove().is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_damaged_file_that_cannot_be_set_aside_is_left() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(NAME);
        let bytes = "not a database, but long enough to be read as one".repeat(99);
        std::fs::write(&path, &bytes).unwrap();
        // Others may read and write it, not move it.
        let held = std::fs::File::options()
            .read(true)
            .share_mode(1 | 2)
            .open(&path)
            .unwrap();
        assert!(Store::new(dir.path()).conn().is_err());
        drop(held);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), bytes);
    }

    #[test]
    fn every_write_and_read_that_fails_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::new(dir.path());
        store.record(("a", "p", "m"), "c", &tags(1), false).unwrap();
        let (none, posts) = (HashSet::new(), HashSet::from(["p".to_string()]));
        let file = ("b", "p", "m");
        let break_with = |store: &mut Store, sql: &str| store.conn().unwrap().execute_batch(sql);
        for (table, what) in [
            ("tags", "DELETE"),
            ("looked", "DELETE"),
            ("looked", "INSERT"),
            ("tags", "INSERT"),
            ("pictures", "INSERT"),
            ("pictures", "DELETE"),
        ] {
            let refuse = format!(
                "CREATE TRIGGER refuse BEFORE {what} ON {table} \
                 BEGIN SELECT RAISE(ABORT, 'refused'); END"
            );
            break_with(&mut store, &refuse).unwrap();
            let record = store.record(("a", "p", "m"), "c", &tags(1), false);
            let note = store.note(&[(file, "d")]);
            let prune = store.prune(&none, &posts);
            assert!(
                record.is_err() || note.is_err() || prune.is_err(),
                "{what} {table}"
            );
            break_with(&mut store, "DROP TRIGGER refuse").unwrap();
            store.record(("a", "p", "m"), "c", &tags(1), false).unwrap();
        }
        // While something else is being written, nothing more can begin.
        break_with(&mut store, "BEGIN").unwrap();
        assert!(store.record(file, "d", &tags(1), false).is_err());
        assert!(store.note(&[(file, "d")]).is_err());
        assert!(store.prune(&none, &posts).is_err());
        break_with(&mut store, "ROLLBACK").unwrap();
        // A question that is not as the tables are.
        let conn = store.conn().unwrap();
        assert!(rows::<String>(conn, "SELECT nothing FROM pictures", []).is_err());
        assert!(rows::<String>(conn, "SELECT X'00', 'a'", []).is_err());
        assert!(rows::<String>(conn, "SELECT id, post FROM pictures", ["one too many"]).is_err());
        assert!(rows::<bool>(conn, "SELECT id, post FROM pictures", []).is_err());
        break_with(&mut store, "DROP TABLE pictures; DROP TABLE looked;").unwrap();
        assert!(store.known().is_err());
        assert!(store.looked().is_err());
        assert!(store.prune(&none, &posts).is_err());
        // A file that opens and is not as written is left alone.
        store.conn = None;
        store.remove().unwrap();
        let other = Connection::open(dir.path().join(NAME)).unwrap();
        other
            .execute_batch("CREATE VIEW pictures AS SELECT 1 AS post, 2 AS content, 3 AS mark")
            .unwrap();
        drop(other);
        assert!(store.conn().is_err());
        assert!(dir.path().join(NAME).exists());
    }

    #[test]
    fn a_table_that_is_not_as_written_answers_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::new(dir.path());
        let conn = store.conn().unwrap();
        conn.execute_batch("DROP TABLE tags; CREATE TABLE tags (other TEXT);")
            .unwrap();
        assert!(store.posts_with(&[id(0)]).is_empty());
        assert!(store.of_posts(&["p"], &[id(0)]).is_empty());
        assert!(!store.has_tags());
        assert!(store.record(("a", "p", "m"), "c", &tags(1), false).is_err());
        // A note that is not text is said, not passed over.
        let conn = store.conn().unwrap();
        conn.execute_batch("INSERT INTO pictures VALUES ('a', 'p', 'm', x'00')")
            .unwrap();
        assert!(store.known().is_err());
    }
}
