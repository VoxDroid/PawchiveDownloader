//! Organize: puts files that are already downloaded where the current folder
//! and file name templates would put them, also files saved by older
//! versions of the app or by other downloaders.
//!
//! Files are recognised by their content: the sites store every file under
//! its SHA-256, so a file's hash says which post it belongs to whatever its
//! name. The creators to look at come from the app's own records and from
//! folder names; their post lists are fetched once each. Nothing moves until
//! the user has seen the plan, files are never overwritten, and every run
//! keeps a log it can be undone with.
//!
//! Instead of moving them, the recognised files can only be remembered where
//! they are, as when a download folder was copied from another device. That
//! is all Android does.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::core::Core;
use crate::gallery::{creator_and_service, fold_path};
use crate::jobs::engine::{now_ms, Hold};
use crate::jobs::filter::PostFilter;
use crate::jobs::model::{CreatorInfo, ItemKind, JobOptions, JobOverrides};
use crate::jobs::plan::plan_post;
use crate::jobs::transfer::numbered;
use crate::pawchive::client::ApiError;
use crate::pawchive::types::{usable_id, FileCategory, Post};
use crate::pawchive::urls::{split_service, Site};
use crate::settings::{ContentFormat, DownloadMode, PreviewOnlyAction, Settings};
use crate::store::carry::{Remembered, WholePost};
use crate::store::KnownFile;

/// How deep and how much a folder is read, so a folder set to a whole drive
/// cannot make it run for ever.
const MAX_DEPTH: usize = 16;
const MAX_FILES: usize = 1_000_000;
/// Services as they appear in folder names (`.../patreon/12345/...`).
const SERVICES: &[&str] = &[
    "patreon",
    "fanbox",
    "fantia",
    "gumroad",
    "subscribestar",
    "dlsite",
    "discord",
    "afdian",
    "boosty",
    "onlyfans",
    "fansly",
    "candfans",
];

// ------------------------------------------------------------------- files

/// A file in the folder being organized.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalFile {
    pub path: PathBuf,
    pub size: u64,
    /// Last change, epoch ms.
    pub modified: i64,
}

/// Every file under `root`, without hidden files and folders, without
/// downloads still in progress and without the folder `skip` (the app's
/// own data). Blocking.
pub fn list_files(root: &Path, skip: &Path, cancel: &CancellationToken) -> Vec<LocalFile> {
    list_files_within(root, skip, cancel, MAX_FILES)
}

/// `list_files`, reading no further folder once it has `most` files.
fn list_files_within(
    root: &Path,
    skip: &Path,
    cancel: &CancellationToken,
    most: usize,
) -> Vec<LocalFile> {
    let skip = fold_path(skip);
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut visited = HashSet::new();
    while let Some((dir, depth)) = stack.pop() {
        if cancel.is_cancelled() || out.len() >= most {
            break;
        }
        if !visited.insert(fold_path(&dir)) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name.ends_with(".part") || system_file(&name) {
                continue;
            }
            // (What is gone since it was listed is neither.)
            let kind = entry.file_type().ok();
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                const HIDDEN: u32 = 0x2;
                const SYSTEM: u32 = 0x4;
                if entry
                    .metadata()
                    .is_ok_and(|m| m.file_attributes() & (HIDDEN | SYSTEM) != 0)
                {
                    continue;
                }
            }
            if kind.is_some_and(|k| k.is_dir()) {
                if depth < MAX_DEPTH && fold_path(&entry.path()) != skip {
                    stack.push((entry.path(), depth + 1));
                }
            } else if kind.is_some_and(|k| k.is_file()) {
                out.extend(entry.metadata().ok().map(|meta| LocalFile {
                    path: entry.path(),
                    size: meta.len(),
                    modified: modified_ms(&meta),
                }));
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Files the system keeps in folders (thumbnails, folder settings).
fn system_file(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "desktop.ini" | "thumbs.db" | "ehthumbs.db" | "ehthumbs_vista.db" | "icon\r"
    )
}

/// A file's last change, epoch ms.
fn modified_ms(meta: &std::fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64)
}

/// The SHA-256 of a file, None when it cannot be read (or on cancel).
pub fn hash_file(path: &Path, cancel: &CancellationToken) -> Option<String> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path).ok()?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        if cancel.is_cancelled() {
            return None;
        }
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(hex::encode(hasher.finalize()))
}

// ------------------------------------------------------------------- clues

/// What a file's place says about its creator.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Clue {
    /// The app recorded the file when it downloaded it.
    Known { service: String, id: String },
    /// `Aster Vale (patreon)`: the app's creator folders. The site comes
    /// from the folder above (`Kemono/...`) when it names one.
    Named {
        name: String,
        service: String,
        site: Option<Site>,
    },
    /// `12345_Aster Vale`: KemonoDownloader's creator folders.
    Numbered { id: String, name: String },
    /// `.../patreon/12345/...`.
    Path { service: String, id: String },
}

fn numbered_folder(name: &str) -> Option<(String, String)> {
    let (id, rest) = name.split_once('_')?;
    let rest = rest.trim();
    (!id.is_empty()
        && id.len() <= 40
        && id.chars().all(|c| c.is_ascii_alphanumeric())
        && !rest.is_empty())
    .then(|| (id.to_string(), rest.to_string()))
}

/// The best clue for each file, nearest the root first, and how many files
/// each clue covers. `known` maps folded paths to the `service:creator:post`
/// the app recorded for them.
pub fn clues(
    root: &Path,
    files: &[LocalFile],
    known: &HashMap<String, String>,
) -> Vec<(Clue, u32)> {
    let mut counts: HashMap<Clue, u32> = HashMap::new();
    let mut order: Vec<Clue> = Vec::new();
    for file in files {
        let clue = known
            .get(&fold_path(&file.path))
            .and_then(|key| {
                let mut parts = key.split(':');
                match (parts.next(), parts.next()) {
                    (Some(service), Some(id)) => Some(Clue::Known {
                        service: service.to_string(),
                        id: id.to_string(),
                    }),
                    _ => None,
                }
            })
            .or_else(|| folder_clue(root, &file.path));
        if let Some(clue) = clue {
            let n = counts.entry(clue.clone()).or_default();
            if *n == 0 {
                order.push(clue);
            }
            *n += 1;
        }
    }
    order
        .into_iter()
        .map(|c| {
            let n = counts[&c];
            (c, n)
        })
        .collect()
}

fn folder_clue(root: &Path, file: &Path) -> Option<Clue> {
    let relative = file.strip_prefix(root).ok()?;
    let parts: Vec<String> = relative
        .parent()?
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    // The root's own name counts too: the folder picked may be a creator's.
    let own = root.file_name().map(|n| n.to_string_lossy().into_owned());
    let above = root
        .parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned());
    let mut names: Vec<String> = own.into_iter().collect();
    names.extend(parts);
    let site_of = |i: usize| -> Option<Site> {
        let name = if i == 0 {
            above.clone()
        } else {
            names.get(i - 1).cloned()
        };
        name.and_then(|n| Site::parse(&n))
    };
    for (i, name) in names.iter().enumerate() {
        if let Some((creator, service)) = creator_and_service(name) {
            return Some(Clue::Named {
                name: creator,
                service,
                site: site_of(i),
            });
        }
        let lower = name.to_ascii_lowercase();
        if SERVICES.contains(&lower.as_str()) {
            if let Some(id) = names.get(i + 1).filter(|id| usable_id(id)) {
                // `fanbox/12345_Title` is KemonoDownloader's single posts.
                if numbered_folder(id).is_none() {
                    return Some(Clue::Path {
                        service: lower,
                        id: id.clone(),
                    });
                }
            }
        }
        if let Some((id, creator)) = numbered_folder(name) {
            return Some(Clue::Numbered { id, name: creator });
        }
    }
    None
}

// --------------------------------------------------------------- the plan

/// Where a file with some content belongs.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    /// Relative to the download folder, with `/`.
    pub path: String,
    /// `service:creator:post`.
    pub post: String,
    pub title: String,
    pub creator: String,
}

/// The options files are named with: the settings, with every file of a
/// post in its own file (not in ZIP archives) and none left out.
pub fn naming_options(settings: &Settings) -> JobOptions {
    JobOptions::from_settings(
        settings,
        &JobOverrides {
            mode: Some(DownloadMode::Individual),
            categories: Some(FileCategory::ALL.to_vec()),
            save_content: Some(ContentFormat::None),
            save_metadata: Some(false),
            save_comments: Some(false),
            save_announcements: Some(false),
            save_older: Some(false),
            download_links: Some(false),
            preview_only: Some(PreviewOnlyAction::Relay),
            skip_downloaded: Some(false),
            filter: Some(PostFilter::default()),
            ..Default::default()
        },
    )
}

/// The places of one post's files: hash -> paths, in the post's order.
fn post_targets(
    creator: &CreatorInfo,
    post: &Post,
    options: &JobOptions,
    now: i64,
) -> Vec<(String, Target)> {
    let none = HashSet::new();
    plan_post(post, Some(creator), options, None, &none, now)
        .into_iter()
        .filter(|item| !item.fallback)
        .filter_map(|item| {
            let ItemKind::File {
                hash: Some(hash), ..
            } = &item.kind
            else {
                return None;
            };
            Some((
                hash.to_ascii_lowercase(),
                Target {
                    path: item.path.clone(),
                    post: item.post.key(),
                    title: post.title.clone(),
                    creator: creator.name.clone(),
                },
            ))
        })
        .collect()
}

/// Every file of these posts by content: hash -> where it belongs (a file
/// in several posts belongs in each, in the order the site lists them).
pub fn targets(
    creators: &[(CreatorInfo, Vec<Post>)],
    options: &JobOptions,
    now: i64,
) -> HashMap<String, Vec<Target>> {
    let mut out: HashMap<String, Vec<Target>> = HashMap::new();
    for (creator, posts) in creators {
        for post in posts {
            for (hash, target) in post_targets(creator, post, options, now) {
                let list = out.entry(hash).or_default();
                if !list.iter().any(|t| t.path == target.path) {
                    list.push(target);
                }
            }
        }
    }
    out
}

/// The places of files whose names hold the day they were saved (the
/// `{date}` field): each file keeps its own day, so files saved on other
/// days are not moved to today's folder.
pub struct Dated<'a> {
    creators: &'a [(CreatorInfo, Vec<Post>)],
    options: &'a JobOptions,
    /// Hash -> the posts (creator, post) that have it.
    posts: HashMap<String, Vec<(usize, usize)>>,
    /// Two moments every part of a date differs between (the year's
    /// century aside), to tell which characters of a name are the day.
    samples: Option<(i64, i64)>,
}

/// The moment of this local date and time, in epoch ms.
fn local_ms(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> Option<i64> {
    use chrono::TimeZone;
    chrono::Local
        .with_ymd_and_hms(y, mo, d, h, mi, s)
        .earliest()
        .map(|t| t.timestamp_millis())
}

/// Whether `path` is the name made at either moment with another date in
/// it: equal where the two agree, a digit where they differ.
fn same_but_date(path: &str, a: &str, b: &str) -> bool {
    let fold = |p: &str| -> Vec<char> {
        let tidy: Vec<&str> = p.split('/').filter(|x| !x.is_empty()).collect();
        fold_path(Path::new(&tidy.join("/"))).chars().collect()
    };
    let (path, a, b) = (fold(path), fold(a), fold(b));
    path.len() == a.len()
        && a.len() == b.len()
        && path
            .iter()
            .zip(a.iter().zip(&b))
            .all(|(c, (x, y))| if x == y { c == x } else { c.is_ascii_digit() })
}

impl<'a> Dated<'a> {
    /// None when the names do not depend on the day.
    pub fn new(
        creators: &'a [(CreatorInfo, Vec<Post>)],
        options: &'a JobOptions,
        today: &HashMap<String, Vec<Target>>,
        now: i64,
    ) -> Option<Self> {
        const DAY: i64 = 86_400_000;
        // 33 days back changes the day and the month, 400 the year.
        let same_then =
            |days: i64| targets(creators, options, now - days * DAY - DAY / 2) == *today;
        if same_then(33) && same_then(400) {
            return None;
        }
        let mut posts: HashMap<String, Vec<(usize, usize)>> = HashMap::new();
        for (ci, (creator, list)) in creators.iter().enumerate() {
            for (pi, post) in list.iter().enumerate() {
                for (hash, _) in post_targets(creator, post, options, now) {
                    let at = posts.entry(hash).or_default();
                    if !at.contains(&(ci, pi)) {
                        at.push((ci, pi));
                    }
                }
            }
        }
        let samples = local_ms(2001, 2, 3, 4, 5, 6).zip(local_ms(2012, 11, 24, 15, 36, 47));
        Some(Self {
            creators,
            options,
            posts,
            samples,
        })
    }

    /// The places of some content for a file saved at `at`. A file at
    /// `here` (its path in the folder organized into, '/' between parts)
    /// whose name is one of them with another day in it is in its place:
    /// the name holds when its download began, which can be days before
    /// it was saved.
    pub fn places(&self, hash: &str, at: i64, here: Option<&str>) -> Vec<Target> {
        let mut out: Vec<Target> = Vec::new();
        for &(ci, pi) in self.posts.get(hash).into_iter().flatten() {
            let (creator, posts) = &self.creators[ci];
            let post = &posts[pi];
            let mine = |list: Vec<(String, Target)>| -> Vec<Target> {
                list.into_iter()
                    .filter(|(h, _)| h == hash)
                    .map(|(_, t)| t)
                    .collect()
            };
            let now = mine(post_targets(creator, post, self.options, at));
            let both = self.samples.map(|(a, b)| {
                (
                    mine(post_targets(creator, post, self.options, a)),
                    mine(post_targets(creator, post, self.options, b)),
                )
            });
            for (k, mut target) in now.into_iter().enumerate() {
                let held = here.zip(both.as_ref()).is_some_and(|(here, (a, b))| {
                    a.get(k)
                        .zip(b.get(k))
                        .is_some_and(|(a, b)| same_but_date(here, &a.path, &b.path))
                });
                if held {
                    target.path = here.unwrap_or_default().to_string();
                }
                if !out.iter().any(|t| t.path == target.path) {
                    out.push(target);
                }
            }
        }
        out
    }
}

/// The posts and the contents each one has.
pub fn post_files(targets: &HashMap<String, Vec<Target>>) -> HashMap<String, HashSet<String>> {
    let mut out: HashMap<String, HashSet<String>> = HashMap::new();
    for (hash, list) in targets {
        for t in list {
            out.entry(t.post.clone()).or_default().insert(hash.clone());
        }
    }
    out
}

/// The posts of these creators that can be told complete: all of them but
/// those of which not every file can be named (`unsure`, or a file without a
/// content).
fn whole_posts(creators: &[(CreatorInfo, Vec<Post>)], unsure: &HashSet<String>) -> Vec<WholePost> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for post in creators.iter().flat_map(|(_, posts)| posts) {
        let key = format!("{}:{}:{}", post.service, post.creator_id, post.id);
        let hashes: Option<HashSet<String>> = post
            .files
            .iter()
            .map(|f| f.hash.as_ref().map(|h| h.to_ascii_lowercase()))
            .collect();
        let Some(hashes) = hashes.filter(|h| !h.is_empty()) else {
            continue;
        };
        if !unsure.contains(&key) && seen.insert(key.clone()) {
            out.push(WholePost {
                key,
                title: post.title.clone(),
                hashes: hashes.into_iter().collect(),
            });
        }
    }
    out
}

/// A recognised file, and the post it is remembered for.
#[derive(Debug, Clone, PartialEq)]
pub struct Recognised {
    pub file: LocalFile,
    pub hash: String,
    /// `service:creator:post`.
    pub post: String,
    /// When it was saved, as `Scanned::saved`.
    pub saved: i64,
    /// The plan moves it, so a run of moves records it at its new place.
    pub moves: bool,
}

/// The recognised files, those in their places first: of two copies of a
/// content that is the one remembered.
fn recognised(files: &[Scanned], plan: &Plan, target_root: &Path) -> Vec<Recognised> {
    let moved: HashMap<String, &str> = plan
        .moves
        .iter()
        .filter(|m| !m.hop && !m.companion)
        .filter_map(|m| {
            let from = m.origin.as_ref().unwrap_or(&m.from);
            m.post.as_deref().map(|post| (fold_path(from), post))
        })
        .collect();
    let mut out: Vec<(u8, Recognised)> = files
        .iter()
        .filter_map(|s| {
            let hash = s.hash.as_ref()?;
            let first = s.targets.first()?;
            let here = fold_path(&s.file.path);
            let folder = s.file.path.parent().map(fold_path);
            let place = |t: &Target| target_root.join(rel_string(&t.path));
            let (rank, post) = match moved.get(&here) {
                Some(post) => (2, post.to_string()),
                None => {
                    let at = s.targets.iter().find(|t| fold_path(&place(t)) == here);
                    // (A numbered one is in its post's folder all the same.)
                    let near = || {
                        let same = |t: &&Target| place(t).parent().map(fold_path) == folder;
                        s.targets.iter().find(same)
                    };
                    let rank = u8::from(at.is_none());
                    (rank, at.or_else(near).unwrap_or(first).post.clone())
                }
            };
            let found = Recognised {
                file: s.file.clone(),
                hash: hash.clone(),
                post,
                saved: s.saved,
                moves: rank == 2,
            };
            Some((rank, found))
        })
        .collect();
    // The same content in its place outside of what was read is the one to
    // remember: what lies here is only another copy of it.
    let standing = plan.standing.iter().map(|(path, hash, post)| {
        // (One that is gone by now is not as it was read, and left out.)
        let now = std::fs::metadata(path);
        let (size, modified) = now.map_or((0, 0), |m| (m.len(), modified_ms(&m)));
        let file = LocalFile {
            path: path.clone(),
            size,
            modified,
        };
        let found = Recognised {
            saved: file.modified,
            file,
            hash: hash.clone(),
            post: post.clone(),
            moves: false,
        };
        (0, found)
    });
    out.splice(0..0, standing);
    out.sort_by_key(|(rank, _)| *rank);
    out.into_iter().map(|(_, found)| found).collect()
}

/// What the library takes of recognised files: those still as they were read,
/// whose names can be written down.
fn to_record<'a>(files: impl Iterator<Item = &'a Recognised>) -> Vec<(KnownFile, i64)> {
    files
        .filter(|r| unchanged(&r.file.path, r.file.size, r.file.modified))
        .filter_map(|r| {
            let file = KnownFile {
                hash: r.hash.clone(),
                post: r.post.clone(),
                path: r.file.path.to_str()?.to_string(),
            };
            Some((file, r.saved))
        })
        .collect()
}

/// A file read for a scan: its content and where that content belongs.
#[derive(Debug, Clone, PartialEq)]
pub struct Scanned {
    pub file: LocalFile,
    /// None when it could not be read.
    pub hash: Option<String>,
    /// Empty when no post has it.
    pub targets: Vec<Target>,
    /// When it was saved (epoch ms): the app's record, else its last change.
    pub saved: i64,
}

/// One file to move.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Move {
    pub from: PathBuf,
    pub to: PathBuf,
    pub hash: Option<String>,
    /// `service:creator:post`, when the file is a post's.
    pub post: Option<String>,
    pub title: String,
    pub creator: String,
    /// Not recognised itself: it sits in a post's folder and goes with it
    /// (texts, notes, files the site no longer has).
    pub companion: bool,
    /// Its name was taken there: it gets a number.
    pub numbered: bool,
    /// Size and last change when read, so a file changed since is left.
    pub size: u64,
    pub modified: i64,
    /// When it was saved, as the app records it (the day in its name).
    pub saved: i64,
    /// Files trading places: the first step, out of the way to a name of
    /// its own (not shown, the next step is).
    pub hop: bool,
    /// For the step after a hop: where the file was at first.
    pub origin: Option<PathBuf>,
}

/// What a run would do.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Plan {
    /// In the order they can be done in.
    pub moves: Vec<Move>,
    /// Already where they belong.
    pub in_place: u32,
    /// Copies of files that already have their place (left where they are).
    pub duplicates: u32,
    /// Files in their places that were not read (they lie outside of the
    /// folder) but are the same as one that was: with content and post.
    pub standing: Vec<(PathBuf, String, String)>,
    /// Files no post of these creators has.
    pub unknown: Vec<PathBuf>,
    /// Posts all of whose files are in their places afterwards, with their
    /// titles.
    pub complete: Vec<(String, String)>,
}

impl Plan {
    /// The moves as the user sees them: one per file.
    pub fn shown(&self) -> impl Iterator<Item = &Move> {
        self.moves.iter().filter(|m| !m.hop)
    }
}

fn rel_string(path: &str) -> PathBuf {
    path.split('/').filter(|p| !p.is_empty()).collect()
}

/// A post's text or notes, by its kind (what the site or a downloader
/// saves beside the files).
fn is_note(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "txt" | "html" | "htm" | "md" | "json" | "nfo" | "url" | "rtf"
    )
}

/// Whether a folder's name is that of a post: it holds the post's number
/// (on its own, not inside a longer one) or its title.
fn named_for(dir: &Path, post: &str, title: &str) -> bool {
    let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let id = post.rsplit(':').next().unwrap_or_default().to_lowercase();
    let has_id = !id.is_empty()
        && name.match_indices(&id).any(|(at, _)| {
            let before = name[..at].chars().next_back();
            let after = name[at + id.len()..].chars().next();
            !before.is_some_and(|c| c.is_alphanumeric())
                && !after.is_some_and(|c| c.is_alphanumeric())
        });
    let title = title.trim().to_lowercase();
    has_id || (title.chars().count() >= 3 && name.contains(&title))
}

/// The number `path` has as a numbered form of `wanted` (`name (2).png`
/// of `name.png`), if it is one.
fn number_of(wanted: &Path, path: &Path) -> Option<u32> {
    if fold_path(wanted.parent()?) != fold_path(path.parent()?) {
        return None;
    }
    let name = path.file_name()?.to_string_lossy().into_owned();
    let stem = wanted.file_stem()?.to_string_lossy().into_owned();
    let (head, rest) = name.split_at_checked(stem.len())?;
    if fold_path(Path::new(head)) != fold_path(Path::new(&stem)) {
        return None;
    }
    let (digits, _) = rest.strip_prefix(" (")?.split_once(')')?;
    let k: u32 = digits.parse().ok().filter(|k| *k > 0)?;
    (fold_path(&numbered(wanted, k)) == fold_path(path)).then_some(k)
}

/// A free name: the first of `path`, `path (1)`, ... not taken.
fn free_name(path: &Path, taken: impl Fn(&Path) -> bool) -> (PathBuf, bool) {
    (0..10_000)
        .map(|n| numbered(path, n))
        .find(|p| !taken(p))
        .map_or((path.to_path_buf(), false), |p| {
            let numbered = p != path;
            (p, numbered)
        })
}

/// Works out the moves. Targets are relative to `target_root`; `post_files`
/// says which contents each post has; `same` says whether a file already
/// at a path has some content (read only for files outside the scan).
pub fn plan(
    source_root: &Path,
    target_root: &Path,
    files: &[Scanned],
    post_files: &HashMap<String, HashSet<String>>,
    same: &dyn Fn(&Path, &str) -> bool,
) -> Plan {
    let mut plan = Plan::default();
    let place_of = |t: &Target| target_root.join(rel_string(&t.path));
    let on_disk = |p: &Path| std::fs::symlink_metadata(p).is_ok();
    let scanned: HashSet<String> = files.iter().map(|s| fold_path(&s.file.path)).collect();
    // Places a copy of their content holds: hash -> places.
    let mut placed: HashMap<&str, HashSet<String>> = HashMap::new();
    // Contents of posts that are in their post's place: (hash, post).
    let mut filled: HashSet<(&str, &str)> = HashSet::new();
    // Folders holding a post's file in its place: other files there are
    // that post's own (its text, notes), not files to report.
    let mut post_dirs: HashSet<String> = HashSet::new();
    let dir_of = |p: &Path| fold_path(p.parent().unwrap_or(p));

    // Files already in place keep their place first, so a copy elsewhere
    // does not take it.
    let mut settled = vec![false; files.len()];
    for (i, s) in files.iter().enumerate() {
        let Some(hash) = &s.hash else { continue };
        let here = fold_path(&s.file.path);
        if let Some(t) = s.targets.iter().find(|t| fold_path(&place_of(t)) == here) {
            settled[i] = true;
            plan.in_place += 1;
            post_dirs.insert(dir_of(&s.file.path));
            placed.entry(hash).or_default().insert(here);
            filled.insert((hash, &t.post));
        }
    }
    // So is a file numbered by an earlier run because its name was taken,
    // while the names before its own still are, by files that stay.
    let mobile: HashSet<String> = files
        .iter()
        .enumerate()
        .filter(|(i, s)| !settled[*i] && s.hash.is_some() && !s.targets.is_empty())
        .map(|(_, s)| fold_path(&s.file.path))
        .collect();
    for (i, s) in files.iter().enumerate() {
        if settled[i] {
            continue;
        }
        let Some(hash) = &s.hash else { continue };
        for t in &s.targets {
            let wanted = place_of(t);
            let key = fold_path(&wanted);
            if placed.get(hash.as_str()).is_some_and(|d| d.contains(&key)) {
                continue;
            }
            // (Or with the id of its post, as downloads name it.)
            let named = || {
                let mut post = t.post.split(':');
                let (service, id) = (post.next()?, post.nth(1)?);
                let name = wanted.file_name()?.to_string_lossy();
                let here = fold_path(&s.file.path);
                crate::jobs::plan::other_names(&name, service, id)
                    .iter()
                    .any(|n| fold_path(&wanted.with_file_name(n)) == here)
                    .then_some(1)
            };
            let Some(k) = number_of(&wanted, &s.file.path).or_else(named) else {
                continue;
            };
            let held = (0..k).all(|j| {
                let name = numbered(&wanted, j);
                on_disk(&name) && !mobile.contains(&fold_path(&name))
            });
            if held {
                settled[i] = true;
                plan.in_place += 1;
                post_dirs.insert(dir_of(&s.file.path));
                placed.entry(hash).or_default().insert(key);
                filled.insert((hash, &t.post));
                break;
            }
        }
    }

    // Where each other file belongs: the first place of its content no
    // copy holds (another content there makes it numbered). A place outside
    // the scan holding the same content counts as held.
    struct Pending<'a> {
        i: usize,
        hash: &'a str,
        target: &'a Target,
        wanted: PathBuf,
    }
    let mut pending: Vec<Pending> = Vec::new();
    for (i, s) in files.iter().enumerate() {
        if settled[i] || s.targets.is_empty() {
            continue;
        }
        let Some(hash) = &s.hash else { continue };
        let mut chosen = None;
        for t in &s.targets {
            let place = place_of(t);
            let key = fold_path(&place);
            if placed.get(hash.as_str()).is_some_and(|d| d.contains(&key)) {
                filled.insert((hash, &t.post));
                continue;
            }
            if !scanned.contains(&key) && on_disk(&place) && same(&place, hash) {
                let there = (place, hash.clone(), t.post.clone());
                plan.standing.push(there);
                placed.entry(hash).or_default().insert(key);
                filled.insert((hash, &t.post));
                continue;
            }
            chosen = Some((t, place, key));
            break;
        }
        settled[i] = true;
        let Some((target, wanted, key)) = chosen else {
            plan.duplicates += 1;
            continue;
        };
        placed.entry(hash).or_default().insert(key);
        filled.insert((hash, &target.post));
        pending.push(Pending {
            i,
            hash,
            target,
            wanted,
        });
    }

    // Files about to leave free their names. A numbered file whose earlier
    // names are held by files that stay is in place after all.
    let mut leaving: HashSet<String> = pending
        .iter()
        .map(|p| fold_path(&files[p.i].file.path))
        .collect();
    loop {
        let before = pending.len();
        pending.retain(|p| {
            let own = fold_path(&files[p.i].file.path);
            let earlier_taken = |k: u32| {
                (0..k).all(|j| {
                    let name = numbered(&p.wanted, j);
                    let key = fold_path(&name);
                    on_disk(&name) && !leaving.contains(&key)
                })
            };
            match number_of(&p.wanted, &files[p.i].file.path) {
                Some(k) if earlier_taken(k) => {
                    plan.in_place += 1;
                    post_dirs.insert(dir_of(&files[p.i].file.path));
                    leaving.remove(&own);
                    false
                }
                _ => true,
            }
        });
        if pending.len() == before {
            break;
        }
    }

    // Files nobody recognises go along with their folder when it is a
    // post's: everything recognised in it goes to one post's folder, none
    // of it stays, and they are not more than those files (a folder of
    // other things with one post's picture in it stays as it is).
    #[derive(Default)]
    struct Folder {
        to: Option<(PathBuf, String, String)>,
        /// The post its files go to (`service:creator:post`).
        post: String,
        mixed: bool,
        moved: usize,
        stays: bool,
        unknown: usize,
        /// Unknown files that are not notes.
        others: usize,
    }
    let mut folders: HashMap<String, Folder> = HashMap::new();
    for p in &pending {
        let from = &files[p.i].file.path;
        let from_dir = from.parent().unwrap_or(source_root);
        let to_dir = p.wanted.parent().unwrap_or(target_root);
        let f = folders.entry(fold_path(from_dir)).or_default();
        f.moved += 1;
        match &f.to {
            None => {
                f.to = Some((
                    to_dir.to_path_buf(),
                    p.target.title.clone(),
                    p.target.creator.clone(),
                ));
                f.post = p.target.post.clone();
            }
            Some((d, _, _)) if fold_path(d) != fold_path(to_dir) => f.mixed = true,
            Some(_) => {}
        }
    }
    for s in files {
        let dir = fold_path(s.file.path.parent().unwrap_or(source_root));
        if s.targets.is_empty() {
            let f = folders.entry(dir).or_default();
            f.unknown += 1;
            f.others += usize::from(!is_note(&s.file.path));
        } else if !leaving.contains(&fold_path(&s.file.path)) {
            folders.entry(dir).or_default().stays = true;
        }
    }
    struct Companion<'a> {
        s: &'a Scanned,
        wanted: PathBuf,
        title: String,
        creator: String,
    }
    let mut companions: Vec<Companion> = Vec::new();
    let root_key = fold_path(source_root);
    for s in files {
        if !s.targets.is_empty() {
            continue;
        }
        let dir = s.file.path.parent().unwrap_or(source_root);
        let key = fold_path(dir);
        // Only a folder named for the post, or one with nothing but notes
        // besides: someone's own folder with one saved picture in it keeps
        // their photos and notes.
        let dest = folders
            .get(&key)
            .filter(|f| key != root_key && !f.mixed && !f.stays && f.unknown <= f.moved.max(3))
            .filter(|f| {
                f.others == 0
                    || f.to
                        .as_ref()
                        .is_some_and(|(_, title, _)| named_for(dir, &f.post, title))
            })
            .and_then(|f| f.to.clone());
        let Some((to_dir, title, creator)) = dest else {
            if !post_dirs.contains(&key) {
                plan.unknown.push(s.file.path.clone());
            }
            continue;
        };
        if fold_path(&to_dir) == key {
            // Its folder is the post's already: it stays.
            continue;
        }
        leaving.insert(fold_path(&s.file.path));
        companions.push(Companion {
            s,
            wanted: to_dir.join(s.file.path.file_name().unwrap_or_default()),
            title,
            creator,
        });
    }

    // Names, now that every file leaving is known. A file whose free name
    // is its own stays where it is.
    let mut given: HashSet<String> = HashSet::new();
    let mut moves: Vec<Move> = Vec::new();
    let name = |wanted: &Path, leaving: &HashSet<String>, given: &mut HashSet<String>| {
        let (to, numbered) = free_name(wanted, |c| {
            let key = fold_path(c);
            given.contains(&key) || (on_disk(c) && !leaving.contains(&key))
        });
        given.insert(fold_path(&to));
        (to, numbered)
    };
    for p in &pending {
        let s = &files[p.i];
        let (to, numbered) = name(&p.wanted, &leaving, &mut given);
        let own = fold_path(&s.file.path);
        if fold_path(&to) == own {
            leaving.remove(&own);
            plan.in_place += 1;
            continue;
        }
        moves.push(Move {
            from: s.file.path.clone(),
            to,
            hash: Some(p.hash.to_string()),
            post: Some(p.target.post.clone()),
            title: p.target.title.clone(),
            creator: p.target.creator.clone(),
            companion: false,
            numbered,
            size: s.file.size,
            modified: s.file.modified,
            saved: s.saved,
            hop: false,
            origin: None,
        });
    }
    // A companion's new folder is not its own: it always moves.
    for c in &companions {
        let (to, numbered) = name(&c.wanted, &leaving, &mut given);
        moves.push(Move {
            from: c.s.file.path.clone(),
            to,
            hash: c.s.hash.clone(),
            post: None,
            title: c.title.clone(),
            creator: c.creator.clone(),
            companion: true,
            numbered,
            size: c.s.file.size,
            modified: c.s.file.modified,
            saved: c.s.saved,
            hop: false,
            origin: None,
        });
    }

    plan.moves = order(moves, &given);

    let titles: HashMap<&str, &str> = files
        .iter()
        .flat_map(|s| &s.targets)
        .map(|t| (t.post.as_str(), t.title.as_str()))
        .collect();
    let mut complete: Vec<(String, String)> = Vec::new();
    for (post, hashes) in post_files {
        let Some(title) = titles.get(post.as_str()) else {
            continue;
        };
        if hashes
            .iter()
            .all(|h| filled.contains(&(h.as_str(), post.as_str())))
        {
            complete.push((post.clone(), title.to_string()));
        }
    }
    complete.sort();
    plan.complete = complete;
    plan
}

/// Puts the moves in an order they can be done in: a file moves only after
/// the one in its new place has left. Files trading places go through a
/// name of their own first.
fn order(moves: Vec<Move>, given: &HashSet<String>) -> Vec<Move> {
    let from: HashMap<String, usize> = moves
        .iter()
        .enumerate()
        .map(|(i, m)| (fold_path(&m.from), i))
        .collect();
    // The move whose file is in the new place of each move.
    let after: Vec<Option<usize>> = moves
        .iter()
        .enumerate()
        .map(|(i, m)| from.get(&fold_path(&m.to)).copied().filter(|&j| j != i))
        .collect();
    let mut state = vec![0u8; moves.len()];
    let mut hopped: Vec<Option<PathBuf>> = vec![None; moves.len()];
    let mut out = Vec::with_capacity(moves.len());
    let mut taken: HashSet<String> = given.clone();
    for start in 0..moves.len() {
        // Walks the chain without recursion: a stack of moves waiting for
        // the one in their place.
        let mut stack = vec![start];
        while let Some(&i) = stack.last() {
            if state[i] == 2 {
                stack.pop();
                continue;
            }
            state[i] = 1;
            match after[i] {
                Some(j) if state[j] == 0 => {
                    stack.push(j);
                    continue;
                }
                Some(j) if state[j] == 1 => {
                    // A circle: the file waited for steps aside first.
                    let m = &moves[j];
                    let aside = (0..10_000)
                        .map(|n| {
                            let mut name = numbered(&m.from, n).into_os_string();
                            name.push(".organize-swap");
                            PathBuf::from(name)
                        })
                        .find(|p| {
                            !taken.contains(&fold_path(p)) && std::fs::symlink_metadata(p).is_err()
                        })
                        .unwrap_or_else(|| m.from.with_extension("organize-swap"));
                    taken.insert(fold_path(&aside));
                    out.push(Move {
                        to: aside.clone(),
                        hop: true,
                        numbered: false,
                        post: None,
                        ..m.clone()
                    });
                    hopped[j] = Some(aside);
                }
                _ => {}
            }
            let m = &moves[i];
            out.push(match hopped[i].take() {
                Some(aside) => Move {
                    from: aside,
                    origin: Some(m.from.clone()),
                    ..m.clone()
                },
                None => m.clone(),
            });
            state[i] = 2;
            stack.pop();
        }
    }
    out
}

// ------------------------------------------------------------ moving files

/// Moves one file without ever replacing another: renamed where it can be,
/// else copied, checked and then deleted (to another drive).
pub fn move_file(from: &Path, to: &Path) -> std::io::Result<()> {
    move_file_by(from, to, &rename_new)
}

/// `move_file` with the rename given, so the copy can be tried on one drive.
fn move_file_by(
    from: &Path,
    to: &Path,
    rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let taken = || {
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "a file already has this name",
        )
    };
    if std::fs::symlink_metadata(to).is_ok() {
        return Err(taken());
    }
    if !std::fs::symlink_metadata(from)?.is_file() {
        return Err(std::io::Error::other("not a file"));
    }
    // (An empty path has no parent; making "" does nothing.)
    std::fs::create_dir_all(to.parent().unwrap_or(Path::new("")))?;
    match rename(from, to) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(taken()),
        // Another drive, or a file in use: copied below.
        Err(_) => {}
    }
    // The copy goes to a name nobody else has, then takes its place only if
    // that is still free.
    let part = (0..1000).map(|n| part_of(&numbered(to, n))).find_map(|p| {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
            .ok()
            .map(|f| (p, f))
    });
    let Some((part, mut out)) = part else {
        return Err(std::io::Error::other("no name free for the copy"));
    };
    let copied = (|| {
        let mut input = std::fs::File::open(from)?;
        let expected = input.metadata()?.len();
        seam!("organize-copy", from.display());
        let n = std::io::copy(&mut input, &mut out)?;
        out.sync_all()?;
        drop(out);
        if n != expected {
            return Err(std::io::Error::other("the copy is incomplete"));
        }
        let _ = input
            .metadata()
            .and_then(|meta| meta.modified())
            .and_then(|modified| {
                std::fs::File::options()
                    .write(true)
                    .open(&part)
                    .and_then(|f| f.set_modified(modified))
            });
        // Who may read and run it goes along (on Windows the read-only mark
        // stays behind, or the copy could not be taken back).
        #[cfg(unix)]
        let _ = input
            .metadata()
            .and_then(|meta| std::fs::set_permissions(&part, meta.permissions()));
        rename(&part, to)?;
        settle(to);
        Ok(())
    })();
    if let Err(e) = copied {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    drop_original(from, to)
}

/// Has the new name written to the disk before the original goes, or a power
/// cut could take both.
fn settle(to: &Path) {
    #[cfg(windows)]
    let named = std::fs::File::options().write(true).open(to);
    #[cfg(not(windows))]
    let named = std::fs::File::open(to.parent().unwrap_or(to));
    let _ = named.and_then(|f| f.sync_all());
}

/// Deletes the original of a file that is at `to` now. When it cannot go (in
/// use, read-only) the copy goes instead, so the file is never in two
/// places; but never when the original did go after all (a network drive can
/// lose the answer).
fn drop_original(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(from) {
        Err(e) if std::fs::symlink_metadata(from).is_ok() => {
            let _ = std::fs::remove_file(to);
            Err(e)
        }
        _ => Ok(()),
    }
}

/// A path as Windows takes it: long ones need the \\?\ form, which takes
/// only full paths.
#[cfg(windows)]
fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let full = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let s: Vec<u16> = full.as_os_str().encode_wide().collect();
    let slash = u16::from(b'\\');
    let verbatim = [slash, slash, u16::from(b'?'), slash];
    let mut out: Vec<u16> = Vec::with_capacity(s.len() + 9);
    if s.len() >= 248 && !s.starts_with(&verbatim) {
        if s.starts_with(&[slash, slash]) {
            // \\server\share\... becomes \\?\UNC\server\share\...
            out.extend(r"\\?\UNC".encode_utf16());
            out.extend_from_slice(&s[1..]);
        } else {
            out.extend(r"\\?\".encode_utf16());
            out.extend_from_slice(&s);
        }
    } else {
        out = s;
    }
    out.push(0);
    out
}

/// Renames `from` to `to` only if `to` is free, at once: a file that turns
/// up there meanwhile is never replaced. Windows renames that way itself.
#[cfg(windows)]
pub(crate) fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let (a, b) = (wide(from), wide(to));
    // No flags: never replaces a file, never copies to another drive.
    // SAFETY: both are NUL-terminated wide strings that outlive the call.
    if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), 0) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Renames `from` to `to` only if `to` is free, at once: a file that turns
/// up there meanwhile is never replaced. A hard link fails when the name is
/// taken; drives without links (FAT, exFAT) fall back to checking first.
#[cfg(not(windows))]
pub(crate) fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::hard_link(from, to) {
        Ok(()) => drop_original(from, to),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        Err(_) if same_device(from, to) => {
            if std::fs::symlink_metadata(to).is_ok() {
                return Err(std::io::ErrorKind::AlreadyExists.into());
            }
            std::fs::rename(from, to)
        }
        Err(e) => Err(e),
    }
}

/// Whether two paths are on one drive, so a rename can join them.
#[cfg(not(windows))]
fn same_device(from: &Path, to: &Path) -> bool {
    let dir = to.parent().unwrap_or(to);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(from), std::fs::metadata(dir)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (from, dir);
        false
    }
}

/// Folders that are the system's own (home, desktop, documents ...): never
/// removed, even when organizing leaves them empty.
fn kept_folders() -> HashSet<String> {
    [
        dirs::home_dir(),
        dirs::desktop_dir(),
        dirs::document_dir(),
        dirs::download_dir(),
        dirs::picture_dir(),
        dirs::video_dir(),
        dirs::audio_dir(),
        dirs::public_dir(),
    ]
    .into_iter()
    .flatten()
    .map(|p| fold_path(&p))
    .collect()
}

/// Removes folders left empty, from `dir` up to (not including) the roots.
fn prune(dir: &Path, roots: &[&Path]) {
    let stops: Vec<String> = roots.iter().map(|r| fold_path(r)).collect();
    let kept = kept_folders();
    let mut current = Some(dir.to_path_buf());
    while let Some(d) = current {
        let key = fold_path(&d);
        let inside = stops.iter().any(|s| key.starts_with(&format!("{s}/")));
        if stops.contains(&key) || !inside || kept.contains(&key) {
            break;
        }
        // Only an empty folder can be removed; anything else stops here.
        if std::fs::remove_dir(&d).is_err() {
            break;
        }
        current = d.parent().map(Path::to_path_buf);
    }
}

/// One line of a run's log.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Logged {
    from: PathBuf,
    to: PathBuf,
    #[serde(default)]
    hash: Option<String>,
    #[serde(default)]
    post: Option<String>,
    /// The file's size and last change, so undo leaves a file changed since
    /// alone.
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    modified: Option<i64>,
    /// Folders the move made, which undo removes again once empty.
    #[serde(default)]
    made: Vec<PathBuf>,
    /// Puts a step aside back, when the move after it failed: undo skips
    /// both.
    #[serde(default)]
    back: bool,
    /// A step aside of files trading places (not counted).
    #[serde(default)]
    hop: bool,
    /// The app's record of the file was changed: what it was before (None:
    /// there was none).
    #[serde(default)]
    recorded: bool,
    #[serde(default)]
    was: Option<(String, String, i64)>,
}

impl Logged {
    /// The line for a move done; `was` is the app's record of the file
    /// before it.
    fn of(m: &Move, to: &Path, was: Option<(String, String, i64)>, made: Vec<PathBuf>) -> Self {
        let recorded = m.hash.is_some() && m.post.is_some();
        Logged {
            from: m.from.clone(),
            to: to.to_path_buf(),
            hash: m.hash.clone(),
            post: m.post.clone(),
            size: Some(m.size),
            modified: std::fs::metadata(to).ok().map(|meta| modified_ms(&meta)),
            made,
            back: false,
            hop: m.hop,
            recorded,
            was: if recorded { was } else { None },
        }
    }

    /// The same, when the app's record of the file is left as it is.
    fn unless(self, copy: bool) -> Self {
        Self {
            recorded: self.recorded && !copy,
            ..self
        }
    }

    /// The line of a move that was only announced, if the disk shows that it
    /// was made.
    fn happened(self) -> Option<Self> {
        let meta = std::fs::metadata(&self.to).ok()?;
        let moved = Some(meta.len()) == self.size && std::fs::symlink_metadata(&self.from).is_err();
        moved.then(|| Logged {
            modified: Some(modified_ms(&meta)),
            ..self
        })
    }

    /// Whether the file is back where it came from, as it was: an undo cut
    /// short had done this one.
    fn is_back(&self) -> bool {
        self.size
            .zip(self.modified)
            .is_some_and(|(size, modified)| unchanged(&self.from, size, modified))
    }
}

/// A log's last line: the posts the run marked downloaded.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Marked {
    marked: Vec<String>,
}

/// A log's first line: the folders of the run, where pruning stops.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Header {
    roots: Vec<PathBuf>,
}

/// Written before a move: what is about to happen. The line of the move
/// itself follows; when it does not (the app was closed in between), the
/// disk tells whether the file moved. None: that move failed.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Next {
    next: Option<Logged>,
}

/// How far an undo is, by the number of the line: written before a file goes
/// back, and once it has. An undo cut short goes on from there.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Back {
    Undo(usize),
    Undone(usize),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub moved: u32,
    /// Files that could not be moved, with the reason (the first ones
    /// once the run is over: all of them are in the app's log).
    pub failed: Vec<(String, String)>,
    /// How many could not be moved.
    pub failed_count: u32,
    /// The run moved files back (an undo).
    pub undo: bool,
    /// What the library did not know before the run.
    pub remembered: Remembered,
    /// The run only remembered files: nothing was to be moved.
    pub remember_only: bool,
    /// The moves done: from, to, size and last change.
    #[serde(skip)]
    pub moves: Vec<(String, String, u64, i64)>,
}

/// Failures a finished run's status lists.
const SHOWN_FAILURES: usize = 50;

fn logs_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("organize")
}

fn write_line(log: &mut std::fs::File, value: &impl Serialize) -> std::io::Result<()> {
    // In one go: a line whose end was not written would take the next one along.
    let mut line = serde_json::to_string(value).map_err(std::io::Error::other)?;
    line.push('\n');
    log.write_all(line.as_bytes())?;
    log.sync_data()
}

/// Whether a file is still as it was when read.
fn unchanged(path: &Path, size: u64, modified: i64) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|m| m.is_file() && m.len() == size && modified_ms(&m) == modified)
}

/// Starts the log of a run, never over another one.
fn new_log(path: &Path, roots: &[&Path]) -> std::io::Result<std::fs::File> {
    let mut log = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    let header = Header {
        roots: roots.iter().map(|r| r.to_path_buf()).collect(),
    };
    if let Err(e) = write_line(&mut log, &header) {
        drop(log);
        let _ = std::fs::remove_file(path);
        return Err(e);
    }
    Ok(log)
}

/// Carries out the moves, writing each one to a new log as it is done (so
/// a run cut short can still be undone), and records where the files of
/// posts now are; `complete` are the posts all of whose files are then in
/// place. Blocking.
pub fn apply(
    core: &Core,
    moves: &[Move],
    complete: &[(String, String)],
    roots: &[&Path],
    progress: impl Fn(u32),
) -> Result<Report, String> {
    let mover = |from: &Path, to: &Path| {
        move_file(from, to)?;
        let _ = core.store.move_copy(from, to);
        Ok(())
    };
    apply_with(core, moves, complete, roots, progress, &mover)
}

/// How one file is moved: `move_file`.
type Mover<'a> = &'a dyn Fn(&Path, &Path) -> std::io::Result<()>;

/// `apply` with the mover given.
fn apply_with(
    core: &Core,
    moves: &[Move],
    complete: &[(String, String)],
    roots: &[&Path],
    progress: impl Fn(u32),
    mover: Mover,
) -> Result<Report, String> {
    let dir = logs_dir(&core.data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let at = now_ms();
    let log_path = dir.join(format!("{at}.jsonl"));
    let mut log = new_log(&log_path, roots).map_err(|e| e.to_string())?;
    clear_parts(moves);
    let mut report = Report::default();
    let mut emptied = Vec::new();
    let mut moved_posts: HashSet<&str> = HashSet::new();
    let mut stopped = None;
    let mut written = 0usize;
    // Steps aside that failed: the file never left, and why.
    let mut not_aside: HashMap<String, String> = HashMap::new();
    for (n, m) in moves.iter().enumerate() {
        progress(n as u32);
        let shown = m.origin.as_ref().unwrap_or(&m.from);
        let name = shown.to_string_lossy().into_owned();
        if let Some(reason) = &stopped {
            if !m.hop && m.origin.is_some() {
                step_back(m, &mut log, &mut written, mover);
            }
            if !m.hop {
                report.failed.push((name, String::clone(reason)));
            }
            continue;
        }
        if let Some(reason) = not_aside.get(&fold_path(&m.from)) {
            report.failed.push((name, reason.clone()));
            continue;
        }
        let made = missing_folders(&m.to);
        let record = m.hash.as_ref().zip(m.post.as_ref());
        let was = record.and_then(|(hash, _)| core.store.file_record(hash));
        // Another post's copy of the file: the library goes on showing the one
        // it has, and `mover` tells where this one went.
        let copy = was.as_ref().is_some_and(|(post, at, _)| {
            let at = Path::new(at);
            let theirs = m.post.as_ref() != Some(post);
            theirs && fold_path(at) != fold_path(&m.from) && at.exists()
        });
        let was = was.filter(|_| !copy);
        let done = if m.from.to_str().is_none() || m.to.to_str().is_none() {
            // The undo log is text. Only this file stays; the others go on.
            Err("its name has characters that cannot be written down".to_string())
        } else if unchanged(&m.from, m.size, m.modified) {
            let next = Logged::of(m, &m.to, was.clone(), made.clone()).unless(copy);
            let _ = write_line(&mut log, &Next { next: Some(next) });
            mover(&m.from, &m.to).map_err(|e| {
                let _ = write_line(&mut log, &Next { next: None });
                e.to_string()
            })
        } else {
            Err("changed or gone since the scan".to_string())
        };
        if let Err(reason) = done {
            if m.hop {
                not_aside.insert(fold_path(&m.to), reason);
                continue;
            }
            if m.origin.is_some() && !step_back(m, &mut log, &mut written, mover) {
                // Neither logged nor back aside: the log no longer tells
                // the truth, so nothing more is moved.
                stopped = Some("the undo log could not be written".to_string());
            }
            report.failed.push((name, reason));
            continue;
        }
        let line = Logged::of(m, &m.to, was, made).unless(copy);
        // A move the log cannot hold could not be undone: it is put back and
        // the run stops.
        if let Err(e) = write_line(&mut log, &line) {
            let reason = format!("the undo log could not be written: {e}");
            if m.hop {
                // Never left under a name of the app's own.
                let _ = move_near(&m.to, &m.from, 0, mover);
            } else if mover(&m.to, &m.from).is_err() {
                // It stays in its new place, which the app should know.
                if let Some((hash, post)) = record.filter(|_| !copy) {
                    let _ = core
                        .store
                        .record_file(hash, post, &m.to.to_string_lossy(), m.saved);
                }
            }
            // Its own move, still to come, tells of the file.
            if !m.hop {
                report.failed.push((name, reason.clone()));
            }
            stopped = Some(reason);
            continue;
        }
        written += 1;
        report.moved += u32::from(!m.hop);
        report.moves.push((
            m.from.to_string_lossy().into_owned(),
            m.to.to_string_lossy().into_owned(),
            m.size,
            m.modified,
        ));
        if let Some((hash, post)) = record {
            let to = m.to.to_string_lossy();
            let _ = match copy {
                true => core.store.record_copy(hash, post, &to, m.saved),
                false => core.store.record_file(hash, post, &to, m.saved),
            };
            moved_posts.insert(post);
        }
        emptied.extend(m.from.parent().map(Path::to_path_buf));
    }
    // Posts whose files are all there now count as downloaded; undo takes
    // the mark back from those that had none.
    if report.failed.is_empty() {
        let keys: Vec<String> = complete
            .iter()
            .filter(|(post, _)| moved_posts.contains(post.as_str()))
            .map(|(post, _)| post.clone())
            .collect();
        let had = core.store.known_posts(&keys);
        let mut marked = Vec::new();
        for (post, title) in complete {
            if moved_posts.contains(post.as_str()) {
                let _ = core.store.record_post(post, title, at);
                if !had.contains(post) {
                    marked.push(post.clone());
                }
            }
        }
        report.remembered.posts = marked.len() as u32;
        if !marked.is_empty() {
            let _ = write_line(&mut log, &Marked { marked });
        }
    }
    emptied.sort();
    emptied.dedup();
    for d in emptied.iter().rev() {
        prune(d, roots);
    }
    drop(log);
    // A run with nothing to undo (no move, or only steps aside put back)
    // leaves no log, so the one before stays the one undo takes back.
    let nothing = |log: Log| log.steps().is_empty();
    if read_log(&log_path).is_ok_and(nothing) {
        let _ = std::fs::remove_file(&log_path);
    }
    Ok(report)
}

/// Where the copy of a file going to `to` is written first.
fn part_of(to: &Path) -> PathBuf {
    let mut name = to.as_os_str().to_owned();
    name.push(".organize.part");
    PathBuf::from(name)
}

/// Removes the copies of these files that a run cut short (the app closed
/// mid-copy) left. Only those: the one of a file that is not where it was
/// any more could be all there is of it.
fn clear_parts(moves: &[Move]) {
    for m in moves {
        if unchanged(&m.from, m.size, m.modified) {
            let _ = std::fs::remove_file(part_of(&m.to));
        }
    }
}

/// Moves a file to `near`, or else to its first free numbered form (from
/// the `start`th); where it went.
fn move_near(from: &Path, near: &Path, start: u32, mover: Mover) -> Option<PathBuf> {
    for n in start..start + 1000 {
        let to = numbered(near, n);
        match mover(from, &to) {
            Ok(()) => return Some(to),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
}

/// A file stepped aside whose move on failed (or was never tried) goes
/// back to its name, or next to it when that is taken (in a circle of
/// three, a file has moved in): never left under a name of the app's own.
/// The step is logged. When it could not be, a file back under its own name
/// is fine (undo sees that it is back); one next to it is put back aside,
/// where the log has it: false when that fails, too.
fn step_back(m: &Move, log: &mut std::fs::File, written: &mut usize, mover: Mover) -> bool {
    let Some(origin) = &m.origin else {
        return true;
    };
    if std::fs::symlink_metadata(&m.from).is_err() {
        return true;
    }
    let Some(landed) = move_near(&m.from, origin, 0, mover) else {
        return true;
    };
    let back = fold_path(&landed) == fold_path(origin);
    let line = Logged {
        from: m.from.clone(),
        back,
        hop: back,
        recorded: false,
        was: None,
        post: None,
        ..Logged::of(m, &landed, None, Vec::new())
    };
    if write_line(log, &line).is_ok() {
        *written += 1;
        return true;
    }
    back || mover(&landed, &m.from).is_ok()
}

/// The folders that moving a file to `to` will make, outermost first.
fn missing_folders(to: &Path) -> Vec<PathBuf> {
    let mut made: Vec<PathBuf> = to
        .ancestors()
        .skip(1)
        .take_while(|d| !d.as_os_str().is_empty() && std::fs::symlink_metadata(d).is_err())
        .map(Path::to_path_buf)
        .collect();
    made.reverse();
    made
}

/// The last run that can be undone: when, and how many files it moved.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UndoInfo {
    pub at: i64,
    pub files: u32,
}

/// The logs of all runs that were not undone, the last one first.
fn logs(data_dir: &Path) -> Vec<(PathBuf, i64)> {
    let mut all: Vec<(PathBuf, i64)> = std::fs::read_dir(logs_dir(data_dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let at = name.strip_suffix(".jsonl")?.parse::<i64>().ok()?;
            Some((e.path(), at))
        })
        .collect();
    all.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
    all
}

/// The log undo takes back: the last one with a move in it. A run cut short
/// before its first move does not hide the one before; one that cannot be
/// read now may well have moves, so it is not passed over.
fn last_log(data_dir: &Path) -> Option<(PathBuf, i64)> {
    logs(data_dir)
        .into_iter()
        .find(|(path, _)| !read_log(path).is_ok_and(|log| log.steps().is_empty()))
}

/// What a log holds; lines that cannot be read are left out.
#[derive(Default)]
struct Log {
    roots: Vec<PathBuf>,
    lines: Vec<Logged>,
    marked: Vec<String>,
    /// The last move was only announced; if it happened, it is the last
    /// line.
    announced: bool,
    /// The lines an undo cut short had carried out.
    undone: HashSet<usize>,
    /// The file that was being moved when the app was closed, and where to.
    moving: Option<(PathBuf, PathBuf)>,
}

impl Log {
    /// The lines undo carries out (a step aside put back is not, nor the
    /// put back itself), each with whether it counts as a file: a step
    /// aside counts when nothing moved the file on.
    fn steps(&self) -> Vec<(usize, bool)> {
        let lines = &self.lines;
        let mut skip = vec![false; lines.len()];
        // Steps aside not put back yet, by where they went: the latest
        // last.
        let mut aside: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, l) in lines.iter().enumerate() {
            if l.back {
                skip[i] = true;
                if let Some(j) = aside.get_mut(&fold_path(&l.from)).and_then(Vec::pop) {
                    skip[j] = true;
                }
            } else if l.hop {
                aside.entry(fold_path(&l.to)).or_default().push(i);
            }
        }
        // The last line that moved a file from each place.
        let mut last_from: HashMap<String, usize> = HashMap::new();
        for (i, l) in lines.iter().enumerate().filter(|(i, _)| !skip[*i]) {
            last_from.insert(fold_path(&l.from), i);
        }
        (0..lines.len())
            .filter(|&i| !skip[i])
            .map(|i| {
                let on = !lines[i].hop
                    || last_from
                        .get(&fold_path(&lines[i].to))
                        .is_none_or(|&k| k <= i);
                (i, on)
            })
            .collect()
    }

    fn files(&self) -> u32 {
        self.steps().iter().filter(|(_, counts)| *counts).count() as u32
    }
}

/// What a log holds. One that cannot be read now (another program has it
/// open) is an error, never an empty log: that would lose the way back.
fn read_log(path: &Path) -> std::io::Result<Log> {
    let mut log = Log::default();
    // As bytes: a line cut short by a crash must not hide the ones before.
    let text = std::fs::read(path)?;
    let mut next = None;
    let mut undoing = None;
    for line in String::from_utf8_lossy(&text).lines() {
        if let Ok(l) = serde_json::from_str::<Logged>(line) {
            log.lines.push(l);
            next = None;
        } else if let Ok(h) = serde_json::from_str::<Header>(line) {
            log.roots = h.roots;
        } else if let Ok(m) = serde_json::from_str::<Marked>(line) {
            log.marked.extend(m.marked);
        } else if let Ok(step) = serde_json::from_str::<Back>(line) {
            undoing = match step {
                Back::Undo(i) => {
                    log.undone.remove(&i);
                    Some(i)
                }
                Back::Undone(i) => {
                    log.undone.insert(i);
                    None
                }
            };
        } else if let Ok(n) = serde_json::from_str::<Next>(line) {
            next = n.next;
        }
    }
    log.announced = next.is_some();
    let back = undoing.and_then(|i: usize| log.lines.get(i));
    log.moving = match (&next, back) {
        (_, Some(l)) => Some((l.to.clone(), l.from.clone())),
        (Some(l), None) => Some((l.from.clone(), l.to.clone())),
        (None, None) => None,
    };
    log.lines.extend(next.and_then(Logged::happened));
    // Cut short in the middle of one file: the disk tells where it is.
    let there = |path: &Path| std::fs::symlink_metadata(path).is_ok();
    log.undone.extend(undoing.filter(|&i| {
        log.lines
            .get(i)
            .is_some_and(|l| there(&l.from) && !there(&l.to))
    }));
    Ok(log)
}

/// Removes the half copy that a run or an undo left when the app was closed in
/// the middle of a move to another drive: as large as a video, and nobody knows
/// it. Not when it could be all there is of the file.
pub fn clear_half(data_dir: &Path) {
    let last = logs(data_dir).into_iter().next();
    let log = last.and_then(|(path, _)| read_log(&path).ok());
    if let Some((from, to)) = log.and_then(|log| log.moving) {
        if from.is_file() {
            let _ = std::fs::remove_file(part_of(&to));
        }
    }
}

pub fn undo_info(data_dir: &Path) -> Option<UndoInfo> {
    let (path, at) = last_log(data_dir)?;
    let files = read_log(&path).ok()?.files();
    (files > 0).then_some(UndoInfo { at, files })
}

/// The logs as they are on disk (path, size, last change), to tell when what
/// is known of them is out of date.
type LogStamp = Vec<(PathBuf, Option<(u64, i64)>)>;

fn log_stamp(data_dir: &Path) -> LogStamp {
    logs(data_dir)
        .into_iter()
        .map(|(path, _)| {
            let meta = std::fs::metadata(&path).ok();
            (path, meta.map(|m| (m.len(), modified_ms(&m))))
        })
        .collect()
}

/// Whether a file cannot be looked for now, as when a USB drive is unplugged:
/// the folder of the run is not there, nor what it was in. (A folder that was
/// deleted or renamed is gone: waiting for it would keep the runs before from
/// being undone.)
fn out_of_reach(path: &Path, roots: &[PathBuf]) -> bool {
    let missing = |p: &Path| std::fs::metadata(p).is_err();
    let root = roots.iter().find(|r| path.starts_with(r));
    let top = root.map(PathBuf::as_path).or(path.ancestors().last());
    top.is_some_and(|top| {
        missing(top) && top.parent().is_none_or(|p| missing(p) || holds_drives(p))
    })
}

/// The folders in which macOS, Linux and Android show drives.
fn holds_drives(folder: &Path) -> bool {
    ["/Volumes", "/mnt", "/media", "/storage"]
        .iter()
        .any(|d| folder == Path::new(d))
        || ["/media", "/run/media"]
            .iter()
            .any(|d| folder.parent() == Some(Path::new(d)))
}

/// Moves the files of the last run back, newest first. A file changed
/// since is left as it is; files that could not go back stay in the log, so
/// undo can be tried again. Blocking.
pub fn undo(core: &Core, progress: impl Fn(u32)) -> Result<Report, String> {
    let Some((path, _)) = last_log(&core.data_dir) else {
        return Err("nothing-to-undo".into());
    };
    clear_half(&core.data_dir);
    seam!("undo-read", path.display());
    let log = read_log(&path).map_err(|e| e.to_string())?;
    let steps = log.steps();
    if steps.is_empty() {
        return Err("nothing-to-undo".into());
    }
    let Log {
        roots: logged_roots,
        lines,
        marked,
        announced,
        undone: already,
        ..
    } = log;
    if announced {
        // Settled before anything moves: a line like the others if it
        // happened, gone if not. (Later the disk would tell something else.)
        rewrite_log(&path, &logged_roots, &lines, &marked).map_err(|e| e.to_string())?;
    }
    let mut marks = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    // (On a line of its own, whatever a crash left at the end.)
    let _ = writeln!(marks);
    // The line that moved on the file each step aside put there.
    let mut from_at: HashMap<String, Vec<usize>> = HashMap::new();
    for &(i, _) in &steps {
        from_at
            .entry(fold_path(&lines[i].from))
            .or_default()
            .push(i);
    }
    let mut onward: HashMap<usize, usize> = HashMap::new();
    for &(i, _) in steps.iter().filter(|(i, _)| lines[*i].hop) {
        if let Some(at) = from_at.get(&fold_path(&lines[i].to)) {
            let next = at.get(at.partition_point(|&k| k <= i));
            onward.extend(next.map(|&k| (i, k)));
        }
    }
    let counts: HashMap<usize, bool> = steps.iter().copied().collect();
    let mut report = Report {
        undo: true,
        ..Default::default()
    };
    // Lines carried out, lines kept for another try (and whether they only
    // wait for a later one: the file is not at their `to` yet).
    let mut undone: Vec<usize> = Vec::new();
    let mut done_at = vec![false; lines.len()];
    let mut left: Vec<(usize, Logged)> = Vec::new();
    // Where the files of lines kept are, and of lines given up: earlier
    // lines that moved the same file there wait for them, or are given up
    // with them.
    let mut needed: HashSet<String> = HashSet::new();
    let mut gone: HashSet<String> = HashSet::new();
    let mut seen = 0;
    for &(i, n) in steps.iter().rev() {
        let line = &lines[i];
        progress(seen);
        seen += u32::from(n);
        if already.contains(&i) {
            report.moved += u32::from(n);
            undone.push(i);
            done_at[i] = true;
            continue;
        }
        let to = fold_path(&line.to);
        if needed.contains(&to) {
            needed.insert(fold_path(&line.from));
            left.push((i, line.clone()));
            continue;
        }
        if gone.contains(&to) {
            gone.insert(fold_path(&line.from));
            continue;
        }
        let changed = std::fs::metadata(&line.to).map_or(true, |m| {
            !m.is_file()
                || line.size.is_some_and(|size| m.len() != size)
                || line.modified.is_some_and(|at| modified_ms(&m) != at)
        });
        if changed && out_of_reach(&line.to, &logged_roots) {
            // Kept, to be undone when its drive is back.
            report.failed.push((
                line.to.to_string_lossy().into_owned(),
                "its drive or folder is not there now".to_string(),
            ));
            needed.insert(fold_path(&line.from));
            left.push((i, line.clone()));
            continue;
        }
        let done = if changed && line.is_back() {
            Ok(())
        } else if changed {
            Err("changed or gone since".to_string())
        } else {
            let _ = write_line(&mut marks, &Back::Undo(i));
            move_file(&line.to, &line.from)
                .map(|()| {
                    let _ = core.store.move_copy(&line.to, &line.from);
                    let _ = write_line(&mut marks, &Back::Undone(i));
                })
                .map_err(|e| e.to_string())
        };
        let reason = match done {
            Ok(()) => {
                report.moved += u32::from(n);
                undone.push(i);
                done_at[i] = true;
                continue;
            }
            Err(reason) => reason,
        };
        report
            .failed
            .push((line.to.to_string_lossy().into_owned(), reason));
        // A file back from where it was moved on, that cannot go further,
        // goes on again rather than stay under a name of the app's own.
        let mut forward = false;
        let taken_back = |done_at: &mut Vec<bool>, report: &mut Report| {
            if let Some(&k) = onward.get(&i) {
                report.moved -= u32::from(std::mem::take(&mut done_at[k]) && counts[&k]);
            }
        };
        if let Some(&k) = onward.get(&i) {
            // (Not undone any more, which the log must say first.)
            let mut on = || {
                let _ = write_line(&mut marks, &Back::Undo(k));
                move_file(&line.to, &lines[k].to)
                    .map(|()| {
                        let _ = core.store.move_copy(&line.to, &lines[k].to);
                    })
                    .is_ok()
            };
            if done_at[k] && on() {
                taken_back(&mut done_at, &mut report);
                left.push((k, lines[k].clone()));
                forward = true;
            }
        }
        if !forward && line.hop && std::fs::symlink_metadata(&line.to).is_ok() {
            // Neither back nor on: it goes next to its own name, and undo
            // takes it there later.
            if let Some(landed) = move_near(&line.to, &line.from, 1, &move_file) {
                let _ = core.store.move_copy(&line.to, &landed);
                taken_back(&mut done_at, &mut report);
                let rescued = Logged {
                    to: landed.clone(),
                    hop: false,
                    back: false,
                    post: None,
                    recorded: false,
                    was: None,
                    made: Vec::new(),
                    modified: std::fs::metadata(&landed).ok().map(|m| modified_ms(&m)),
                    ..line.clone()
                };
                needed.insert(fold_path(&line.from));
                left.push((i, rescued));
                continue;
            }
        }
        if forward || (!changed && std::fs::symlink_metadata(&line.to).is_ok()) {
            // Still there: it can be tried again.
            needed.insert(fold_path(&line.from));
            left.push((i, line.clone()));
        } else {
            gone.insert(fold_path(&line.from));
        }
    }
    drop(marks);
    let mut made: Vec<PathBuf> = Vec::new();
    let mut back_posts: HashSet<&str> = HashSet::new();
    // Newest first, so a file's oldest record is the one it ends with.
    for &i in undone.iter().filter(|&&i| done_at[i]) {
        let line = &lines[i];
        if let (Some(size), Some(modified)) = (line.size, line.modified) {
            report.moves.push((
                line.to.to_string_lossy().into_owned(),
                line.from.to_string_lossy().into_owned(),
                size,
                modified,
            ));
        }
        // The app's record of the file goes back to what it was.
        if let (true, Some(hash)) = (line.recorded, &line.hash) {
            let _ = match &line.was {
                Some((post, path, at)) => core.store.record_file(hash, post, path, *at),
                None => core.store.forget_files(std::slice::from_ref(hash), &[]),
            };
        }
        if let Some(post) = &line.post {
            back_posts.insert(post);
        }
        made.extend(line.made.iter().cloned());
    }
    // The posts this run marked downloaded are not any more, once a file
    // of theirs went back.
    let (unmarked, still): (Vec<String>, Vec<String>) = marked
        .into_iter()
        .partition(|post| back_posts.contains(post.as_str()));
    let _ = core.store.unmark_posts(&unmarked);
    // The folders the run made go again, once empty; innermost first.
    made.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    made.dedup();
    let kept = kept_folders();
    for d in made.iter().filter(|d| !kept.contains(&fold_path(d))) {
        let _ = std::fs::remove_dir(d);
    }
    left.sort_by_key(|(i, _)| *i);
    left.dedup_by_key(|(i, _)| *i);
    let left: Vec<Logged> = left.into_iter().map(|(_, l)| l).collect();
    let result = if left.is_empty() {
        let mut done = path.as_os_str().to_owned();
        done.push(".undone");
        std::fs::rename(&path, PathBuf::from(done))
    } else {
        rewrite_log(&path, &logged_roots, &left, &still)
    };
    result.map_err(|e| e.to_string())?;
    Ok(report)
}

/// Replaces a log with these lines, safely: written aside, then swapped in.
fn rewrite_log(
    path: &Path,
    roots: &[PathBuf],
    lines: &[Logged],
    marked: &[String],
) -> std::io::Result<()> {
    let mut aside = path.as_os_str().to_owned();
    aside.push(".new");
    let aside = PathBuf::from(aside);
    let mut file = std::fs::File::create(&aside)?;
    write_line(
        &mut file,
        &Header {
            roots: roots.to_vec(),
        },
    )?;
    for l in lines {
        write_line(&mut file, l)?;
    }
    if !marked.is_empty() {
        write_line(
            &mut file,
            &Marked {
                marked: marked.to_vec(),
            },
        )?;
    }
    drop(file);
    std::fs::rename(&aside, path)
}

// --------------------------------------------------------------- the runs

/// A creator to look at.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatorRef {
    pub service: String,
    pub id: String,
    #[serde(default)]
    pub name: String,
}

/// A creator found in the folder.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Candidate {
    pub service: String,
    pub id: String,
    pub name: String,
    /// Files that point to this creator.
    pub files: u32,
    /// Recorded by the app (true) or read from folder names.
    pub recorded: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    pub source: String,
    pub target: String,
    pub files: u32,
    pub creators: Vec<Candidate>,
    /// Folder names that look like a creator's but match none.
    pub unmatched: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    #[default]
    Idle,
    Posts,
    Hashing,
    Ready,
    Applying,
    Remembering,
    Undoing,
    Done,
    Failed,
    Cancelled,
}

impl Phase {
    fn busy(self) -> bool {
        matches!(
            self,
            Phase::Posts | Phase::Hashing | Phase::Applying | Phase::Remembering | Phase::Undoing
        )
    }
}

/// A creator looked at in a scan.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Looked {
    pub service: String,
    pub id: String,
    pub name: String,
    pub posts: u32,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub phase: Phase,
    pub done: u32,
    pub total: u32,
    /// What is being worked on (a creator's name, a file's).
    pub current: String,
    pub error: Option<String>,
    pub report: Option<Report>,
    pub undo: Option<UndoInfo>,
}

/// One planned move as the window shows it: paths relative to the folders.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveView {
    pub from: String,
    pub to: String,
    pub title: String,
    pub creator: String,
    pub companion: bool,
    pub numbered: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub source: String,
    pub target: String,
    pub files: u32,
    pub moves: Vec<MoveView>,
    pub in_place: u32,
    pub duplicates: u32,
    pub unknown: u32,
    /// Some of the files not recognised, relative to the folder.
    pub unknown_examples: Vec<String>,
    /// Files whose content a post of these creators has.
    pub recognised: u32,
    /// What only remembering them would add: files the library does not know
    /// where they are, and posts that would count as downloaded.
    pub new_files: u32,
    pub new_posts: u32,
    pub creators: Vec<Looked>,
}

struct Ready {
    source: PathBuf,
    target: PathBuf,
    /// The names the plan was made with.
    options: JobOptions,
    plan: Plan,
    preview: Preview,
    recognised: Vec<Recognised>,
    posts: Vec<WholePost>,
}

#[derive(Default)]
pub struct Organizer {
    status: Mutex<Status>,
    /// What undo would take back, for the log as it was then: the status
    /// is asked for often, and a big run's log takes a while to read.
    undo_known: Mutex<Option<(LogStamp, UndoInfo)>>,
    ready: Mutex<Option<Ready>>,
    cancel: Mutex<CancellationToken>,
    /// Hashes of files already read this run of the app, by path, size and
    /// time, so a second scan is quick.
    hashes: Mutex<HashMap<String, String>>,
}

fn shown(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The folder to organize: the one asked for, else the download folder.
fn source_of(settings: &Settings, source: Option<&str>) -> Result<PathBuf, String> {
    let path = PathBuf::from(
        source
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&settings.download_dir),
    );
    if !path.is_absolute() || !path.is_dir() {
        return Err("folder-missing".into());
    }
    Ok(path)
}

impl Organizer {
    pub fn status(&self, data_dir: &Path) -> Status {
        let mut status = self.status.lock().clone();
        if !status.phase.busy() {
            status.undo = self.undo_summary(data_dir);
        }
        status
    }

    fn undo_summary(&self, data_dir: &Path) -> Option<UndoInfo> {
        let stamp = log_stamp(data_dir);
        let mut known = self.undo_known.lock();
        if let Some((at, info)) = known.as_ref() {
            if *at == stamp {
                return Some(info.clone());
            }
        }
        // Only what was found is kept: a log that cannot be read now is
        // looked at again.
        let info = undo_info(data_dir)?;
        *known = Some((stamp, info.clone()));
        Some(info)
    }

    pub fn preview(&self) -> Option<Preview> {
        self.ready.lock().as_ref().map(|r| r.preview.clone())
    }

    /// Stops the run going on; with none, drops the plan and starts over.
    pub fn cancel(&self) {
        let mut status = self.status.lock();
        if status.phase.busy() {
            self.cancel.lock().cancel();
            return;
        }
        *status = Status::default();
        drop(status);
        *self.ready.lock() = None;
    }

    /// Claims the organizer for a run, or says it is busy.
    /// Whether files are being moved (organized or put back).
    pub fn moving(&self) -> bool {
        matches!(self.status.lock().phase, Phase::Applying | Phase::Undoing)
    }

    #[cfg(test)]
    pub fn set_moving(&self, on: bool) {
        self.status.lock().phase = if on { Phase::Applying } else { Phase::Idle };
    }

    /// Stops new downloads for a run that moves files, when none is going
    /// on; returns the hold there was, to put back after. Every run that moves
    /// files starts here, and none does on Android, whose shared storage is
    /// only looked at.
    fn hold_downloads(core: &Core, android: bool) -> Result<Option<Hold>, String> {
        if android {
            return Err("desktop-only".into());
        }
        // (Nothing is moved away from under an archive being unpacked.)
        if core.organizer.status.lock().phase.busy() || core.unpacking() {
            return Err("busy".into());
        }
        // Another run's hold is not one to go back to.
        let previous = core.engine.hold().filter(|h| *h != Hold::Organizing);
        // Held first, then checked: a download starting in between is seen.
        core.engine.set_hold(Some(Hold::Organizing));
        if core.engine.busy_count() > 0 {
            Self::release_downloads(core, previous);
            return Err("downloads-running".into());
        }
        Ok(previous)
    }

    /// Puts back the hold there was, unless files are being moved (by a
    /// run started meanwhile).
    fn release_downloads(core: &Core, previous: Option<Hold>) {
        if !core.organizer.moving() && core.engine.hold() == Some(Hold::Organizing) {
            core.engine.set_hold(previous);
        }
    }

    fn begin(&self, phase: Phase) -> Result<CancellationToken, String> {
        let mut status = self.status.lock();
        if status.phase.busy() {
            return Err("busy".into());
        }
        *status = Status {
            phase,
            ..Default::default()
        };
        let token = CancellationToken::new();
        *self.cancel.lock() = token.clone();
        Ok(token)
    }

    /// A file's hash, from the cache when the file has not changed since;
    /// `reading` is called before a file is read.
    fn hash_cached(
        &self,
        file: &LocalFile,
        cancel: &CancellationToken,
        reading: impl FnOnce(),
    ) -> Option<String> {
        let key = format!(
            "{}|{}|{}",
            file.path.to_string_lossy(),
            file.size,
            file.modified
        );
        if let Some(h) = self.hashes.lock().get(&key) {
            return Some(h.clone());
        }
        reading();
        let h = hash_file(&file.path, cancel)?;
        self.hashes.lock().insert(key, h.clone());
        Some(h)
    }

    /// Moved files keep their content: their hashes stay known by the new
    /// path, so the next scan need not read them again.
    fn remember_moved(&self, report: &Report) {
        let mut hashes = self.hashes.lock();
        for (from, to, size, modified) in &report.moves {
            let old = format!("{from}|{size}|{modified}");
            if let Some(h) = hashes.remove(&old) {
                hashes.insert(format!("{to}|{size}|{modified}"), h);
            }
        }
    }

    fn set(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.status.lock());
    }

    /// The creators the files in a folder point to. Reads the folder and,
    /// for names alone, the sites' creator lists.
    pub async fn find(core: &Arc<Core>, source: Option<String>) -> Result<Found, String> {
        let settings = core.settings();
        let root = source_of(&settings, source.as_deref())?;
        let cancel = core.cancel.child_token();
        let known: HashMap<String, String> = core
            .store
            .list_known_files()
            .into_iter()
            .map(|k| (fold_path(Path::new(&k.path)), k.post))
            .collect();
        let (files, found) = {
            let root = root.clone();
            let data_dir = core.data_dir.clone();
            let cancel = cancel.clone();
            tokio::task::spawn_blocking(move || {
                seam!("organize-find", root.display());
                let files = list_files(&root, &data_dir, &cancel);
                let found = clues(&root, &files, &known);
                (files.len() as u32, found)
            })
            .await
            .map_err(|e| e.to_string())?
        };
        // Names the app already knows, from its history, watchlist and
        // favorites: no site needed for those.
        let mut names: HashMap<(String, String), String> = HashMap::new();
        for h in core.store.list_history() {
            for c in h.named().cloned() {
                names.entry((c.service, c.id)).or_insert(c.name);
            }
        }
        for w in core.store.list_watch() {
            names.entry((w.service, w.creator_id)).or_insert(w.name);
        }
        for f in core.store.list_favorites() {
            if let Some(name) = f.creator_name {
                names.entry((f.service, f.creator_id)).or_insert(name);
            }
        }
        let fold = |s: &str| s.trim().to_lowercase();
        let local_named = |name: &str, service: &str| {
            names
                .iter()
                .find(|((s, _), n)| split_service(s).1 == service && fold(n) == fold(name))
                .map(|((s, id), n)| (s.clone(), id.clone(), n.clone()))
        };
        let local_id = |id: &str, name: Option<&str>| {
            names
                .iter()
                .find(|((_, i), n)| i == id && name.is_none_or(|w| fold(n) == fold(w)))
                .map(|((s, id), n)| (s.clone(), id.clone(), n.clone()))
        };
        let mut loaded: HashSet<Site> = HashSet::new();
        let mut creators: Vec<Candidate> = Vec::new();
        let mut unmatched = Vec::new();
        let mut add =
            |service: String, id: String, name: String, files: u32, recorded: bool| match creators
                .iter_mut()
                .find(|c| c.service == service && c.id == id)
            {
                Some(c) => {
                    c.files += files;
                    c.recorded |= recorded;
                }
                None => creators.push(Candidate {
                    service,
                    id,
                    name,
                    files,
                    recorded,
                }),
            };
        for (clue, n) in found {
            // The creator, or the folder name that matched none.
            let resolved = match &clue {
                Clue::Known { service, id } => Ok((
                    service.clone(),
                    id.clone(),
                    names
                        .get(&(service.clone(), id.clone()))
                        .cloned()
                        .unwrap_or_else(|| id.clone()),
                )),
                Clue::Path { service, id } => {
                    // The app's own records say which site it is on.
                    let local = names
                        .iter()
                        .find(|((s, i), _)| i == id && split_service(s).1 == service)
                        .map(|((s, _), n)| (s.clone(), n.clone()));
                    let (service, name) = local.unwrap_or_else(|| (service.clone(), id.clone()));
                    Ok((service, id.clone(), name))
                }
                Clue::Named {
                    name,
                    service,
                    site,
                } => match local_named(name, service) {
                    Some(hit) => Ok(hit),
                    None => {
                        let sites: Vec<Site> = match site {
                            Some(s) => vec![*s],
                            None => Site::ALL.to_vec(),
                        };
                        let mut hit = None;
                        for s in sites {
                            Self::load(core, s, &mut loaded, &cancel).await;
                            let hits = core.directory(s).named(name, Some(service));
                            if hits.len() == 1 {
                                hit = hits.into_iter().next();
                                break;
                            }
                        }
                        hit.map(|h| (h.service, h.id, h.name))
                            .ok_or_else(|| format!("{name} ({service})"))
                    }
                },
                Clue::Numbered { id, name } => match local_id(id, Some(name)) {
                    Some(hit) => Ok(hit),
                    None => {
                        let mut hit = None;
                        for s in Site::ALL {
                            Self::load(core, s, &mut loaded, &cancel).await;
                            let hits: Vec<_> = core
                                .directory(s)
                                .with_id(id)
                                .into_iter()
                                .filter(|h| fold(&h.name) == fold(name))
                                .collect();
                            if hits.len() == 1 {
                                hit = hits.into_iter().next();
                                break;
                            }
                        }
                        hit.map(|h| (h.service, h.id, h.name))
                            .ok_or_else(|| format!("{id}_{name}"))
                    }
                },
            };
            match resolved {
                Ok((service, id, name)) => {
                    add(service, id, name, n, matches!(clue, Clue::Known { .. }))
                }
                Err(label) => {
                    if !unmatched.contains(&label) {
                        unmatched.push(label);
                    }
                }
            }
        }
        creators.sort_by(|a, b| b.files.cmp(&a.files).then(a.name.cmp(&b.name)));
        Ok(Found {
            source: root.to_string_lossy().into_owned(),
            target: settings.download_dir.clone(),
            files,
            creators,
            unmatched,
        })
    }

    /// Loads a site's creator list once per search (a day old at most).
    async fn load(
        core: &Arc<Core>,
        site: Site,
        loaded: &mut HashSet<Site>,
        cancel: &CancellationToken,
    ) {
        if loaded.insert(site) {
            let _ = core
                .directory(site)
                .ensure(&core.client, now_ms(), false, cancel)
                .await;
        }
    }

    /// Fetches the creators' posts, reads every file in the folder and
    /// works out the plan. Checks and claims the organizer at once; the
    /// returned work runs until done, and the status says how far it is.
    pub fn start_scan(
        core: &Arc<Core>,
        source: Option<String>,
        creators: Vec<CreatorRef>,
    ) -> Result<impl std::future::Future<Output = ()> + Send + 'static, String> {
        let settings = core.settings();
        let root = source_of(&settings, source.as_deref())?;
        let target = PathBuf::from(&settings.download_dir);
        let cancel = core.organizer.begin(Phase::Posts)?;
        *core.organizer.ready.lock() = None;
        let core = Arc::clone(core);
        Ok(async move {
            let result =
                Self::scan_inner(&core, &settings, &root, &target, creators, &cancel).await;
            Self::scanned(&core, result, &cancel);
        })
    }

    fn scanned(core: &Core, result: Result<Ready, String>, cancel: &CancellationToken) {
        let me = &core.organizer;
        match result {
            Ok(ready) => {
                let moves = ready.plan.moves.len() as u32;
                *me.ready.lock() = Some(ready);
                me.set(|s| {
                    s.phase = Phase::Ready;
                    s.done = moves;
                    s.total = moves;
                    s.current.clear();
                });
            }
            Err(e) => me.set(|s| {
                s.phase = if cancel.is_cancelled() {
                    Phase::Cancelled
                } else {
                    Phase::Failed
                };
                s.error = Some(e);
            }),
        }
    }

    async fn scan_inner(
        core: &Arc<Core>,
        settings: &Settings,
        root: &Path,
        target: &Path,
        creators: Vec<CreatorRef>,
        cancel: &CancellationToken,
    ) -> Result<Ready, String> {
        let me = &core.organizer;
        let mut wanted: Vec<CreatorRef> = Vec::new();
        for c in creators {
            if usable_id(&c.id)
                && !wanted
                    .iter()
                    .any(|w| w.service == c.service && w.id == c.id)
            {
                wanted.push(c);
            }
        }
        if wanted.is_empty() {
            return Err("no-creators".into());
        }
        me.set(|s| s.total = wanted.len() as u32);
        let mut lists: Vec<(CreatorInfo, Vec<Post>)> = Vec::new();
        let mut looked: Vec<Looked> = Vec::new();
        // Posts whose files may not all be known from what the site said.
        let mut unsure: HashSet<String> = HashSet::new();
        for (n, c) in wanted.iter().enumerate() {
            let label = if c.name.is_empty() {
                c.id.clone()
            } else {
                c.name.clone()
            };
            me.set(|s| {
                s.done = n as u32;
                s.current = label.clone();
            });
            let fetched: Result<(String, Vec<Post>), ApiError> = async {
                // Without its name the creator's folder cannot be named.
                let name = core
                    .client
                    .get_creator(&c.service, &c.id, cancel)
                    .await?
                    .name;
                let posts = core
                    .client
                    .get_all_creator_posts(
                        &c.service,
                        &c.id,
                        None,
                        None,
                        cancel,
                        |_, _| {},
                        |_| false,
                    )
                    .await?;
                // Listings leave some files out: those posts are read in full,
                // or their files would be numbered differently.
                let mut full = Vec::with_capacity(posts.len());
                for post in posts {
                    if post.incomplete || post.content_html.contains("<img") {
                        match core
                            .client
                            .get_post(&post.service, &post.creator_id, &post.id, cancel)
                            .await
                        {
                            Ok(p) => full.push(p),
                            Err(ApiError::Cancelled) => return Err(ApiError::Cancelled),
                            Err(_) => {
                                let of = (&post.service, &post.creator_id, &post.id);
                                unsure.insert(format!("{}:{}:{}", of.0, of.1, of.2));
                                full.push(post)
                            }
                        }
                    } else {
                        full.push(post);
                    }
                }
                Ok((name, full))
            }
            .await;
            match fetched {
                Ok((name, posts)) => {
                    looked.push(Looked {
                        service: c.service.clone(),
                        id: c.id.clone(),
                        name: name.clone(),
                        posts: posts.len() as u32,
                        error: None,
                    });
                    lists.push((
                        CreatorInfo {
                            service: c.service.clone(),
                            id: c.id.clone(),
                            name,
                        },
                        posts,
                    ));
                }
                Err(ApiError::Cancelled) => return Err("cancelled".into()),
                Err(e) => looked.push(Looked {
                    service: c.service.clone(),
                    id: c.id.clone(),
                    name: label,
                    posts: 0,
                    error: Some(e.to_string()),
                }),
            }
        }
        if lists.is_empty() {
            return Err(looked
                .iter()
                .find_map(|l| l.error.clone())
                .unwrap_or("no-posts".into()));
        }
        // When each recorded file was saved, for names holding that day.
        let saved: HashMap<String, i64> = core
            .store
            .list_known_files_with_time()
            .into_iter()
            .map(|(k, at)| (fold_path(Path::new(&k.path)), at))
            .collect();

        // Every file's content, then the plan.
        me.set(|s| {
            s.phase = Phase::Hashing;
            s.done = 0;
            s.total = 0;
            s.current.clear();
        });
        let posts = whole_posts(&lists, &unsure);
        let worked = {
            let root = root.to_path_buf();
            let target = target.to_path_buf();
            let options = naming_options(settings);
            let own_copies = settings.complete_folders;
            let cancel = cancel.clone();
            let core = Arc::clone(core);
            tokio::task::spawn_blocking(move || {
                seam!("organize-plan", root.display());
                let me = &core.organizer;
                let now = now_ms();
                let today = targets(&lists, &options, now);
                let dated = Dated::new(&lists, &options, &today, now);
                let files = list_files(&root, &core.data_dir, &cancel);
                me.set(|s| s.total = files.len() as u32);
                let mut scanned = Vec::with_capacity(files.len());
                for (n, file) in files.into_iter().enumerate() {
                    if cancel.is_cancelled() {
                        return None;
                    }
                    let hash = me.hash_cached(&file, &cancel, || {
                        me.set(|s| {
                            s.done = n as u32;
                            s.current = shown(&file.path, &root);
                        });
                    });
                    let at = saved
                        .get(&fold_path(&file.path))
                        .copied()
                        .unwrap_or(file.modified);
                    let targets = match (&hash, &dated) {
                        (None, _) => Vec::new(),
                        (Some(h), None) => today.get(h).cloned().unwrap_or_default(),
                        (Some(h), Some(dated)) if today.contains_key(h) => {
                            let here = file.path.strip_prefix(&target).ok().map(|rel| {
                                rel.components()
                                    .map(|c| c.as_os_str().to_string_lossy())
                                    .collect::<Vec<_>>()
                                    .join("/")
                            });
                            dated.places(h, at, here.as_deref())
                        }
                        (Some(_), Some(_)) => Vec::new(),
                    };
                    scanned.push(Scanned {
                        file,
                        hash,
                        targets,
                        saved: at,
                    });
                }
                if cancel.is_cancelled() {
                    return None;
                }
                // A place held under another day is that post's place of
                // the content for every copy, so a copy is not moved to a
                // second day's folder.
                if let Some(dated) = &dated {
                    let rel = |p: &Path| -> Option<String> {
                        let rel = p.strip_prefix(&target).ok()?;
                        Some(
                            rel.components()
                                .map(|c| c.as_os_str().to_string_lossy())
                                .collect::<Vec<_>>()
                                .join("/"),
                        )
                    };
                    // Only where a post has the content once (twice, the
                    // places differ by more than the day).
                    let once = |targets: &[Target], post: &str| {
                        targets.iter().filter(|t| t.post == post).count() == 1
                    };
                    let mut held: HashMap<(String, String), String> = HashMap::new();
                    for s in &scanned {
                        let (Some(hash), Some(here)) = (&s.hash, rel(&s.file.path)) else {
                            continue;
                        };
                        for t in s.targets.iter().filter(|t| t.path == here) {
                            if once(&s.targets, &t.post) {
                                held.entry((hash.clone(), t.post.clone()))
                                    .or_insert_with(|| here.clone());
                            }
                        }
                    }
                    // Also where the app knows a copy is, outside the scan.
                    let hashes: HashSet<&String> = scanned
                        .iter()
                        .filter(|s| !s.targets.is_empty())
                        .filter_map(|s| s.hash.as_ref())
                        .collect();
                    for hash in hashes {
                        let Some((_, path, at)) = core.store.file_record(hash) else {
                            continue;
                        };
                        let path = PathBuf::from(path);
                        let Some(here) = rel(&path) else { continue };
                        if !path.is_file() {
                            continue;
                        }
                        let targets = dated.places(hash, at, Some(&here));
                        for t in targets.iter().filter(|t| t.path == here) {
                            if once(&targets, &t.post) {
                                held.entry((hash.clone(), t.post.clone()))
                                    .or_insert_with(|| here.clone());
                            }
                        }
                    }
                    for s in &mut scanned {
                        let Some(hash) = &s.hash else { continue };
                        let single: Vec<bool> = s
                            .targets
                            .iter()
                            .map(|t| once(&s.targets, &t.post))
                            .collect();
                        for (t, single) in s.targets.iter_mut().zip(single) {
                            if let (true, Some(path)) =
                                (single, held.get(&(hash.clone(), t.post.clone())))
                            {
                                t.path = path.clone();
                            }
                        }
                    }
                }
                let same = |path: &Path, hash: &str| {
                    let Ok(meta) = std::fs::metadata(path) else {
                        return false;
                    };
                    let file = LocalFile {
                        path: path.to_path_buf(),
                        size: meta.len(),
                        modified: modified_ms(&meta),
                    };
                    me.hash_cached(&file, &cancel, || {}).as_deref() == Some(hash)
                };
                let mut plan = plan(&root, &target, &scanned, &post_files(&today), &same);
                // (Never downloaded where a file of the post cannot be told.)
                let sure: HashSet<&str> = posts.iter().map(|p| p.key.as_str()).collect();
                plan.complete
                    .retain(|(post, _)| sure.contains(post.as_str()));
                let found = recognised(&scanned, &plan, &target);
                let new =
                    core.store
                        .remember(&to_record(found.iter()), &posts, own_copies, now, false);
                Some((scanned.len() as u32, plan, found, posts, new))
            })
            .await
            .map_err(|e| e.to_string())?
        };
        let Some((files, plan, recognised, posts, new)) = worked else {
            return Err("cancelled".into());
        };
        let new = new?;
        let preview = Preview {
            source: root.to_string_lossy().into_owned(),
            target: target.to_string_lossy().into_owned(),
            files,
            moves: plan
                .shown()
                .map(|m| MoveView {
                    from: shown(m.origin.as_ref().unwrap_or(&m.from), root),
                    to: shown(&m.to, target),
                    title: m.title.clone(),
                    creator: m.creator.clone(),
                    companion: m.companion,
                    numbered: m.numbered,
                })
                .collect(),
            in_place: plan.in_place,
            duplicates: plan.duplicates,
            unknown: plan.unknown.len() as u32,
            unknown_examples: plan
                .unknown
                .iter()
                .take(200)
                .map(|p| shown(p, root))
                .collect(),
            recognised: (recognised.len() - plan.standing.len()) as u32,
            new_files: new.files,
            new_posts: new.posts,
            creators: looked,
        };
        core.log.info(format!(
            "Organize: {} files to move, {} in place, {} not recognised",
            plan.moves.len(),
            plan.in_place,
            plan.unknown.len()
        ));
        Ok(Ready {
            source: root.to_path_buf(),
            target: target.to_path_buf(),
            options: naming_options(settings),
            plan,
            preview,
            recognised,
            posts,
        })
    }

    /// Carries out the plan the last scan made.
    pub fn start_apply(
        core: &Arc<Core>,
    ) -> Result<impl std::future::Future<Output = ()> + Send + 'static, String> {
        let me = &core.organizer;
        let previous = Self::hold_downloads(core, cfg!(target_os = "android"))?;
        let release = |e: &str| {
            Self::release_downloads(core, previous.clone());
            Err(e.to_string())
        };
        seam!("organize-held", core.data_dir.display());
        let ready = {
            let mut status = me.status.lock();
            if status.phase.busy() {
                drop(status);
                return release("busy");
            }
            let mut slot = me.ready.lock();
            // A plan made with other folders or names is no good any more.
            let settings = core.settings();
            if slot.as_ref().is_some_and(|r| {
                r.target != Path::new(&settings.download_dir)
                    || naming_options(&settings) != r.options
            }) {
                *slot = None;
                *status = Status::default();
                drop((slot, status));
                return release("stale-plan");
            }
            let Some(ready) = slot.take() else {
                drop((slot, status));
                return release("no-plan");
            };
            *status = Status {
                phase: Phase::Applying,
                total: ready.plan.moves.len() as u32,
                ..Default::default()
            };
            *me.cancel.lock() = CancellationToken::new();
            ready
        };
        let core = Arc::clone(core);
        Ok(async move {
            let worker = Arc::clone(&core);
            let result = tokio::task::spawn_blocking(move || {
                seam!("organize-apply", ready.target.display());
                let roots = [ready.source.as_path(), ready.target.as_path()];
                // What stays where it is is remembered first: the moves then
                // find it there, and its records are theirs to leave alone.
                let stay = ready.recognised.iter().filter(|r| !r.moves);
                let remembered = remember_in(&worker, &to_record(stay), &ready.posts);
                let report = apply(
                    &worker,
                    &ready.plan.moves,
                    &ready.plan.complete,
                    &roots,
                    |n| worker.organizer.set(|s| s.done = n),
                );
                report.map(|mut report| {
                    let stayed = remembered.unwrap_or_default();
                    report.remembered.files = stayed.files;
                    report.remembered.posts += stayed.posts;
                    report
                })
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
            if let Ok(report) = &result {
                core.organizer.remember_moved(report);
            }
            Self::finish(&core, result, "moved", previous);
        })
    }

    /// Remembers the files the last scan recognised, where they are. Nothing
    /// is moved or changed.
    pub fn start_remember(
        core: &Arc<Core>,
    ) -> Result<impl std::future::Future<Output = ()> + Send + 'static, String> {
        let me = &core.organizer;
        let ready = {
            let mut status = me.status.lock();
            if status.phase.busy() {
                return Err("busy".into());
            }
            let Some(ready) = me.ready.lock().take() else {
                return Err("no-plan".into());
            };
            *status = Status {
                phase: Phase::Remembering,
                ..Default::default()
            };
            ready
        };
        let core = Arc::clone(core);
        Ok(async move {
            let worker = Arc::clone(&core);
            let result = tokio::task::spawn_blocking(move || {
                seam!("organize-remember", ready.source.display());
                let files = to_record(ready.recognised.iter());
                remember_in(&worker, &files, &ready.posts)
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
            match result {
                Ok(remembered) => core.organizer.set(|s| {
                    s.phase = Phase::Done;
                    s.report = Some(Report {
                        remembered,
                        remember_only: true,
                        ..Default::default()
                    });
                }),
                Err(e) => core.organizer.set(|s| {
                    s.phase = Phase::Failed;
                    s.error = Some(e);
                }),
            }
        })
    }

    /// Moves the files of the last run back.
    pub fn start_undo(
        core: &Arc<Core>,
    ) -> Result<impl std::future::Future<Output = ()> + Send + 'static, String> {
        let me = &core.organizer;
        let total = undo_info(&core.data_dir).map_or(0, |u| u.files);
        if total == 0 {
            return Err("nothing-to-undo".into());
        }
        let previous = Self::hold_downloads(core, cfg!(target_os = "android"))?;
        seam!("organize-held", core.data_dir.display());
        if let Err(e) = me.begin(Phase::Undoing) {
            Self::release_downloads(core, previous);
            return Err(e);
        }
        *me.ready.lock() = None;
        me.set(|s| s.total = total);
        let core = Arc::clone(core);
        Ok(async move {
            let worker = Arc::clone(&core);
            let result = tokio::task::spawn_blocking(move || {
                seam!("organize-undo", worker.data_dir.display());
                undo(&worker, |n| worker.organizer.set(|s| s.done = n))
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
            if let Ok(report) = &result {
                core.organizer.remember_moved(report);
            }
            Self::finish(&core, result, "moved back", previous);
        })
    }

    /// Ends a run that moved files; downloads go on under the hold there
    /// was before (the app checks it again within seconds).
    fn finish(core: &Core, result: Result<Report, String>, what: &str, previous: Option<Hold>) {
        match result {
            Ok(mut report) => {
                core.log.info(format!(
                    "Organize: {} files {what}, {} could not be",
                    report.moved,
                    report.failed.len()
                ));
                if !report.failed.is_empty() {
                    let list: Vec<String> = report
                        .failed
                        .iter()
                        .map(|(path, reason)| format!("{path}: {reason}"))
                        .collect();
                    core.log.warn(
                        format!("Organize: files that could not be {what}"),
                        Some(list.join("\n")),
                    );
                }
                // The status is asked for often: it keeps what is shown.
                report.failed_count = report.failed.len() as u32;
                report.failed.truncate(SHOWN_FAILURES);
                report.moves = Vec::new();
                core.organizer.set(|s| {
                    s.phase = Phase::Done;
                    s.done = s.total;
                    s.current.clear();
                    s.report = Some(report);
                });
            }
            Err(e) => core.organizer.set(|s| {
                s.phase = Phase::Failed;
                s.error = Some(e);
            }),
        }
        Self::release_downloads(core, previous);
    }
}

/// Notes files and the posts they complete, and logs what was news.
fn remember_in(
    core: &Core,
    files: &[(KnownFile, i64)],
    posts: &[WholePost],
) -> Result<Remembered, String> {
    let own_copies = core.settings().complete_folders;
    let done = core
        .store
        .remember(files, posts, own_copies, now_ms(), true);
    match &done {
        Ok(done) => core.log.info(format!(
            "Organize: remembered {} files and {} posts",
            done.files, done.posts
        )),
        Err(e) => core
            .log
            .warn(format!("Organize: not remembered: {e}"), None),
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::records::{Favorite, WatchEntry};
    use serde_json::json;
    use std::time::Duration;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn file(path: &Path) -> LocalFile {
        LocalFile {
            path: path.to_path_buf(),
            size: 1,
            modified: 0,
        }
    }

    #[test]
    fn folder_names_point_to_creators() {
        let root = Path::new("/d/Downloads");
        let clue = |rel: &str| folder_clue(root, &root.join(rel));
        assert_eq!(
            clue("Kemono/Aster Vale (fanbox)/2026-01-01 Hi [12]/01_a.png"),
            Some(Clue::Named {
                name: "Aster Vale".into(),
                service: "fanbox".into(),
                site: Some(Site::Kemono),
            })
        );
        assert_eq!(
            clue("4821_Aster Vale/993_Forest/1_a.png"),
            Some(Clue::Numbered {
                id: "4821".into(),
                name: "Aster Vale".into()
            })
        );
        assert_eq!(
            clue("patreon/4821/a.png"),
            Some(Clue::Path {
                service: "patreon".into(),
                id: "4821".into()
            })
        );
        assert_eq!(clue("loose.png"), None);
        assert_eq!(clue("misc/stuff/a.png"), None);
    }

    #[test]
    fn the_folder_picked_can_be_a_creators_own() {
        let root = Path::new("/d/Pawchive/Aster Vale (patreon)");
        assert_eq!(
            folder_clue(root, &root.join("post [1]/a.png")),
            Some(Clue::Named {
                name: "Aster Vale".into(),
                service: "patreon".into(),
                site: Some(Site::Pawchive),
            })
        );
    }

    #[test]
    fn recorded_files_beat_folder_names_and_are_counted() {
        let root = Path::new("/d");
        let a = root.join("4821_Aster/1.png");
        let b = root.join("4821_Aster/2.png");
        let known = HashMap::from([(fold_path(&a), "patreon:4821:9".to_string())]);
        let found = clues(root, &[file(&a), file(&b)], &known);
        assert_eq!(
            found,
            vec![
                (
                    Clue::Known {
                        service: "patreon".into(),
                        id: "4821".into()
                    },
                    1
                ),
                (
                    Clue::Numbered {
                        id: "4821".into(),
                        name: "Aster".into()
                    },
                    1
                )
            ]
        );
    }

    fn target(path: &str, post: &str) -> Target {
        Target {
            path: path.into(),
            post: format!("patreon:7:{post}"),
            title: format!("Post {post}"),
            creator: "Aster".into(),
        }
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// Plans these files (path, hash) with these places of contents; `same`
    /// says which paths outside the scan hold which content.
    fn plan_of(
        src: &Path,
        dst: &Path,
        files: &[(&Path, &str)],
        targets: &HashMap<String, Vec<Target>>,
        same: &[(&Path, &str)],
    ) -> Plan {
        let scanned: Vec<Scanned> = files
            .iter()
            .map(|(p, h)| {
                let meta = std::fs::metadata(p).unwrap();
                Scanned {
                    file: LocalFile {
                        path: p.to_path_buf(),
                        size: meta.len(),
                        modified: modified_ms(&meta),
                    },
                    hash: Some(h.to_string()),
                    targets: targets.get(*h).cloned().unwrap_or_default(),
                    saved: modified_ms(&meta),
                }
            })
            .collect();
        let same = |p: &Path, h: &str| {
            same.iter()
                .any(|(q, g)| fold_path(q) == fold_path(p) && *g == h)
        };
        plan(src, dst, &scanned, &post_files(targets), &same)
    }

    /// Carries the moves out the way apply does.
    fn carry_out(plan: &Plan) {
        for m in &plan.moves {
            assert!(unchanged(&m.from, m.size, m.modified), "{m:?}");
            move_file(&m.from, &m.to).unwrap_or_else(|e| panic!("{m:?}: {e}"));
        }
    }

    #[test]
    fn plans_moves_keeps_places_numbers_clashes_and_takes_companions_along() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("old");
        let dst = dir.path().join("new");
        let a = src.join("4821_Aster/1_Forest/a.png");
        let a_text = src.join("4821_Aster/1_Forest/description.txt");
        let b = src.join("4821_Aster/2_Sea/b.png");
        let b_copy = src.join("copies/b.png");
        let c = dst.join("Aster/Post 3/c.png");
        let stray = src.join("notes.txt");
        for p in [&a, &a_text, &b, &b_copy, &c, &stray] {
            write(p, b"x");
        }
        // Something else already holds b's place.
        write(&dst.join("Aster/Post 2/01_b.png"), b"other");
        let targets = HashMap::from([
            ("ha".to_string(), vec![target("Aster/Post 1/01_a.png", "1")]),
            ("hb".to_string(), vec![target("Aster/Post 2/01_b.png", "2")]),
            ("hc".to_string(), vec![target("Aster/Post 3/c.png", "3")]),
        ]);
        let files: Vec<(&Path, &str)> = vec![
            (&a, "ha"),
            (&a_text, "ht"),
            (&b, "hb"),
            (&b_copy, "hb"),
            (&c, "hc"),
            (&stray, "hs"),
        ];
        let p = plan_of(&src, &dst, &files, &targets, &[]);
        assert_eq!(p.in_place, 1, "{p:#?}");
        assert_eq!(p.duplicates, 1);
        assert_eq!(p.unknown, vec![stray.clone()]);
        let to = |from: &Path| p.moves.iter().find(|m| m.from == from).unwrap();
        assert_eq!(to(&a).to, dst.join("Aster/Post 1/01_a.png"));
        assert!(!to(&a).numbered && !to(&a).companion);
        assert_eq!(to(&b).to, dst.join("Aster/Post 2/01_b (1).png"));
        assert!(to(&b).numbered);
        assert_eq!(to(&a_text).to, dst.join("Aster/Post 1/description.txt"));
        assert!(to(&a_text).companion);
        assert_eq!(p.moves.len(), 3);
        // Post 2 has its file (numbered), post 3 too; post 1 as well.
        let complete: Vec<&str> = p.complete.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(complete, ["patreon:7:1", "patreon:7:2", "patreon:7:3"]);
    }

    #[test]
    fn two_copies_of_a_file_in_two_posts_fill_both_places() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("s");
        let one = src.join("x/a.png");
        let two = src.join("y/a.png");
        write(&one, b"x");
        write(&two, b"x");
        let targets = HashMap::from([(
            "h".to_string(),
            vec![target("A/1/a.png", "1"), target("A/2/a.png", "2")],
        )]);
        let p = plan_of(&src, &src, &[(&one, "h"), (&two, "h")], &targets, &[]);
        let places: HashSet<PathBuf> = p.moves.iter().map(|m| m.to.clone()).collect();
        assert_eq!(
            places,
            HashSet::from([src.join("A/1/a.png"), src.join("A/2/a.png")])
        );
    }

    #[test]
    fn a_file_of_the_post_next_to_renamed_ones_stays_as_it_is() {
        // Only the file names changed: the post's own text stays, unnumbered.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = root.join("A/Post 1/a.png");
        let text = root.join("A/Post 1/content.txt");
        write(&a, b"a");
        write(&text, b"t");
        let targets = HashMap::from([("ha".to_string(), vec![target("A/Post 1/01_a.png", "1")])]);
        let p = plan_of(root, root, &[(&a, "ha"), (&text, "ht")], &targets, &[]);
        assert_eq!(p.moves.len(), 1, "{p:#?}");
        assert_eq!(p.moves[0].to, root.join("A/Post 1/01_a.png"));
        assert!(p.unknown.is_empty());
    }

    #[test]
    fn other_files_stay_where_a_folder_is_not_a_posts() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("s");
        let dst = dir.path().join("d");
        // A folder of other things with one post's picture in it.
        let pic = src.join("misc/pic.png");
        write(&pic, b"p");
        let mut files: Vec<(PathBuf, String)> = vec![(pic.clone(), "hp".into())];
        for n in 0..5 {
            let other = src.join(format!("misc/holiday {n}.jpg"));
            write(&other, format!("{n}").as_bytes());
            files.push((other, format!("o{n}")));
        }
        // A post's folder whose first file is in place already.
        let placed = dst.join("A/Post 1/01_a.png");
        let notes = dst.join("A/Post 1/notes.txt");
        let stray = dst.join("A/Post 1/b.png");
        write(&placed, b"a");
        write(&notes, b"n");
        write(&stray, b"b");
        files.push((placed.clone(), "ha".into()));
        files.push((notes.clone(), "hn".into()));
        files.push((stray.clone(), "hb".into()));
        let targets = HashMap::from([
            ("hp".to_string(), vec![target("A/Post 3/01_pic.png", "3")]),
            ("ha".to_string(), vec![target("A/Post 1/01_a.png", "1")]),
            ("hb".to_string(), vec![target("A/Post 2/01_b.png", "2")]),
        ]);
        let refs: Vec<(&Path, &str)> = files
            .iter()
            .map(|(p, h)| (p.as_path(), h.as_str()))
            .collect();
        let p = plan_of(dir.path(), &dst, &refs, &targets, &[]);
        let moved: Vec<&Path> = p.moves.iter().map(|m| m.from.as_path()).collect();
        assert_eq!(moved.len(), 2, "{p:#?}");
        assert!(moved.contains(&pic.as_path()) && moved.contains(&stray.as_path()));
        // The holiday photos are reported; the notes stay with their post
        // without being reported.
        assert_eq!(p.unknown.len(), 5, "{p:#?}");
        assert!(!p.unknown.contains(&notes) && !moved.contains(&notes.as_path()));
    }

    #[test]
    fn files_trading_places_go_through_a_name_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let x = root.join("A/1/01_x.png");
        let y = root.join("A/1/02_y.png");
        let z = root.join("A/1/03_z.png");
        write(&x, b"x");
        write(&y, b"y");
        write(&z, b"z");
        // The post's files came back in another order: a circle of three.
        let targets = HashMap::from([
            ("hx".to_string(), vec![target("A/1/02_y.png", "1")]),
            ("hy".to_string(), vec![target("A/1/03_z.png", "1")]),
            ("hz".to_string(), vec![target("A/1/01_x.png", "1")]),
        ]);
        let p = plan_of(
            root,
            root,
            &[(&x, "hx"), (&y, "hy"), (&z, "hz")],
            &targets,
            &[],
        );
        assert_eq!(p.shown().count(), 3, "{p:#?}");
        assert_eq!(p.moves.len(), 4);
        assert!(p.moves.iter().all(|m| !m.numbered));
        carry_out(&p);
        assert_eq!(std::fs::read(&y).unwrap(), b"x");
        assert_eq!(std::fs::read(&z).unwrap(), b"y");
        assert_eq!(std::fs::read(&x).unwrap(), b"z");
        assert_eq!(std::fs::read_dir(root.join("A/1")).unwrap().count(), 3);
    }

    #[test]
    fn a_chain_of_moves_runs_from_its_free_end() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let x = root.join("A/1/01_x.png");
        let y = root.join("A/1/02_y.png");
        write(&x, b"x");
        write(&y, b"y");
        // x goes where y is, y goes to a free name.
        let targets = HashMap::from([
            ("hx".to_string(), vec![target("A/1/02_y.png", "1")]),
            ("hy".to_string(), vec![target("A/1/03_y.png", "1")]),
        ]);
        let p = plan_of(root, root, &[(&x, "hx"), (&y, "hy")], &targets, &[]);
        assert_eq!(p.moves.len(), 2, "{p:#?}");
        assert_eq!(p.moves[0].from, y);
        carry_out(&p);
        assert_eq!(std::fs::read(&y).unwrap(), b"x");
        assert_eq!(std::fs::read(root.join("A/1/03_y.png")).unwrap(), b"y");
        assert!(!x.exists());
    }

    #[test]
    fn a_file_numbered_because_its_name_was_taken_stays() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let other = root.join("A/1/01_a.png");
        let mine = root.join("A/1/01_a (1).png");
        write(&other, b"someone else's");
        write(&mine, b"a");
        let targets = HashMap::from([("ha".to_string(), vec![target("A/1/01_a.png", "1")])]);
        let files: Vec<(&Path, &str)> = vec![(&other, "ho"), (&mine, "ha")];
        let p = plan_of(root, root, &files, &targets, &[]);
        assert!(p.moves.is_empty(), "{p:#?}");
        assert_eq!(p.in_place, 1);
        // Once the name is free, it takes it.
        std::fs::remove_file(&other).unwrap();
        let p = plan_of(root, root, &[(&mine, "ha")], &targets, &[]);
        assert_eq!(p.moves.len(), 1);
        assert_eq!(p.moves[0].to, other);
        assert!(!p.moves[0].numbered);
    }

    #[test]
    fn a_file_whose_free_name_is_its_own_stays() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // Two contents want one name; the second already has the number
        // it would get.
        let first = root.join("old/a.png");
        let second = root.join("A/1/a (1).png");
        write(&first, b"1");
        write(&second, b"2");
        let targets = HashMap::from([
            ("h1".to_string(), vec![target("A/1/a.png", "1")]),
            ("h2".to_string(), vec![target("A/1/a.png", "1")]),
        ]);
        let files: Vec<(&Path, &str)> = vec![(&first, "h1"), (&second, "h2")];
        let p = plan_of(root, root, &files, &targets, &[]);
        assert_eq!(p.moves.len(), 1, "{p:#?}");
        assert_eq!(p.moves[0].from, first);
        assert_eq!(p.moves[0].to, root.join("A/1/a.png"));
        assert_eq!(p.in_place, 1);
        carry_out(&p);
        assert_eq!(std::fs::read(&second).unwrap(), b"2");
    }

    #[test]
    fn a_numbered_file_keeps_its_place_before_a_copy_found_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let copy = root.join("old/a.png");
        let other = root.join("A/1/01_a.png");
        let mine = root.join("A/1/01_a (1).png");
        write(&copy, b"a");
        write(&other, b"someone else's");
        write(&mine, b"a");
        let targets = HashMap::from([("ha".to_string(), vec![target("A/1/01_a.png", "1")])]);
        let files: Vec<(&Path, &str)> = vec![(&copy, "ha"), (&other, "ho"), (&mine, "ha")];
        let p = plan_of(root, root, &files, &targets, &[]);
        assert!(p.moves.is_empty(), "{p:#?}");
        assert_eq!(p.in_place, 1);
        assert_eq!(p.duplicates, 1);
    }

    #[test]
    fn own_files_stay_in_a_folder_not_named_for_the_post() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let saved = root.join("Wallpapers/forest.png");
        let photo = root.join("Wallpapers/holiday.jpg");
        let note = root.join("Wallpapers/readme.txt");
        let named = root.join("4821 Forest/forest.png");
        let named_photo = root.join("4821 Forest/extra.jpg");
        for p in [&saved, &photo, &note, &named, &named_photo] {
            write(p, p.to_string_lossy().as_bytes());
        }
        let targets = HashMap::from([
            ("ha".to_string(), vec![target("A/1/a.png", "4821")]),
            ("hb".to_string(), vec![target("A/2/b.png", "77")]),
        ]);
        let mut all: Vec<Scanned> = Vec::new();
        for (p, h, t) in [
            (&saved, "hb", true),
            (&photo, "hp", false),
            (&note, "hn", false),
            (&named, "ha", true),
            (&named_photo, "hq", false),
        ] {
            let meta = std::fs::metadata(p).unwrap();
            all.push(Scanned {
                file: LocalFile {
                    path: p.to_path_buf(),
                    size: meta.len(),
                    modified: modified_ms(&meta),
                },
                hash: Some(h.into()),
                targets: if t { targets[h].clone() } else { Vec::new() },
                saved: 0,
            });
        }
        let p = plan(root, root, &all, &post_files(&targets), &|_, _| false);
        let moved: Vec<&Path> = p.moves.iter().map(|m| m.from.as_path()).collect();
        // Someone's own folder keeps their photo and note; from the post's
        // folder everything goes.
        assert!(p.unknown.contains(&photo), "{p:#?}");
        assert!(p.unknown.contains(&note), "{p:#?}");
        assert!(moved.contains(&named_photo.as_path()), "{p:#?}");
        assert_eq!(p.moves.len(), 3, "{p:#?}");
    }

    #[test]
    fn a_posts_own_notes_beside_its_files_in_place_are_not_reported() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = root.join("A/1/01_a.png");
        let text = root.join("A/1/content.txt");
        let stray = root.join("Elsewhere/notes.txt");
        for p in [&a, &text, &stray] {
            write(p, p.to_string_lossy().as_bytes());
        }
        let targets = HashMap::from([("ha".to_string(), vec![target("A/1/01_a.png", "1")])]);
        let mut all: Vec<Scanned> = Vec::new();
        for (p, h, t) in [
            (&a, "ha", true),
            (&text, "ht", false),
            (&stray, "hs", false),
        ] {
            let meta = std::fs::metadata(p).unwrap();
            all.push(Scanned {
                file: LocalFile {
                    path: p.to_path_buf(),
                    size: meta.len(),
                    modified: modified_ms(&meta),
                },
                hash: Some(h.into()),
                targets: if t { targets[h].clone() } else { Vec::new() },
                saved: 0,
            });
        }
        let p = plan(root, root, &all, &post_files(&targets), &|_, _| false);
        assert!(p.moves.is_empty(), "{p:#?}");
        assert_eq!(p.in_place, 1);
        assert_eq!(p.unknown, vec![stray.clone()], "{p:#?}");
    }

    #[test]
    fn folder_names_for_posts_are_recognised() {
        let d = |n: &str| PathBuf::from(format!("/x/{n}"));
        assert!(named_for(&d("401_Forest"), "patreon:7:401", "Sea"));
        assert!(named_for(&d("[401] Sea"), "patreon:7:401", "Sea"));
        assert!(!named_for(&d("14012 Sea"), "patreon:7:401", "Other"));
        assert!(named_for(
            &d("2024-05-01 Forest at night"),
            "patreon:7:9",
            "Forest at night"
        ));
        assert!(!named_for(&d("Wallpapers"), "patreon:7:401", "Forest"));
        // Titles too short to tell anything by.
        assert!(!named_for(&d("Wallpapers"), "patreon:7:401", "a"));
    }

    #[test]
    fn a_name_freed_by_a_companion_is_not_numbered() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // X holds k and something nobody knows; k goes to Y, and that
        // thing with it. b wants the name that thing leaves.
        let k = root.join("1 X/k.png");
        let thing = root.join("1 X/01_b.png");
        let b = root.join("Z/b.png");
        write(&k, b"k");
        write(&thing, b"thing");
        write(&b, b"b");
        let targets = HashMap::from([
            ("hk".to_string(), vec![target("Y/k.png", "1")]),
            ("hb".to_string(), vec![target("1 X/01_b.png", "2")]),
        ]);
        let scanned: Vec<(&Path, &str)> = vec![(&k, "hk"), (&b, "hb")];
        // The unknown file is scanned too, with no places.
        let meta = std::fs::metadata(&thing).unwrap();
        let mut all: Vec<Scanned> = scanned
            .iter()
            .map(|(path, h)| {
                let meta = std::fs::metadata(path).unwrap();
                Scanned {
                    file: LocalFile {
                        path: path.to_path_buf(),
                        size: meta.len(),
                        modified: modified_ms(&meta),
                    },
                    hash: Some(h.to_string()),
                    targets: targets.get(*h).cloned().unwrap_or_default(),
                    saved: 0,
                }
            })
            .collect();
        all.push(Scanned {
            file: LocalFile {
                path: thing.clone(),
                size: meta.len(),
                modified: modified_ms(&meta),
            },
            hash: Some("ht".into()),
            targets: Vec::new(),
            saved: 0,
        });
        let p = plan(root, root, &all, &post_files(&targets), &|_, _| false);
        assert_eq!(p.moves.len(), 3, "{p:#?}");
        assert!(p.moves.iter().all(|m| !m.numbered), "{p:#?}");
        carry_out(&p);
        assert_eq!(std::fs::read(root.join("1 X/01_b.png")).unwrap(), b"b");
        assert_eq!(std::fs::read(root.join("Y/01_b.png")).unwrap(), b"thing");
        assert_eq!(std::fs::read(root.join("Y/k.png")).unwrap(), b"k");
    }

    #[test]
    fn the_same_content_in_its_place_already_makes_a_copy_a_duplicate() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("old");
        let dst = dir.path().join("new");
        let a = src.join("a.png");
        let there = dst.join("A/1/01_a.png");
        write(&a, b"a");
        write(&there, b"a");
        let targets = HashMap::from([("ha".to_string(), vec![target("A/1/01_a.png", "1")])]);
        let p = plan_of(&src, &dst, &[(&a, "ha")], &targets, &[(&there, "ha")]);
        assert!(p.moves.is_empty(), "{p:#?}");
        assert_eq!(p.duplicates, 1);
        assert_eq!(p.complete.len(), 1);
        // Other content there: the file comes, numbered.
        let p = plan_of(&src, &dst, &[(&a, "ha")], &targets, &[]);
        assert_eq!(p.moves.len(), 1);
        assert!(p.moves[0].numbered);
    }

    #[test]
    fn a_post_missing_files_is_not_complete() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let a = root.join("a.png");
        write(&a, b"a");
        let targets = HashMap::from([
            ("ha".to_string(), vec![target("A/1/01_a.png", "1")]),
            ("hb".to_string(), vec![target("A/1/02_b.png", "1")]),
        ]);
        let p = plan_of(root, root, &[(&a, "ha")], &targets, &[]);
        assert_eq!(p.moves.len(), 1);
        assert!(p.complete.is_empty());
    }

    fn line(from: &str, to: &str, hop: bool, back: bool) -> Logged {
        Logged {
            from: from.into(),
            to: to.into(),
            hash: None,
            post: None,
            size: None,
            modified: None,
            made: Vec::new(),
            back,
            hop,
            recorded: false,
            was: None,
        }
    }

    #[test]
    fn undo_skips_steps_aside_put_back_and_counts_files_once() {
        let log = |lines: Vec<Logged>| Log {
            lines,
            ..Default::default()
        };
        // A swap: the step aside is not a file of its own.
        let swap = log(vec![
            line("/a", "/a.swap", true, false),
            line("/b", "/a", false, false),
            line("/a.swap", "/b", false, false),
        ]);
        assert_eq!(swap.steps(), vec![(0, false), (1, true), (2, true)]);
        assert_eq!(swap.files(), 2);
        // A step aside nothing moved on is one.
        let stranded = log(vec![line("/a", "/a.swap", true, false)]);
        assert_eq!(stranded.files(), 1);
        // Put back: nothing to undo.
        let back = log(vec![
            line("/a", "/a.swap", true, false),
            line("/a.swap", "/a", true, true),
        ]);
        assert!(back.steps().is_empty());
        assert_eq!(back.files(), 0);
        // Only the step aside it puts back is skipped.
        let two = log(vec![
            line("/a", "/a.swap", true, false),
            line("/c", "/d", false, false),
            line("/a.swap", "/a", true, true),
            line("/e", "/a.swap", true, false),
        ]);
        assert_eq!(two.steps(), vec![(1, true), (3, true)]);
    }

    #[test]
    fn a_name_with_another_day_is_recognised() {
        let a = "Aster/2001-02-03 Post/01_a.png";
        let b = "Aster/2012-11-24 Post/01_a.png";
        assert!(same_but_date("Aster/2023-12-31 Post/01_a.png", a, b));
        assert!(
            same_but_date("aster//2023-12-31 post/01_a.png", a, b)
                == cfg!(any(windows, target_os = "macos", target_os = "android"))
        );
        assert!(!same_but_date("Aster/2023-12-3x Post/01_a.png", a, b));
        assert!(!same_but_date("Aster/2023-12-31 Post/02_a.png", a, b));
        assert!(!same_but_date("Aster/2023-12-31 Post/01_a (1).png", a, b));
        // Names that do not hold the day match only themselves.
        assert!(same_but_date("A/01_a.png", "A/01_a.png", "A/01_a.png"));
        assert!(!same_but_date("A/01_b.png", "A/01_a.png", "A/01_a.png"));
    }

    #[test]
    fn numbered_names_are_recognised() {
        let w = Path::new("/d/A/01_a.png");
        assert_eq!(number_of(w, Path::new("/d/A/01_a (3).png")), Some(3));
        assert_eq!(number_of(w, Path::new("/d/A/01_a.png")), None);
        assert_eq!(number_of(w, Path::new("/d/A/01_a (x).png")), None);
        assert_eq!(number_of(w, Path::new("/d/B/01_a (1).png")), None);
        assert_eq!(number_of(w, Path::new("/d/A/01_ab (1).png")), None);
        assert_eq!(
            number_of(Path::new("/d/README"), Path::new("/d/README (2)")),
            Some(2)
        );
    }

    #[test]
    fn moves_files_with_long_paths_read_only_or_held_open() {
        let dir = tempfile::tempdir().unwrap();
        let deep = |root: &Path| {
            (0..6).fold(root.to_path_buf(), |p, n| {
                p.join(format!("{n}{}", "x".repeat(50)))
            })
        };
        let from = deep(&dir.path().join("a")).join("f.txt");
        let to = deep(&dir.path().join("b")).join("f.txt");
        assert!(to.as_os_str().len() > 300);
        write(&from, b"long");
        move_file(&from, &to).unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), b"long");
        assert!(!from.exists());

        let ro = dir.path().join("ro.txt");
        write(&ro, b"read only");
        let mut perms = std::fs::metadata(&ro).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&ro, perms).unwrap();
        let ro_to = dir.path().join("c/ro.txt");
        move_file(&ro, &ro_to).unwrap();
        assert_eq!(std::fs::read(&ro_to).unwrap(), b"read only");
        assert!(!ro.exists());
        let mut perms = std::fs::metadata(&ro_to).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&ro_to, perms).unwrap();

        // Held open by a program that lets nobody delete it: it stays, and
        // no copy is left anywhere.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = dir.path().join("held.txt");
            write(&held, b"busy");
            let handle = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1) // FILE_SHARE_READ
                .open(&held)
                .unwrap();
            let held_to = dir.path().join("d/held.txt");
            assert!(move_file(&held, &held_to).is_err());
            drop(handle);
            assert_eq!(std::fs::read(&held).unwrap(), b"busy");
            let d: Vec<_> = std::fs::read_dir(dir.path().join("d"))
                .map(|r| r.flatten().map(|e| e.file_name()).collect())
                .unwrap_or_default();
            assert!(d.is_empty(), "{d:?}");
            move_file(&held, &held_to).unwrap();
        }
    }

    /// Moves to another drive when ORGANIZE_OTHER_DRIVE names a folder on
    /// one (not run by default).
    #[test]
    #[ignore]
    fn moves_files_to_another_drive() {
        let other = PathBuf::from(std::env::var("ORGANIZE_OTHER_DRIVE").unwrap());
        let there = tempfile::tempdir_in(&other).unwrap();
        let here = tempfile::tempdir().unwrap();
        let from = here.path().join("f.txt");
        write(&from, b"far");
        let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        std::fs::File::options()
            .write(true)
            .open(&from)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        let to = there.path().join("x/f.txt");
        move_file(&from, &to).unwrap();
        assert!(!from.exists());
        assert_eq!(std::fs::read(&to).unwrap(), b"far");
        assert_eq!(std::fs::metadata(&to).unwrap().modified().unwrap(), stamp);
        // Never over a file there.
        write(&from, b"again");
        assert!(move_file(&from, &to).is_err());
        assert_eq!(std::fs::read(&to).unwrap(), b"far");
        let left: Vec<_> = std::fs::read_dir(there.path().join("x"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }

    #[test]
    fn moving_never_replaces_a_file_and_empty_folders_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let from = root.join("a/b/f.txt");
        let to = root.join("c/f.txt");
        write(&from, b"one");
        write(&to, b"two");
        let err = move_file(&from, &to).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&to).unwrap(), b"two");
        assert_eq!(std::fs::read(&from).unwrap(), b"one");
        assert!(rename_new(&from, &to).is_err());
        assert_eq!(std::fs::read(&to).unwrap(), b"two");
        let to2 = root.join("c/g.txt");
        move_file(&from, &to2).unwrap();
        assert_eq!(std::fs::read(&to2).unwrap(), b"one");
        assert!(!from.exists());
        // A folder is not a file to move.
        assert!(move_file(&root.join("c"), &root.join("e")).is_err());
        prune(&root.join("a/b"), &[root]);
        assert!(!root.join("a").exists());
        assert!(root.exists());
        // A folder with something in it stays.
        prune(&root.join("c"), &[root]);
        assert!(root.join("c/g.txt").exists());
    }

    #[test]
    fn system_files_and_the_apps_own_folder_are_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for name in ["a.png", "desktop.ini", "Thumbs.db", ".hidden", "b.png.part"] {
            write(&root.join("x").join(name), b"1");
        }
        write(&root.join("data/library.db"), b"1");
        let files = list_files(root, &root.join("data"), &CancellationToken::new());
        let names: Vec<String> = files
            .iter()
            .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["a.png"]);
    }

    /// A rename that only works for the copy, as between two drives.
    fn other_drive(from: &Path, to: &Path) -> std::io::Result<()> {
        if from.extension().is_some_and(|e| e == "part") {
            return rename_new(from, to);
        }
        Err(std::io::Error::other("another drive"))
    }

    fn file_names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    #[test]
    fn a_move_to_another_drive_copies_checks_and_then_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("a/f.txt");
        write(&from, b"far");
        let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        std::fs::File::options()
            .write(true)
            .open(&from)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        // Someone's file has the first name a copy would take: it stays.
        let to = dir.path().join("b/f.txt");
        write(&dir.path().join("b/f.txt.organize.part"), b"theirs");
        move_file_by(&from, &to, &other_drive).unwrap();
        assert!(!from.exists());
        assert_eq!(std::fs::read(&to).unwrap(), b"far");
        assert_eq!(std::fs::metadata(&to).unwrap().modified().unwrap(), stamp);
        assert_eq!(
            file_names(&dir.path().join("b")),
            ["f.txt", "f.txt.organize.part"]
        );
        assert_eq!(
            std::fs::read(dir.path().join("b/f.txt.organize.part")).unwrap(),
            b"theirs"
        );
    }

    #[test]
    fn a_copy_that_cannot_take_its_place_keeps_the_original_only() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("f.txt");
        write(&from, b"mine");
        // A file turns up in the new place while the copy is made.
        let to = dir.path().join("b/f.txt");
        let late = |a: &Path, b: &Path| -> std::io::Result<()> {
            if a.extension().is_some_and(|e| e == "part") {
                std::fs::write(b, b"newer")?;
                return rename_new(a, b);
            }
            other_drive(a, b)
        };
        assert!(move_file_by(&from, &to, &late).is_err());
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
        assert_eq!(std::fs::read(&to).unwrap(), b"newer");
        assert_eq!(file_names(&dir.path().join("b")), ["f.txt"]);
        // No name is free for the copy.
        let full = dir.path().join("c/f.txt");
        for n in 0..1000 {
            let mut name = numbered(&full, n).into_os_string();
            name.push(".organize.part");
            write(Path::new(&name), b"");
        }
        let err = move_file_by(&from, &full, &other_drive).unwrap_err();
        assert_eq!(err.to_string(), "no name free for the copy");
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
        assert!(!full.exists());
        // A file is where a folder is needed.
        assert!(move_file(&from, &to.join("g.txt")).is_err());
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
    }

    #[cfg(windows)]
    #[test]
    fn a_file_that_cannot_be_read_is_not_moved() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("f.txt");
        write(&from, b"mine");
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&from)
            .unwrap();
        assert!(move_file(&from, &dir.path().join("b/f.txt")).is_err());
        assert_eq!(hash_file(&from, &CancellationToken::new()), None);
        drop(held);
        assert!(file_names(&dir.path().join("b")).is_empty());
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
    }

    #[test]
    fn a_folder_is_read_only_so_far() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut deep = root.to_path_buf();
        for level in 1..=MAX_DEPTH + 1 {
            deep.push("d");
            write(&deep.join(format!("{level:02}.png")), b"1");
        }
        let skip = root.join("data");
        let cancel = CancellationToken::new();
        let found = list_files(root, &skip, &cancel);
        assert_eq!(found.len(), MAX_DEPTH);
        assert!(found
            .iter()
            .all(|f| !f.path.ends_with(format!("{}.png", MAX_DEPTH + 1))));
        // Past the most files, no further folder is read.
        assert_eq!(list_files_within(root, &skip, &cancel, 2).len(), 2);
        assert!(list_files(&root.join("gone"), &skip, &cancel).is_empty());
        assert_eq!(hash_file(&root.join("gone"), &cancel), None);
        cancel.cancel();
        assert!(list_files(root, &skip, &cancel).is_empty());
        assert_eq!(hash_file(&root.join("d/01.png"), &cancel), None);
    }

    #[cfg(windows)]
    #[test]
    fn hidden_and_system_files_are_left_alone() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        for (name, attributes) in [("hidden.png", 0x2), ("system.png", 0x4), ("a.png", 0x80)] {
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .attributes(attributes)
                .open(dir.path().join(name))
                .unwrap();
        }
        let files = list_files(dir.path(), Path::new("x"), &CancellationToken::new());
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(files[0].path.ends_with("a.png"));
    }

    #[test]
    fn odd_records_and_folders_still_give_the_right_clue() {
        let root = Path::new("/d");
        let a = root.join("patreon/4821/a.png");
        let b = root.join("loose.png");
        // Records that are not `service:creator:post` say nothing.
        let known = HashMap::from([
            (fold_path(&a), "patreon".to_string()),
            (fold_path(&b), String::new()),
        ]);
        assert_eq!(
            clues(
                root,
                &[file(&a), file(&b), file(Path::new("/e/x.png"))],
                &known
            ),
            vec![(
                Clue::Path {
                    service: "patreon".into(),
                    id: "4821".into()
                },
                1
            )]
        );
        // KemonoDownloader's single posts are not a creator's id.
        assert_eq!(
            folder_clue(root, &root.join("fanbox/12345_Title/a.png")),
            Some(Clue::Numbered {
                id: "12345".into(),
                name: "Title".into()
            })
        );
        assert_eq!(
            folder_clue(root, &root.join("fanbox/not an id/a.png")),
            None
        );
        assert_eq!(folder_clue(root, &root.join("fanbox/a.png")), None);
        assert_eq!(numbered_folder("_x"), None);
    }

    #[test]
    fn names_that_are_all_taken_are_not_written_over() {
        let path = Path::new("/d/a.png");
        assert_eq!(free_name(path, |_| true), (path.to_path_buf(), false));
        assert_eq!(number_of(path, Path::new("/e/a (1).png")), None);
        assert_eq!(number_of(path, Path::new("/d/b (1).png")), None);
        assert_eq!(number_of(path, Path::new("/d/a (0).png")), None);
        assert_eq!(number_of(path, Path::new("/d/a (1).jpg")), None);
        assert_eq!(number_of(path, Path::new("/d/a (1).png")), Some(1));
    }

    fn step(from: &Path, to: &Path) -> Move {
        let meta = std::fs::metadata(from).ok();
        Move {
            from: from.to_path_buf(),
            to: to.to_path_buf(),
            hash: None,
            post: None,
            title: "Post".into(),
            creator: "Aster".into(),
            companion: false,
            numbered: false,
            size: meta.as_ref().map_or(1, std::fs::Metadata::len),
            modified: meta.as_ref().map_or(0, modified_ms),
            saved: 5,
            hop: false,
            origin: None,
        }
    }

    #[test]
    fn a_swap_steps_aside_to_a_name_nothing_has() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a.png"), dir.path().join("b.png"));
        write(&a, b"a");
        write(&b, b"b");
        let aside = |n: u32| {
            let mut name = numbered(&a, n).into_os_string();
            name.push(".organize-swap");
            PathBuf::from(name)
        };
        let moves = || vec![step(&a, &b), step(&b, &a)];
        let given = HashSet::from([fold_path(&a), fold_path(&b)]);
        // A file of the app's swap name is there already: the next one.
        write(&aside(0), b"left");
        let ordered = order(moves(), &given);
        let hop = ordered.iter().find(|m| m.hop).unwrap();
        assert_eq!(hop.to, aside(1));
        // Even with every number taken, the file steps aside.
        let mut full = given.clone();
        full.extend((0..10_000).map(|n| fold_path(&aside(n))));
        let ordered = order(moves(), &full);
        let hop = ordered.iter().find(|m| m.hop).unwrap();
        assert_eq!(hop.to, hop.from.with_extension("organize-swap"));
    }

    fn core_in(dir: &Path) -> Arc<Core> {
        Core::new(crate::core::CoreOptions {
            data_dir: dir.join("data"),
            log_file: None,
            origin_override: Some("http://127.0.0.1:9".into()),
            in_memory: true,
            fast_timing: true,
        })
        .unwrap()
    }

    /// The log of the run going on, or of the last one.
    fn newest(core: &Core) -> (PathBuf, i64) {
        logs(&core.data_dir)[0].clone()
    }

    /// Keeps every other program from writing (and reading) a file until
    /// dropped.
    #[cfg(windows)]
    fn lock_log(path: &Path) -> std::fs::File {
        use std::os::windows::io::AsRawHandle;
        #[link(name = "kernel32")]
        extern "system" {
            fn LockFile(
                file: *mut std::ffi::c_void,
                offset_low: u32,
                offset_high: u32,
                length_low: u32,
                length_high: u32,
            ) -> i32;
        }
        let file = std::fs::File::options()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        // SAFETY: the handle is open for as long as the call.
        let locked = unsafe { LockFile(file.as_raw_handle().cast(), 0, 0, u32::MAX, 0) };
        assert_ne!(locked, 0, "{}", std::io::Error::last_os_error());
        file
    }

    /// Another program (a virus scanner, say) holding the log as the run
    /// ends does not take the way back.
    #[cfg(windows)]
    #[test]
    fn a_log_that_cannot_be_read_as_the_run_ends_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (old, new) = (root.join("old"), root.join("new"));
        write(&old.join("a.png"), b"a");
        write(&old.join("b.png"), b"b");
        let moves = ["a.png", "b.png"].map(|n| step(&old.join(n), &new.join(n)));
        std::fs::remove_file(old.join("b.png")).unwrap();
        let lock = Mutex::new(None);
        let report = apply(&core, &moves, &[], &[&root], |n| {
            if n == 1 {
                *lock.lock() = Some(lock_log(&newest(&core).0));
            }
        })
        .unwrap();
        assert_eq!((report.moved, report.failed.len()), (1, 1), "{report:?}");
        assert_eq!(undo_info(&core.data_dir), None);
        assert_ne!(undo(&core, |_| {}).unwrap_err(), "nothing-to-undo");
        *lock.lock() = None;
        assert_eq!(undo(&core, |_| {}).unwrap().moved, 1);
        assert_eq!(file_names(&old), ["a.png"]);
    }

    /// The disk fills, say, part way through a run: a move the undo log
    /// cannot hold is put back, and nothing more is moved.
    #[cfg(windows)]
    #[test]
    fn a_move_the_undo_log_cannot_hold_is_put_back_and_stops_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (old, new) = (root.join("old"), root.join("new"));
        let names = ["a.png", "b.png", "c.png"];
        for n in names {
            write(&old.join(n), n.as_bytes());
        }
        let moves: Vec<Move> = names
            .iter()
            .map(|n| step(&old.join(n), &new.join(n)))
            .collect();
        let lock = Mutex::new(None);
        let logs = logs_dir(&core.data_dir);
        let report = apply(&core, &moves, &[], &[&root], |n| match n {
            1 => *lock.lock() = Some(lock_log(&newest(&core).0)),
            2 => *lock.lock() = None,
            _ => {}
        })
        .unwrap();
        assert_eq!(report.moved, 1, "{report:?}");
        assert_eq!(report.failed.len(), 2, "{report:?}");
        assert!(
            report
                .failed
                .iter()
                .all(|(_, why)| why.starts_with("the undo log could not be written")),
            "{report:?}"
        );
        assert_eq!(file_names(&old), ["b.png", "c.png"]);
        assert_eq!(file_names(&new), ["a.png"]);
        // The move that was done can still be undone.
        assert_eq!(file_names(&logs).len(), 1);
        assert_eq!(undo(&core, |_| {}).unwrap().moved, 1);
        assert_eq!(file_names(&old), names);
    }

    /// The same while files trade places: neither is left under a name of
    /// the app's own.
    #[cfg(windows)]
    #[test]
    fn a_log_that_fails_on_a_step_aside_leaves_both_files_as_they_were() {
        for failing in [0u32, 1] {
            let dir = tempfile::tempdir().unwrap();
            let core = core_in(dir.path());
            let root = dir.path().join("files");
            let (a, b) = (root.join("a.png"), root.join("b.png"));
            write(&a, b"first");
            write(&b, b"other");
            let moves = order(
                vec![step(&a, &b), step(&b, &a)],
                &HashSet::from([fold_path(&a), fold_path(&b)]),
            );
            assert_eq!(moves.len(), 3);
            let lock = Mutex::new(None);
            let report = apply(&core, &moves, &[], &[&root], |n| {
                if n == failing {
                    *lock.lock() = Some(lock_log(&newest(&core).0));
                } else if n == 2 {
                    *lock.lock() = None;
                }
            })
            .unwrap();
            assert_eq!(report.moved, 0, "{report:?}");
            let mut failed: Vec<&str> = report.failed.iter().map(|(f, _)| f.as_str()).collect();
            failed.sort_unstable();
            assert_eq!(failed, [a.to_string_lossy(), b.to_string_lossy()]);
            assert_eq!(file_names(&root), ["a.png", "b.png"], "{failing}");
            assert_eq!(std::fs::read(&a).unwrap(), b"first");
            assert_eq!(std::fs::read(&b).unwrap(), b"other");
        }
    }

    #[test]
    fn a_step_aside_goes_back_and_never_over_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let aside = dir.path().join("a.png.organize-swap");
        let origin = dir.path().join("a.png");
        let log_path = dir.path().join("log");
        let mut log = std::fs::File::create(&log_path).unwrap();
        let mut written = 0;
        write(&aside, b"mine");
        let mut m = step(&aside, &dir.path().join("b.png"));
        // Not a step after a step aside: nothing to do.
        assert!(step_back(&m, &mut log, &mut written, &move_file));
        assert!(aside.exists());
        m.origin = Some(origin.clone());
        // A log that cannot be written: back under its own name all the same.
        #[cfg(windows)]
        {
            let lock = lock_log(&log_path);
            assert!(step_back(&m, &mut log, &mut written, &move_file));
            assert_eq!(std::fs::read(&origin).unwrap(), b"mine");
            assert!(!aside.exists());
            // Next to it, though, is a place only the log could tell of.
            std::fs::rename(&origin, &aside).unwrap();
            write(&origin, b"moved in");
            assert!(step_back(&m, &mut log, &mut written, &move_file));
            assert_eq!(std::fs::read(&aside).unwrap(), b"mine");
            assert_eq!(written, 0);
            drop(lock);
        }
        // Another file has its name by now: it goes next to it.
        write(&origin, b"moved in");
        assert!(step_back(&m, &mut log, &mut written, &move_file));
        assert_eq!(std::fs::read(&origin).unwrap(), b"moved in");
        let beside = dir.path().join("a (1).png");
        assert_eq!(std::fs::read(&beside).unwrap(), b"mine");
        assert_eq!(written, 1);
        // Gone meanwhile, or no way back: nothing is logged.
        assert!(step_back(&m, &mut log, &mut written, &move_file));
        write(&aside, b"again");
        m.origin = Some(origin.join("under a file.png"));
        assert!(step_back(&m, &mut log, &mut written, &move_file));
        assert_eq!(std::fs::read(&aside).unwrap(), b"again");
        assert_eq!(written, 1);
    }

    #[test]
    fn a_run_without_a_log_moves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let from = dir.path().join("a.png");
        write(&from, b"mine");
        write(&logs_dir(&core.data_dir), b"in the way");
        let moves = [step(&from, &dir.path().join("x/a.png"))];
        assert!(apply(&core, &moves, &[], &[dir.path()], |_| {}).is_err());
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
        assert!(!dir.path().join("x").exists());
    }

    #[test]
    fn a_run_clears_half_copies_and_keeps_the_log_of_the_run_before() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (old, new) = (root.join("old"), root.join("new"));
        write(&old.join("a.png"), b"a");
        write(&new.join("a.png.organize.part"), b"half");
        write(&new.join("theirs.part"), b"keep");
        std::fs::create_dir_all(new.join("folder.organize.part")).unwrap();
        let report = apply(
            &core,
            &[step(&old.join("a.png"), &new.join("a.png"))],
            &[],
            &[&root],
            |_| {},
        )
        .unwrap();
        assert_eq!(report.moved, 1);
        assert_eq!(
            file_names(&new),
            ["a.png", "folder.organize.part", "theirs.part"]
        );
        let before = undo_info(&core.data_dir).unwrap();
        // A run that moves nothing leaves no log of its own.
        let gone = step(&old.join("gone.png"), &new.join("gone.png"));
        let report = apply(&core, &[gone], &[], &[&root], |_| {}).unwrap();
        assert_eq!((report.moved, report.failed.len()), (0, 1));
        assert_eq!(undo_info(&core.data_dir), Some(before));
    }

    /// The app was closed while a video was copied to another drive.
    #[test]
    fn a_half_copy_is_removed_at_the_next_start_or_undo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (from, to) = (root.join("a.png"), root.join("new/a.png"));
        let half = part_of(&to);
        let back = part_of(&from);
        let log = logs_dir(&core.data_dir).join("5.jsonl");
        clear_half(&core.data_dir);
        write(&from, b"whole");
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        let start = |lines: &[serde_json::Value]| {
            let lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
            std::fs::write(&log, lines.join("\n")).unwrap();
        };
        let head = serde_json::json!({ "roots": [root] });
        let line = serde_json::json!({ "from": from, "to": to, "size": 5 });
        let next = serde_json::json!({ "next": line });
        write(&half, b"who");
        start(&[head.clone(), next.clone()]);
        clear_half(&core.data_dir);
        assert!(!half.exists() && from.exists());
        // It could be all there is.
        write(&half, b"who");
        std::fs::remove_file(&from).unwrap();
        clear_half(&core.data_dir);
        assert!(half.exists());
        // On the way back.
        write(&to, b"whole");
        write(&back, b"who");
        start(&[head, line, serde_json::json!({ "undo": 0 })]);
        assert_eq!(undo(&core, |_| {}).unwrap().moved, 1);
        assert!(!back.exists() && !to.exists());
        assert_eq!(std::fs::read(&from).unwrap(), b"whole");
    }

    /// Moved back by hand before the undo: that is what was wanted.
    #[test]
    fn a_file_the_user_moved_back_is_no_failure() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (a, b) = (root.join("a.png"), root.join("sub/b.png"));
        write(&a, b"first");
        apply(&core, &[step(&a, &b)], &[], &[&root], |_| {}).unwrap();
        std::fs::rename(&b, &a).unwrap();
        let report = undo(&core, |_| {}).unwrap();
        assert_eq!((report.moved, report.failed.len()), (1, 0));
        assert_eq!(std::fs::read(&a).unwrap(), b"first");
        assert_eq!(undo_info(&core.data_dir), None);
    }

    /// The app was closed, or the computer lost power, while files that had
    /// traded places went back: undo carries on from any point.
    #[test]
    fn an_undo_cut_short_is_finished_by_the_next_one() {
        let all = (0..=3).flat_map(|n| [(n, false), (n, true)]);
        for ((steps_done, cut), alike) in all.flat_map(|x| [(x, false), (x, true)]) {
            let dir = tempfile::tempdir().unwrap();
            let core = core_in(dir.path());
            let root = dir.path().join("files");
            let (a, b) = (root.join("a.png"), root.join("b.png"));
            write(&a, b"first");
            write(&b, b"other");
            if alike {
                // The same size and time: only the log can tell them apart.
                let time = std::fs::metadata(&a).unwrap().modified().unwrap();
                let b = std::fs::File::options().write(true).open(&b).unwrap();
                b.set_modified(time).unwrap();
            }
            let moves = order(
                vec![step(&a, &b), step(&b, &a)],
                &HashSet::from([fold_path(&a), fold_path(&b)]),
            );
            assert_eq!(moves.len(), 3);
            apply(&core, &moves, &[], &[&root], |_| {}).unwrap();
            assert_eq!(std::fs::read(&a).unwrap(), b"other");
            let mut log = std::fs::OpenOptions::new()
                .append(true)
                .open(newest(&core).0)
                .unwrap();
            for (n, m) in moves.iter().enumerate().rev().take(steps_done) {
                write_line(&mut log, &Back::Undo(n)).unwrap();
                move_file(&m.to, &m.from).unwrap();
                // The last one was not written down any more.
                if n + steps_done > moves.len() || !cut {
                    write_line(&mut log, &Back::Undone(n)).unwrap();
                }
            }
            drop(log);
            let report = undo(&core, |_| {}).unwrap();
            let at = format!("{steps_done} {cut} {alike}");
            assert!(report.failed.is_empty(), "{at}: {report:?}");
            assert_eq!(report.moved, 2, "{at}");
            assert_eq!(file_names(&root), ["a.png", "b.png"], "{at}");
            assert_eq!(std::fs::read(&a).unwrap(), b"first", "{at}");
            assert_eq!(std::fs::read(&b).unwrap(), b"other", "{at}");
            assert_eq!(undo_info(&core.data_dir), None);
        }
    }

    /// The run itself was cut short after its last move, and then the undo.
    #[test]
    fn a_run_and_its_undo_both_cut_short_leave_every_file_in_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (a, b) = (root.join("a.png"), root.join("b.png"));
        write(&a, b"first");
        write(&b, b"other");
        let moves = order(
            vec![step(&a, &b), step(&b, &a)],
            &HashSet::from([fold_path(&a), fold_path(&b)]),
        );
        apply(&core, &moves, &[], &[&root], |_| {}).unwrap();
        // The line of the last move is missing.
        let (log, _) = newest(&core);
        let text = std::fs::read_to_string(&log).unwrap();
        let kept: Vec<&str> = text.lines().take(6).collect();
        assert!(kept[5].starts_with("{\"next\":{"), "{text}");
        std::fs::write(&log, kept.join("\n")).unwrap();
        let before = read_log(&log).unwrap();
        assert!(before.announced);
        assert_eq!(before.lines.len(), 3);
        // An undo that got no further than its last move.
        rewrite_log(&log, &before.roots, &before.lines, &before.marked).unwrap();
        let mut marks = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        for (n, m) in moves.iter().enumerate().rev() {
            write_line(&mut marks, &Back::Undo(n)).unwrap();
            move_file(&m.to, &m.from).unwrap();
            write_line(&mut marks, &Back::Undone(n)).unwrap();
        }
        drop(marks);
        assert_eq!(undo(&core, |_| {}).unwrap().failed, []);
        assert_eq!(file_names(&root), ["a.png", "b.png"]);
        assert_eq!(std::fs::read(&a).unwrap(), b"first");
        assert_eq!(std::fs::read(&b).unwrap(), b"other");
    }

    /// Undo with the drive of the files unplugged keeps the way back.
    #[test]
    fn undo_waits_for_a_drive_that_is_not_there() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let (from, drive) = (dir.path().join("a.png"), dir.path().join("drive"));
        let (root, to) = (drive.join("Pawchive"), drive.join("Pawchive/to/a.png"));
        write(&from, b"mine");
        std::fs::create_dir_all(&root).unwrap();
        apply(&core, &[step(&from, &to)], &[], &[&root], |_| {}).unwrap();
        let away = dir.path().join("unplugged");
        std::fs::rename(&drive, &away).unwrap();
        let undoable = undo_info(&core.data_dir);
        assert!(undoable.is_some());
        for _ in 0..2 {
            let report = undo(&core, |_| {}).unwrap();
            assert_eq!((report.moved, report.failed.len()), (0, 1), "{report:?}");
            assert_eq!(undo_info(&core.data_dir), undoable);
        }
        std::fs::rename(&away, &drive).unwrap();
        assert_eq!(undo(&core, |_| {}).unwrap().moved, 1);
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
        // A folder deleted for good does not keep the run before from being
        // undone.
        let (first, other) = (dir.path().join("b.png"), dir.path().join("in/b.png"));
        write(&first, b"other");
        apply(&core, &[step(&first, &other)], &[], &[dir.path()], |_| {}).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        apply(&core, &[step(&from, &to)], &[], &[&root], |_| {}).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(undo(&core, |_| {}).unwrap().moved, 0);
        assert_eq!(undo(&core, |_| {}).unwrap().moved, 1);
        assert_eq!(std::fs::read(&first).unwrap(), b"other");
        // Without a folder named in the log, the drive itself counts.
        assert!(!out_of_reach(&from, &[]));
        #[cfg(windows)]
        assert!(out_of_reach(Path::new(r"\\?\Q:\none\a.png"), &[]));
        for (folder, drives) in [
            ("/Volumes", true),
            ("/media/someone", true),
            ("/run/media/someone", true),
            ("/home/someone", false),
            ("/", false),
        ] {
            assert_eq!(holds_drives(Path::new(folder)), drives, "{folder}");
        }
    }

    /// The run was cut short before its last move, and its undo right before
    /// it was done: the move that never happened must not look as if it had.
    #[test]
    fn a_move_that_never_happened_does_not_come_back_with_a_second_undo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (a, b) = (root.join("a.png"), root.join("b.png"));
        write(&a, b"first");
        write(&b, b"other");
        let moves = order(
            vec![step(&a, &b), step(&b, &a)],
            &HashSet::from([fold_path(&a), fold_path(&b)]),
        );
        apply(&core, &moves, &[], &[&root], |_| {}).unwrap();
        let (log, _) = newest(&core);
        let text = std::fs::read_to_string(&log).unwrap();
        let kept: Vec<&str> = text.lines().take(6).collect();
        std::fs::write(&log, kept.join("\n")).unwrap();
        move_file(&moves[2].to, &moves[2].from).unwrap();
        // The log cannot be put away at first.
        let mut undone = log.clone().into_os_string();
        undone.push(".undone");
        std::fs::create_dir_all(Path::new(&undone).join("x")).unwrap();
        assert!(undo(&core, |_| {}).is_err());
        std::fs::remove_dir_all(&undone).unwrap();
        assert_eq!(undo(&core, |_| {}).unwrap().failed, []);
        assert_eq!(file_names(&root), ["a.png", "b.png"]);
        assert_eq!(std::fs::read(&a).unwrap(), b"first");
        assert_eq!(std::fs::read(&b).unwrap(), b"other");
    }

    /// The app was closed between moving a file and writing that it did.
    #[test]
    fn a_move_that_was_only_announced_is_undone_if_it_happened() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (from, to) = (root.join("a.png"), root.join("to/a.png"));
        write(&from, b"mine");
        apply(&core, &[step(&from, &to)], &[], &[&root], |_| {}).unwrap();
        let (log, _) = newest(&core);
        let text = std::fs::read_to_string(&log).unwrap();
        let announced: Vec<&str> = text.lines().take(2).collect();
        assert!(announced[1].starts_with("{\"next\":{"), "{text}");
        std::fs::write(&log, announced.join("\n") + "\n{\"from\":\"cut sh").unwrap();
        assert_eq!(undo_info(&core.data_dir).unwrap().files, 1);
        assert_eq!(undo(&core, |_| {}).unwrap().moved, 1);
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
        assert!(!root.join("to").exists());
        // It did not happen: there is nothing to undo.
        std::fs::write(&log, announced.join("\n")).unwrap();
        assert_eq!(undo_info(&core.data_dir), None);
        // Nor when something else is there.
        write(&to, b"another file");
        assert_eq!(undo_info(&core.data_dir), None);
        write(&to, b"mine");
        assert_eq!(undo_info(&core.data_dir), None);
    }

    /// Before anything is moved back the log has to take the marks of it.
    #[test]
    fn an_undo_whose_log_cannot_be_written_moves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (from, to) = (root.join("a.png"), root.join("to/a.png"));
        write(&from, b"mine");
        apply(&core, &[step(&from, &to)], &[], &[&root], |_| {}).unwrap();
        let (log, _) = newest(&core);
        let full = std::fs::read_to_string(&log).unwrap();
        // A log that may only be read.
        let before = std::fs::metadata(&log).unwrap().permissions();
        let mut held = before.clone();
        held.set_readonly(true);
        std::fs::set_permissions(&log, held).unwrap();
        assert!(undo(&core, |_| {}).is_err());
        std::fs::set_permissions(&log, before).unwrap();
        // One that ends in an announcement is written again first, aside.
        let announced: Vec<&str> = full.lines().take(2).collect();
        std::fs::write(&log, announced.join("\n")).unwrap();
        let mut aside = log.into_os_string();
        aside.push(".new");
        std::fs::create_dir(aside).unwrap();
        assert!(undo(&core, |_| {}).is_err());
        assert_eq!(std::fs::read(&to).unwrap(), b"mine");
        assert!(!from.exists());
    }

    #[test]
    fn a_run_cut_short_before_its_first_move_does_not_hide_the_one_before() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (from, to) = (root.join("a.png"), root.join("to/a.png"));
        write(&from, b"mine");
        apply(&core, &[step(&from, &to)], &[], &[&root], |_| {}).unwrap();
        let undoable = undo_info(&core.data_dir).unwrap();
        let later = logs_dir(&core.data_dir).join(format!("{}.jsonl", undoable.at + 1));
        new_log(&later, &[&root]).unwrap();
        assert_eq!(undo_info(&core.data_dir), Some(undoable));
        assert_eq!(undo(&core, |_| {}).unwrap().moved, 1);
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
    }

    /// Another program has the log open just as the page asks for it.
    #[cfg(windows)]
    #[test]
    fn a_log_that_could_not_be_read_is_looked_at_again() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let from = root.join("a.png");
        write(&from, b"mine");
        let moves = [step(&from, &root.join("to/a.png"))];
        apply(&core, &moves, &[], &[&root], |_| {}).unwrap();
        let lock = lock_log(&newest(&core).0);
        assert_eq!(core.organizer.status(&core.data_dir).undo, None);
        drop(lock);
        let undo = core.organizer.status(&core.data_dir).undo;
        assert_eq!(undo.unwrap().files, 1);
    }

    #[test]
    fn a_copy_goes_only_while_the_original_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a.png"), dir.path().join("b.png"));
        // A network drive deleted the original, though it said it did not.
        write(&to, b"mine");
        assert!(drop_original(&from, &to).is_ok());
        assert_eq!(std::fs::read(&to).unwrap(), b"mine");
        // One that stays (here a folder, which is no file to delete).
        std::fs::create_dir(&from).unwrap();
        assert!(drop_original(&from, &to).is_err());
        assert!(!to.exists());
    }

    /// Lost power can leave a finished copy under its first name, with the
    /// original gone already.
    #[test]
    fn a_copy_that_is_all_there_is_left_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (gone, other) = (root.join("a.png"), root.join("b.png"));
        write(&gone, b"mine");
        write(&other, b"other");
        let moves = [&gone, &other].map(|f| step(f, &root.join("to").join(f.file_name().unwrap())));
        std::fs::remove_file(&gone).unwrap();
        write(&part_of(&moves[0].to), b"mine");
        apply(&core, &moves, &[], &[&root], |_| {}).unwrap();
        assert_eq!(
            file_names(&root.join("to")),
            ["a.png.organize.part", "b.png"]
        );
    }

    #[test]
    fn undo_with_nothing_to_undo_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        assert_eq!(undo(&core, |_| {}).unwrap_err(), "nothing-to-undo");
        assert_eq!(undo_info(&core.data_dir), None);
        let logs = logs_dir(&core.data_dir);
        write(&logs.join("notes.jsonl"), b"not a run's");
        write(&logs.join("5.jsonl"), b"{\"roots\":[]}\nnot json\n");
        assert_eq!(undo_info(&core.data_dir), None);
        assert_eq!(undo(&core, |_| {}).unwrap_err(), "nothing-to-undo");
        assert!(logs.join("5.jsonl").exists());
        assert!(read_log(&logs.join("gone.jsonl")).is_err());
    }

    /// A log that cannot be rewritten is kept as it was, and undo says so.
    #[test]
    fn a_log_that_cannot_be_replaced_is_kept() {
        for (blocked, files_back) in [("5.jsonl.undone", true), ("5.jsonl.new", false)] {
            let dir = tempfile::tempdir().unwrap();
            let core = core_in(dir.path());
            let (from, to) = (dir.path().join("a.png"), dir.path().join("b.png"));
            write(&to, b"mine");
            let logs = logs_dir(&core.data_dir);
            std::fs::create_dir_all(logs.join(blocked).join("x")).unwrap();
            let mut entry = line(&from.to_string_lossy(), &to.to_string_lossy(), false, false);
            if !files_back {
                // Changed since: the line stays, so the log is rewritten.
                entry.size = Some(999);
                write(&from, b"taken");
                entry.size = None;
            }
            let mut log = std::fs::File::create(logs.join("5.jsonl")).unwrap();
            write_line(&mut log, &entry).unwrap();
            drop(log);
            let before = std::fs::read(logs.join("5.jsonl")).unwrap();
            assert!(undo(&core, |_| {}).is_err(), "{blocked}");
            // (With how far it came, below what was there.)
            let after = std::fs::read(logs.join("5.jsonl")).unwrap();
            assert!(after.starts_with(&before), "{blocked}");
            if files_back {
                assert_eq!(std::fs::read(&from).unwrap(), b"mine");
                assert!(!to.exists());
            } else {
                assert_eq!(std::fs::read(&from).unwrap(), b"taken");
                assert_eq!(std::fs::read(&to).unwrap(), b"mine");
            }
        }
    }

    #[tokio::test]
    async fn creators_the_app_knows_are_named_without_asking_a_site() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let relative = Organizer::find(&core, Some("files".into())).await;
        assert_eq!(relative.err().as_deref(), Some("folder-missing"));
        let gone = Organizer::find(&core, Some(root.to_string_lossy().into_owned())).await;
        assert_eq!(gone.err().as_deref(), Some("folder-missing"));

        for rel in [
            "Aster (patreon)/a.png",
            "Aster (patreon)/b.png",
            "9_Bee/c.png",
        ] {
            write(&root.join(rel), rel.as_bytes());
        }
        for (job, id, service, name) in
            [("a", "7", "patreon", "Aster"), ("b", "9", "fanbox", "Bee")]
        {
            let mut entry = crate::store::records::HistoryEntry::sample(job, 1);
            entry.creator = Some(CreatorInfo {
                service: service.into(),
                id: id.into(),
                name: name.into(),
            });
            core.store.add_history(&entry).unwrap();
        }
        let found = Organizer::find(&core, Some(root.to_string_lossy().into_owned()))
            .await
            .unwrap();
        assert_eq!(found.files, 3);
        let creators: Vec<_> = found
            .creators
            .iter()
            .map(|c| (c.service.as_str(), c.id.as_str(), c.files))
            .collect();
        assert_eq!(creators, [("patreon", "7", 2), ("fanbox", "9", 1)]);
        assert!(found.unmatched.is_empty(), "{:?}", found.unmatched);
    }

    /// A core that asks a local server, with its download folder in `dir`.
    fn core_at(dir: &Path, origin: &str) -> Arc<Core> {
        let core = Core::new(crate::core::CoreOptions {
            data_dir: dir.join("data"),
            log_file: None,
            origin_override: Some(origin.into()),
            in_memory: true,
            fast_timing: true,
        })
        .unwrap();
        core.settings.write().download_dir = dir.join("out").to_string_lossy().into_owned();
        core
    }

    async fn answers(server: &MockServer, at: &str, response: ResponseTemplate) {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(response)
            .mount(server)
            .await;
    }

    fn json_of(value: serde_json::Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(value)
    }

    fn sha(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(bytes))
    }

    /// A post of creator 7 whose one file has these bytes.
    fn raw_post(id: &str, title: &str, bytes: &[u8], content: &str) -> serde_json::Value {
        let hash = sha(bytes);
        json!({
            "id": id, "user": "7", "service": "patreon", "title": title,
            "published": "2026-05-01T10:00:00", "content": content,
            "file": {"name": "art.png", "path": format!("/{}/{}/{hash}.png", &hash[..2], &hash[2..4])},
            "attachments": [],
        })
    }

    /// Creator 7, "Aster", with these posts.
    async fn creator_with(server: &MockServer, posts: Vec<serde_json::Value>) {
        answers(
            server,
            "/api/v1/patreon/user/7/profile",
            json_of(json!({"id": "7", "name": "Aster", "service": "patreon"})),
        )
        .await;
        answers(
            server,
            "/api/v1/patreon/user/7/posts",
            json_of(json!(posts)),
        )
        .await;
    }

    fn wanted(id: &str) -> CreatorRef {
        CreatorRef {
            service: "patreon".into(),
            id: id.into(),
            name: String::new(),
        }
    }

    fn text_of(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    /// Waits for a run to end.
    async fn ended(core: &Arc<Core>) -> Status {
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let status = core.organizer.status(&core.data_dir);
                if !status.phase.busy() {
                    return status;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the run ends")
    }

    async fn scan(core: &Arc<Core>, source: &Path, creators: Vec<CreatorRef>) -> Status {
        Organizer::start_scan(core, Some(text_of(source)), creators)
            .unwrap()
            .await;
        core.organizer.status(&core.data_dir)
    }

    /// A junction: a folder that stands for another one.
    #[cfg(windows)]
    fn junction(link: &Path, target: &Path) {
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    /// A name Windows allows that is not valid Unicode.
    #[cfg(windows)]
    fn broken_name() -> std::ffi::OsString {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&[0x61, 0xd800, 0x2e, 0x70, 0x6e, 0x67])
    }

    #[cfg(windows)]
    #[test]
    fn linked_folders_are_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("files");
        write(&dir.path().join("elsewhere/theirs.png"), b"theirs");
        write(&root.join("mine.png"), b"mine");
        junction(&root.join("link"), &dir.path().join("elsewhere"));
        let found = list_files(&root, &dir.path().join("data"), &CancellationToken::new());
        let names: Vec<&Path> = found.iter().map(|f| f.path.as_path()).collect();
        assert_eq!(names, [root.join("mine.png")]);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_another_program_keeps_to_itself_has_no_hash() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("a.png");
        write(&at, b"mine");
        let lock = lock_log(&at);
        assert_eq!(hash_file(&at, &CancellationToken::new()), None);
        let organizer = Organizer::default();
        let found = list_files(
            dir.path(),
            &dir.path().join("data"),
            &CancellationToken::new(),
        );
        assert_eq!(
            organizer.hash_cached(&found[0], &CancellationToken::new(), || {}),
            None
        );
        drop(lock);
        assert_eq!(
            hash_file(&at, &CancellationToken::new()),
            Some(sha(b"mine"))
        );
    }

    #[test]
    fn a_record_that_names_no_creator_leaves_the_folders_to_tell() {
        let root = Path::new("/d");
        let a = root.join("4821_Aster/1.png");
        let known = HashMap::from([(fold_path(&a), "damaged".to_string())]);
        let found = clues(root, &[file(&a)], &known);
        assert_eq!(
            found,
            [(
                Clue::Numbered {
                    id: "4821".into(),
                    name: "Aster".into()
                },
                1
            )]
        );
        // The folder itself is not a file in it.
        assert_eq!(folder_clue(root, root), None);
    }

    fn post_of(id: &str, files: &[(&str, Option<&str>)]) -> Post {
        let files: Vec<serde_json::Value> = files
            .iter()
            .enumerate()
            .map(|(i, (name, hash))| {
                json!({
                    "index": i + 1, "role": "attachment", "name": name, "ext": "png",
                    "hash": hash, "path": format!("/x/{name}"),
                    "url": format!("https://n1.pawchive.pw/data/x/{name}"),
                    "thumbnailUrl": null, "previewOnly": false, "category": "image",
                })
            })
            .collect();
        serde_json::from_value(json!({
            "id": id, "service": "patreon", "creatorId": "7", "title": format!("Post {id}"),
            "contentHtml": "", "published": "2026-05-01T10:00:00", "added": null, "edited": null,
            "tags": [], "files": files, "url": "", "nextId": null, "prevId": null,
        }))
        .unwrap()
    }

    fn aster_with(posts: Vec<Post>) -> Vec<(CreatorInfo, Vec<Post>)> {
        vec![(
            CreatorInfo {
                service: "patreon".into(),
                id: "7".into(),
                name: "Aster".into(),
            },
            posts,
        )]
    }

    #[test]
    fn a_content_has_one_place_per_name_and_none_without_a_hash() {
        let same = "a".repeat(64);
        let post = post_of(
            "1",
            &[
                ("a.png", Some(&same)),
                ("b.png", Some(&same)),
                ("c.png", None),
            ],
        );
        let settings = Settings {
            download_dir: text_of(&std::env::temp_dir()),
            file_template: "{title}".into(),
            ..Default::default()
        };
        let options = naming_options(&settings);
        // The post listed twice (the site does that across pages).
        let lists = aster_with(vec![post.clone(), post]);
        let found = targets(&lists, &options, 0);
        assert_eq!(found.len(), 1, "{found:?}");
        let places: HashSet<&str> = found[&same].iter().map(|t| t.path.as_str()).collect();
        assert_eq!(places.len(), found[&same].len());
    }

    #[test]
    fn a_dated_name_is_listed_once_for_a_content_in_a_post_twice() {
        let same = "a".repeat(64);
        let post = post_of("1", &[("a.png", Some(&same)), ("a.png", Some(&same))]);
        let settings = Settings {
            download_dir: text_of(&std::env::temp_dir()),
            folder_template: "{date}".into(),
            file_template: "{filename}".into(),
            ..Default::default()
        };
        let options = naming_options(&settings);
        let lists = aster_with(vec![post]);
        let now = now_ms();
        let today = targets(&lists, &options, now);
        let dated = Dated::new(&lists, &options, &today, now).expect("names hold the day");
        let places = dated.places(&same, now, None);
        let paths: HashSet<&str> = places.iter().map(|t| t.path.as_str()).collect();
        assert_eq!(paths.len(), places.len(), "{places:?}");
    }

    #[test]
    fn only_a_number_in_brackets_after_the_name_is_a_number() {
        let number = |wanted: &str, path: &str| number_of(Path::new(wanted), Path::new(path));
        assert_eq!(number("d/a.png", "d/a (3).png"), Some(3));
        for (wanted, path) in [
            ("", "d/a.png"),
            ("d/a.png", ""),
            ("a/x.png", "a/.."),
            ("a/..", "a/b.png"),
            ("d/longer.png", "d/x.png"),
            ("d/é.png", "d/a.png"),
            ("d/ab.png", "d/cd (1).png"),
            ("d/a.png", "d/a (3.png"),
            ("d/a.png", "d/a 3).png"),
            ("d/a.png", "d/a (0).png"),
            ("d/a.png", "d/a (1).jpg"),
            ("d/a.png", "e/a (1).png"),
        ] {
            assert_eq!(number(wanted, path), None, "{wanted} {path}");
        }
    }

    #[test]
    fn a_file_that_could_not_be_read_stays() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("old");
        let a = src.join("x/a.png");
        write(&a, b"x");
        let unread = Scanned {
            file: file(&a),
            hash: None,
            targets: vec![target("Aster/Post 1/a.png", "1")],
            saved: 0,
        };
        let p = plan(
            &src,
            &dir.path().join("new"),
            &[unread],
            &HashMap::new(),
            &|_, _| false,
        );
        assert!(p.moves.is_empty(), "{p:?}");
    }

    #[test]
    fn a_numbered_copy_of_a_file_in_its_place_is_a_duplicate() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("files");
        let (first, second) = (root.join("p/a.png"), root.join("p/a (1).png"));
        write(&first, b"x");
        write(&second, b"x");
        let targets = HashMap::from([("h".to_string(), vec![target("p/a.png", "1")])]);
        let p = plan_of(
            &root,
            &root,
            &[(&first, "h"), (&second, "h")],
            &targets,
            &[],
        );
        assert_eq!((p.in_place, p.duplicates), (1, 1), "{p:?}");
        assert!(p.moves.is_empty());
    }

    #[test]
    fn a_number_stays_when_the_name_before_it_turns_out_to_stay() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("files");
        let taken = root.join("p/x.png");
        let numbered_one = root.join("p/x (1).png");
        let original = root.join("other/a.png");
        write(&taken, b"a");
        write(&numbered_one, b"b");
        write(&original, b"a");
        // The file under the plain name is a copy of one in its place, so it
        // does not leave after all.
        let targets = HashMap::from([
            ("ha".to_string(), vec![target("other/a.png", "1")]),
            ("hb".to_string(), vec![target("p/x.png", "2")]),
        ]);
        let files: [(&Path, &str); 3] = [(&taken, "ha"), (&numbered_one, "hb"), (&original, "ha")];
        let p = plan_of(&root, &root, &files, &targets, &[]);
        assert_eq!((p.in_place, p.duplicates), (2, 1), "{p:?}");
        assert!(p.moves.is_empty(), "{p:?}");
    }

    #[test]
    fn notes_stay_where_a_folders_files_go_to_two_places() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("old");
        let (a, b, note) = (
            src.join("mix/a.png"),
            src.join("mix/b.png"),
            src.join("mix/note.txt"),
        );
        for p in [&a, &b, &note] {
            write(p, b"x");
        }
        let targets = HashMap::from([
            ("ha".to_string(), vec![target("Post 1/a.png", "1")]),
            ("hb".to_string(), vec![target("Post 2/b.png", "2")]),
        ]);
        let p = plan_of(
            &src,
            &dir.path().join("new"),
            &[(&a, "ha"), (&b, "hb"), (&note, "hn")],
            &targets,
            &[],
        );
        assert_eq!(p.moves.len(), 2, "{p:?}");
        assert_eq!(p.unknown, [note]);
    }

    #[test]
    fn a_missing_file_or_a_folder_is_not_moved() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone.png");
        let to = dir.path().join("to.png");
        let error = move_file(&gone, &to).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert!(move_file(dir.path(), &to).is_err());
        assert_eq!(move_near(&gone, &to, 0, &move_file), None);
        assert!(!to.exists());
    }

    #[test]
    fn a_file_that_turns_up_at_the_last_moment_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("a.png");
        let to = dir.path().join("b.png");
        write(&from, b"mine");
        let late = |_: &Path, to: &Path| -> std::io::Result<()> {
            std::fs::write(to, b"theirs")?;
            Err(std::io::ErrorKind::AlreadyExists.into())
        };
        let error = move_file_by(&from, &to, &late).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
        assert_eq!(std::fs::read(&to).unwrap(), b"theirs");
    }

    #[cfg(windows)]
    #[test]
    fn a_copy_of_a_file_held_by_another_program_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("a.png");
        let to = dir.path().join("to/a.png");
        write(&from, b"mine");
        let lock = lock_log(&from);
        assert!(move_file_by(&from, &to, &other_drive).is_err());
        drop(lock);
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
        assert_eq!(file_names(&dir.path().join("to")), Vec::<String>::new());
    }

    #[cfg(windows)]
    #[test]
    fn long_paths_get_the_long_form() {
        let text = |p: &str| {
            let w = wide(Path::new(p));
            assert_eq!(w.last(), Some(&0));
            String::from_utf16(&w[..w.len() - 1]).unwrap()
        };
        let long = "a".repeat(250);
        assert_eq!(text(r"C:\short"), r"C:\short");
        assert_eq!(text(&format!(r"C:\{long}")), format!(r"\\?\C:\{long}"));
        assert_eq!(
            text(&format!(r"\\server\share\{long}")),
            format!(r"\\?\UNC\server\share\{long}")
        );
        assert_eq!(text(&format!(r"\\?\C:\{long}")), format!(r"\\?\C:\{long}"));
        // No path at all stays none, and renaming it fails.
        assert_eq!(text(""), "");
        assert!(rename_new(Path::new(""), Path::new("")).is_err());
    }

    #[test]
    fn a_new_log_never_takes_the_place_of_another() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().join("1.jsonl");
        write(&at, b"the run before");
        assert!(new_log(&at, &[dir.path()]).is_err());
        assert_eq!(std::fs::read(&at).unwrap(), b"the run before");
    }

    /// The undo log is text: a name that is not Unicode cannot go in it.
    /// Whatever happens to the run then, no file may be lost.
    #[cfg(windows)]
    #[test]
    fn a_name_the_log_cannot_hold_leaves_the_file_where_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let from = root.join(broken_name());
        write(&from, b"mine");
        let moves = [step(&from, &root.join("to").join(broken_name()))];
        let report = apply(&core, &moves, &[], &[&root], |_| {}).unwrap();
        assert_eq!((report.moved, report.failed.len()), (0, 1), "{report:?}");
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
        // It does not keep the files after it from being moved.
        let other = root.join("b.png");
        write(&other, b"other");
        let both = [moves[0].clone(), step(&other, &root.join("to/b.png"))];
        let report = apply(&core, &both, &[], &[&root], |_| {}).unwrap();
        assert_eq!((report.moved, report.failed.len()), (1, 1), "{report:?}");
        assert_eq!(undo(&core, |_| {}).unwrap().moved, 1);
        // Nor can a run start whose folders cannot be written down.
        let odd = root.join(broken_name());
        assert!(apply(&core, &[], &[], &[&odd], |_| {}).is_err());
        assert_eq!(super::logs(&core.data_dir), []);
        // A log that cannot be rewritten in full is kept as it was.
        let log = dir.path().join("log");
        write(&log, b"before");
        let line = Logged::of(&moves[0], &from, None, Vec::new());
        assert!(rewrite_log(&log, &[], std::slice::from_ref(&line), &[]).is_err());
        assert!(rewrite_log(&log, &[odd], &[], &[]).is_err());
        assert_eq!(std::fs::read(&log).unwrap(), b"before");
    }

    #[test]
    fn a_put_back_with_no_step_before_it_is_left_alone() {
        let log = Log {
            lines: vec![line("b", "a", false, true), line("c", "d", false, false)],
            ..Default::default()
        };
        assert_eq!(log.steps(), [(1, true)]);
    }

    /// Two files trading places, when the last step fails and nothing can be
    /// put back: the run stops, and every file is still there.
    #[cfg(windows)]
    #[test]
    fn a_step_aside_that_cannot_be_undone_stops_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let [a, b, c, d] = ["a.png", "b.png", "c.png", "d.png"].map(|n| root.join(n));
        for (path, bytes) in [(&a, "one"), (&b, "two"), (&c, "three"), (&d, "four")] {
            write(path, bytes.as_bytes());
        }
        // Two swaps, one after the other.
        let mut moves = Vec::new();
        for (x, y) in [(&a, &b), (&c, &d)] {
            moves.extend(order(
                vec![step(x, y), step(y, x)],
                &HashSet::from([fold_path(x), fold_path(y)]),
            ));
        }
        assert_eq!(moves.len(), 6);
        let aside = moves[0].to.clone();
        let beside = root.join("a (1).png");
        // The first swap's last step fails, and neither does the file that
        // went back next to its name go aside again.
        let mover = |from: &Path, to: &Path| {
            if (from == aside && to == b) || from == beside {
                Err(std::io::Error::other("held"))
            } else {
                move_file(from, to)
            }
        };
        let lock = Mutex::new(None);
        let report = apply_with(
            &core,
            &moves,
            &[],
            &[&root],
            |n| {
                if n == 2 {
                    *lock.lock() = Some(lock_log(&newest(&core).0));
                }
            },
            &mover,
        )
        .unwrap();
        *lock.lock() = None;
        // One move was made and logged; nothing of the second swap happened.
        assert_eq!(report.moved, 1, "{report:?}");
        assert_eq!(report.failed.len(), 3, "{report:?}");
        assert!(report.failed[1..]
            .iter()
            .all(|(_, why)| why == "the undo log could not be written"));
        assert_eq!(std::fs::read(&a).unwrap(), b"two");
        assert_eq!(std::fs::read(&beside).unwrap(), b"one");
        assert_eq!(std::fs::read(&c).unwrap(), b"three");
        assert_eq!(std::fs::read(&d).unwrap(), b"four");
    }

    #[cfg(windows)]
    #[test]
    fn a_move_neither_logged_nor_put_back_is_known_to_the_app() {
        // A file that is no post's: there is no record to keep.
        {
            let dir = tempfile::tempdir().unwrap();
            let core = core_in(dir.path());
            let (from, to) = (dir.path().join("note.txt"), dir.path().join("to/note.txt"));
            write(&from, b"note");
            let calls = std::cell::Cell::new(0);
            let mover = |a: &Path, b: &Path| {
                calls.set(calls.get() + 1);
                match calls.get() {
                    1 => move_file(a, b),
                    _ => Err(std::io::Error::other("held")),
                }
            };
            let lock = Mutex::new(None);
            let report = apply_with(
                &core,
                &[step(&from, &to)],
                &[],
                &[dir.path()],
                |_| *lock.lock() = Some(lock_log(&newest(&core).0)),
                &mover,
            )
            .unwrap();
            assert_eq!((report.moved, report.failed.len()), (0, 1), "{report:?}");
            assert_eq!(std::fs::read(&to).unwrap(), b"note");
        }
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (from, to) = (root.join("a.png"), root.join("to/a.png"));
        write(&from, b"mine");
        let mut m = step(&from, &to);
        m.hash = Some("h".into());
        m.post = Some("patreon:7:1".into());
        let lock = Mutex::new(None);
        let calls = std::cell::Cell::new(0);
        let mover = |a: &Path, b: &Path| {
            calls.set(calls.get() + 1);
            match calls.get() {
                1 => move_file(a, b),
                _ => Err(std::io::Error::other("held")),
            }
        };
        let report = apply_with(
            &core,
            &[m],
            &[],
            &[&root],
            |_| *lock.lock() = Some(lock_log(&newest(&core).0)),
            &mover,
        )
        .unwrap();
        *lock.lock() = None;
        assert_eq!(report.failed.len(), 1, "{report:?}");
        assert_eq!(std::fs::read(&to).unwrap(), b"mine");
        assert_eq!(core.store.path_of("h"), Some(text_of(&to)));
    }

    #[test]
    fn a_companion_moves_without_a_record_and_only_moved_posts_are_marked() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let note = root.join("old/note.txt");
        write(&note, b"note");
        let moves = [step(&note, &root.join("new/note.txt"))];
        let complete = [("patreon:7:1".to_string(), "Post 1".to_string())];
        let report = apply(&core, &moves, &complete, &[&root], |_| {}).unwrap();
        assert_eq!(report.moved, 1);
        assert!(core.store.known_posts(&[complete[0].0.clone()]).is_empty());
    }

    #[test]
    fn stopping_a_run_keeps_the_plan_and_idle_drops_it() {
        let organizer = Organizer::default();
        let token = organizer.begin(Phase::Posts).unwrap();
        assert_eq!(
            organizer.begin(Phase::Undoing).err().as_deref(),
            Some("busy")
        );
        organizer.cancel();
        assert!(token.is_cancelled());
        assert_eq!(organizer.status.lock().phase, Phase::Posts);
        organizer.set(|s| s.phase = Phase::Failed);
        organizer.cancel();
        assert_eq!(*organizer.status.lock(), Status::default());
    }

    /// The files under a folder with what is in them.
    fn contents(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let cancel = CancellationToken::new();
        let skip = root.join("none");
        list_files(root, &skip, &cancel)
            .into_iter()
            .map(|f| (f.path.clone(), std::fs::read(f.path).unwrap()))
            .collect()
    }

    fn posts_known(core: &Core, ids: &[&str]) -> Vec<String> {
        let keys: Vec<String> = ids.iter().map(|id| format!("patreon:7:{id}")).collect();
        let known = core.store.known_posts(&keys);
        keys.into_iter().filter(|k| known.contains(k)).collect()
    }

    /// A leftover folder has another copy of a file that is in its place in the
    /// download folder: that one is remembered, not the leftover.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_file_in_its_place_is_remembered_before_a_copy_elsewhere() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        creator_with(&server, vec![raw_post("1", "One", b"one", "")]).await;
        let old = dir.path().join("leftover");
        write(&old.join("dup.png"), b"one");
        scan(&core, &old, vec![wanted("7")]).await;
        let to = core.organizer.preview().unwrap().moves[0].to.clone();
        let place = dir.path().join("out").join(rel_string(&to));
        write(&place, b"one");
        scan(&core, &old, vec![wanted("7")]).await;
        let preview = core.organizer.preview().unwrap();
        assert_eq!((preview.duplicates, preview.recognised), (1, 1));
        Organizer::start_remember(&core).unwrap().await;
        let known = core.store.list_known_files();
        assert_eq!(known.len(), 1);
        assert_eq!(fold_path(Path::new(&known[0].path)), fold_path(&place));
        std::fs::remove_dir_all(&old).unwrap();
        assert_eq!(core.store.known_hashes(&[known[0].hash.clone()]).len(), 1);
    }

    /// A download folder copied from another device: the files are noted where
    /// they are, the posts that have all of theirs count as downloaded, and
    /// nothing on the disk changes.
    #[tokio::test(flavor = "multi_thread")]
    async fn files_brought_along_are_remembered_and_nothing_moves() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        let mut two = raw_post("2", "Two", b"two", "");
        two["attachments"] = json!([raw_post("2", "Two", b"three", "")["file"]]);
        // A file whose content the site does not name.
        let mut unnamed = raw_post("4", "Four", b"one", "");
        unnamed["attachments"] = json!([{"name": "x.png", "path": "/x/y/x.png"}]);
        creator_with(
            &server,
            vec![
                raw_post("1", "One", b"one", ""),
                two,
                // The content of the first post again.
                raw_post("3", "Again", b"one", ""),
                unnamed,
                // Cannot be read in full: files may be missing from it.
                raw_post("5", "Five", b"two", "<img src=\"/x\">"),
            ],
        )
        .await;
        answers(
            &server,
            "/api/v1/patreon/user/7/post/5",
            ResponseTemplate::new(404),
        )
        .await;
        let out = dir.path().join("out");
        write(&out.join("Old/1.png"), b"one");
        write(&out.join("Old/copy of 1.png"), b"one");
        write(&out.join("Old/2.png"), b"two");
        write(&out.join("Old/notes.txt"), b"mine");
        let before = contents(&out);

        let status = scan(&core, &out, vec![wanted("7")]).await;
        assert_eq!(status.phase, Phase::Ready, "{status:?}");
        let preview = core.organizer.preview().unwrap();
        assert_eq!(
            (preview.recognised, preview.new_files, preview.new_posts),
            (3, 3, 2),
            "{preview:#?}"
        );
        // Looking says it, and writes nothing.
        assert!(core.store.list_known_files().is_empty());
        assert!(posts_known(&core, &["1", "2", "3", "4", "5"]).is_empty());

        Organizer::start_remember(&core).unwrap().await;
        let status = core.organizer.status(&core.data_dir);
        assert_eq!(status.phase, Phase::Done, "{status:?}");
        let report = status.report.unwrap();
        assert!(report.remember_only);
        // The copy is the second post's, as a move would make it.
        assert_eq!(report.remembered, Remembered { files: 3, posts: 2 });
        assert_eq!((report.moved, status.undo), (0, None));
        assert_eq!(contents(&out), before);
        assert!(logs(&core.data_dir).is_empty());
        let known = core
            .store
            .known_hashes(&[sha(b"one"), sha(b"two"), sha(b"three")]);
        assert_eq!(known.len(), 2);
        assert_eq!(
            posts_known(&core, &["1", "2", "3", "4", "5"]),
            ["patreon:7:1", "patreon:7:3"]
        );
        // Nothing is known of their texts, which are saved when asked for.
        assert!(core.store.texts_of("patreon:7:1").is_empty());
        assert_eq!(core.engine.hold(), None);
        assert_eq!(
            Organizer::start_remember(&core).err().as_deref(),
            Some("no-plan")
        );

        // A second look finds nothing new.
        scan(&core, &out, vec![wanted("7")]).await;
        let preview = core.organizer.preview().unwrap();
        assert_eq!((preview.new_files, preview.new_posts), (0, 0));

        // With complete folders a post needs its own copy.
        core.settings.write().complete_folders = true;
        core.store.forget_known().unwrap();
        std::fs::remove_file(out.join("Old/copy of 1.png")).unwrap();
        scan(&core, &out, vec![wanted("7")]).await;
        let preview = core.organizer.preview().unwrap();
        assert_eq!((preview.new_files, preview.new_posts), (2, 1));
        core.settings.write().complete_folders = false;
        scan(&core, &out, vec![wanted("7")]).await;
        let preview = core.organizer.preview().unwrap();
        assert_eq!((preview.new_files, preview.new_posts), (2, 2));
    }

    /// Moving remembers what stays where it is, too, and undo leaves that.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_run_of_moves_remembers_the_files_in_their_places() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        {
            let mut s = core.settings.write();
            s.folder_template = "Posts".into();
            s.file_template = "{post_id}".into();
        }
        creator_with(
            &server,
            vec![
                raw_post("1", "One", b"one", ""),
                raw_post("2", "Two", b"two", ""),
            ],
        )
        .await;
        let out = dir.path().join("out");
        write(&out.join("Posts/1.png"), b"one");
        write(&out.join("old/second.png"), b"two");
        scan(&core, &out, vec![wanted("7")]).await;
        let preview = core.organizer.preview().unwrap();
        assert_eq!(
            (preview.moves.len(), preview.in_place),
            (1, 1),
            "{preview:#?}"
        );
        assert_eq!((preview.new_files, preview.new_posts), (2, 2));
        Organizer::start_apply(&core).unwrap().await;
        let status = core.organizer.status(&core.data_dir);
        let report = status.report.unwrap();
        assert!(!report.remember_only);
        assert_eq!((report.moved, report.failed_count), (1, 0));
        // (The one that moved is recorded by the move, which also marks its
        // post: both posts are told of.)
        assert_eq!(report.remembered, Remembered { files: 1, posts: 2 });
        assert_eq!(
            posts_known(&core, &["1", "2"]),
            ["patreon:7:1", "patreon:7:2"]
        );
        let path_of = |bytes: &[u8]| core.store.path_of(&sha(bytes)).map(PathBuf::from);
        assert_eq!(path_of(b"one"), Some(out.join("Posts").join("1.png")));
        assert_eq!(path_of(b"two"), Some(out.join("Posts").join("2.png")));
        // What was saved from a link of the second post is not undone.
        let linked = out.join("linked.bin");
        write(&linked, b"linked");
        core.store
            .record_outside("patreon:7:2", "l", "Mega:1", &linked, 6, 1)
            .unwrap();
        core.store
            .record_link("patreon:7:2", "l", "", 0, 1)
            .unwrap();
        Organizer::start_undo(&core).unwrap().await;
        let link = "l".to_string();
        assert!(core.store.outside_complete("patreon:7:2", &[&link], "", 0));
        assert!(out.join("old/second.png").exists());
        assert_eq!(path_of(b"one"), Some(out.join("Posts").join("1.png")));
        assert_eq!(path_of(b"two"), None);
        assert_eq!(posts_known(&core, &["1", "2"]), ["patreon:7:1"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn remembering_waits_for_a_run_and_says_when_it_could_not() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        core.organizer.begin(Phase::Posts).unwrap();
        assert_eq!(
            Organizer::start_remember(&core).err().as_deref(),
            Some("busy")
        );
        core.organizer.set(|s| s.phase = Phase::Idle);
        // A library that takes nothing.
        ready(&core, Vec::new());
        let file = dir.path().join("a.png");
        write(&file, b"mine");
        core.organizer
            .ready
            .lock()
            .as_mut()
            .unwrap()
            .recognised
            .push(Recognised {
                file: LocalFile {
                    path: file.clone(),
                    size: 4,
                    modified: modified_ms(&std::fs::metadata(&file).unwrap()),
                },
                hash: sha(b"mine"),
                post: "patreon:7:1".into(),
                saved: 1,
                moves: false,
            });
        core.store.refuse("files");
        Organizer::start_remember(&core).unwrap().await;
        let status = core.organizer.status(&core.data_dir);
        assert_eq!(status.phase, Phase::Failed);
        assert!(status.error.unwrap().contains("refused"));
        // A run that breaks off says so.
        ready(&core, Vec::new());
        let source = core.settings().download_dir.clone();
        let _broken = crate::seam::testing::at("organize-remember", source, |_| panic!("broke"));
        Organizer::start_remember(&core).unwrap().await;
        let status = core.organizer.status(&core.data_dir);
        assert!(status.error.unwrap().contains("panicked"));
    }

    /// What is new cannot be told where the library cannot be read.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_scan_of_a_library_that_cannot_be_read_fails() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        creator_with(&server, vec![raw_post("1", "One", b"one", "")]).await;
        let source = dir.path().join("old");
        write(&source.join("a.png"), b"one");
        core.store.sql("DROP TABLE names");
        let status = scan(&core, &source, vec![wanted("7")]).await;
        assert_eq!(status.phase, Phase::Failed, "{status:?}");
    }

    /// A file changed since it was read is not what was said of it.
    #[test]
    fn only_files_as_they_were_read_are_recorded() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        write(&file, b"mine");
        let mut found = Recognised {
            file: LocalFile {
                path: file.clone(),
                size: 4,
                modified: modified_ms(&std::fs::metadata(&file).unwrap()),
            },
            hash: "h".into(),
            post: "patreon:7:1".into(),
            saved: 1,
            moves: false,
        };
        assert_eq!(to_record([&found].into_iter()).len(), 1);
        found.file.size = 5;
        assert!(to_record([&found].into_iter()).is_empty());
        // A name that cannot be written down.
        #[cfg(windows)]
        {
            let odd = dir.path().join(broken_name());
            write(&odd, b"mine");
            found.file.size = 4;
            found.file.modified = modified_ms(&std::fs::metadata(&odd).unwrap());
            found.file.path = odd;
            assert!(to_record([&found].into_iter()).is_empty());
        }
    }

    #[test]
    fn android_moves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        assert_eq!(
            Organizer::hold_downloads(&core, true).err().as_deref(),
            Some("desktop-only")
        );
        assert_eq!(core.engine.hold(), None);
    }

    #[test]
    fn downloads_get_back_the_hold_they_had() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let waiting = Hold::Schedule { opens_at: 5 };
        core.engine.set_hold(Some(waiting.clone()));
        let previous = Organizer::hold_downloads(&core, false).unwrap();
        assert_eq!(previous, Some(waiting.clone()));
        assert_eq!(core.engine.hold(), Some(Hold::Organizing));
        // While files move, the hold stays.
        core.organizer.begin(Phase::Applying).unwrap();
        Organizer::release_downloads(&core, previous.clone());
        assert_eq!(core.engine.hold(), Some(Hold::Organizing));
        assert_eq!(
            Organizer::hold_downloads(&core, false).err().as_deref(),
            Some("busy")
        );
        // Another run's hold is not one to go back to.
        core.organizer.set(|s| s.phase = Phase::Done);
        assert_eq!(Organizer::hold_downloads(&core, false), Ok(None));
        core.engine.set_hold(Some(Hold::Organizing));
        Organizer::release_downloads(&core, previous);
        assert_eq!(core.engine.hold(), Some(waiting));
    }

    #[cfg(windows)]
    #[test]
    fn a_log_that_leads_nowhere_offers_no_undo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let target = dir.path().join("gone");
        std::fs::create_dir_all(&target).unwrap();
        junction(&logs_dir(&core.data_dir).join("5.jsonl"), &target);
        std::fs::remove_dir(&target).unwrap();
        assert_eq!(core.organizer.status(&core.data_dir).undo, None);
        assert!(undo(&core, |_| {}).is_err());
    }

    /// Makes a plan ready as a scan would, to carry out.
    fn ready(core: &Core, moves: Vec<Move>) {
        let settings = core.settings();
        let root = PathBuf::from(&settings.download_dir);
        *core.organizer.ready.lock() = Some(Ready {
            source: root.clone(),
            target: root,
            options: naming_options(&settings),
            plan: Plan {
                moves,
                ..Default::default()
            },
            preview: Preview {
                source: String::new(),
                target: String::new(),
                files: 0,
                moves: Vec::new(),
                in_place: 0,
                duplicates: 0,
                unknown: 0,
                unknown_examples: Vec::new(),
                recognised: 0,
                new_files: 0,
                new_posts: 0,
                creators: Vec::new(),
            },
            recognised: Vec::new(),
            posts: Vec::new(),
        });
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_run_that_cannot_start_says_so_and_lets_downloads_go_on() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let from = dir.path().join("out/a.png");
        write(&from, b"mine");
        ready(&core, vec![step(&from, &dir.path().join("out/to/a.png"))]);
        write(&logs_dir(&core.data_dir), b"in the way");
        Organizer::start_apply(&core).unwrap().await;
        let status = core.organizer.status(&core.data_dir);
        assert_eq!(status.phase, Phase::Failed);
        assert!(status.error.is_some());
        assert_eq!(core.engine.hold(), None);
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
    }

    #[test]
    fn undo_waits_while_the_organizer_is_busy() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let from = dir.path().join("a.png");
        write(&from, b"mine");
        let moves = [step(&from, &dir.path().join("to/a.png"))];
        apply(&core, &moves, &[], &[dir.path()], |_| {}).unwrap();
        core.organizer.begin(Phase::Posts).unwrap();
        assert_eq!(Organizer::start_undo(&core).err().as_deref(), Some("busy"));
        assert!(dir.path().join("to/a.png").exists());
    }

    /// The posts found by a scan, read in full where the listing leaves
    /// files out.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_scan_reads_in_full_the_posts_the_listing_cuts_short() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        let listed = "<p><img src=\"/x\"></p>";
        creator_with(
            &server,
            vec![
                raw_post("1", "One", b"one", listed),
                raw_post("2", "Two", b"two", listed),
            ],
        )
        .await;
        // The first is read in full; the second cannot be, and stays as listed.
        answers(
            &server,
            "/api/v1/patreon/user/7/post/1",
            json_of(raw_post("1", "One", b"one", "")),
        )
        .await;
        answers(
            &server,
            "/api/v1/patreon/user/7/post/2",
            ResponseTemplate::new(404),
        )
        .await;
        let source = dir.path().join("old");
        write(&source.join("first.png"), b"one");
        write(&source.join("second.png"), b"two");
        let status = scan(&core, &source, vec![wanted("7"), wanted("7"), wanted("..")]).await;
        assert_eq!(status.phase, Phase::Ready, "{status:?}");
        let preview = core.organizer.preview().unwrap();
        assert_eq!(preview.moves.len(), 2, "{preview:#?}");
        assert_eq!(preview.creators.len(), 1);
        assert_eq!(preview.creators[0].posts, 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_scan_says_why_nothing_was_found() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        answers(
            &server,
            "/api/v1/patreon/user/7/profile",
            ResponseTemplate::new(404),
        )
        .await;
        let status = scan(&core, dir.path(), vec![wanted("..")]).await;
        assert_eq!(
            (status.phase, status.error.as_deref()),
            (Phase::Failed, Some("no-creators"))
        );
        let status = scan(&core, dir.path(), vec![wanted("7")]).await;
        assert_eq!(status.phase, Phase::Failed);
        assert!(status.error.unwrap().contains("404"));
        assert!(core.organizer.preview().is_none());
        // Its posts cannot be listed, though it is there.
        answers(
            &server,
            "/api/v1/patreon/user/8/profile",
            json_of(json!({"id": "8", "name": "Bel", "service": "patreon"})),
        )
        .await;
        answers(
            &server,
            "/api/v1/patreon/user/8/posts",
            ResponseTemplate::new(400),
        )
        .await;
        let mut named = wanted("8");
        named.name = "Bel".into();
        let status = scan(&core, dir.path(), vec![named]).await;
        assert_eq!(status.phase, Phase::Failed);
        assert!(status.error.unwrap().contains("400"));
        // A folder that is not there is refused before anything starts.
        let gone = text_of(&dir.path().join("gone"));
        assert!(Organizer::start_scan(&core, Some(gone), vec![wanted("8")]).is_err());
        assert!(!core.organizer.status(&core.data_dir).phase.busy());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_scan_can_be_stopped_while_it_reads_posts() {
        let later = |value| json_of(value).set_delay(Duration::from_secs(30));
        let profile = json!({"id": "7", "name": "Aster", "service": "patreon"});
        for slow in ["profile", "post"] {
            let server = MockServer::start().await;
            let dir = tempfile::tempdir().unwrap();
            let core = core_at(dir.path(), &server.uri());
            let asked = if slow == "profile" {
                answers(
                    &server,
                    "/api/v1/patreon/user/7/profile",
                    later(profile.clone()),
                )
                .await;
                "/api/v1/patreon/user/7/profile"
            } else {
                creator_with(&server, vec![raw_post("1", "One", b"one", "<img>")]).await;
                let post = later(raw_post("1", "One", b"one", ""));
                answers(&server, "/api/v1/patreon/user/7/post/1", post).await;
                "/api/v1/patreon/user/7/post/1"
            };
            let run =
                Organizer::start_scan(&core, Some(text_of(dir.path())), vec![wanted("7")]).unwrap();
            let run = tokio::spawn(run);
            tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    let requests = server.received_requests().await.unwrap();
                    if requests.iter().any(|r| r.url.path() == asked) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("the site is asked");
            core.organizer.cancel();
            run.await.unwrap();
            let status = core.organizer.status(&core.data_dir);
            assert_eq!(
                (status.phase, status.error.as_deref()),
                (Phase::Cancelled, Some("cancelled")),
                "{slow}"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_scan_can_be_stopped_while_it_reads_files() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        creator_with(&server, vec![raw_post("1", "One", b"one", "")]).await;
        // Files large enough to be still being read when the stop comes.
        // Stopped during the first one and during the last one.
        for (folder, during) in [("first", "a.png"), ("last", "b.png")] {
            let source = dir.path().join(folder);
            std::fs::create_dir_all(&source).unwrap();
            for name in ["a.png", "b.png"] {
                std::fs::File::create(source.join(name))
                    .unwrap()
                    .set_len(64 << 20)
                    .unwrap();
            }
            let run =
                Organizer::start_scan(&core, Some(text_of(&source)), vec![wanted("7")]).unwrap();
            let run = tokio::spawn(run);
            tokio::time::timeout(Duration::from_secs(60), async {
                while core.organizer.status(&core.data_dir).current != during {
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            })
            .await
            .expect("the file is read");
            core.organizer.cancel();
            run.await.unwrap();
            let status = ended(&core).await;
            assert_eq!(status.phase, Phase::Cancelled, "{during}: {status:?}");
            assert!(core.organizer.preview().is_none());
        }
    }

    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_scan_counts_what_is_at_a_files_place_already() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        core.settings.write().folder_template = "Posts".into();
        core.settings.write().file_template = "{post_id}".into();
        creator_with(
            &server,
            vec![
                raw_post("1", "One", b"one", ""),
                raw_post("2", "Two", b"two", ""),
            ],
        )
        .await;
        let source = dir.path().join("old");
        write(&source.join("first.png"), b"one");
        write(&source.join("second.png"), b"two");
        // One is in its place already (outside the folder looked at), and
        // where the other goes is a link to a folder that is gone.
        let status = scan(&core, &source, vec![wanted("7")]).await;
        assert_eq!(status.phase, Phase::Ready, "{status:?}");
        let places: Vec<String> = {
            let ready = core.organizer.ready.lock();
            ready
                .as_ref()
                .unwrap()
                .plan
                .moves
                .iter()
                .map(|m| text_of(&m.to))
                .collect()
        };
        assert_eq!(places.len(), 2, "{places:?}");
        write(Path::new(&places[0]), b"one");
        let gone = dir.path().join("gone");
        std::fs::create_dir_all(&gone).unwrap();
        junction(Path::new(&places[1]), &gone);
        std::fs::remove_dir(&gone).unwrap();
        scan(&core, &source, vec![wanted("7")]).await;
        let preview = core.organizer.preview().unwrap();
        assert_eq!(preview.duplicates, 1, "{preview:#?}");
        assert_eq!(preview.moves.len(), 1);
        assert!(preview.moves[0].numbered);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_dated_scan_leaves_files_under_the_day_they_have() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        {
            let mut s = core.settings.write();
            s.folder_template = "{date}".into();
            s.file_template = "{post_id}".into();
        }
        creator_with(
            &server,
            vec![
                raw_post("1", "One", b"one", ""),
                raw_post("2", "Two", b"two", ""),
                raw_post("3", "Three", b"three", ""),
                raw_post("4", "Four", b"four", ""),
                raw_post("5", "Five", b"five", ""),
            ],
        )
        .await;
        let out = dir.path().join("out");
        // Where today's names go tells the layout.
        let probe = dir.path().join("probe");
        write(&probe.join("x.png"), b"one");
        scan(&core, &probe, vec![wanted("7")]).await;
        let today = core.organizer.preview().unwrap().moves[0].to.clone();
        let day = today.rsplit('/').nth(1).unwrap().to_string();
        let old = today.replace(&day, "2001-02-03");
        // Saved on another day: in place. A copy of it is not moved again.
        write(&out.join(&old), b"one");
        write(&out.join("copy.png"), b"one");
        // The app knows where another one is, under its day.
        let known = out.join(old.replace("/1.png", "/2.png"));
        write(&known, b"two");
        core.store
            .record_file(&sha(b"two"), "patreon:7:2", &text_of(&known), 1)
            .unwrap();
        // Records that lead nowhere or outside are no help.
        core.store
            .record_file(
                &sha(b"three"),
                "patreon:7:3",
                &text_of(&out.join("gone.png")),
                1,
            )
            .unwrap();
        core.store
            .record_file(
                &sha(b"four"),
                "patreon:7:4",
                &text_of(&probe.join("x.png")),
                1,
            )
            .unwrap();
        let source = dir.path().join("old");
        for (name, bytes) in [
            ("one.png", "one"),
            ("two.png", "two"),
            ("three.png", "three"),
            ("four.png", "four"),
            ("five.png", "five"),
            ("stranger.png", "nobody's"),
        ] {
            write(&source.join(name), bytes.as_bytes());
        }
        // Both folders at once: the one above them.
        let status = scan(&core, dir.path(), vec![wanted("7")]).await;
        assert_eq!(status.phase, Phase::Ready, "{status:?}");
        let preview = core.organizer.preview().unwrap();
        let moved: Vec<&str> = preview.moves.iter().map(|m| m.from.as_str()).collect();
        assert!(!moved.contains(&format!("out/{old}").as_str()), "{moved:?}");
        // The second post's file has its place in the record: only one file
        // may go there, and it goes under that day.
        assert!(
            preview.moves.iter().all(|m| !m.to.ends_with("/2.png")),
            "{preview:#?}"
        );
        assert!(preview.moves.iter().any(|m| m.to.contains(&day)));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn creators_are_looked_up_from_every_kind_of_clue() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        answers(
            &server,
            "/api/v1/creators",
            json_of(json!([
                {"id": "11", "name": "Listed", "service": "fanbox"},
                {"id": "12", "name": "Twice", "service": "fanbox"},
                {"id": "13", "name": "Twice", "service": "fanbox"},
                {"id": "14", "name": "Numbered", "service": "fanbox"},
            ])),
        )
        .await;
        core.store
            .save_watch(&[WatchEntry::new("fanbox", "21", None, "Watched", 1)])
            .unwrap();
        core.store
            .put_favorite(&Favorite::creator("patreon", "22", "Liked", 1))
            .unwrap();
        let mut unnamed = Favorite::creator("patreon", "23", "x", 1);
        unnamed.creator_name = None;
        core.store.put_favorite(&unnamed).unwrap();
        core.store
            .add_history(&crate::store::records::HistoryEntry::sample("none", 1))
            .unwrap();
        let root = dir.path().join("files");
        for rel in [
            "Listed (fanbox)/a.png",
            "14_Numbered/a.png",
            "Liked (patreon)/a.png",
            "21_Watched/a.png",
            "fanbox/21/b.png",
            "gumroad/99/a.png",
            "Twice (fanbox)/a.png",
            "Kemono/Nobody (fanbox)/a.png",
            "Coomer/Nobody (fanbox)/b.png",
            "77_Ghost/a.png",
        ] {
            write(&root.join(rel), b"x");
        }
        for (name, post) in [("known.png", "patreon:22:1"), ("new.png", "patreon:31:1")] {
            write(&root.join(name), name.as_bytes());
            core.store
                .record_file(name, post, &text_of(&root.join(name)), 1)
                .unwrap();
        }
        let found = Organizer::find(&core, Some(text_of(&root))).await.unwrap();
        let mut creators: Vec<(&str, &str, &str, u32, bool)> = found
            .creators
            .iter()
            .map(|c| {
                (
                    c.id.as_str(),
                    c.service.as_str(),
                    c.name.as_str(),
                    c.files,
                    c.recorded,
                )
            })
            .collect();
        creators.sort_unstable();
        assert_eq!(
            creators,
            [
                ("11", "fanbox", "Listed", 1, false),
                ("14", "fanbox", "Numbered", 1, false),
                ("21", "fanbox", "Watched", 2, false),
                ("22", "patreon", "Liked", 2, true),
                ("31", "patreon", "31", 1, true),
                ("99", "gumroad", "99", 1, false),
            ]
        );
        assert_eq!(
            found.unmatched,
            ["77_Ghost", "Nobody (fanbox)", "Twice (fanbox)"]
        );
    }

    /// The app can be closed between a step aside and the step after it:
    /// undo then has a file under a name of the app's own.
    #[cfg(windows)]
    #[test]
    fn a_lone_step_aside_is_taken_back_or_kept_for_later() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let a = root.join("a.png");
        let aside = root.join("a.png.organize-swap");
        write(&aside, b"mine");
        let logs = logs_dir(&core.data_dir);
        std::fs::create_dir_all(&logs).unwrap();
        let log = logs.join("1.jsonl");
        let mut file = new_log(&log, &[&root]).unwrap();
        let mut hop = step(&a, &aside);
        hop.hop = true;
        hop.size = 4;
        hop.modified = modified_ms(&std::fs::metadata(&aside).unwrap());
        write_line(&mut file, &Logged::of(&hop, &aside, None, Vec::new())).unwrap();
        drop(file);
        // Held by another program: it cannot be moved anywhere, so undo can
        // be tried again.
        let held = std::fs::File::options()
            .read(true)
            .share_mode(0)
            .open(&aside)
            .unwrap();
        let report = undo(&core, |_| {}).unwrap();
        drop(held);
        assert_eq!((report.moved, report.failed.len()), (0, 1), "{report:?}");
        assert_eq!(std::fs::read(&aside).unwrap(), b"mine");
        assert!(core.organizer.status(&core.data_dir).undo.is_some());
        // Another file has its name by now: it goes next to it.
        write(&a, b"moved in");
        core.store
            .record_outside("patreon:7:1", "l", "Mega:1", &aside, 4, 1)
            .unwrap();
        let report = undo(&core, |_| {}).unwrap();
        let noted = &core.store.outside_places("Mega:1")[0].path;
        assert_eq!(*noted, text_of(&root.join("a (1).png")));
        assert_eq!(report.failed.len(), 1, "{report:?}");
        assert_eq!(std::fs::read(&a).unwrap(), b"moved in");
        assert_eq!(std::fs::read(root.join("a (1).png")).unwrap(), b"mine");
        assert!(!aside.exists());
    }

    /// A step aside whose line comes after the move it is for leads nowhere.
    #[test]
    fn a_step_aside_logged_out_of_order_is_still_undone() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let [a, t, b] = ["a.png", "t.png", "b.png"].map(|n| root.join(n));
        write(&b, b"one");
        write(&t, b"two");
        let logs = logs_dir(&core.data_dir);
        std::fs::create_dir_all(&logs).unwrap();
        let mut file = new_log(&logs.join("1.jsonl"), &[&root]).unwrap();
        for (from, to, hop) in [(&t, &b, false), (&a, &t, true)] {
            let mut m = step(from, to);
            m.hop = hop;
            m.size = 3;
            m.modified = modified_ms(&std::fs::metadata(to).unwrap());
            write_line(&mut file, &Logged::of(&m, to, None, Vec::new())).unwrap();
        }
        drop(file);
        let report = undo(&core, |_| {}).unwrap();
        assert!(report.failed.is_empty(), "{report:?}");
        assert_eq!(std::fs::read(&a).unwrap(), b"two");
        assert_eq!(std::fs::read(&t).unwrap(), b"one");
        assert!(!b.exists());
    }

    /// A file of a link that undo sends on again after all is noted where it
    /// ends up.
    #[test]
    fn what_is_noted_of_a_linked_file_follows_a_step_taken_again() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let [a, aside, b] = ["a.png", "a.png.organize-swap", "b.png"].map(|n| root.join(n));
        write(&b, b"mine");
        let logs = logs_dir(&core.data_dir);
        std::fs::create_dir_all(&logs).unwrap();
        let mut file = new_log(&logs.join("1.jsonl"), &[&root]).unwrap();
        for (from, to, hop) in [(&a, &aside, true), (&aside, &b, false)] {
            let mut m = step(from, to);
            m.hop = hop;
            m.size = 4;
            m.modified = modified_ms(&std::fs::metadata(&b).unwrap());
            write_line(&mut file, &Logged::of(&m, to, None, Vec::new())).unwrap();
        }
        drop(file);
        core.store
            .record_outside("patreon:7:1", "l", "Mega:1", &b, 4, 1)
            .unwrap();
        // Another file has its first name by now.
        write(&a, b"moved in");
        let report = undo(&core, |_| {}).unwrap();
        assert_eq!(report.failed.len(), 1, "{report:?}");
        assert_eq!(std::fs::read(&b).unwrap(), b"mine");
        assert_eq!(core.store.outside_places("Mega:1")[0].path, text_of(&b));
    }

    /// Windows folders can be told to tell names apart by case (WSL does).
    /// The walk takes two such folders as one, and lists no file twice. Does
    /// nothing where the system cannot set a folder so.
    #[cfg(windows)]
    #[test]
    fn folders_that_differ_only_by_case_list_no_file_twice() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("files");
        std::fs::create_dir_all(&root).unwrap();
        let set = std::process::Command::new("fsutil")
            .args(["file", "setCaseSensitiveInfo"])
            .arg(&root)
            .arg("enable")
            .output();
        if !set.is_ok_and(|o| o.status.success()) {
            return;
        }
        write(&root.join("A/one.png"), b"one");
        write(&root.join("a/two.png"), b"two");
        let found = list_files(&root, &dir.path().join("data"), &CancellationToken::new());
        let folded: HashSet<String> = found.iter().map(|f| fold_path(&f.path)).collect();
        assert_eq!(folded.len(), found.len(), "{found:?}");
        assert!(found.iter().all(|f| f.path.is_file()));
    }

    /// Names with the day: files already under a day stay there, also when
    /// their post is listed by two creators, or one cannot be read.
    #[cfg(windows)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_dated_scan_leaves_a_shared_post_and_unreadable_files_alone() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        {
            let mut s = core.settings.write();
            s.folder_template = "{creator} {date}".into();
            s.file_template = "{filename}".into();
        }
        // One post shown by two creators: it has a place under each name.
        creator_with(&server, vec![raw_post("1", "One", b"one", "")]).await;
        answers(
            &server,
            "/api/v1/patreon/user/8/profile",
            json_of(json!({"id": "8", "name": "Birch", "service": "patreon"})),
        )
        .await;
        answers(
            &server,
            "/api/v1/patreon/user/8/posts",
            json_of(json!([raw_post("1", "One", b"one", "")])),
        )
        .await;
        let out = dir.path().join("out");
        let (first, second) = (
            out.join("Aster 2001-02-03/art.png"),
            out.join("Birch 2001-02-03/art.png"),
        );
        write(&first, b"one");
        write(&second, b"one");
        // The app knows one of them too, and there is a file nobody can read.
        core.store
            .record_file(&sha(b"one"), "patreon:7:1", &text_of(&first), 1)
            .unwrap();
        let held = out.join("held.png");
        write(&held, b"held");
        let lock = lock_log(&held);
        let status = scan(&core, &out, vec![wanted("7"), wanted("8")]).await;
        drop(lock);
        assert_eq!(status.phase, Phase::Ready, "{status:?}");
        let preview = core.organizer.preview().unwrap();
        // Each copy keeps the day in its own name.
        assert!(preview.moves.is_empty(), "{preview:#?}");
        assert_eq!(std::fs::read(&held).unwrap(), b"held");
        assert_eq!(std::fs::read(&second).unwrap(), b"one");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_undo_that_cannot_be_closed_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let from = dir.path().join("out/a.png");
        let to = dir.path().join("out/to/a.png");
        write(&from, b"mine");
        ready(&core, vec![step(&from, &to)]);
        Organizer::start_apply(&core).unwrap().await;
        assert!(to.exists());
        // Something is in the way of the name the finished log takes.
        let logs: Vec<PathBuf> = std::fs::read_dir(logs_dir(&core.data_dir))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        assert_eq!(logs.len(), 1, "{logs:?}");
        let mut done = logs[0].clone().into_os_string();
        done.push(".undone");
        write(&PathBuf::from(done).join("in the way"), b"x");
        Organizer::start_undo(&core).unwrap().await;
        let status = core.organizer.status(&core.data_dir);
        assert_eq!(status.phase, Phase::Failed, "{status:?}");
        assert!(status.error.is_some());
        assert_eq!(core.engine.hold(), None);
        // The file is back where it was.
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
        assert!(!to.exists());
    }

    /// A folder the system gives the user is never removed, even if a log
    /// says the run made it.
    #[test]
    fn undo_never_asks_to_remove_the_users_own_folders() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let root = dir.path().join("files");
        let (from, to) = (root.join("a.png"), root.join("new/a.png"));
        write(&to, b"mine");
        let logs = logs_dir(&core.data_dir);
        std::fs::create_dir_all(&logs).unwrap();
        let mut file = new_log(&logs.join("1.jsonl"), &[&root]).unwrap();
        let mut m = step(&from, &to);
        m.size = 4;
        m.modified = modified_ms(&std::fs::metadata(&to).unwrap());
        let made = vec![dirs::home_dir().unwrap(), root.join("new")];
        write_line(&mut file, &Logged::of(&m, &to, None, made)).unwrap();
        drop(file);
        let report = undo(&core, |_| {}).unwrap();
        assert_eq!((report.moved, report.failed.len()), (1, 0), "{report:?}");
        assert_eq!(std::fs::read(&from).unwrap(), b"mine");
        assert!(!root.join("new").exists());
        assert!(dirs::home_dir().unwrap().is_dir());
    }

    // ------------------------------------- what happens between two lines

    #[test]
    fn a_file_still_being_written_is_not_moved_to_another_drive() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("f.txt");
        write(&from, b"half");
        let _writing = crate::seam::testing::at("organize-copy", from.display(), |from| {
            let mut file = std::fs::File::options().append(true).open(from).unwrap();
            std::io::Write::write_all(&mut file, b" and more").unwrap();
        });
        let to = dir.path().join("b/f.txt");
        let error = move_file_by(&from, &to, &other_drive).unwrap_err();
        assert_eq!(error.to_string(), "the copy is incomplete");
        assert_eq!(std::fs::read(&from).unwrap(), b"half and more");
        assert_eq!(file_names(&dir.path().join("b")), Vec::<String>::new());
    }

    /// Another run begins while this one holds the downloads: this one steps
    /// back and lets them go on.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_run_that_another_beat_to_it_says_busy() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let from = dir.path().join("out/a.png");
        write(&from, b"mine");
        let other = Arc::downgrade(&core);
        let _other =
            crate::seam::testing::at("organize-held", core.data_dir.display(), move |_| {
                let core = other.upgrade().unwrap();
                core.organizer.begin(Phase::Posts).unwrap();
            });
        ready(&core, vec![step(&from, &dir.path().join("out/to/a.png"))]);
        assert_eq!(Organizer::start_apply(&core).err().as_deref(), Some("busy"));
        assert_eq!(core.engine.hold(), None);

        core.organizer.set(|s| s.phase = Phase::Done);
        let moves = [step(&from, &dir.path().join("out/to/a.png"))];
        apply(&core, &moves, &[], &[dir.path()], |_| {}).unwrap();
        assert_eq!(Organizer::start_undo(&core).err().as_deref(), Some("busy"));
        assert_eq!(core.engine.hold(), None);
        assert!(dir.path().join("out/to/a.png").exists());
    }

    #[test]
    fn a_log_emptied_as_it_is_taken_up_has_nothing_to_undo() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path());
        let from = dir.path().join("a.png");
        write(&from, b"mine");
        let moves = [step(&from, &dir.path().join("to/a.png"))];
        apply(&core, &moves, &[], &[dir.path()], |_| {}).unwrap();
        let _emptied = crate::seam::testing::at("undo-read", dir.path().display(), |log| {
            std::fs::write(log, "").unwrap();
        });
        assert_eq!(undo(&core, |_| {}).unwrap_err(), "nothing-to-undo");
        assert!(dir.path().join("to/a.png").exists());
    }

    /// A fault in any step of the organizer ends that run with a message and
    /// lets the downloads go on; no file is lost.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_fault_ends_a_run_with_a_message() {
        let server = MockServer::start().await;
        creator_with(&server, Vec::new()).await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        let root = dir.path().join("out");
        let (from, to) = (root.join("a.png"), root.join("to/a.png"));
        write(&from, b"mine");
        let fault = |name: &'static str, whose: &Path| {
            crate::seam::testing::at(name, whose.display(), move |_| panic!("broke: {name}"))
        };
        {
            let _fault = fault("organize-find", &root);
            let error = Organizer::find(&core, Some(text_of(&root))).await;
            assert!(error.err().unwrap().contains("panicked"));
        }
        let failed = || {
            let status = core.organizer.status(&core.data_dir);
            assert_eq!(status.phase, Phase::Failed);
            let error = status.error.unwrap();
            assert!(error.contains("panicked"), "{error}");
            assert_eq!(core.engine.hold(), None);
            assert_eq!(std::fs::read(&from).unwrap(), b"mine");
        };
        {
            let _fault = fault("organize-plan", &root);
            scan(&core, &root, vec![wanted("7")]).await;
            failed();
        }
        {
            let _fault = fault("organize-apply", &root);
            ready(&core, vec![step(&from, &to)]);
            Organizer::start_apply(&core).unwrap().await;
            failed();
        }
        apply(&core, &[step(&from, &to)], &[], &[&root], |_| {}).unwrap();
        let _fault = fault("organize-undo", &core.data_dir);
        Organizer::start_undo(&core).unwrap().await;
        let status = core.organizer.status(&core.data_dir);
        assert_eq!(status.phase, Phase::Failed);
        assert_eq!(std::fs::read(&to).unwrap(), b"mine");
    }

    /// Two posts sharing a folder, each with an `a.png`: as downloads leave
    /// them, they are in place.
    #[test]
    fn files_named_with_the_id_of_their_post_stay() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let settings = Settings {
            folder_template: "All".into(),
            file_template: "{filename}".into(),
            ..Settings::default()
        };
        let (h1, h2) = ("1".repeat(64), "2".repeat(64));
        let posts = aster_with(vec![
            post_of("11", &[("a.png", Some(&h1))]),
            post_of("22", &[("a.png", Some(&h2))]),
        ]);
        let map = targets(&posts, &naming_options(&settings), 0);
        let planned = |second: &str| {
            let scanned: Vec<Scanned> = [("All/a.png", &h1), (second, &h2)]
                .into_iter()
                .map(|(p, h)| {
                    write(&root.join(p), b"x");
                    Scanned {
                        file: file(&root.join(p)),
                        hash: Some(h.clone()),
                        targets: map[h].clone(),
                        saved: 0,
                    }
                })
                .collect();
            let made = plan(root, root, &scanned, &post_files(&map), &|_, _| false);
            (made.in_place, made.moves.len())
        };
        assert_eq!(planned("All/a [22].png"), (2, 0));
        assert_eq!(planned("All/a [patreon 22].png"), (2, 0));
        assert_eq!(planned("All/a [33].png"), (1, 1));
    }

    /// A numbered name is only in place for a post that can be told.
    #[test]
    fn a_target_no_post_of_the_app_names_is_not_taken_as_there() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let here = root.join("All/a [22].png");
        write(&here, b"x");
        for (path, post) in [("All/a.png", "22"), ("..", "patreon:7:22")] {
            let target = Target {
                path: path.into(),
                post: post.into(),
                title: String::new(),
                creator: String::new(),
            };
            let scanned = [Scanned {
                file: file(&here),
                hash: Some("1".repeat(64)),
                targets: vec![target],
                saved: 0,
            }];
            let made = plan(root, root, &scanned, &HashMap::new(), &|_, _| false);
            assert_eq!(made.in_place, 0, "{path}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn organize_and_undo_know_both_files_two_posts_share() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        creator_with(
            &server,
            vec![
                raw_post("1", "One", b"same", ""),
                raw_post("2", "Two", b"same", ""),
            ],
        )
        .await;
        let out = dir.path().join("out");
        let (first, second) = (out.join("old/a/1.png"), out.join("old/b/1.png"));
        write(&first, b"same");
        write(&second, b"same");
        let h = sha(b"same");
        core.store
            .record_file(&h, "patreon:7:1", &text_of(&first), 1)
            .unwrap();
        core.store
            .record_copy(&h, "patreon:7:2", &text_of(&second), 1)
            .unwrap();
        let known = |core: &Core| {
            let mut all: Vec<String> = core
                .store
                .list_saved_files()
                .into_iter()
                .map(|(f, _)| f.path)
                .filter(|p| Path::new(p).is_file())
                .collect();
            all.sort();
            all.dedup();
            all
        };
        assert_eq!(known(&core).len(), 2);
        let status = scan(&core, &out, vec![wanted("7")]).await;
        assert_eq!(status.phase, Phase::Ready, "{status:?}");
        let preview = core.organizer.preview().unwrap();
        assert_eq!(preview.moves.len(), 2, "{preview:#?}");
        Organizer::start_apply(&core).unwrap().await;
        let after_apply = known(&core);
        Organizer::start_undo(&core).unwrap().await;
        let after_undo = known(&core);
        assert!(first.is_file() && second.is_file(), "both are back");
        assert_eq!(
            (after_apply.len(), after_undo.len()),
            (2, 2),
            "a file on disk is not known any more"
        );
    }

    /// The library was copied to another folder (the old one still there),
    /// and Organize puts the copy in order. The app must follow the moved
    /// file, or deleting the old folder loses it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_library_that_was_copied_is_followed() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        creator_with(&server, vec![raw_post("1", "One", b"mine", "")]).await;
        let (before, out) = (dir.path().join("before"), dir.path().join("out"));
        let (old, copied) = (before.join("x/1.png"), out.join("x/1.png"));
        write(&old, b"mine");
        write(&copied, b"mine");
        let h = sha(b"mine");
        core.store
            .record_file(&h, "patreon:7:1", &text_of(&old), 1)
            .unwrap();
        let status = scan(&core, &out, vec![wanted("7")]).await;
        assert_eq!(status.phase, Phase::Ready, "{status:?}");
        Organizer::start_apply(&core).unwrap().await;
        assert!(!copied.exists(), "it moved");
        std::fs::remove_dir_all(&before).unwrap();
        assert_eq!(
            core.store.known_hashes(std::slice::from_ref(&h)).len(),
            1,
            "the app does not know the file it just organized; it is at {:?}",
            core.store.path_of(&h)
        );
    }
}
