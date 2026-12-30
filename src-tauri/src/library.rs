//! What the library knows about past downloads: lifetime statistics, and a
//! check that finds files deleted or moved since they were downloaded so
//! they can be fetched again.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use chrono::{Datelike, TimeZone};
use serde::{Deserialize, Serialize};

use crate::health::{own_folder, own_folders, Again};
use crate::jobs::extract::is_unpacked;
use crate::jobs::model::{CreatorInfo, PostRef};
use crate::pawchive::normalize::{category_of, extension_of};
use crate::pawchive::types::FileCategory;
use crate::settings::DownloadMode;
use crate::store::records::{CreatorShare, HistoryEntry};
use crate::store::{KnownFile, Store};

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatorStat {
    pub service: String,
    pub id: String,
    pub name: String,
    pub files: u64,
    pub bytes: u64,
    pub downloads: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthStat {
    /// `YYYY-MM`, local time.
    pub month: String,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    /// Finished downloads in the history.
    pub downloads: u64,
    pub files: u64,
    pub failed: u64,
    pub skipped: u64,
    pub bytes: u64,
    pub posts: u64,
    pub creators: u64,
    /// Files the library remembers (for skipping duplicates).
    pub known_files: u64,
    pub first_at: Option<i64>,
    pub last_at: Option<i64>,
    /// Most downloaded creators, by bytes.
    pub top_creators: Vec<CreatorStat>,
    /// The last twelve months, oldest first.
    pub months: Vec<MonthStat>,
    /// Remembered files by kind.
    pub categories: BTreeMap<FileCategory, u64>,
}

fn month_key(ms: i64) -> String {
    match chrono::Local.timestamp_millis_opt(ms).single() {
        Some(d) => format!("{:04}-{:02}", d.year(), d.month()),
        None => String::new(),
    }
}

/// The twelve months up to and including the one holding `now_ms`.
fn last_twelve_months(now_ms: i64) -> Vec<String> {
    let Some(now) = chrono::Local.timestamp_millis_opt(now_ms).single() else {
        return vec![];
    };
    let (mut y, mut m) = (now.year(), now.month() as i32);
    let mut out = Vec::with_capacity(12);
    for _ in 0..12 {
        out.push(format!("{y:04}-{m:02}"));
        m -= 1;
        if m == 0 {
            m = 12;
            y -= 1;
        }
    }
    out.reverse();
    out
}

pub fn stats(history: &[HistoryEntry], known: &[KnownFile], now_ms: i64) -> Stats {
    let mut s = Stats {
        downloads: history.len() as u64,
        known_files: known.len() as u64,
        ..Default::default()
    };
    let mut creators: HashMap<String, CreatorStat> = HashMap::new();
    let months = last_twelve_months(now_ms);
    let mut by_month: HashMap<String, (u64, u64)> = HashMap::new();
    let mut posts = HashSet::new();
    for h in history {
        s.files += u64::from(h.files.done);
        s.failed += u64::from(h.files.failed);
        s.skipped += u64::from(h.files.skipped);
        s.bytes += h.bytes;
        s.first_at = Some(s.first_at.map_or(h.finished_at, |f| f.min(h.finished_at)));
        s.last_at = Some(s.last_at.map_or(h.finished_at, |l| l.max(h.finished_at)));
        for r in &h.refs {
            posts.insert(r.key());
        }
        let month = by_month.entry(month_key(h.finished_at)).or_default();
        month.0 += u64::from(h.files.done);
        month.1 += h.bytes;
        let mut shares = h.creators.clone();
        if shares.is_empty() {
            let by = h.creator.clone().or_else(|| {
                let first = h.refs.first()?;
                let same = |x: &PostRef| x.creator_id == first.creator_id;
                h.refs.iter().all(same).then(|| CreatorInfo {
                    service: first.service.clone(),
                    id: first.creator_id.clone(),
                    name: first.creator_id.clone(),
                })
            });
            shares.extend(by.map(|creator| CreatorShare {
                creator,
                files: h.files.done,
                bytes: h.bytes,
            }));
        }
        for share in shares {
            let CreatorInfo { service, id, name } = share.creator;
            let c = creators
                .entry(format!("{service}:{id}"))
                .or_insert_with(|| CreatorStat {
                    service,
                    id,
                    name: name.clone(),
                    ..Default::default()
                });
            // Prefer a real name over the id a link-only download had.
            if c.name == c.id && name != c.id {
                c.name = name;
            }
            c.files += u64::from(share.files);
            c.bytes += share.bytes;
            c.downloads += 1;
        }
    }
    s.posts = posts.len() as u64;
    s.creators = creators.len() as u64;
    let mut top: Vec<CreatorStat> = creators.into_values().collect();
    top.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(b.files.cmp(&a.files)));
    top.truncate(10);
    s.top_creators = top;
    s.months = months
        .into_iter()
        .map(|month| {
            let (files, bytes) = by_month.get(&month).copied().unwrap_or_default();
            MonthStat {
                month,
                files,
                bytes,
            }
        })
        .collect();
    for f in known {
        let ext = extension_of(&f.path);
        // Files inside a ZIP are recorded with the archive's path.
        *s.categories.entry(category_of(&ext)).or_default() += 1;
    }
    s
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingPost {
    /// `service:creator:post`.
    pub post: String,
    pub hashes: Vec<String>,
    /// One of the missing paths, to show.
    #[serde(default)]
    pub example: String,
    #[serde(default)]
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryCheck {
    pub checked: usize,
    pub missing_files: usize,
    pub posts: Vec<MissingPost>,
    /// The folders of missing files that cannot be reached.
    pub unreachable: Vec<String>,
}

/// Whether a remembered file is where it was saved.
fn present(path: &str) -> bool {
    Path::new(path).is_file() || is_unpacked(Path::new(path))
}

/// The folders files are downloaded to: the download folder, and the ones
/// chosen for single downloads and followed creators.
pub fn download_folders(store: &Store, download_dir: &str) -> Vec<String> {
    let mut folders = own_folders(store);
    folders.push(download_dir.to_string());
    folders
}

/// Looks for remembered files that are no longer where they were saved.
/// Blocking: run it off the async threads.
pub fn check(known: &[KnownFile], ours: &[String]) -> LibraryCheck {
    let mut exists: HashMap<&str, bool> = HashMap::new();
    let mut posts: BTreeMap<String, MissingPost> = BTreeMap::new();
    let mut missing_files = 0;
    let mut gone = Vec::new();
    for f in known {
        let there = *exists
            .entry(f.path.as_str())
            .or_insert_with(|| present(&f.path));
        if there {
            continue;
        }
        missing_files += 1;
        gone.push(Path::new(&f.path));
        let entry = posts.entry(f.post.clone()).or_insert_with(|| MissingPost {
            post: f.post.clone(),
            hashes: vec![],
            example: f.path.clone(),
            count: 0,
        });
        entry.hashes.push(f.hash.clone());
        entry.count += 1;
    }
    LibraryCheck {
        checked: known.len(),
        missing_files,
        posts: posts.into_values().collect(),
        unreachable: unreachable(gone, ours),
    }
}

/// Of the files a check found missing, those that still are: one of a drive
/// that is plugged in again is there, and must not be forgotten.
pub fn still_missing(store: &Store, posts: Vec<MissingPost>) -> Vec<MissingPost> {
    let asked: HashSet<(&str, &str)> = posts
        .iter()
        .flat_map(|p| p.hashes.iter().map(|h| (p.post.as_str(), h.as_str())))
        .collect();
    let back: HashSet<(String, String)> = store
        .list_known_files()
        .into_iter()
        .filter(|f| asked.contains(&(f.post.as_str(), f.hash.as_str())) && present(&f.path))
        .map(|f| (f.post, f.hash))
        .collect();
    posts
        .into_iter()
        .filter_map(|mut p| {
            // (One named without files stays: only its mark is forgotten.)
            let had = p.hashes.len();
            let post = p.post.clone();
            p.hashes
                .retain(|h| !back.contains(&(post.clone(), h.clone())));
            p.count = p.hashes.len();
            (had == 0 || !p.hashes.is_empty()).then_some(p)
        })
        .collect()
}

/// The folders that cannot be reached, of those that files were in: a drive
/// that is not plugged in, a share that is gone, or access taken away. `ours`
/// are the folders files are downloaded to; a file in none of them is looked
/// at by its drive.
pub fn unreachable<'a>(files: impl IntoIterator<Item = &'a Path>, ours: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut away = Vec::new();
    for file in files {
        let folder = own_folder(ours, file)
            .map(PathBuf::from)
            .or_else(|| drive_of(file));
        let Some(folder) = folder else {
            continue;
        };
        // (Asked once: a share that is gone takes its time to say so.)
        if seen.insert(folder.clone()) && std::fs::read_dir(&folder).is_err() {
            away.push(folder.to_string_lossy().into_owned());
        }
    }
    away.sort();
    away
}

/// The drive a file is on, where one can be taken out: a drive letter or a
/// share on Windows, and where Android, macOS and Linux put such drives.
pub fn drive_of(file: &Path) -> Option<PathBuf> {
    let parts: Vec<Component> = file.components().collect();
    let name = |i: usize| parts.get(i).and_then(|c| c.as_os_str().to_str());
    let take = match parts.first()? {
        // `D:` and the slash after it.
        Component::Prefix(_) => 2,
        Component::RootDir => match name(1)? {
            "Volumes" | "mnt" => 3,
            // (The phone's own storage is a level further down.)
            "storage" if name(2) == Some("emulated") => 4,
            "storage" => 3,
            "media" => 4,
            "run" if name(2) == Some("media") => 5,
            _ => return None,
        },
        _ => return None,
    };
    (parts.len() > take).then(|| parts[..take].iter().collect())
}

/// The downloads that bring missing files back as they were: loose, or in an
/// archive, and in the folder they were in. Asked before they are forgotten.
pub fn again(store: &Store, posts: &[MissingPost]) -> Again {
    let known = store.list_known_files();
    let folders = own_folders(store);
    let history = store.list_history();
    let mut files: BTreeMap<&str, Vec<&KnownFile>> = BTreeMap::new();
    for file in &known {
        files.entry(&file.path).or_default().push(file);
    }
    let mut again = Again::default();
    for (path, files) in files {
        let wanted = |f: &&&KnownFile| {
            let post = posts.iter().find(|p| p.post == f.post);
            post.is_some_and(|p| p.hashes.contains(&f.hash))
        };
        let mode = match extension_of(path).as_str() {
            "cbz" => DownloadMode::Cbz,
            // One file: an archive of the app, or one that was in the post.
            "zip" if files.len() > 1 || zipped(&history, &files[0].post) => DownloadMode::Zip,
            _ => DownloadMode::Individual,
        };
        for file in files.iter().filter(wanted) {
            let how = (mode, own_folder(&folders, Path::new(path)));
            again.add(
                how,
                vec![file.hash.clone()],
                std::slice::from_ref(&file.post),
            );
        }
    }
    // One without a record any more.
    for post in posts {
        let recorded = |f: &KnownFile| f.post == post.post && post.hashes.contains(&f.hash);
        if !known.iter().any(recorded) {
            let how = (DownloadMode::Individual, None);
            again.add(how, post.hashes.clone(), std::slice::from_ref(&post.post));
        }
    }
    again
}

/// Whether a post was last downloaded as an archive.
fn zipped(history: &[HistoryEntry], post: &str) -> bool {
    let of = |h: &&HistoryEntry| h.refs.iter().any(|r| r.key() == post);
    history
        .iter()
        .find(of)
        .is_some_and(|h| h.mode == DownloadMode::Zip)
}

/// Forgets missing files (and their posts' "downloaded" marks) so the next
/// download fetches them again.
pub fn forget(store: &Store, posts: &[MissingPost]) -> Result<(), String> {
    let hashes: Vec<String> = posts.iter().flat_map(|p| p.hashes.clone()).collect();
    let keys: Vec<String> = posts.iter().map(|p| p.post.clone()).collect();
    store.forget_files(&hashes, &keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::model::{CreatorInfo, JobRequest, PostRef};

    fn entry(
        id: &str,
        at: i64,
        creator: Option<(&str, &str)>,
        files: u32,
        bytes: u64,
    ) -> HistoryEntry {
        let mut h = HistoryEntry::sample(id, at);
        h.creator = creator.map(|(id, name)| CreatorInfo {
            service: "fanbox".into(),
            id: id.into(),
            name: name.into(),
        });
        h.files.done = files;
        h.bytes = bytes;
        h.refs = vec![PostRef {
            service: "fanbox".into(),
            creator_id: creator.map(|c| c.0).unwrap_or("9").into(),
            post_id: id.into(),
        }];
        h
    }

    /// Where Android, macOS and Linux put drives that can be taken out.
    #[test]
    fn drives_are_known_by_the_paths_of_their_files() {
        for (file, drive) in [
            ("/Volumes/Disk/a/b.png", Some("/Volumes/Disk")),
            ("/mnt/usb/b.png", Some("/mnt/usb")),
            ("/storage/1A2B-3C4D/b.png", Some("/storage/1A2B-3C4D")),
            (
                "/storage/emulated/0/Download/b.png",
                Some("/storage/emulated/0"),
            ),
            ("/media/ann/Disk/b.png", Some("/media/ann/Disk")),
            ("/run/media/ann/Disk/b.png", Some("/run/media/ann/Disk")),
            // The drive itself, and what cannot be taken out.
            ("/mnt/usb", None),
            ("/home/ann/b.png", None),
            ("/run/user/b.png", None),
            ("pictures/b.png", None),
            ("/", None),
            ("", None),
        ] {
            let drive = drive.map(PathBuf::from);
            assert_eq!(drive_of(Path::new(file)), drive, "{file:?}");
        }
    }

    /// Loose files, a ZIP of two, one of a single file, a comic, and one in a
    /// folder of its own: each comes back as it was.
    #[test]
    fn missing_files_come_back_in_the_form_and_the_folder_they_had() {
        let store = Store::in_memory();
        let hash = |n: u32| format!("{n:064}");
        for (n, post, path) in [
            (1, "1", "/dl/a/01.png"),
            (2, "2", "/dl/b.zip"),
            (3, "2", "/dl/b.zip"),
            (4, "3", "/dl/c.zip"),
            (5, "4", "/dl/d.cbz"),
            (6, "5", "/mine/special/e.png"),
            (7, "6", "/dl/of the post.zip"),
        ] {
            let post = format!("fanbox:9:{post}");
            store.record_file(&hash(n), &post, path, 1).unwrap();
        }
        let mut zip = entry("3", 1, Some(("9", "Kemo")), 1, 1);
        zip.mode = DownloadMode::Zip;
        store.add_history(&zip).unwrap();
        let mut special = entry("5", 2, Some(("9", "Kemo")), 1, 1);
        special.asked.download_dir = Some("/mine/special".into());
        store.add_history(&special).unwrap();
        let mut posts = check(&store.list_known_files(), &[]).posts;
        // One file of the ZIP is not asked for.
        posts[1].hashes.truncate(1);
        let mut jobs: Vec<_> = again(&store, &posts)
            .jobs("Missing files")
            .into_iter()
            .map(|job| match job {
                JobRequest::Refs { refs, options, .. } => (
                    options.mode.unwrap(),
                    options.download_dir,
                    refs.into_iter().map(|r| r.post_id).collect::<Vec<_>>(),
                    options.only.unwrap().len(),
                ),
                _ => unreachable!(),
            })
            .collect();
        jobs.sort_by_key(|j| j.2.clone());
        let ids = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let special = Some("/mine/special".to_string());
        assert_eq!(
            jobs,
            [
                (DownloadMode::Individual, None, ids(&["1", "6"]), 2),
                (DownloadMode::Zip, None, ids(&["2", "3"]), 2),
                (DownloadMode::Cbz, None, ids(&["4"]), 1),
                (DownloadMode::Individual, special, ids(&["5"]), 1),
            ]
        );
    }

    #[test]
    fn a_download_of_nobody_counts_for_nobody() {
        let mut nobody = entry("a", 1, None, 2, 10);
        nobody.refs.clear();
        let s = stats(&[nobody], &[], 1);
        assert_eq!((s.files, s.creators, s.posts), (2, 0, 0));
    }

    #[test]
    fn sums_history_by_creator_and_month() {
        let now = chrono::Local
            .with_ymd_and_hms(2026, 11, 18, 12, 0, 0)
            .unwrap()
            .timestamp_millis();
        let older = chrono::Local
            .with_ymd_and_hms(2026, 3, 2, 12, 0, 0)
            .unwrap()
            .timestamp_millis();
        let history = vec![
            entry("1", now, Some(("5", "Cat")), 3, 300),
            entry("2", older, Some(("5", "Cat")), 2, 200),
            entry("3", now, Some(("6", "Dog")), 9, 900),
            entry("4", now, None, 1, 10),
        ];
        let known = vec![
            KnownFile {
                hash: "a".into(),
                post: "p".into(),
                path: "/x/a.PNG".into(),
            },
            KnownFile {
                hash: "b".into(),
                post: "p".into(),
                path: "/x/b.zip".into(),
            },
        ];
        let s = stats(&history, &known, now);
        assert_eq!(
            (s.downloads, s.files, s.bytes, s.posts, s.creators),
            (4, 15, 1410, 4, 3)
        );
        assert_eq!(s.top_creators[0].name, "Dog");
        assert_eq!(s.top_creators[1].files, 5);
        assert_eq!(s.months.len(), 12);
        assert_eq!(s.months[11].month, "2026-11");
        assert_eq!(s.months[11].files, 13);
        assert_eq!(s.months[3].month, "2026-03");
        assert_eq!(s.months[3].bytes, 200);
        assert_eq!(s.categories[&FileCategory::Image], 1);
        assert_eq!(s.categories[&FileCategory::Archive], 1);
        assert_eq!(s.first_at, Some(older));
    }

    #[test]
    fn finds_missing_files_grouped_by_post() {
        let dir = tempfile::tempdir().unwrap();
        let kept = dir.path().join("kept.png");
        std::fs::write(&kept, b"x").unwrap();
        let gone = dir.path().join("gone.png");
        let known = vec![
            KnownFile {
                hash: "1".into(),
                post: "s:c:1".into(),
                path: kept.to_string_lossy().into(),
            },
            KnownFile {
                hash: "2".into(),
                post: "s:c:1".into(),
                path: gone.to_string_lossy().into(),
            },
            KnownFile {
                hash: "3".into(),
                post: "s:c:2".into(),
                path: gone.to_string_lossy().into(),
            },
        ];
        let r = check(&known, &[]);
        assert_eq!((r.checked, r.missing_files, r.posts.len()), (3, 2, 2));
        assert_eq!(r.posts[0].hashes, ["2"]);
        // A ZIP deleted once it was unpacked is not missing.
        std::fs::create_dir(dir.path().join("pack")).unwrap();
        let mut unpacked = known[..1].to_vec();
        unpacked[0].path = dir.path().join("pack.zip").to_string_lossy().into();
        assert_eq!(check(&unpacked, &[]).missing_files, 0);
    }

    #[test]
    fn a_time_no_calendar_has_lands_in_no_month() {
        let entry = entry("a", i64::MAX, Some(("9", "Nine")), 1, 2);
        let s = stats(&[entry], &[], i64::MAX);
        assert_eq!((s.downloads, s.files, s.bytes), (1, 1, 2));
        assert!(s.months.is_empty());
    }

    #[test]
    fn a_name_seen_later_replaces_the_id_and_mixed_downloads_count_for_nobody() {
        let now = chrono::Local
            .with_ymd_and_hms(2026, 11, 18, 12, 0, 0)
            .unwrap()
            .timestamp_millis();
        let unnamed = entry("1", now, None, 1, 10);
        let named = entry("2", now, Some(("9", "Nine")), 2, 20);
        let mut mixed = entry("3", now, None, 4, 40);
        mixed.refs.push(PostRef {
            service: "fanbox".into(),
            creator_id: "8".into(),
            post_id: "4".into(),
        });
        let s = stats(&[unnamed, named, mixed], &[], now);
        assert_eq!(s.files, 7);
        let creators: Vec<(&str, u64)> = s
            .top_creators
            .iter()
            .map(|c| (c.name.as_str(), c.files))
            .collect();
        assert_eq!(creators, [("Nine", 3)]);
    }
}
