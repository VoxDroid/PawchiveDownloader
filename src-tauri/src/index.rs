//! What the Library looks up often and could read again: the words of saved
//! posts (`words.rs`) and what is in archives (`inside.rs`). It has a file of
//! its own beside the library, so a fault in it costs nothing but time.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use parking_lot::Mutex;
use rusqlite::{params, Connection};

use crate::inside::Contents;
use crate::words::{fold, Words};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS words (source TEXT PRIMARY KEY, stamp TEXT NOT NULL, post TEXT NOT NULL, title TEXT NOT NULL, posted INTEGER, tags TEXT NOT NULL, body TEXT NOT NULL, folded TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS words_post ON words (post);
CREATE TABLE IF NOT EXISTS archives (path TEXT PRIMARY KEY, stamp TEXT NOT NULL, contents TEXT NOT NULL);
";

type Result<T> = std::result::Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// The title and day of a post, as the site gave them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Details {
    pub title: String,
    pub posted: Option<i64>,
}

pub struct Index {
    conn: Mutex<Connection>,
}

/// Rows of the site, not of a file.
const SITE: &str = "site:";

impl Index {
    /// Opens the file. One that is damaged is made anew; one that cannot be
    /// had now is left alone, and this one lasts until the app is closed.
    pub fn open(path: &Path) -> Self {
        use rusqlite::ErrorCode::*;
        let not_now = |e: &rusqlite::Error| {
            matches!(
                e.sqlite_error_code(),
                Some(
                    DatabaseBusy
                        | DatabaseLocked
                        | SystemIoFailure
                        | DiskFull
                        | CannotOpen
                        | ReadOnly
                        | PermissionDenied
                )
            )
        };
        let conn = Self::at(path).or_else(|e| {
            if not_now(&e) {
                return Err(e);
            }
            for end in ["", "-wal", "-shm"] {
                let mut file = path.as_os_str().to_owned();
                file.push(end);
                let _ = std::fs::remove_file(file);
            }
            Self::at(path)
        });
        conn.map_or_else(|_| Self::in_memory(), Self::with)
    }

    pub fn in_memory() -> Self {
        let conn = Connection::open_in_memory().expect("SQLite opens in memory");
        conn.execute_batch(SCHEMA).expect("the tables are right");
        Self::with(conn)
    }

    fn with(conn: Connection) -> Self {
        Self {
            conn: Mutex::new(conn),
        }
    }

    fn at(path: &Path) -> rusqlite::Result<Connection> {
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL;")?;
        conn.execute_batch(SCHEMA)?;
        // (Damaged further on: found out now, not in the middle of a search.)
        conn.query_row("SELECT count(*) FROM words", [], |r| r.get::<_, i64>(0))?;
        Ok(conn)
    }

    /// Notes the title, day and tags of posts, as the site gives them.
    pub fn note_posts(&self, posts: Vec<Words>) -> Result<()> {
        let site = |w: Words| Words {
            source: format!("{SITE}{}", w.post),
            ..w
        };
        self.put(posts.into_iter().map(site).collect())
    }

    /// Takes in what was read.
    pub fn put(&self, words: Vec<Words>) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(err)?;
        for w in words {
            let tags = w.tags.join("\n");
            let folded = fold(&format!("{}\n{tags}\n{}", w.title, w.body));
            tx.prepare_cached("INSERT OR REPLACE INTO words (source, stamp, post, title, posted, tags, body, folded) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")
                .and_then(|mut s| s.execute(params![w.source, w.stamp, w.post, w.title, w.posted, tags, w.body, folded]))
                .map_err(err)?;
        }
        tx.commit().map_err(err)
    }

    /// The files that were read: their stamps and posts.
    pub fn read_before(&self) -> HashMap<String, (String, String)> {
        let sql = "SELECT source, stamp, post FROM words WHERE source NOT LIKE 'site:%'";
        self.all(sql, |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))
    }

    /// Drops what files said that are not there any more.
    pub fn drop_sources(&self, sources: &[String]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(err)?;
        for source in sources {
            tx.execute("DELETE FROM words WHERE source = ?1", [source])
                .map_err(err)?;
        }
        tx.commit().map_err(err)
    }

    /// What the site said of posts, by their keys.
    pub fn details(&self) -> HashMap<String, Details> {
        let sql = "SELECT post, title, posted FROM words WHERE source LIKE 'site:%'";
        self.all(sql, |r| {
            let (title, posted) = (r.get(1)?, r.get(2)?);
            Ok((r.get(0)?, Details { title, posted }))
        })
    }

    fn all<K, V>(
        &self,
        sql: &str,
        read: impl Fn(&rusqlite::Row) -> rusqlite::Result<(K, V)>,
    ) -> HashMap<K, V>
    where
        K: std::hash::Hash + Eq,
    {
        let conn = self.conn.lock();
        let Ok(mut stmt) = conn.prepare(sql) else {
            return HashMap::new();
        };
        let rows = stmt.query_map([], |r| read(r));
        rows.map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// The posts that have a word (as `fold` writes it) in their texts,
    /// title or tags.
    pub fn with_word(&self, word: &str) -> HashSet<String> {
        let conn = self.conn.lock();
        let sql = "SELECT DISTINCT post FROM words WHERE instr(folded, ?1) > 0";
        let Ok(mut stmt) = conn.prepare_cached(sql) else {
            return HashSet::new();
        };
        let rows = stmt.query_map([word], |r| r.get(0));
        rows.map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// The tags and texts of a post.
    pub fn of_post(&self, post: &str) -> Vec<(Vec<String>, String)> {
        let conn = self.conn.lock();
        let sql = "SELECT tags, body FROM words WHERE post = ?1 ORDER BY source";
        let Ok(mut stmt) = conn.prepare_cached(sql) else {
            return vec![];
        };
        let rows = stmt.query_map([post], |r| {
            let tags: String = r.get(0)?;
            let tags = tags.lines().map(str::to_string).collect();
            Ok((tags, r.get(1)?))
        });
        rows.map(|rows| rows.flatten().collect())
            .unwrap_or_default()
    }

    /// What was found in archives before.
    pub fn archives(&self) -> HashMap<String, (String, Contents)> {
        let sql = "SELECT path, stamp, contents FROM archives";
        let read = self.all(sql, |r| {
            Ok((
                r.get::<_, String>(0)?,
                (r.get::<_, String>(1)?, r.get::<_, String>(2)?),
            ))
        });
        let known = |(path, (stamp, contents)): (String, (String, String))| {
            let contents = serde_json::from_str(&contents).ok()?;
            Some((path, (stamp, contents)))
        };
        read.into_iter().filter_map(known).collect()
    }

    /// Keeps what archives hold, and forgets those that are gone.
    pub fn keep_archives(&self, new: &[(String, String, Contents)], gone: &[String]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(err)?;
        for (path, stamp, contents) in new {
            // (Nothing in it could fail to be written down.)
            let contents = serde_json::to_string(contents).unwrap();
            let sql = "INSERT OR REPLACE INTO archives (path, stamp, contents) VALUES (?1, ?2, ?3)";
            tx.execute(sql, [path, stamp, &contents]).map_err(err)?;
        }
        for path in gone {
            tx.execute("DELETE FROM archives WHERE path = ?1", [path])
                .map_err(err)?;
        }
        tx.commit().map_err(err)
    }

    /// For tests: nothing works any more.
    #[cfg(test)]
    pub fn break_it(&self) {
        let gone = "DROP TABLE words; DROP TABLE archives";
        self.conn.lock().execute_batch(gone).unwrap();
    }

    /// Forgets everything.
    pub fn clear(&self) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute_batch("DELETE FROM words; DELETE FROM archives; VACUUM;")
            .map_err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(post: &str, title: &str, tags: &[&str], body: &str) -> Words {
        Words {
            source: format!("/d/{post}"),
            stamp: "1|1".into(),
            post: post.into(),
            title: title.into(),
            posted: Some(5),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            body: body.into(),
        }
    }

    #[test]
    fn it_keeps_what_was_read_and_what_the_site_said() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("words.db");
        let index = Index::open(&file);
        index
            .put(vec![words("p:1:1", "", &["Pine", "moss"], "Rain")])
            .unwrap();
        let site = words("p:1:1", "A: title", &["ink"], "");
        index.note_posts(vec![site]).unwrap();
        drop(index);
        let index = Index::open(&file);
        for word in ["pine", "rain", "a: t", "ink"] {
            assert_eq!(index.with_word(word).len(), 1, "{word}");
        }
        assert!(index.with_word("100%").is_empty());
        let details = index.details();
        assert_eq!(details["p:1:1"].title, "A: title");
        assert_eq!(details["p:1:1"].posted, Some(5));
        let before = index.read_before();
        assert_eq!(before.len(), 1);
        assert_eq!(before["/d/p:1:1"], ("1|1".into(), "p:1:1".into()));
        let of_post = index.of_post("p:1:1");
        assert_eq!(of_post.len(), 2);
        assert_eq!(of_post[0].0, ["Pine", "moss"]);
        index.drop_sources(&["/d/p:1:1".into()]).unwrap();
        assert!(index.with_word("rain").is_empty());
        index.clear().unwrap();
        assert!(index.details().is_empty());
    }

    #[test]
    fn it_remembers_what_archives_hold() {
        let index = Index::in_memory();
        let held = Contents {
            ours: true,
            ..Default::default()
        };
        let new = [("/d/a.cbz".to_string(), "1|1".to_string(), held.clone())];
        index.keep_archives(&new, &[]).unwrap();
        assert_eq!(index.archives()["/d/a.cbz"], ("1|1".into(), held));
        index.keep_archives(&[], &["/d/a.cbz".into()]).unwrap();
        assert!(index.archives().is_empty());
        // Written by another version, maybe: read again.
        let odd = "INSERT INTO archives VALUES ('/d/b.cbz', '1|1', 'odd')";
        index.conn.lock().execute_batch(odd).unwrap();
        assert!(index.archives().is_empty());
    }

    #[test]
    fn a_damaged_file_is_made_anew_and_one_without_a_place_lasts_a_while() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("words.db");
        std::fs::write(&file, "no database ".repeat(900)).unwrap();
        let index = Index::open(&file);
        index.put(vec![words("p:1:1", "", &[], "Rain")]).unwrap();
        drop(index);
        assert_eq!(Index::open(&file).with_word("rain").len(), 1);
        // A folder is in the way.
        let index = Index::open(dir.path());
        index.put(vec![words("p:1:1", "", &[], "Rain")]).unwrap();
        assert_eq!(index.with_word("rain").len(), 1);
    }

    #[test]
    fn a_file_damaged_further_on_or_of_another_kind_is_made_anew() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("words.db");
        let many = |n: usize| words(&format!("p:1:{n}"), "", &[], &"rain ".repeat(200));
        let index = Index::open(&file);
        index.put((0..300).map(many).collect()).unwrap();
        drop(index);
        let mut bytes = std::fs::read(&file).unwrap();
        bytes[4096..].fill(0xee);
        std::fs::write(&file, bytes).unwrap();
        assert!(Index::open(&file).with_word("rain").is_empty());
        std::fs::remove_file(&file).unwrap();
        let other = Connection::open(&file).unwrap();
        other
            .execute_batch("CREATE TABLE words (other TEXT)")
            .unwrap();
        drop(other);
        let index = Index::open(&file);
        index.put(vec![many(1)]).unwrap();
        assert_eq!(index.with_word("rain").len(), 1);
    }

    /// Another program has it: what it holds is not thrown away.
    #[test]
    fn a_file_that_is_in_use_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("words.db");
        let index = Index::open(&file);
        index.put(vec![words("p:1:1", "", &[], "rain")]).unwrap();
        drop(index);
        let other = Connection::open(&file).unwrap();
        other
            .execute_batch("PRAGMA journal_mode = DELETE; BEGIN EXCLUSIVE")
            .unwrap();
        assert!(Index::open(&file).with_word("rain").is_empty());
        other.execute_batch("ROLLBACK").unwrap();
        drop(other);
        assert_eq!(Index::open(&file).with_word("rain").len(), 1);
    }

    #[test]
    fn a_row_that_cannot_be_read_is_passed_over() {
        let index = Index::in_memory();
        let good = "'a', '1|1', 'p:1:1', 'T', 5, 'ink', 'Rain', 'rain'";
        let bad = |list: &str, n: usize| {
            let mut all: Vec<&str> = list.split(", ").collect();
            all[n] = "x'00ff'";
            all.join(", ")
        };
        let run = |sql: String| index.conn.lock().execute_batch(&sql).unwrap();
        for n in 0..8 {
            run(format!(
                "DELETE FROM words; INSERT INTO words VALUES ({})",
                bad(good, n)
            ));
            assert_eq!(index.read_before().is_empty(), n < 3, "{n}");
            assert_eq!(
                index.of_post("p:1:1").is_empty(),
                [2, 5, 6].contains(&n),
                "{n}"
            );
            let site = good.replace("'a'", "'site:a'");
            run(format!(
                "DELETE FROM words; INSERT INTO words VALUES ({})",
                bad(&site, n)
            ));
            assert_eq!(index.details().is_empty(), [0, 2, 3, 4].contains(&n), "{n}");
        }
        for n in 0..3 {
            let row = bad("'/a.cbz', '1|1', '{}'", n);
            run(format!(
                "DELETE FROM archives; INSERT INTO archives VALUES ({row})"
            ));
            assert!(index.archives().is_empty());
        }
    }

    #[test]
    fn what_cannot_be_begun_is_an_error() {
        let index = Index::in_memory();
        index.conn.lock().execute_batch("BEGIN").unwrap();
        assert!(index.put(vec![]).is_err());
        assert!(index.drop_sources(&[]).is_err());
        assert!(index.keep_archives(&[], &[]).is_err());
    }

    #[test]
    fn without_its_tables_it_finds_nothing_and_says_so() {
        let index = Index::in_memory();
        index.break_it();
        assert!(index.put(vec![words("p:1:1", "", &[], "")]).is_err());
        assert!(index.drop_sources(&["a".into()]).is_err());
        assert!(index.clear().is_err());
        let one = ("a".to_string(), "b".to_string(), Contents::default());
        assert!(index.keep_archives(&[one], &[]).is_err());
        assert!(index.keep_archives(&[], &["a".into()]).is_err());
        assert!(index.with_word("a").is_empty() && index.of_post("a").is_empty());
        assert!(index.archives().is_empty() && index.details().is_empty());
    }
}
