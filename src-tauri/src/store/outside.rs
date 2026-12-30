//! The record of the files saved from outside links (Mega, Google Drive and
//! the like), so that one shared under many posts is fetched once.
//!
//! A file is noted by what its host calls it, for each post it was saved for,
//! with the link of the post it came from. The record never stands for a file
//! that is not there: whoever reads it looks first, so a deleted file is
//! downloaded again.
//!
//! A row whose `file` starts with `link:` says that a post's link is through
//! and not to be asked about again; its path is empty. Its `mark` stands for
//! the filters or picks that left files out (empty when none were), and
//! `until` is when to look again after all (0: not by itself).
//!
//! One whose `file` starts with `kept:` says that a file of the link was not
//! fetched because another has its name, the one at its path. It is no place
//! the file is at, only why the link is looked at again once that is gone.

use std::path::Path;

use rusqlite::params;
use sha2::{Digest, Sha256};

use super::{err, native, Result, Store};
use crate::gallery::fold_path;
use crate::jobs::extract::is_there;

/// Where a file of an outside link was saved.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub path: String,
    pub size: u64,
    /// When (epoch ms).
    pub at: i64,
}

pub(super) fn link_row(link: &str) -> String {
    format!("link:{}", hex::encode(Sha256::digest(link.as_bytes())))
}

impl Store {
    /// Notes that a post has this file of its link, saved at `path`. Whatever
    /// else was noted there is not there any more.
    pub fn record_outside(
        &self,
        post: &str,
        link: &str,
        file: &str,
        path: &Path,
        size: u64,
        at: i64,
    ) -> Result<()> {
        let path = native(&path.to_string_lossy());
        // (By the path as each was noted: where case tells names apart,
        // another spelling is another file.)
        for (other, noted) in self.noted_at(Path::new(&path), file) {
            let conn = self.conn.lock();
            // (A link with a file that is not noted any more is not through.)
            conn.execute(
                "DELETE FROM outside WHERE (post, file) IN
                 (SELECT post, link FROM outside WHERE path = ?1 AND file = ?2)",
                [&noted, &other],
            )
            .and_then(|_| {
                conn.execute(
                    "DELETE FROM outside WHERE path = ?1 AND file = ?2",
                    [&noted, &other],
                )
            })
            .map_err(err)?;
        }
        self.put_outside(post, file, &path, size, at, "", 0, &link_row(link))
    }

    /// Notes that a file of a post's link was left out because another file
    /// has its name, at `path`. What is noted there stays.
    pub fn record_kept(
        &self,
        post: &str,
        link: &str,
        file: &str,
        path: &Path,
        size: u64,
        at: i64,
    ) -> Result<()> {
        let (file, path) = (format!("kept:{file}"), native(&path.to_string_lossy()));
        self.put_outside(post, &file, &path, size, at, "", 0, &link_row(link))
    }

    /// The other files that are noted as saved at `path`.
    pub fn others_at(&self, path: &Path, file: &str) -> Vec<String> {
        let noted = self.noted_at(path, file).into_iter();
        noted.map(|(file, _)| file).collect()
    }

    /// The same, each with the path as it was noted.
    fn noted_at(&self, path: &Path, file: &str) -> Vec<(String, String)> {
        let path = native(&path.to_string_lossy());
        let conn = self.conn.lock();
        let sql = "SELECT file, path FROM outside WHERE path = ?1 COLLATE NOCASE AND file <> ?2
                   AND file NOT LIKE 'kept:%'";
        // (The path matched as text: it can be read.)
        let row = |r: &rusqlite::Row| {
            let noted = r.get::<_, String>(1).unwrap_or_default();
            Ok((r.get::<_, String>(0)?, noted))
        };
        let found = conn.prepare_cached(sql).and_then(|mut s| {
            let rows = s.query_map([&path, file], row);
            rows.map(|rows| rows.filter_map(|r| r.ok()).collect::<Vec<_>>())
        });
        // (Where case tells two names apart, they are two files.)
        let same = |other: &str| fold_path(Path::new(other)) == fold_path(Path::new(&path));
        let found = found.unwrap_or_default().into_iter();
        found.filter(|(_, p)| same(p)).collect()
    }

    /// Notes that a post's link is through: all of it was had, but for what
    /// `mark` left out, or nothing more can be until `until` (0: ever).
    ///
    /// The link was looked at just now, so what is noted of files of it that
    /// are not there is dropped: they are not what it would be asked about
    /// again for. (One that could be had again has just been saved.)
    pub fn record_link(
        &self,
        post: &str,
        link: &str,
        mark: &str,
        until: i64,
        at: i64,
    ) -> Result<()> {
        for (file, path) in self.files_of(post, link) {
            if !is_there(Path::new(&path)) {
                self.conn
                    .lock()
                    .execute(
                        "DELETE FROM outside WHERE post = ?1 AND file = ?2",
                        [post, &file],
                    )
                    .map_err(err)?;
            }
        }
        self.put_outside(post, &link_row(link), "", 0, at, mark, until, "")
    }

    /// Whether any file is noted as saved of a post's link.
    pub fn has_link_files(&self, post: &str, link: &str) -> bool {
        !self.files_of(post, link).is_empty()
    }

    /// The files noted of a post's link, each with where.
    fn files_of(&self, post: &str, link: &str) -> Vec<(String, String)> {
        let link = link_row(link);
        let conn = self.conn.lock();
        let sql = "SELECT file, path FROM outside WHERE post = ?1 AND link = ?2";
        let row = |r: &rusqlite::Row| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?));
        let found = conn.prepare_cached(sql).and_then(|mut s| {
            let rows = s.query_map([post, &link], row);
            rows.map(|rows| rows.filter_map(|r| r.ok()).collect())
        });
        found.unwrap_or_default()
    }

    /// Whether a file noted of any link of a post is not there any more.
    pub fn lost_outside(&self, post: &str) -> bool {
        let conn = self.conn.lock();
        let sql = "SELECT path FROM outside WHERE post = ?1 AND path <> ''";
        let gone =
            |path: rusqlite::Result<String>| path.is_ok_and(|path| !is_there(Path::new(&path)));
        let lost = conn.prepare_cached(sql).and_then(|mut s| {
            let rows = s.query_map([post], |r| r.get(0));
            rows.map(|mut rows| rows.any(gone))
        });
        lost.unwrap_or(false)
    }

    /// Takes back what was noted of a link: it is being looked at anew.
    pub fn forget_link(&self, post: &str, link: &str) -> Result<()> {
        self.conn
            .lock()
            .execute(
                "DELETE FROM outside WHERE post = ?1 AND file = ?2",
                [post, &link_row(link)],
            )
            .map(|_| ())
            .map_err(err)
    }

    /// Whether anything is noted of a post's link as a whole.
    pub fn has_link(&self, post: &str, link: &str) -> bool {
        self.conn
            .lock()
            .prepare_cached("SELECT 1 FROM outside WHERE post = ?1 AND file = ?2")
            .and_then(|mut s| s.exists([post, &link_row(link)]))
            .unwrap_or(false)
    }

    #[allow(clippy::too_many_arguments)]
    fn put_outside(
        &self,
        post: &str,
        file: &str,
        path: &str,
        size: u64,
        at: i64,
        mark: &str,
        until: i64,
        link: &str,
    ) -> Result<()> {
        self.conn
            .lock()
            .prepare_cached(
                "INSERT OR REPLACE INTO outside (post, file, path, size, at, mark, until, link)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )
            .and_then(|mut s| {
                s.execute(params![
                    post,
                    file,
                    path,
                    size as i64,
                    at,
                    mark,
                    until,
                    link
                ])
            })
            .map(|_| ())
            .map_err(err)
    }

    /// Where this file was saved, newest first. Whether it is still there is
    /// for the caller to see.
    pub fn outside_places(&self, file: &str) -> Vec<Place> {
        let conn = self.conn.lock();
        let sql =
            "SELECT path, size, at FROM outside WHERE file = ?1 AND path <> '' ORDER BY at DESC";
        let place = |r: &rusqlite::Row| {
            Ok(Place {
                path: r.get(0)?,
                size: r.get::<_, i64>(1)?.max(0) as u64,
                at: r.get(2)?,
            })
        };
        let found = conn.prepare_cached(sql).and_then(|mut s| {
            let rows = s.query_map([file], place);
            rows.map(|rows| rows.filter_map(|r| r.ok()).collect())
        });
        found.unwrap_or_default()
    }

    /// Whether all these links of a post are through for a download that
    /// leaves out what `mark` stands for, and every file noted of them is
    /// still there. Otherwise they are looked at again.
    pub fn outside_complete(&self, post: &str, links: &[&String], mark: &str, now: i64) -> bool {
        let conn = self.conn.lock();
        let has = |link: &str| {
            conn.prepare_cached(
                "SELECT 1 FROM outside WHERE post = ?1 AND file = ?2
                 AND (mark = '' OR mark = ?3) AND (until = 0 OR until > ?4)",
            )
            .and_then(|mut s| s.exists(params![post, link_row(link), mark, now]))
            .unwrap_or(false)
        };
        if !links.iter().all(|l| has(l)) {
            return false;
        }
        drop(conn);
        links.iter().all(|link| {
            let files = self.files_of(post, link);
            files.iter().all(|(_, path)| is_there(Path::new(path)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_complete_while_its_files_are_there() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        std::fs::write(&file, b"abc").unwrap();
        let store = Store::in_memory();
        let link = "https://mega.nz/folder/x#k".to_string();
        let other = "https://mega.nz/folder/y#k".to_string();
        let post = "patreon:7:1";
        assert!(store.outside_complete(post, &[], "", 0));
        assert!(!store.outside_complete(post, &[&link], "", 0));
        store
            .record_outside(post, &link, "Mega:h1", &file, 3, 5)
            .unwrap();
        // A file alone does not say that the link is through.
        assert!(!store.outside_complete(post, &[&link], "", 0));
        store.record_link(post, &link, "", 0, 5).unwrap();
        assert!(store.outside_complete(post, &[&link], "", 0));
        assert!(!store.outside_complete(post, &[&link, &other], "", 0));
        assert!(!store.outside_complete("patreon:7:2", &[&link], "", 0));
        let places = store.outside_places("Mega:h1");
        assert_eq!((places.len(), places[0].size, places[0].at), (1, 3, 5));
        assert!(store.outside_places("Mega:h2").is_empty());
        // Deleted, it is not had any more.
        std::fs::remove_file(&file).unwrap();
        assert!(!store.outside_complete(post, &[&link], "", 0));
    }

    #[test]
    fn a_record_that_cannot_be_read_or_changed_says_so() {
        let store = Store::in_memory();
        let (old, new) = (Path::new("/d/a.png"), Path::new("/d/b.png"));
        // A row nothing can be read of is as none.
        for column in ["path", "size", "at"] {
            store
                .record_outside("patreon:7:1", "l", "f", old, 1, 1)
                .unwrap();
            store.sql(&format!("UPDATE outside SET {column} = x'00'"));
            assert!(store.outside_places("f").is_empty(), "{column}");
        }
        // Nor of a file of a link.
        for column in ["file", "path"] {
            store
                .record_outside("patreon:7:1", "l", "f", old, 1, 1)
                .unwrap();
            assert!(store.has_link_files("patreon:7:1", "l"));
            store.sql(&format!("UPDATE outside SET {column} = x'00'"));
            assert!(!store.has_link_files("patreon:7:1", "l"), "{column}");
            store.sql("DELETE FROM outside");
        }
        store
            .record_outside("patreon:7:1", "l", "f", old, 1, 1)
            .unwrap();
        store.refuse("outside");
        assert!(store.record_link("patreon:7:1", "l", "", 0, 1).is_err());
        for what in ["INSERT", "UPDATE", "DELETE"] {
            store.sql(&format!("DROP TRIGGER no_{what}_outside"));
        }
        store
            .record_outside("patreon:7:1", "l", "g", old, 1, 1)
            .unwrap();
        // A row whose file cannot be read is none.
        store.sql("UPDATE outside SET file = x'00'");
        assert!(store.others_at(old, "g").is_empty());
        store
            .record_outside("patreon:7:1", "l", "i", old, 1, 1)
            .unwrap();
        store.refuse_updates("outside");
        // What was noted there cannot be taken out.
        assert!(store
            .record_outside("patreon:7:1", "l", "h", old, 1, 1)
            .is_err());
        assert!(store.move_copy(old, new).is_err());
        assert!(store.forget_files(&[], &["patreon:7:1".into()]).is_err());
        // Nor can a copy be told its new place, or an outside file looked for.
        let store = Store::in_memory();
        store
            .record_copy("h", "patreon:7:1", &old.to_string_lossy(), 1)
            .unwrap();
        store.refuse_updates("file_copies");
        assert!(store.move_copy(old, new).is_err());
        let store = Store::in_memory();
        store.break_reads("outside", true);
        assert!(store.move_copy(old, new).is_err());
        assert!(!store.lost_outside("patreon:7:1"));
    }

    #[test]
    fn the_record_follows_its_files_and_is_forgotten_with_them() {
        let store = Store::in_memory();
        let (old, new) = (Path::new("/d/a.png"), Path::new("/d/b.png"));
        let other = Path::new("/d/g.png");
        let paths = |file: &str| {
            let places = store.outside_places(file);
            places.into_iter().map(|p| p.path).collect::<Vec<_>>()
        };
        let note = |post: &str, file: &str, at: &Path| {
            store.record_outside(post, "l", file, at, 1, 1).unwrap()
        };
        note("patreon:7:1", "f", old);
        note("patreon:7:2", "g", other);
        store.move_copy(old, new).unwrap();
        let moved = native(&new.to_string_lossy());
        assert_eq!(paths("f"), std::slice::from_ref(&moved));
        // Named in another spelling: the same file on Windows and macOS.
        let (spelled, on) = (Path::new("/d/B.png"), Path::new("/d/c.png"));
        store.move_copy(spelled, on).unwrap();
        let any_case = cfg!(any(windows, target_os = "macos", target_os = "android"));
        let at = if any_case { on } else { new };
        assert_eq!(paths("f"), [native(&at.to_string_lossy())]);
        store.move_copy(at, new).unwrap();
        // Known on another site as the same creator's.
        store.copy_marks("patreon:7", "patreon@kemono:7").unwrap();
        assert_eq!(paths("f").len(), 2);
        // Something else took the name.
        store.forget_files_at(Path::new(&moved)).unwrap();
        assert!(paths("f").is_empty() && paths("g").len() == 2);
        note("patreon:7:1", "f", old);
        // A damaged file of the post set aside says nothing of its links.
        store.forget_saved(&[], &["patreon:7:1".into()]).unwrap();
        assert_eq!(paths("f").len(), 1);
        store.forget_files(&[], &["patreon:7:1".into()]).unwrap();
        assert!(paths("f").is_empty());
        assert_eq!(paths("g").len(), 2);
        store.forget_known().unwrap();
        assert!(paths("g").is_empty());
    }

    /// A link that was through with files left out, or with nothing to be had,
    /// stays so for the same filters and until it is time to look again.
    #[test]
    fn a_link_is_through_for_the_same_filters_and_for_its_time() {
        let store = Store::in_memory();
        let link = "https://mega.nz/folder/x#k".to_string();
        let post = "patreon:7:1";
        let through = |mark: &str, now: i64| store.outside_complete(post, &[&link], mark, now);
        assert!(!store.has_link(post, &link));
        store.record_link(post, &link, "", 0, 1).unwrap();
        assert!(store.has_link(post, &link));
        assert!(through("a", i64::MAX - 1));
        store.record_link(post, &link, "a", 0, 1).unwrap();
        assert!(through("a", 5) && !through("b", 5) && !through("", 5));
        store.record_link(post, &link, "", 100, 1).unwrap();
        assert!(through("", 99) && !through("", 100));
        store.forget_link(post, &link).unwrap();
        assert!(!store.has_link(post, &link) && !through("", 1));
    }

    /// A link one of whose files another took the place of, or that was
    /// forgotten, is not through any more.
    #[test]
    fn a_link_is_not_through_once_a_note_of_its_files_is_taken_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pack.zip");
        std::fs::write(&path, b"abc").unwrap();
        let store = Store::in_memory();
        let link = "l".to_string();
        let (first, second) = ("patreon:7:1", "patreon:7:2");
        let through = |post: &str| store.outside_complete(post, &[&link], "", 0);
        let had = |post: &str, file: &str| {
            store
                .record_outside(post, &link, file, &path, 3, 1)
                .unwrap();
            store.record_link(post, &link, "", 0, 1).unwrap();
        };
        had(first, "Mega:h1");
        had(second, "Mega:h1");
        assert!(through(first) && through(second));
        // The first fetched a new upload over it.
        had(first, "Mega:h2");
        assert!(through(first) && !through(second));
        // Something else took the name.
        had(second, "Mega:h2");
        store.forget_files_at(&path).unwrap();
        assert!(!through(first) && !through(second));
        // What cannot be taken out is told.
        had(first, "Mega:h1");
        store.refuse_updates("outside");
        assert!(store.forget_files_at(&path).is_err());
    }

    #[test]
    fn a_name_has_the_one_file_that_was_noted_there_last() {
        let store = Store::in_memory();
        let path = Path::new("/d/a.png");
        store
            .record_outside("patreon:7:1", "l", "f", path, 1, 1)
            .unwrap();
        store
            .record_outside("patreon:7:2", "l", "f", path, 1, 1)
            .unwrap();
        assert_eq!(store.others_at(path, "g"), ["f", "f"]);
        assert!(store.others_at(path, "f").is_empty());
        store
            .record_outside("patreon:7:3", "l", "g", path, 2, 2)
            .unwrap();
        assert!(store.outside_places("f").is_empty());
        assert_eq!(store.outside_places("g").len(), 1);
        // Another spelling: one file on Windows and macOS, two on Linux.
        let other = Path::new("/d/A.png");
        store
            .record_outside("patreon:7:3", "l", "h", other, 1, 3)
            .unwrap();
        let any_case = cfg!(any(windows, target_os = "macos", target_os = "android"));
        assert_eq!(store.outside_places("g").len(), usize::from(!any_case));
    }
}
