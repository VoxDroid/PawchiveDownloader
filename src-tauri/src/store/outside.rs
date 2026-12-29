//! The record of the files saved from outside links (Mega, Google Drive and
//! the like), so that one shared under many posts is fetched once.
//!
//! A file is noted by what its host calls it, for each post it was saved for.
//! The record never stands for a file that is not there: whoever reads it
//! looks first, so a deleted file is downloaded again.
//!
//! A row whose `file` starts with `link:` says that all of a post's link was
//! had; its path is empty.

use std::path::Path;

use rusqlite::params;
use sha2::{Digest, Sha256};

use super::{err, native, Result, Store};
use crate::jobs::extract::is_there;

/// Where a file of an outside link was saved.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub path: String,
    pub size: u64,
    /// When (epoch ms).
    pub at: i64,
}

fn link_row(link: &str) -> String {
    format!("link:{}", hex::encode(Sha256::digest(link.as_bytes())))
}

impl Store {
    /// Notes that a post has this file, saved at `path`.
    pub fn record_outside(
        &self,
        post: &str,
        file: &str,
        path: &Path,
        size: u64,
        at: i64,
    ) -> Result<()> {
        let path = native(&path.to_string_lossy());
        self.put_outside(post, file, &path, size, at)
    }

    /// Notes that all a post's link has was had (or that nothing can be).
    pub fn record_link(&self, post: &str, link: &str, at: i64) -> Result<()> {
        self.put_outside(post, &link_row(link), "", 0, at)
    }

    fn put_outside(&self, post: &str, file: &str, path: &str, size: u64, at: i64) -> Result<()> {
        self.conn
            .lock()
            .prepare_cached(
                "INSERT OR REPLACE INTO outside (post, file, path, size, at) VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .and_then(|mut s| s.execute(params![post, file, path, size as i64, at]))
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

    /// Whether all these links of a post were had, and every file noted for
    /// it is still there. Otherwise they are looked at again.
    pub fn outside_complete(&self, post: &str, links: &[&String]) -> bool {
        let conn = self.conn.lock();
        let has = |file: &str| {
            conn.prepare_cached("SELECT 1 FROM outside WHERE post = ?1 AND file = ?2")
                .and_then(|mut s| s.exists([post, file]))
                .unwrap_or(false)
        };
        if !links.iter().all(|l| has(&link_row(l))) {
            return false;
        }
        let paths = conn
            .prepare_cached("SELECT path FROM outside WHERE post = ?1 AND path <> ''")
            .and_then(|mut s| {
                let rows = s.query_map([post], |r| r.get::<_, String>(0));
                rows.map(|rows| rows.filter_map(|r| r.ok()).collect::<Vec<_>>())
            })
            .unwrap_or_default();
        paths.iter().all(|p| is_there(Path::new(p)))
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
        assert!(store.outside_complete(post, &[]));
        assert!(!store.outside_complete(post, &[&link]));
        store.record_outside(post, "Mega:h1", &file, 3, 5).unwrap();
        // A file alone does not say that the link is through.
        assert!(!store.outside_complete(post, &[&link]));
        store.record_link(post, &link, 5).unwrap();
        assert!(store.outside_complete(post, &[&link]));
        assert!(!store.outside_complete(post, &[&link, &other]));
        assert!(!store.outside_complete("patreon:7:2", &[&link]));
        let places = store.outside_places("Mega:h1");
        assert_eq!((places.len(), places[0].size, places[0].at), (1, 3, 5));
        assert!(store.outside_places("Mega:h2").is_empty());
        // Deleted, it is not had any more.
        std::fs::remove_file(&file).unwrap();
        assert!(!store.outside_complete(post, &[&link]));
    }

    #[test]
    fn a_record_that_cannot_be_read_or_changed_says_so() {
        let store = Store::in_memory();
        let (old, new) = (Path::new("/d/a.png"), Path::new("/d/b.png"));
        // A row nothing can be read of is as none.
        for column in ["path", "size", "at"] {
            store.record_outside("patreon:7:1", "f", old, 1, 1).unwrap();
            store.sql(&format!("UPDATE outside SET {column} = x'00'"));
            assert!(store.outside_places("f").is_empty(), "{column}");
        }
        store.refuse("outside");
        assert!(store.record_link("patreon:7:1", "l", 1).is_err());
        store.sql("DROP TRIGGER no_UPDATE_outside; DROP TRIGGER no_INSERT_outside");
        store.record_outside("patreon:7:1", "g", old, 1, 1).unwrap();
        store.refuse_updates("outside");
        assert!(store.move_copy(old, new).is_err());
        assert!(store.forget_files(&[], &["patreon:7:1".into()]).is_err());
    }

    #[test]
    fn the_record_follows_its_files_and_is_forgotten_with_them() {
        let store = Store::in_memory();
        let (old, new) = (Path::new("/d/a.png"), Path::new("/d/b.png"));
        let paths = |file: &str| {
            let places = store.outside_places(file);
            places.into_iter().map(|p| p.path).collect::<Vec<_>>()
        };
        let note = |post: &str, file: &str| store.record_outside(post, file, old, 1, 1).unwrap();
        note("patreon:7:1", "f");
        note("patreon:7:2", "g");
        store.move_copy(old, new).unwrap();
        let new = native(&new.to_string_lossy());
        assert_eq!(paths("f"), std::slice::from_ref(&new));
        // Known on another site as the same creator's.
        store.copy_marks("patreon:7", "patreon@kemono:7").unwrap();
        assert_eq!(paths("f").len(), 2);
        // Something else took the name.
        store.forget_files_at(Path::new(&new)).unwrap();
        assert!(paths("f").is_empty() && paths("g").is_empty());
        note("patreon:7:1", "f");
        note("patreon:7:2", "g");
        store.forget_files(&[], &["patreon:7:1".into()]).unwrap();
        assert!(paths("f").is_empty());
        assert_eq!(paths("g").len(), 1);
        store.forget_known().unwrap();
        assert!(paths("g").is_empty());
    }
}
