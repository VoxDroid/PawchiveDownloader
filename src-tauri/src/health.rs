//! "Are my files still what was saved?": reads every file the library knows
//! and compares it with its checksum. Disks, sticks and cloud folders do
//! damage files, and nothing says so until the picture is looked at.

use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use parking_lot::Mutex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::gallery::{self, fold_path};
use crate::jobs::archive;
use crate::jobs::extract::is_unpacked;
use crate::jobs::model::{JobOverrides, JobRequest, PostRef};
use crate::pawchive::types::FileCategory;
use crate::settings::{DownloadMode, PreviewOnlyAction};
use crate::store::KnownFile;

/// A file written to this long after it was saved was changed by someone:
/// saving takes a moment itself.
const SAVED_WITHIN_MS: i64 = 60_000;
/// So many of each kind are listed; all of them are counted.
const LISTED: usize = 200;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Idle,
    Reading,
    Stopped,
    Done,
}

/// What is known so far. Of the lists only the first files are sent.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub phase: Phase,
    pub total: usize,
    pub done: usize,
    pub bytes: u64,
    pub healthy: usize,
    /// Not what was saved, though nobody seems to have changed them.
    pub damaged: usize,
    pub damaged_files: Vec<String>,
    /// Changed after they were saved, by the user or a program.
    pub changed: usize,
    pub changed_files: Vec<String>,
    pub missing: usize,
    /// There, but the system does not let the app read them.
    pub unread: usize,
    pub unread_files: Vec<String>,
}

/// A saved file (or archive) and what the library knows about it.
#[derive(Debug, Clone, Default, PartialEq)]
struct Saved {
    path: PathBuf,
    /// The path as the library has it: with either slash on Windows.
    spelled: Vec<String>,
    hashes: Vec<String>,
    posts: Vec<String>,
    /// When it was last saved.
    at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum State {
    Healthy,
    Damaged,
    Changed,
    Missing,
    Unread,
}

#[derive(Default)]
pub struct Health {
    status: Mutex<Status>,
    damaged: Mutex<Vec<(Saved, Stamp)>>,
    cancel: Mutex<CancellationToken>,
}

/// The size and time of a file.
type Stamp = (u64, i64);

fn stamp(path: &Path) -> std::io::Result<Stamp> {
    let meta = path.metadata()?;
    let time = meta.modified()?.duration_since(UNIX_EPOCH);
    Ok((meta.len(), time.map_or(0, |d| d.as_millis() as i64)))
}

/// The known files by where they are: an archive has many.
fn by_path(known: Vec<(KnownFile, i64)>) -> Vec<Saved> {
    let mut files: BTreeMap<String, Saved> = BTreeMap::new();
    for (file, at) in known {
        // (Files from before checksums were kept have a name of the site's.)
        if !crate::gallery::is_hash(&file.hash) {
            continue;
        }
        let at_path = fold_path(Path::new(&file.path));
        let saved = files.entry(at_path).or_default();
        saved.path = PathBuf::from(&file.path);
        if !saved.spelled.contains(&file.path) {
            saved.spelled.push(file.path);
        }
        if !saved.hashes.contains(&file.hash) {
            saved.hashes.push(file.hash);
        }
        if !saved.posts.contains(&file.post) {
            saved.posts.push(file.post);
        }
        saved.at = saved.at.max(at);
    }
    files.into_values().collect()
}

/// The checksum of a file; None when called off. `read` hears of the bytes.
fn hash_of(
    path: &Path,
    cancel: &CancellationToken,
    read: impl Fn(u64),
) -> std::io::Result<Option<String>> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        let n = file.read(&mut buffer)?;
        if n == 0 {
            return Ok(Some(hex::encode(hasher.finalize())));
        }
        hasher.update(&buffer[..n]);
        read(n as u64);
    }
}

fn is_archive(path: &Path) -> bool {
    let ext = path.extension().unwrap_or_default().to_ascii_lowercase();
    ext == "zip" || ext == "cbz"
}

/// None when called off.
fn look_at(saved: &Saved, cancel: &CancellationToken, read: impl Fn(u64)) -> Option<State> {
    let path = &saved.path;
    if !path.is_file() {
        return Some(State::Missing);
    }
    let known = |hash: &String| saved.hashes.iter().any(|h| h.eq_ignore_ascii_case(hash));
    let found = match hash_of(path, cancel, read) {
        Ok(found) => found?,
        Err(_) => return Some(State::Unread),
    };
    if known(&found) {
        return Some(State::Healthy);
    }
    if is_archive(path) {
        // One the app made: each file in it has a check of its own.
        match archive::contents(path) {
            Ok(files) => {
                let files = files.unwrap_or_default();
                let sound = !files.iter().any(|f| f.broken);
                if sound && files.iter().filter_map(|f| f.hash.as_ref()).any(known) {
                    return Some(State::Healthy);
                }
            }
            Err(_) => return Some(State::Unread),
        }
    }
    let touched = stamp(path).is_ok_and(|(_, time)| time > saved.at + SAVED_WITHIN_MS);
    Some(if touched {
        State::Changed
    } else {
        State::Damaged
    })
}

/// How the post of a file is saved again: in an archive if it was in one that
/// the app made, not in one that was in the post.
fn mode_of(saved: &Saved) -> DownloadMode {
    if !is_archive(&saved.path) {
        return DownloadMode::Individual;
    }
    let ours = || {
        let files = archive::contents(&saved.path).ok().flatten();
        files.is_some_and(|files| files.iter().any(|f| f.ours))
    };
    let ext = saved.path.extension().unwrap_or_default();
    match saved.hashes.len() > 1 || ours() {
        true if ext.eq_ignore_ascii_case("cbz") => DownloadMode::Cbz,
        true => DownloadMode::Zip,
        false => DownloadMode::Individual,
    }
}

fn list(files: &mut Vec<String>, path: &Path) {
    if files.len() < LISTED {
        files.push(path.to_string_lossy().into_owned());
    }
}

/// What a repair did.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Repair {
    /// Files that got another name, to be downloaded again.
    pub again: usize,
    /// Files left as they are: changed since they were read, or in use.
    pub left: usize,
    #[serde(skip)]
    pub jobs: Vec<JobRequest>,
}

/// The form files had, and the folder that was chosen for their download, if one
/// was.
type How = (DownloadMode, Option<String>);

/// Files to be downloaded again as they were, whatever the settings are by now.
#[derive(Default)]
pub struct Again(Vec<(How, Vec<PostRef>, Vec<String>)>);

impl Again {
    pub fn add(&mut self, how: How, hashes: Vec<String>, posts: &[String]) {
        let at = self.0.iter().position(|(h, ..)| *h == how);
        let at = at.unwrap_or_else(|| {
            self.0.push((how, Vec::new(), Vec::new()));
            self.0.len() - 1
        });
        let (_, refs, only) = &mut self.0[at];
        only.extend(hashes);
        for post in posts.iter().filter_map(|p| PostRef::from_key(p)) {
            if !refs.contains(&post) {
                refs.push(post);
            }
        }
    }

    pub fn jobs(self, title: &str) -> Vec<JobRequest> {
        let jobs = self.0.into_iter().filter(|(_, refs, _)| !refs.is_empty());
        jobs.map(|((mode, download_dir), refs, only)| JobRequest::Refs {
            picks: Default::default(),
            title: Some(format!("{title} (posts: {})", refs.len())),
            creator: None,
            refs,
            options: JobOverrides {
                download_dir,
                skip_downloaded: Some(true),
                mode: Some(mode),
                categories: Some(FileCategory::ALL.to_vec()),
                filter: Some(Default::default()),
                preview_only: Some(PreviewOnlyAction::Relay),
                save_older: Some(mode == DownloadMode::Individual),
                // Files from before checksums were kept cannot be told apart.
                only: (!only.is_empty() && only.iter().all(|h| gallery::is_hash(h)))
                    .then_some(only),
                // A file two of the posts have comes back to both: just one
                // would get it, and maybe not the one that had it.
                complete_folders: Some(true),
                ..Default::default()
            },
        })
        .collect()
    }
}

/// The folders that were chosen for single downloads and followed creators.
pub fn own_folders(store: &crate::store::Store) -> Vec<String> {
    let asked = store.list_history().into_iter();
    let asked = asked.filter_map(|h| h.asked.download_dir);
    let watched = store.list_watch().into_iter();
    asked
        .chain(watched.filter_map(|w| w.options.download_dir))
        .collect()
}

/// The innermost of these folders that a file is in.
pub fn own_folder(folders: &[String], file: &Path) -> Option<String> {
    let file = fold_path(file);
    let inside = |f: &&String| {
        let rest = file.strip_prefix(&fold_path(Path::new(f)));
        rest.is_some_and(|rest| rest.starts_with('/'))
    };
    folders
        .iter()
        .filter(inside)
        .max_by_key(|f| f.len())
        .cloned()
}

impl Health {
    pub fn status(&self) -> Status {
        self.status.lock().clone()
    }

    pub fn stop(&self) {
        self.cancel.lock().cancel();
    }

    /// Claims the check for a run; false when one is going on.
    pub fn reading(&self) -> bool {
        self.status.lock().phase == Phase::Reading
    }

    pub fn begin(&self) -> bool {
        let mut status = self.status.lock();
        if status.phase == Phase::Reading {
            return false;
        }
        *status = Status {
            phase: Phase::Reading,
            ..Default::default()
        };
        self.damaged.lock().clear();
        *self.cancel.lock() = CancellationToken::new();
        true
    }

    /// Reads the files. Blocking: run it off the async threads.
    pub fn run(&self, known: Vec<(KnownFile, i64)>) {
        /// Also a run that broke off is over.
        struct Over<'a>(&'a Health);
        impl Drop for Over<'_> {
            fn drop(&mut self) {
                let mut status = self.0.status.lock();
                if status.phase == Phase::Reading {
                    status.phase = Phase::Stopped;
                }
            }
        }
        let over = Over(self);
        let cancel = self.cancel.lock().clone();
        let mut files = by_path(known);
        // (Unpacked and deleted, as the settings say: neither there nor missing.)
        files.retain(|saved| !is_unpacked(&saved.path));
        self.status.lock().total = files.len();
        for saved in files {
            seam!("health", saved.path.display());
            // (Taken before it is read: a change while reading shows.)
            let before = stamp(&saved.path).unwrap_or_default();
            let read = |n| self.status.lock().bytes += n;
            let Some(state) = look_at(&saved, &cancel, read) else {
                return;
            };
            let mut status = self.status.lock();
            status.done += 1;
            match state {
                State::Healthy => status.healthy += 1,
                State::Missing => status.missing += 1,
                State::Changed => {
                    status.changed += 1;
                    list(&mut status.changed_files, &saved.path);
                }
                State::Unread => {
                    status.unread += 1;
                    list(&mut status.unread_files, &saved.path);
                }
                State::Damaged => {
                    status.damaged += 1;
                    list(&mut status.damaged_files, &saved.path);
                    self.damaged.lock().push((saved, before));
                }
            }
        }
        self.status.lock().phase = Phase::Done;
        drop(over);
    }

    /// Gives the damaged files another name and forgets them, so that their
    /// posts can be downloaded again. Nothing is deleted: what the sites do
    /// not have any more stays, as damaged as it is.
    pub fn repair(&self, store: &crate::store::Store) -> Repair {
        let damaged = std::mem::take(&mut *self.damaged.lock());
        let mut done = Repair::default();
        // (A download can have saved another file there meanwhile.)
        let known: HashMap<String, i64> = by_path(store.list_saved_files())
            .into_iter()
            .map(|s| (fold_path(&s.path), s.at))
            .collect();
        let folders = own_folders(store);
        let mut posts = Again::default();
        for (saved, before) in damaged {
            let same = stamp(&saved.path).is_ok_and(|now| now == before)
                && known.get(&fold_path(&saved.path)) == Some(&saved.at);
            let how = (mode_of(&saved), own_folder(&folders, &saved.path));
            let aside = same.then(|| archive::set_aside(&saved.path).ok()).flatten();
            let Some(aside) = aside else {
                done.left += 1;
                continue;
            };
            // Still known, it would not be downloaded again: it stays.
            if store.forget_saved(&saved.spelled, &saved.posts).is_err() {
                let _ = std::fs::rename(&aside, &saved.path);
                done.left += 1;
                continue;
            }
            done.again += 1;
            posts.add(how, saved.hashes, &saved.posts);
        }
        done.jobs = posts.jobs("Damaged files");
        let mut status = self.status.lock();
        status.damaged = 0;
        status.damaged_files.clear();
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::archive::{build, ArchiveEntry, EntryData};
    use crate::pawchive::types::FileCategory;
    use crate::store::Store;
    use std::time::{Duration, SystemTime};

    const SAVED_AT: i64 = 1_760_000_000_000;

    struct Shelf {
        dir: tempfile::TempDir,
        store: Store,
        health: Health,
    }

    fn shelf() -> Shelf {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).unwrap();
        let health = Health::default();
        Shelf { dir, store, health }
    }

    fn sha(bytes: &[u8]) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    impl Shelf {
        fn path(&self, name: &str) -> PathBuf {
            self.dir.path().join(name)
        }

        /// Writes a file as if at `after` milliseconds after it was saved.
        fn put(&self, name: &str, bytes: &[u8], after: i64) {
            let path = self.path(name);
            std::fs::write(&path, bytes).unwrap();
            self.date(name, after);
        }

        fn date(&self, name: &str, after: i64) {
            let file = std::fs::File::options()
                .write(true)
                .open(self.path(name))
                .unwrap();
            let time = Duration::from_millis((SAVED_AT + after) as u64);
            file.set_modified(SystemTime::UNIX_EPOCH + time).unwrap();
        }

        fn record(&self, name: &str, bytes: &[u8], post: &str) {
            let path = self.path(name).to_string_lossy().into_owned();
            let post = format!("patreon:7:{post}");
            self.store
                .record_file(&sha(bytes), &post, &path, SAVED_AT)
                .unwrap();
        }

        /// An archive of the app with these files, and a text of its own.
        fn archive(&self, name: &str, files: &[&[u8]], text: bool, post: &str) {
            let mut entries: Vec<_> = files
                .iter()
                .enumerate()
                .map(|(i, bytes)| {
                    let part = self.path(&format!("part{i}"));
                    std::fs::write(&part, bytes).unwrap();
                    ArchiveEntry {
                        name: format!("{i}.png"),
                        data: EntryData::File(part),
                        category: FileCategory::Image,
                    }
                })
                .collect();
            if text {
                entries.push(ArchiveEntry {
                    name: "content.txt".into(),
                    data: EntryData::Text("words".into()),
                    category: FileCategory::Text,
                });
            }
            build(&self.path(name), None, &entries, 0, |_| {}).unwrap();
            self.date(name, 0);
            for bytes in files {
                self.record(name, bytes, post);
            }
        }

        /// Turns one byte of a file, which keeps its date.
        fn damage(&self, name: &str, what: &[u8]) {
            let mut bytes = std::fs::read(self.path(name)).unwrap();
            let at = bytes.windows(what.len()).position(|w| w == what).unwrap();
            bytes[at] ^= 1;
            self.put(name, &bytes, 0);
        }

        fn check(&self) -> Status {
            assert!(self.health.begin());
            self.health.run(self.store.list_saved_files());
            self.health.status()
        }

        fn repair(&self) -> (usize, usize, Vec<(DownloadMode, Vec<String>)>) {
            let done = self.health.repair(&self.store);
            let jobs = done.jobs.into_iter().map(|job| match job {
                JobRequest::Refs { refs, options, .. } => {
                    let posts = refs.into_iter().map(|r| r.post_id).collect();
                    (options.mode.unwrap(), posts)
                }
                _ => unreachable!(),
            });
            (done.again, done.left, jobs.collect())
        }
    }

    fn found(s: &Status) -> [usize; 5] {
        [s.healthy, s.damaged, s.changed, s.missing, s.unread]
    }

    #[test]
    fn tells_damaged_files_from_changed_ones() {
        let shelf = shelf();
        for (name, now, after) in [
            ("good.png", "good.png", 0),
            // Edited by the user: that has a later date.
            ("edited.png", "painted", 3_600_000),
            ("rotten", "r0tten", 0),
        ] {
            shelf.put(name, now.as_bytes(), after);
            shelf.record(name, name.as_bytes(), "1");
        }
        // A file replaced by a newer one has a checksum of each.
        shelf.record("good.png", b"what was there before", "1");
        shelf.record("away.png", b"away", "1");
        // Not a checksum: from an early version.
        let path = shelf.path("x").to_string_lossy().into_owned();
        shelf
            .store
            .record_file("short", "patreon:7:1", &path, 1)
            .unwrap();

        let status = shelf.check();
        assert_eq!(status.phase, Phase::Done);
        assert_eq!((status.total, status.done), (4, 4));
        assert_eq!(found(&status), [1, 1, 1, 1, 0]);
        assert_eq!(status.bytes, 8 + 7 + 6);
        assert!(status.damaged_files[0].ends_with("rotten"));
        assert!(status.changed_files[0].ends_with("edited.png"));

        // Set aside, never deleted; what the user changed stays.
        let want = (1, 0, vec![(DownloadMode::Individual, vec!["1".into()])]);
        assert_eq!(shelf.repair(), want);
        assert_eq!(
            std::fs::read(shelf.path("rotten (damaged)")).unwrap(),
            b"r0tten"
        );
        assert!(!shelf.path("rotten").exists());
        assert!(shelf.path("edited.png").exists());
        assert!(shelf.store.path_of(&sha(b"rotten")).is_none());
        assert_eq!(shelf.health.status().damaged, 0);
        assert_eq!(shelf.repair(), (0, 0, vec![]));
    }

    #[test]
    fn looks_into_archives() {
        let shelf = shelf();
        shelf.archive("fine.zip", &[b"picture one", b"picture two"], false, "1");
        shelf.archive("many.zip", &[b"picture 3", b"picture 4"], false, "2");
        shelf.archive("text.zip", &[b"picture 5"], true, "3");
        shelf.archive("comic.cbz", &[b"picture 6"], true, "4");
        // Archives that were files of a post: one in order, two not.
        let mut foreign = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let plain = zip::write::SimpleFileOptions::default();
        foreign.start_file("a.txt", plain).unwrap();
        let good = foreign.finish().unwrap().into_inner();
        for (name, bytes) in [
            ("post.zip", &good[..]),
            ("other.zip", b"was"),
            ("off.zip", b"no"),
        ] {
            shelf.put(name, bytes, 0);
        }
        shelf.record("post.zip", &good, "5");
        shelf.record("other.zip", b"a whole archive", "6");
        shelf.put("off.zip", &good, 0);
        shelf.record("off.zip", b"another archive", "6");
        for (name, what) in [
            ("many.zip", "picture 3"),
            ("text.zip", "picture 5"),
            ("comic.cbz", "picture 6"),
        ] {
            shelf.damage(name, what.as_bytes());
        }
        let status = shelf.check();
        assert_eq!(found(&status), [2, 5, 0, 0, 0], "{status:?}");
        let mut jobs = shelf.repair();
        jobs.2[1].1.sort();
        let want = [
            (DownloadMode::Cbz, vec!["4".to_string()]),
            (DownloadMode::Zip, vec!["2".into(), "3".into()]),
            (DownloadMode::Individual, vec!["6".into()]),
        ];
        assert_eq!((jobs.0, jobs.1), (5, 0));
        assert_eq!(jobs.2, want);
        assert!(shelf.path("comic (damaged).cbz").exists());
    }

    #[test]
    fn one_page_that_cannot_be_read_damages_the_whole_comic() {
        let shelf = shelf();
        shelf.archive("comic.cbz", &[b"picture one", b"picture two"], true, "1");
        assert_eq!(found(&shelf.check()), [1, 0, 0, 0, 0]);
        // The other page is as sound as before.
        shelf.damage("comic.cbz", b"picture two");
        assert_eq!(found(&shelf.check()), [0, 1, 0, 0, 0]);
    }

    #[test]
    fn a_zip_deleted_once_it_was_unpacked_is_not_missing() {
        let shelf = shelf();
        shelf.archive("pack.zip", &[b"picture"], false, "1");
        std::fs::remove_file(shelf.path("pack.zip")).unwrap();
        assert_eq!(found(&shelf.check()), [0, 0, 0, 1, 0]);
        std::fs::create_dir(shelf.path("pack")).unwrap();
        assert_eq!(found(&shelf.check()), [0, 0, 0, 0, 0]);
    }

    /// One bit says that a page has a password: no page of the app's has any.
    #[test]
    fn a_page_that_seems_locked_is_damaged() {
        let shelf = shelf();
        shelf.archive("comic.cbz", &[b"picture 1", b"picture 2"], false, "1");
        let mut bytes = std::fs::read(shelf.path("comic.cbz")).unwrap();
        let entry = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        bytes[entry + 8] |= 1;
        shelf.put("comic.cbz", &bytes, 0);
        assert_eq!(found(&shelf.check()), [0, 1, 0, 0, 0]);
    }

    #[test]
    fn an_archive_the_user_changed_or_downloaded_is_no_comic_of_the_app() {
        let shelf = shelf();
        shelf.archive("edited.zip", &[b"picture 1", b"picture 2"], false, "1");
        shelf.damage("edited.zip", b"picture 1");
        shelf.date("edited.zip", 3_600_000);
        // A comic that was a file of a post.
        shelf.put("posted.CBZ", b"r0tten", 0);
        shelf.record("posted.CBZ", b"rotten", "2");
        assert_eq!(found(&shelf.check()), [0, 1, 1, 0, 0]);
        let want = (1, 0, vec![(DownloadMode::Individual, vec!["2".into()])]);
        assert_eq!(shelf.repair(), want);
        assert!(shelf.path("edited.zip").exists());
    }

    #[test]
    fn asks_for_the_damaged_files_only() {
        let shelf = shelf();
        shelf.put("a.png", b"rotten", 0);
        shelf.record("a.png", b"sound", "1");
        shelf.check();
        let mut done = shelf.health.repair(&shelf.store);
        let Some(JobRequest::Refs { options, .. }) = done.jobs.pop() else {
            unreachable!()
        };
        assert_eq!(options.only, Some(vec![sha(b"sound")]));
        assert_eq!(options.categories.unwrap().len(), FileCategory::ALL.len());
        assert_eq!(options.filter, Some(Default::default()));
    }

    #[test]
    fn a_file_saved_again_since_the_check_is_left_alone() {
        let shelf = shelf();
        shelf.put("a.png", b"rotten", 0);
        shelf.record("a.png", b"sound", "1");
        assert_eq!(shelf.check().damaged, 1);
        let path = shelf.path("a.png").to_string_lossy().into_owned();
        shelf
            .store
            .record_file(&sha(b"rotten"), "patreon:7:1", &path, SAVED_AT + 1)
            .unwrap();
        assert_eq!(shelf.repair(), (0, 1, vec![]));
        assert!(shelf.path("a.png").exists());
    }

    #[test]
    fn a_file_that_cannot_be_forgotten_keeps_its_name() {
        let shelf = shelf();
        shelf.put("a.png", b"rotten", 0);
        shelf.record("a.png", b"sound", "1");
        assert_eq!(shelf.check().damaged, 1);
        let other = rusqlite::Connection::open(shelf.path("t.db")).unwrap();
        other
            .execute_batch(
                "CREATE TRIGGER stay BEFORE DELETE ON files BEGIN SELECT RAISE(ABORT, 'no'); END;",
            )
            .unwrap();
        assert_eq!(shelf.repair(), (0, 1, vec![]));
        assert_eq!(std::fs::read(shelf.path("a.png")).unwrap(), b"rotten");
    }

    #[test]
    fn a_file_changed_since_the_check_is_left_alone() {
        let shelf = shelf();
        shelf.put("a.png", b"rotten", 0);
        shelf.record("a.png", b"sound", "1");
        assert_eq!(shelf.check().damaged, 1);
        shelf.put("a.png", b"new work", 9_000_000);
        assert_eq!(shelf.repair(), (0, 1, vec![]));
        assert!(shelf.path("a.png").exists());
        assert!(shelf.store.path_of(&sha(b"sound")).is_some());
    }

    #[test]
    fn can_be_stopped_and_started_once() {
        let shelf = shelf();
        shelf.put("a.png", b"a", 0);
        shelf.record("a.png", b"a", "1");
        assert!(shelf.health.begin());
        assert!(!shelf.health.begin());
        shelf.health.stop();
        shelf.health.run(shelf.store.list_saved_files());
        let status = shelf.health.status();
        assert_eq!((status.phase, status.done), (Phase::Stopped, 0));
        assert_eq!(shelf.check().healthy, 1);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_another_program_keeps_for_itself_is_said_to_be_unread() {
        use std::os::windows::fs::OpenOptionsExt;
        let shelf = shelf();
        let mut held = Vec::new();
        for name in ["a.png", "b.png", "c.png"] {
            shelf.put(name, b"other", 0);
            shelf.record(name, name.as_bytes(), "1");
        }
        let open = |name: &str| {
            let mut options = std::fs::File::options();
            options.read(true).share_mode(1);
            options.open(shelf.path(name)).unwrap()
        };
        held.push(
            std::fs::File::options()
                .read(true)
                .share_mode(0)
                .open(shelf.path("a.png")),
        );
        // One that can be opened, and not read.
        let c = std::fs::File::options()
            .read(true)
            .write(true)
            .open(shelf.path("c.png"))
            .unwrap();
        c.lock().unwrap();
        let status = shelf.check();
        assert_eq!(found(&status), [0, 1, 0, 0, 2]);
        assert!(status.unread_files[0].ends_with("a.png"));
        // One in use cannot get another name.
        let _open = open("b.png");
        assert_eq!(shelf.repair(), (0, 1, vec![]));
    }

    #[test]
    fn only_so_many_are_listed() {
        let mut files = Vec::new();
        for n in 0..LISTED + 5 {
            list(&mut files, Path::new(&n.to_string()));
        }
        assert_eq!(files.len(), LISTED);
    }
}
