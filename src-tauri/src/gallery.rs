//! The offline library: the images and videos in the download folders, to
//! look through without the site and without the network.
//!
//! It shows what the library recorded and also what is simply in the
//! download folders (saved by another install, before the history was
//! cleared, by the browser extension...), placed by the folder names the app
//! writes: `Site/Creator (service)/date Title [post id]/`.
//!
//! The window gets the files through the `pdl-media` protocol, which serves
//! only files the library recorded (by content hash) or that the last scan
//! of the download folders found (by an id made from path, size and time),
//! never by a path, and only images and videos: a page cannot use it to read
//! anything else on the computer.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::index::{Details, Index};
use crate::inside::{self, Media, Piece};
use crate::library::{download_folders, drive_of, unreachable};
use crate::pawchive::urls::{qualify, split_service, Site};
use crate::store::records::HistoryEntry;
use crate::store::{KnownFile, Store};

const IMAGES: &[&str] = &["png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp", "avif"];
const VIDEOS: &[&str] = &["mp4", "m4v", "webm", "mov", "mkv", "ogv"];
/// Images the thumbnailer can read; others are shown as they are.
#[cfg(not(target_os = "android"))]
const THUMBNAILED: &[&str] = &["png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp"];
/// Longest side of a thumbnail, in pixels (sharp at 2x in the grid).
pub const THUMB_SIZE: u32 = 480;
/// The most one answer returns of a video, so a long one starts at once and
/// seeks without being read whole.
const CHUNK: u64 = 4 * 1024 * 1024;
/// Thumbnails sit on the app's dark grey where an image is transparent.
const BACKDROP: [u8; 3] = [24, 27, 34];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    Image,
    Video,
}

pub fn kind_of(path: &Path) -> Option<MediaKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if IMAGES.contains(&ext.as_str()) {
        Some(MediaKind::Image)
    } else if VIDEOS.contains(&ext.as_str()) {
        Some(MediaKind::Video)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaFile {
    pub hash: String,
    pub name: String,
    pub kind: MediaKind,
    pub size: u64,
    pub path: String,
    pub at: i64,
    /// The ZIP or comic it is in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub archive: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaPost {
    /// `service:creator:post`.
    pub key: String,
    pub service: String,
    pub site: String,
    pub creator_id: String,
    pub post_id: String,
    pub title: String,
    pub creator_name: String,
    /// `service:creator`, or a stand-in for creators known only by a folder.
    pub creator_key: String,
    /// The folder holding the post's files.
    pub folder: String,
    /// When its newest file was saved (epoch ms).
    pub at: i64,
    /// When it was posted, as its folder or files are named (epoch ms).
    pub posted: Option<i64>,
    pub files: Vec<MediaFile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCreator {
    /// `service:creator`.
    pub key: String,
    pub service: String,
    pub site: String,
    pub creator_id: String,
    pub name: String,
    pub posts: u32,
    pub images: u32,
    pub videos: u32,
    pub bytes: u64,
    pub at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Gallery {
    /// Most recently added first.
    pub creators: Vec<MediaCreator>,
    /// Most recently added first.
    pub posts: Vec<MediaPost>,
    pub images: u32,
    pub videos: u32,
    pub bytes: u64,
    /// Recorded images and videos that are no longer on disk.
    pub missing: u32,
    /// Folders of files that cannot be reached: a drive that is not there.
    pub unreachable: Vec<String>,
    /// The folders held more than the app looks through.
    pub cut: bool,
    /// Changes when anything else here does.
    pub revision: String,
    /// Where the missing files were.
    #[serde(skip)]
    pub lost: Vec<String>,
    /// Files found in the folders: their ids and where they are, for serving.
    #[serde(skip)]
    pub found: Vec<(String, Media)>,
    /// What the look at the folders gave for each file.
    #[serde(skip)]
    pub sizes: Sizes,
    /// The texts of its posts, by the posts' keys, for the search.
    #[serde(skip)]
    pub texts: Vec<(String, Found)>,
}

/// An image or video (or a text of a post) found in a download folder, or in
/// an archive there.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub path: PathBuf,
    pub size: u64,
    /// Last change, epoch ms.
    pub modified: i64,
    /// The post its name was given to (`service:creator:post`), when known.
    pub post: Option<String>,
    /// The part of the archive at `path` it is.
    pub piece: Option<Piece>,
}

impl Found {
    /// Its path, as if the archive were a folder with its files in it. (The
    /// folders in an archive say nothing of whose it is.)
    fn unpacked(&self) -> PathBuf {
        let Some(piece) = &self.piece else {
            return self.path.clone();
        };
        self.path
            .with_file_name(stem_of(&self.path))
            .join(name_of(Path::new(&piece.name)))
    }

    /// Where it is, for reading it.
    pub fn media(&self) -> Media {
        Media {
            path: self.path.clone(),
            piece: self.piece.clone(),
        }
    }

    /// Changes when the file does.
    pub fn stamp(&self) -> String {
        format!("{}|{}", self.size, self.modified)
    }

    /// Stands for the file in addresses: from its path, size and time, so
    /// a changed file gets a new one (and a new thumbnail).
    pub fn id(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut key = format!(
            "{}|{}|{}",
            self.path.to_string_lossy(),
            self.size,
            self.modified
        );
        if let Some(piece) = &self.piece {
            key = format!("{key}|{}", piece.name);
        }
        hex::encode(Sha256::digest(key.as_bytes()))
    }
}

/// How deep and how much a scan looks, so a download folder set to a whole
/// drive cannot make it run for ever.
const SCAN_DEPTH: usize = 12;
const SCAN_ENTRIES: usize = 500_000;

/// What the download folders hold.
#[derive(Debug, Clone, Default)]
pub struct Look {
    pub media: Vec<Found>,
    pub archives: Vec<Found>,
    pub texts: Vec<Found>,
    /// There was more than a look goes through.
    pub cut: bool,
    /// Folders that are there and could not be read.
    pub unread: Vec<PathBuf>,
}

impl Look {
    /// Puts what is in the archives of posts beside the files. What an archive
    /// holds is remembered: only a new or changed one is opened. Blocking.
    pub fn open_archives(&mut self, index: &Index) {
        let mut known = index.archives();
        let mut new = Vec::new();
        for archive in std::mem::take(&mut self.archives) {
            let path = archive.path.to_string_lossy().into_owned();
            let stamp = archive.stamp();
            let contents = match known.remove(&path) {
                Some((then, contents)) if then == stamp => contents,
                _ => {
                    // (One that cannot be read now is tried the next time.)
                    let Ok(contents) = inside::list(&archive.path) else {
                        continue;
                    };
                    new.push((path, stamp, contents.clone()));
                    contents
                }
            };
            // A pack of the creator's is a file of the post, not its pictures.
            let named = post_id_of(&stem_of(&archive.path)).is_some();
            if !contents.ours && !named {
                continue;
            }
            let part = |piece: Piece| Found {
                size: piece.size,
                piece: Some(piece),
                ..archive.clone()
            };
            self.media.extend(contents.media.into_iter().map(part));
            self.texts.extend(contents.texts.into_iter().map(part));
        }
        let gone: Vec<String> = known
            .into_keys()
            .filter(|path| !Path::new(path).exists())
            .collect();
        if !new.is_empty() || !gone.is_empty() {
            // (Not kept: read again the next time.)
            let _ = index.keep_archives(&new, &gone);
        }
    }
}

impl Look {
    /// Looks again at these folders only, in place of what was found in them
    /// before: where a download has saved. Blocking.
    pub fn again(&mut self, folders: Vec<PathBuf>) {
        let inside: HashSet<String> = folders.iter().map(|f| fold_path(f)).collect();
        let below = |path: &Path| {
            let path = fold_path(path);
            let mut at = path.as_str();
            while let Some((folder, _)) = at.rsplit_once('/') {
                if inside.contains(folder) {
                    return true;
                }
                at = folder;
            }
            false
        };
        let stays = |f: &Found| !below(&f.path);
        self.media.retain(stays);
        self.archives.retain(stays);
        self.texts.retain(stays);
        self.unread
            .retain(|folder| !inside.contains(&fold_path(folder)) && !below(folder));
        let new = look(&roots(folders));
        self.unread.extend(new.unread);
        self.media.extend(new.media);
        self.archives.extend(new.archives);
        self.texts.extend(new.texts);
        self.cut |= new.cut;
    }

    /// Whose the files are that the library has no record of, by their names.
    pub fn own(&mut self, files: &[(KnownFile, i64)], owner: impl Fn(&Path) -> Option<String>) {
        let recorded = files.iter().map(|(f, _)| fold_path(Path::new(&f.path)));
        let recorded: HashSet<String> = recorded.collect();
        // (An archive has many: it is asked for once.)
        let mut asked: HashMap<PathBuf, Option<String>> = HashMap::new();
        for f in self.media.iter_mut().chain(&mut self.texts) {
            if f.piece.is_some() {
                let known = asked.entry(f.path.clone());
                f.post = known.or_insert_with(|| owner(&f.path)).clone();
            } else if !recorded.contains(&fold_path(&f.path)) {
                f.post = owner(&f.path);
            }
        }
    }
}

/// Sizes of the files, as the look at the folders gave them: to ask for each
/// again would take minutes in a large library. One from elsewhere is asked
/// for; None when it is gone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sizes(HashMap<String, (u64, i64)>);

impl Sizes {
    pub fn of(look: &Look) -> Self {
        let files = look.media.iter().filter(|f| f.piece.is_none());
        Self(
            files
                .map(|f| (fold_path(&f.path), (f.size, f.modified)))
                .collect(),
        )
    }

    pub fn get(&self, path: &Path) -> Option<u64> {
        let known = self.0.get(&fold_path(path));
        known.map(|(size, _)| *size).or_else(|| {
            let meta = std::fs::metadata(path).ok()?;
            meta.is_file().then_some(meta.len())
        })
    }

    /// The last change of a file in the folders, epoch ms.
    pub fn changed(&self, path: &Path) -> Option<i64> {
        self.0.get(&fold_path(path)).map(|(_, modified)| *modified)
    }
}

/// The images and videos under these folders. Blocking.
pub fn scan(roots: &[PathBuf]) -> Vec<Found> {
    look(roots).media
}

/// What is under these folders. Hidden folders (the staging area) and links
/// are skipped. Blocking.
pub fn look(roots: &[PathBuf]) -> Look {
    look_within(roots, SCAN_ENTRIES)
}

/// `look`, at no more than `budget` entries.
fn look_within(roots: &[PathBuf], mut budget: usize) -> Look {
    let mut out = Look::default();
    let mut visited = HashSet::new();
    for root in roots {
        let mut stack = vec![(root.clone(), 0usize)];
        while let Some((dir, depth)) = stack.pop() {
            if !visited.insert(fold_path(&dir)) {
                continue;
            }
            let entries = match std::fs::read_dir(&dir) {
                Ok(entries) => entries,
                Err(e) => {
                    // (One deleted since it was listed holds nothing.)
                    if e.kind() != std::io::ErrorKind::NotFound {
                        out.unread.push(dir);
                    }
                    continue;
                }
            };
            for entry in entries.flatten() {
                if budget == 0 {
                    out.cut = true;
                    return out;
                }
                budget -= 1;
                if entry.file_name().to_string_lossy().starts_with('.') {
                    continue;
                }
                // (What is gone since it was listed is neither.)
                let kind = entry.file_type().ok();
                let path = entry.path();
                if kind.is_some_and(|k| k.is_dir()) {
                    if depth < SCAN_DEPTH && !of_the_system(&path) {
                        stack.push((path, depth + 1));
                    }
                } else if kind.is_some_and(|k| k.is_file()) {
                    let list = if kind_of(&path).is_some() {
                        &mut out.media
                    } else if inside::is_archive(&path) {
                        &mut out.archives
                    } else if crate::words::is_text(&name_of(&path)) {
                        &mut out.texts
                    } else {
                        continue;
                    };
                    list.extend(entry.metadata().ok().map(|meta| {
                        let modified = meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map_or(0, |d| d.as_millis() as i64);
                        Found {
                            path,
                            size: meta.len(),
                            modified,
                            post: None,
                            piece: None,
                        }
                    }));
                }
            }
        }
    }
    out
}

/// A folder of the system's own, which the app may not read and never saves
/// in. A download folder that is a whole drive has some.
fn of_the_system(folder: &Path) -> bool {
    let name = name_of(folder).to_ascii_lowercase();
    match name.as_str() {
        "system volume information" | "$recycle.bin" | "lost+found" => true,
        "data" | "obb" => folder
            .parent()
            .is_some_and(|p| name_of(p).eq_ignore_ascii_case("android")),
        _ => false,
    }
}

/// A path as a comparable string: one kind of slash, and any case where the
/// file system ignores case (Windows, macOS, Android's shared storage). On
/// Linux `Art` and `art` are two folders, and both are scanned.
pub fn fold_path(path: &Path) -> String {
    let any_case = cfg!(any(windows, target_os = "macos", target_os = "android"));
    fold_text(&path.to_string_lossy(), any_case)
}

fn fold_text(path: &str, any_case: bool) -> String {
    let text = path.replace('\\', "/");
    let text = text.trim_end_matches('/');
    if any_case {
        text.to_lowercase()
    } else {
        text.to_string()
    }
}

/// The folders to scan: these, without those inside another, that exist.
pub fn roots(candidates: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut list: Vec<(String, PathBuf)> = candidates
        .into_iter()
        .filter(|p| p.is_absolute() && p.is_dir())
        .map(|p| (fold_path(&p), p))
        .collect();
    list.sort_by(|a, b| a.0.len().cmp(&b.0.len()).then_with(|| a.0.cmp(&b.0)));
    let mut kept: Vec<(String, PathBuf)> = Vec::new();
    for (key, path) in list {
        let inside = kept
            .iter()
            .any(|(k, _)| key == *k || key.starts_with(&format!("{k}/")));
        if !inside {
            kept.push((key, path));
        }
    }
    kept.into_iter().map(|(_, p)| p).collect()
}

/// The name of an archive without its ending, and without the number of its
/// part: "Set [5] (part 2).zip" -> "Set [5]".
fn stem_of(archive: &Path) -> String {
    let stem = archive.file_stem().unwrap_or_default().to_string_lossy();
    let part = stem
        .strip_suffix(')')
        .and_then(|s| s.rsplit_once(" (part "));
    match part {
        Some((name, n)) if n.bytes().all(|b| b.is_ascii_digit()) => name.to_string(),
        _ => stem.into_owned(),
    }
}

/// "Aster Vale - 2026-11-23 Bull" -> "2026-11-23 Bull", as archives are named.
fn without_creator<'a>(name: &'a str, creator: &str) -> &'a str {
    let rest = name.strip_prefix(creator);
    rest.and_then(|r| r.strip_prefix(" - ")).unwrap_or(name)
}

/// "... [175803858]" -> "175803858".
fn post_id_of(name: &str) -> Option<&str> {
    let inner = name.trim().strip_suffix(']')?;
    let id = &inner[inner.rfind('[')? + 1..];
    (!id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
    .then_some(id)
}

/// "Aster Vale (patreon)" -> ("Aster Vale", "patreon").
pub(crate) fn creator_and_service(name: &str) -> Option<(String, String)> {
    let inner = name.trim().strip_suffix(')')?;
    let open = inner.rfind(" (")?;
    let service = &inner[open + 2..];
    let ok = (2..=32).contains(&service.len())
        && service
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    let creator = inner[..open].trim();
    (ok && !creator.is_empty()).then(|| (creator.to_string(), service.to_ascii_lowercase()))
}

/// Where a found file belongs, read from its folders.
#[derive(Debug, PartialEq)]
struct Place {
    /// The qualified service (`fanbox`, `fanbox@kemono`), when known.
    service: Option<String>,
    site: Option<Site>,
    creator: Option<String>,
    post_id: Option<String>,
    title: String,
    folder: PathBuf,
    creator_folder: Option<PathBuf>,
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn place_of(file: &Path) -> Place {
    // The post folder is the nearest one named like a post (files of
    // unpacked archives and outside links sit a level or two below it).
    let mut post_folder = None;
    let mut dir = file.parent();
    for _ in 0..4 {
        let Some(d) = dir else { break };
        if post_id_of(&name_of(d)).is_some() {
            post_folder = Some(d);
            break;
        }
        dir = d.parent();
    }
    match post_folder {
        Some(folder) => {
            let name = name_of(folder);
            let post_id = post_id_of(&name).map(str::to_string);
            let creator_dir = folder.parent();
            let creator = creator_dir.and_then(|d| creator_and_service(&name_of(d)));
            let site = creator_dir
                .and_then(Path::parent)
                .and_then(|d| Site::parse(&name_of(d)));
            let service = creator
                .as_ref()
                .map(|(_, s)| qualify(site.unwrap_or_default(), s));
            let title = title_from_folder(&name, post_id.as_deref().unwrap_or(""));
            Place {
                service,
                site: creator.as_ref().map(|_| site.unwrap_or_default()),
                creator: creator.map(|(c, _)| c),
                post_id,
                title: if title.is_empty() { name } else { title },
                folder: folder.to_path_buf(),
                creator_folder: creator_dir.map(Path::to_path_buf),
            }
        }
        None => {
            let folder = file.parent().unwrap_or(file).to_path_buf();
            let parent = folder.parent().map(Path::to_path_buf);
            // One folder for all posts of a creator.
            if let Some((creator, service)) = creator_and_service(&name_of(&folder)) {
                let site = parent.as_deref().and_then(|d| Site::parse(&name_of(d)));
                let site = site.unwrap_or_default();
                return Place {
                    service: Some(qualify(site, &service)),
                    site: Some(site),
                    creator: Some(creator),
                    post_id: None,
                    title: name_of(&folder),
                    creator_folder: Some(folder.clone()),
                    folder,
                };
            }
            // Not laid out by the app: one group per folder.
            Place {
                service: None,
                site: None,
                creator: parent.as_deref().map(name_of).filter(|n| !n.is_empty()),
                post_id: None,
                title: name_of(&folder),
                folder,
                creator_folder: parent,
            }
        }
    }
}

/// "2026-11-23 Bull (Bull) [175803858]" -> "Bull (Bull)", the default
/// folder name of a post; anything else is kept as it is.
fn title_from_folder(folder: &str, post_id: &str) -> String {
    let mut name = folder.trim();
    if let Some(rest) = name.strip_suffix(&format!("[{post_id}]")) {
        name = rest.trim_end();
    }
    if let Some(day) = day_of(name) {
        name = name[day.len()..].strip_prefix(' ').unwrap_or(name);
    }
    name.trim().to_string()
}

/// "2026-11-23 Bull" -> "2026-11-23".
fn day_of(name: &str) -> Option<&str> {
    let day = name.get(..10)?;
    let is_day = day.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 => b == b'-',
        _ => b.is_ascii_digit(),
    });
    is_day.then_some(day)
}

/// The day a post's folder or file is named with, at noon (epoch ms).
fn posted_of(name: &str) -> Option<i64> {
    let noon = format!("{}T12:00:00", day_of(name)?);
    let noon: chrono::NaiveDateTime = noon.parse().ok()?;
    Some(noon.and_utc().timestamp_millis())
}

/// The day a post was posted, from its folder or this file of it.
fn tell_day(post: &mut MediaPost, file: impl AsRef<Path>) {
    if post.posted.is_none() {
        let folder = name_of(Path::new(&post.folder));
        post.posted = posted_of(&folder).or_else(|| posted_of(&name_of(file.as_ref())));
    }
}

/// "Aster Vale (patreon)" -> "Aster Vale", only when it ends with the service.
fn creator_from_folder(folder: &str, service: &str) -> Option<String> {
    let name = folder
        .trim()
        .strip_suffix(&format!("({service})"))?
        .trim_end();
    (!name.is_empty()).then(|| name.to_string())
}

/// Groups the recorded files into posts and creators, with the names the
/// history knows (or the folder names when it does not). `size_of` answers
/// None for a file that is no longer there.
/// Groups the recorded files and the ones found in the folders into posts
/// and creators, with the names the history and the watchlist know (or the
/// folder names when they do not). `size_of` answers None for a recorded
/// file that is no longer there. `known` lists creators as (qualified
/// service, id, name), to match folders to creators.
pub fn build(
    files: &[(KnownFile, i64)],
    history: &[HistoryEntry],
    known: &[(String, String, String)],
    found: &[Found],
    size_of: impl Fn(&Path) -> Option<u64>,
) -> Gallery {
    build_with(files, history, known, (found, &[]), size_of)
}

/// `build`, with the texts of the posts beside the files that were found.
pub fn build_with(
    files: &[(KnownFile, i64)],
    history: &[HistoryEntry],
    known: &[(String, String, String)],
    (found, texts): (&[Found], &[Found]),
    size_of: impl Fn(&Path) -> Option<u64>,
) -> Gallery {
    let mut creator_names: HashMap<String, String> = HashMap::new();
    let mut post_titles: HashMap<String, String> = HashMap::new();
    for h in history {
        for c in h.named() {
            creator_names
                .entry(format!("{}:{}", c.service, c.id))
                .or_insert_with(|| c.name.clone());
        }
        // A download of one post is named after the post.
        let named_after_creator = h.creator.as_ref().is_some_and(|c| c.name == h.title);
        if let [only] = h.refs.as_slice() {
            if !named_after_creator && !h.title.trim().is_empty() {
                post_titles
                    .entry(only.key())
                    .or_insert_with(|| h.title.clone());
            }
        }
    }

    let mut gallery = Gallery::default();
    let mut posts: BTreeMap<String, MediaPost> = BTreeMap::new();
    for (f, at) in files {
        let path = Path::new(&f.path);
        let Some(kind) = kind_of(path) else {
            continue;
        };
        let mut parts = f.post.splitn(3, ':');
        let (Some(service), Some(creator_id), Some(post_id)) =
            (parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        let Some(size) = size_of(path) else {
            gallery.missing += 1;
            gallery.lost.push(f.path.clone());
            continue;
        };
        let parent = path.parent();
        let post = posts.entry(f.post.clone()).or_insert_with(|| {
            let (site, bare) = split_service(service);
            let folder_name = |p: Option<&Path>| {
                p.and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            };
            let title = post_titles.get(&f.post).cloned().unwrap_or_else(|| {
                let folder = folder_name(parent);
                // A folder for all posts of a creator says nothing of this one.
                match creator_and_service(&folder) {
                    Some(_) => String::new(),
                    None => title_from_folder(&folder, post_id),
                }
            });
            let creator_name = creator_names
                .get(&format!("{service}:{creator_id}"))
                .cloned()
                .or_else(|| creator_from_folder(&folder_name(parent.and_then(Path::parent)), bare))
                .or_else(|| creator_from_folder(&folder_name(parent), bare))
                .unwrap_or_else(|| creator_id.to_string());
            MediaPost {
                key: f.post.clone(),
                creator_key: format!("{service}:{creator_id}"),
                service: service.to_string(),
                site: site.id().to_string(),
                creator_id: creator_id.to_string(),
                post_id: post_id.to_string(),
                title: if title.is_empty() {
                    post_id.to_string()
                } else {
                    title
                },
                creator_name,
                folder: parent
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                at: 0,
                posted: None,
                files: vec![],
            }
        });
        post.at = post.at.max(*at);
        tell_day(post, &f.path);
        post.files.push(MediaFile {
            hash: f.hash.clone(),
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            kind,
            size,
            path: f.path.clone(),
            at: *at,
            archive: None,
        });
        match kind {
            MediaKind::Image => gallery.images += 1,
            MediaKind::Video => gallery.videos += 1,
        }
        gallery.bytes += size;
    }

    // Files in the folders the library has no record of: placed by their
    // folder names and joined to the recorded post or creator they belong to.
    let mut recorded: HashSet<String> = HashSet::new();
    // When what is in an archive was saved.
    let mut archived: HashMap<String, i64> = HashMap::new();
    for (f, at) in files {
        let path = Path::new(&f.path);
        if inside::is_archive(path) {
            let saved = archived.entry(fold_path(path)).or_default();
            *saved = (*saved).max(*at);
        } else {
            recorded.insert(fold_path(path));
        }
    }
    let fold = |s: &str| s.trim().to_lowercase();
    let mut creator_ids: HashMap<(String, String), String> = HashMap::new();
    for (service, id, name) in known {
        creator_ids
            .entry((service.clone(), fold(name)))
            .or_insert_with(|| id.clone());
    }
    for h in history {
        if let Some(c) = &h.creator {
            creator_ids
                .entry((c.service.clone(), fold(&c.name)))
                .or_insert_with(|| c.id.clone());
        }
    }
    for p in posts.values() {
        creator_ids
            .entry((p.service.clone(), fold(&p.creator_name)))
            .or_insert_with(|| p.creator_id.clone());
    }
    let recorded_posts: HashMap<(String, String), String> = posts
        .values()
        .map(|p| ((p.service.clone(), p.post_id.clone()), p.key.clone()))
        .collect();
    // Which post a file is of, and how that is called.
    let settle = |f: &Found| {
        let mut place = place_of(&f.unpacked());
        if f.piece.is_some() {
            let creator = place.creator.clone().unwrap_or_default();
            place.title = title_from_folder(without_creator(&place.title, &creator), "");
        }
        // The post its name belongs to says more than any folder.
        let owner = f.post.as_deref().and_then(|p| {
            let (creator, post_id) = p.rsplit_once(':')?;
            let (service, id) = creator.split_once(':')?;
            Some((service.to_string(), id.to_string(), post_id.to_string()))
        });
        if let Some((service, id, post_id)) = &owner {
            place.site = Some(split_service(service).0);
            place.service = Some(service.clone());
            place.post_id = Some(post_id.clone());
            place.creator = creator_names
                .get(&format!("{service}:{id}"))
                .cloned()
                .or(place.creator);
            if let Some(title) = post_titles.get(&format!("{service}:{id}:{post_id}")) {
                place.title = title.clone();
            } else if place.creator_folder.as_ref() == Some(&place.folder) {
                place.title = post_id.clone();
            }
        }
        let creator_name = place.creator.clone().unwrap_or_default();
        let creator_id = match &place.service {
            _ if owner.is_some() => owner.map(|(_, id, _)| id).unwrap_or_default(),
            Some(service) => creator_ids
                .get(&(service.clone(), fold(&creator_name)))
                .cloned()
                .unwrap_or_default(),
            None => String::new(),
        };
        let folder_key = |p: &Path| format!("folder:{}", fold_path(p));
        let key = match (&place.service, &place.post_id) {
            (Some(service), Some(post_id)) => recorded_posts
                .get(&(service.clone(), post_id.clone()))
                .cloned()
                .unwrap_or_else(|| {
                    if creator_id.is_empty() {
                        format!("folder:{service}:{}:{post_id}", fold(&creator_name))
                    } else {
                        format!("{service}:{creator_id}:{post_id}")
                    }
                }),
            _ => folder_key(&place.folder),
        };
        (key, place, creator_id, creator_name)
    };
    let folder_key = |p: &Path| format!("folder:{}", fold_path(p));
    for f in found {
        let path = fold_path(&f.path);
        if f.piece.is_none() && recorded.contains(&path) {
            continue;
        }
        let whole = f.unpacked();
        let Some(kind) = kind_of(&whole) else {
            continue;
        };
        let (key, place, creator_id, creator_name) = settle(f);
        let post = posts.entry(key.clone()).or_insert_with(|| {
            let service = place.service.clone().unwrap_or_default();
            let creator_key = if !creator_id.is_empty() {
                format!("{service}:{creator_id}")
            } else if !service.is_empty() {
                format!("folder:{service}:{}", fold(&creator_name))
            } else {
                place
                    .creator_folder
                    .as_deref()
                    .map(folder_key)
                    .unwrap_or_else(|| folder_key(&place.folder))
            };
            MediaPost {
                key: key.clone(),
                creator_key,
                site: place.site.map(|s| s.id().to_string()).unwrap_or_default(),
                service,
                creator_id: creator_id.clone(),
                post_id: place.post_id.clone().unwrap_or_default(),
                title: place.title.clone(),
                creator_name: if creator_name.is_empty() {
                    let folder = place.creator_folder.as_deref().map(name_of);
                    folder.unwrap_or_else(|| place.title.clone())
                } else {
                    creator_name.clone()
                },
                folder: match &f.piece {
                    Some(_) => f.path.parent().unwrap_or(&f.path),
                    None => &place.folder,
                }
                .to_string_lossy()
                .into_owned(),
                at: 0,
                posted: None,
                files: vec![],
            }
        });
        let at = match &f.piece {
            Some(_) => archived.get(&path).copied().unwrap_or(f.modified),
            None => f.modified,
        };
        post.at = post.at.max(at);
        match &f.piece {
            Some(_) => {
                let stem = stem_of(&f.path);
                let day = posted_of(without_creator(&stem, &post.creator_name));
                post.posted = post.posted.or(day);
            }
            None => tell_day(post, &f.path),
        }
        let id = f.id();
        let archive = || f.path.to_string_lossy().into_owned();
        post.files.push(MediaFile {
            hash: id.clone(),
            name: name_of(&whole),
            kind,
            size: f.size,
            path: match &f.piece {
                Some(piece) => format!("{}/{}", archive(), piece.name),
                None => archive(),
            },
            at,
            archive: f.piece.is_some().then(archive),
        });
        gallery.found.push((id, f.media()));
        match kind {
            MediaKind::Image => gallery.images += 1,
            MediaKind::Video => gallery.videos += 1,
        }
        gallery.bytes += f.size;
    }

    for f in texts {
        let key = match &f.post {
            Some(post) => post.clone(),
            None => settle(f).0,
        };
        if posts.contains_key(&key) {
            gallery.texts.push((key, f.clone()));
        }
    }

    let mut creators: BTreeMap<String, MediaCreator> = BTreeMap::new();
    let mut posts: Vec<MediaPost> = posts.into_values().collect();
    for post in &mut posts {
        // (One key for each file: one for every comparison took long.)
        post.files.sort_by_cached_key(|f| natural(&f.name));
        let c = creators
            .entry(post.creator_key.clone())
            .or_insert_with(|| MediaCreator {
                key: post.creator_key.clone(),
                service: post.service.clone(),
                site: post.site.clone(),
                creator_id: post.creator_id.clone(),
                name: post.creator_name.clone(),
                posts: 0,
                images: 0,
                videos: 0,
                bytes: 0,
                at: 0,
            });
        c.posts += 1;
        c.at = c.at.max(post.at);
        for f in &post.files {
            c.bytes += f.size;
            match f.kind {
                MediaKind::Image => c.images += 1,
                MediaKind::Video => c.videos += 1,
            }
        }
    }
    posts.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.key.cmp(&b.key)));
    let mut creators: Vec<MediaCreator> = creators.into_values().collect();
    creators.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.name.cmp(&b.name)));
    gallery.posts = posts;
    gallery.creators = creators;
    gallery
}

/// The folders the Library looks in: the download folder, and the folders of
/// past downloads (an earlier download folder, say), for what the library does
/// not know.
pub fn folders(history: &[HistoryEntry], download_dir: &str) -> Vec<PathBuf> {
    let mut candidates = vec![PathBuf::from(download_dir)];
    candidates.extend(
        history
            .iter()
            .filter(|h| !h.folder.is_empty())
            .map(|h| PathBuf::from(&h.folder)),
    );
    seam!("gallery", candidates[0].display());
    roots(candidates)
}

/// What the Library holds: what is recorded and what is in the download
/// folders, with the pictures in archives. Blocking.
pub fn of_library(store: &Store, download_dir: String) -> Gallery {
    let history = store.list_history();
    let look = look(&folders(&history, &download_dir));
    of_look(store, &download_dir, &history, look)
}

/// `of_library`, of a look at the folders that was taken already. Blocking.
pub fn of_look(
    store: &Store,
    download_dir: &str,
    history: &[HistoryEntry],
    mut look: Look,
) -> Gallery {
    let files = store.list_known_files_with_time();
    let known: Vec<(String, String, String)> = store
        .list_watch()
        .into_iter()
        .map(|w| (w.service, w.creator_id, w.name))
        .collect();
    let archives = look.archives.iter().map(|a| fold_path(&a.path));
    let archives: HashSet<String> = archives.collect();
    look.open_archives(&store.index);
    let sizes = Sizes::of(&look);
    look.own(&files, store.owners());
    let found = (&look.media[..], &look.texts[..]);
    // (A file on a drive that is not there is not asked for: a share that is
    // gone can take a long while to say so, each time.)
    let drives: RefCell<HashMap<PathBuf, bool>> = Default::default();
    let away = |path: &Path| {
        drive_of(path).is_some_and(|drive| {
            let mut drives = drives.borrow_mut();
            let known = drives.entry(drive);
            *known.or_insert_with_key(|d| std::fs::metadata(d).is_err())
        })
    };
    let size_of = |p: &Path| {
        sizes
            .0
            .get(&fold_path(p))
            .map(|(size, _)| *size)
            .or_else(|| if away(p) { None } else { sizes.get(p) })
    };
    let mut gallery = build_with(&files, history, &known, found, size_of);
    name_posts(&mut gallery, &store.index.details());
    let mut ours = download_folders(store, download_dir);
    // (Each download into a chosen folder names it again.)
    ours.sort();
    ours.dedup();
    let mut lost: BTreeSet<PathBuf> = gallery.lost.iter().map(PathBuf::from).collect();
    // A comic or ZIP that is gone is not listed as lost: it is no picture.
    let records = files.iter().map(|(f, _)| Path::new(&f.path));
    let gone = records.filter(|p| inside::is_archive(p) && !archives.contains(&fold_path(p)));
    lost.extend(gone.map(Path::to_path_buf));
    // Folders that downloads saved in and that are not there now: what else
    // was in them is not known. (One that was only deleted is not named: what
    // it was in can still be read.)
    let saved_in = history.iter().filter(|h| !h.folder.is_empty());
    let saved_in: BTreeSet<&Path> = saved_in.map(|h| Path::new(&h.folder)).collect();
    let not_there = saved_in.into_iter().filter(|f| away(f) || !f.is_dir());
    lost.extend(not_there.map(|f| f.join("any")));
    // (Of a drive that is not there nothing is known, so it is asked for too.)
    let usual = Path::new(download_dir).join("any");
    if away(&usual) {
        lost.insert(usual);
    }
    gallery.unreachable = unreachable(lost.iter().map(PathBuf::as_path), &ours);
    let unread = look.unread.iter();
    let unread = unread.map(|f| f.to_string_lossy().into_owned());
    gallery.unreachable.extend(unread);
    gallery.unreachable.sort();
    gallery.unreachable.dedup();
    gallery.cut = look.cut;
    gallery.sizes = sizes;
    gallery
}

/// Gives posts the titles and days of the site, where they are known: a folder
/// cannot be called everything a post is.
pub fn name_posts(gallery: &mut Gallery, details: &HashMap<String, Details>) {
    for post in &mut gallery.posts {
        let Some(site) = details.get(&post.key) else {
            continue;
        };
        if !site.title.is_empty() {
            post.title.clone_from(&site.title);
        }
        post.posted = site.posted.or(post.posted);
    }
}

/// What names are sorted by, so that "2.png" comes before "10.png", as people
/// number files.
fn natural(name: &str) -> Vec<(String, u64)> {
    let mut out = vec![];
    let mut text = String::new();
    let mut digits = String::new();
    for ch in name.to_lowercase().chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else {
            if !digits.is_empty() {
                out.push((
                    std::mem::take(&mut text),
                    digits.parse().unwrap_or(u64::MAX),
                ));
                digits.clear();
            }
            text.push(ch);
        }
    }
    out.push((text, digits.parse().unwrap_or(0)));
    out
}

// ------------------------------------------------------------------ serving

/// An answer of the `pdl-media` protocol.
#[derive(Debug)]
pub struct Served {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

impl Served {
    fn status(status: u16) -> Self {
        Served {
            status,
            headers: vec![],
            body: vec![],
        }
    }
}

pub fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn mime(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "ogv" => "video/ogg",
        _ => "application/octet-stream",
    }
}

/// What a Range header asks of a file of `len` bytes. At most CHUNK bytes
/// are answered at a time, whatever was asked: a player asking for
/// `bytes=0-` and its full length must not read a 4 GB video into memory. It
/// asks again for the rest, as with any partial answer.
#[derive(Debug, PartialEq, Eq)]
enum Range {
    /// These bytes, at most CHUNK of them.
    Span(u64, u64),
    /// A well-formed range that lies past the end: 416.
    Unsatisfiable,
    /// Not a range this server reads (another unit, a typo, `5-2`): ignored,
    /// as if no range was asked (RFC 9110, 14.2).
    Unreadable,
}

fn read_range(header: &str, len: u64) -> Range {
    let Some(spec) = header.trim().strip_prefix("bytes=") else {
        return Range::Unreadable;
    };
    let Some((start, end)) = spec.split(',').next().and_then(|s| s.split_once('-')) else {
        return Range::Unreadable;
    };
    let (start, end) = (start.trim(), end.trim());
    if start.is_empty() {
        // The last N bytes.
        let Ok(n) = end.parse::<u64>() else {
            return Range::Unreadable;
        };
        if n == 0 || len == 0 {
            return Range::Unsatisfiable;
        }
        return Range::Span(len.saturating_sub(n.min(CHUNK)), len - 1);
    }
    let Ok(start) = start.parse::<u64>() else {
        return Range::Unreadable;
    };
    let end = match end {
        "" => None,
        // A last byte too big to be a number is still "to the end".
        e if e.bytes().all(|b| b.is_ascii_digit()) => Some(e.parse::<u64>().unwrap_or(u64::MAX)),
        _ => return Range::Unreadable,
    };
    if end.is_some_and(|e| e < start) {
        return Range::Unreadable;
    }
    if start >= len {
        return Range::Unsatisfiable;
    }
    let most = start.saturating_add(CHUNK).min(len) - 1;
    Range::Span(start, end.map_or(most, |e| e.min(most)))
}

/// What a file that cannot be read is answered with: without the memory for
/// it (now), or broken.
fn status_of(error: std::io::ErrorKind) -> u16 {
    if error == std::io::ErrorKind::OutOfMemory {
        503
    } else {
        500
    }
}

/// Reads `want` bytes at `start`, failing rather than aborting the app when
/// the memory is not there. Stops early (and fails) if the file shrank.
pub(crate) fn read_exactly(path: &Path, start: u64, want: u64) -> std::io::Result<Vec<u8>> {
    let size = usize::try_from(want).map_err(|_| std::io::ErrorKind::OutOfMemory)?;
    let mut buf = Vec::new();
    buf.try_reserve_exact(size)
        .map_err(|_| std::io::ErrorKind::OutOfMemory)?;
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(start))?;
    // Never more than was measured, even if the file grew since.
    file.take(want).read_to_end(&mut buf)?;
    if buf.len() != size {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    Ok(buf)
}

/// A video longer than this, asked for without a range, gets its first
/// chunk as a partial answer instead of being read whole: the player then
/// asks for the rest by ranges. A short one is simply answered whole.
const WHOLE_VIDEO: u64 = CHUNK * 4;
/// The biggest file answered whole. An image has to be (`<img>` never asks
/// for a range, so a part or a refusal is a broken picture), and no window
/// shows one bigger than this; past it, a file is more likely not what its
/// name says, and reading it would only take the app's memory.
const WHOLE_MAX: u64 = 1024 * 1024 * 1024;
/// Big files read whole at the same time: more wait their turn, so a grid
/// of large pictures opening at once cannot add up to gigabytes in memory.
const BIG_READS_AT_ONCE: usize = 2;

static BIG_READS: std::sync::Mutex<usize> = std::sync::Mutex::new(0);
static BIG_READ_FREED: std::sync::Condvar = std::sync::Condvar::new();
/// How often a reader had to wait.
#[cfg(test)]
static BIG_WAITS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A turn to read a big file whole; it ends when dropped.
struct BigRead;

impl BigRead {
    fn wait() -> Self {
        let mut busy = BIG_READS.lock().unwrap_or_else(|e| e.into_inner());
        while *busy >= BIG_READS_AT_ONCE {
            #[cfg(test)]
            BIG_WAITS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            busy = BIG_READ_FREED.wait(busy).unwrap_or_else(|e| e.into_inner());
        }
        *busy += 1;
        BigRead
    }
}

impl Drop for BigRead {
    fn drop(&mut self) {
        let mut busy = BIG_READS.lock().unwrap_or_else(|e| e.into_inner());
        *busy -= 1;
        BIG_READ_FREED.notify_one();
    }
}

/// Serves a recorded file: a piece of it when a range is asked, the start
/// of a long video, or the whole of anything else.
pub fn serve_file(media: &Media, range: Option<&str>) -> Served {
    let Some(kind) = kind_of(media.name()) else {
        return Served::status(403);
    };
    let Ok(len) = media.size() else {
        return Served::status(404);
    };
    let mut headers = vec![
        ("Content-Type", mime(media.name()).to_string()),
        ("Accept-Ranges", "bytes".to_string()),
        // The address is the file's content hash, so it never changes.
        ("Cache-Control", "max-age=31536000, immutable".to_string()),
    ];
    let wanted = match range.map(|r| read_range(r, len)) {
        Some(Range::Span(start, end)) => Some((start, end)),
        Some(Range::Unsatisfiable) => {
            headers.push(("Content-Range", format!("bytes */{len}")));
            return Served {
                status: 416,
                headers,
                body: vec![],
            };
        }
        // A long video without a (readable) range: answer with its start,
        // the player asks for the rest.
        Some(Range::Unreadable) | None if kind == MediaKind::Video && len > WHOLE_VIDEO => {
            Some((0, CHUNK - 1))
        }
        Some(Range::Unreadable) | None => None,
    };
    let failed = |e: std::io::Error| Served::status(status_of(e.kind()));
    match wanted {
        Some((start, end)) => match media.read(start, end - start + 1) {
            Ok(body) => {
                headers.push(("Content-Range", format!("bytes {start}-{end}/{len}")));
                Served {
                    status: 206,
                    headers,
                    body,
                }
            }
            Err(e) => failed(e),
        },
        None if len > WHOLE_MAX => Served {
            status: 413,
            headers,
            body: vec![],
        },
        None => {
            let _turn = (len > WHOLE_VIDEO).then(BigRead::wait);
            match media.read(0, len) {
                Ok(body) => Served {
                    status: 200,
                    headers,
                    body,
                },
                Err(e) => failed(e),
            }
        }
    }
}

/// Whether this picture moves (GIF, animated WebP): a copy of it would not.
#[cfg(any(target_os = "android", test))]
pub fn is_animated(path: &Path) -> bool {
    let mut head = Vec::new();
    let read = File::open(path).and_then(|f| f.take(21).read_to_end(&mut head));
    let extended = |h: &[u8]| h.starts_with(b"RIFF") && h[8..16] == *b"WEBPVP8X" && h[20] & 2 != 0;
    read.is_ok() && (head.starts_with(b"GIF8") || (head.len() == 21 && extended(&head)))
}

/// Removes what a run that was cut short left half done in the thumbnails'
/// folder. For the start of the app, before any is made.
pub fn tidy_thumbs(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with('.') {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Where the thumbnail of a file is kept.
pub fn thumb_path(dir: &Path, hash: &str) -> PathBuf {
    dir.join(format!("{}.jpg", hash.to_ascii_lowercase()))
}

/// Whether a thumbnail can be made of this file.
pub fn can_thumbnail(path: &Path) -> bool {
    // Android makes them of whatever it can show, videos too.
    #[cfg(target_os = "android")]
    return kind_of(path).is_some();
    #[cfg(not(target_os = "android"))]
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| THUMBNAILED.contains(&e.to_ascii_lowercase().as_str()))
}

/// Makes a JPEG thumbnail (THUMB_SIZE on its longest side). Blocking.
pub fn make_thumbnail(src: &Media, dest: &Path) -> Result<(), String> {
    match src.piece {
        None => {
            let file = File::open(&src.path).map_err(|e| e.to_string())?;
            shrink(std::io::BufReader::new(file), dest)
        }
        Some(_) => {
            let bytes = src.whole().map_err(|e| e.to_string())?;
            shrink(std::io::Cursor::new(bytes), dest)
        }
    }
}

/// A decoder for a picture, within the memory a picture may take.
pub(crate) fn decoder<'a>(
    src: impl std::io::BufRead + Seek + 'a,
) -> Result<impl image::ImageDecoder + 'a, String> {
    use image::ImageDecoder;
    const MOST_MEMORY: u64 = 512 * 1024 * 1024;
    let mut reader = image::ImageReader::new(src)
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    // A decompression bomb (a small file that claims a huge picture) is
    // refused by the memory it would take, not by its sides: a long comic
    // strip (800 x 30000) is an ordinary picture here.
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MOST_MEMORY);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    if decoder.total_bytes() > MOST_MEMORY {
        return Err("too large".into());
    }
    Ok(decoder)
}

/// The picture, standing as it was taken.
pub(crate) fn upright(
    mut decoder: impl image::ImageDecoder,
) -> Result<image::DynamicImage, String> {
    use image::metadata::Orientation;
    // A camera writes how it was held beside the picture.
    let way = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    image.apply_orientation(way);
    Ok(image)
}

fn shrink(src: impl std::io::BufRead + Seek, dest: &Path) -> Result<(), String> {
    let image = upright(decoder(src)?)?;
    let small = image.thumbnail(THUMB_SIZE, THUMB_SIZE).to_rgba8();
    let mut rgb = image::RgbImage::new(small.width(), small.height());
    for (x, y, p) in small.enumerate_pixels() {
        let a = u16::from(p[3]);
        let mix = |c: u8, b: u8| ((u16::from(c) * a + u16::from(b) * (255 - a)) / 255) as u8;
        rgb.put_pixel(
            x,
            y,
            image::Rgb([
                mix(p[0], BACKDROP[0]),
                mix(p[1], BACKDROP[1]),
                mix(p[2], BACKDROP[2]),
            ]),
        );
    }
    let dir = dest.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // Written aside and moved in, so a half-written thumbnail is never served.
    let tmp = dir.join(format!(
        ".{}.{:08x}.part",
        dest.file_name().and_then(|n| n.to_str()).unwrap_or("thumb"),
        rand::random::<u32>()
    ));
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 82)
        .encode_image(&rgb)
        .map_err(|e| e.to_string())?;
    let saved = std::fs::write(&tmp, jpeg).and_then(|()| std::fs::rename(&tmp, dest));
    saved.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Serves a thumbnail made earlier (cached for good: it never changes).
pub fn serve_thumb(path: &Path) -> Served {
    match std::fs::read(path) {
        Ok(body) => Served {
            status: 200,
            headers: vec![
                ("Content-Type", "image/jpeg".to_string()),
                ("Cache-Control", "max-age=31536000, immutable".to_string()),
            ],
            body,
        },
        Err(_) => Served::status(404),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::jobs::model::{CreatorInfo, PostRef};

    fn at(path: impl AsRef<Path>) -> Media {
        Media::file(path.as_ref())
    }

    fn known(hash: &str, post: &str, path: &Path) -> KnownFile {
        KnownFile {
            hash: hash.into(),
            post: post.into(),
            path: path.to_string_lossy().into_owned(),
        }
    }

    #[test]
    fn a_drive_that_is_not_there_is_named() {
        let away = if cfg!(windows) {
            let gone = |l: &char| std::fs::metadata(format!("{l}:\\")).is_err();
            format!("{}:\\pdl", ('D'..='Z').rev().find(gone).unwrap())
        } else {
            "/mnt/pdl-not-there/pdl".to_string()
        };
        let store = Store::in_memory();
        let file = Path::new(&away).join("a.png");
        store
            .record_file("h1", "patreon:7:1", &file.to_string_lossy(), 1)
            .unwrap();
        let gallery = of_library(&store, away.clone());
        assert_eq!(gallery.missing, 1);
        assert_eq!(gallery.unreachable, [away]);
    }

    #[test]
    fn a_folder_that_is_gone_is_named_also_without_a_loose_file_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let usual = dir.path().join("dl");
        std::fs::create_dir_all(&usual).unwrap();
        let text = |p: &Path| p.to_string_lossy().into_owned();
        // A folder chosen for a creator, and not there now.
        let own = dir.path().join("comics");
        let saved = |folder: &Path| {
            let mut entry = HistoryEntry::sample("h", 1);
            entry.asked.download_dir = Some(text(&own));
            entry.folder = text(folder);
            entry
        };
        let unreachable = |store: &Store| of_library(store, text(&usual)).unreachable;
        // It held only a comic, which is no picture the Library counts.
        let store = Store::in_memory();
        store.add_history(&saved(&own.join("A (patreon)"))).unwrap();
        let comic = own.join("A (patreon)/set.cbz");
        store
            .record_file("h1", "patreon:7:1", &text(&comic), 1)
            .unwrap();
        assert_eq!(unreachable(&store), [text(&own)]);
        // Only files the library has no record of.
        let store = Store::in_memory();
        store.add_history(&saved(&own.join("A (patreon)"))).unwrap();
        assert_eq!(unreachable(&store), [text(&own)]);
        // There again, and the folder in it only deleted: nothing is out of reach.
        std::fs::create_dir_all(&own).unwrap();
        assert!(unreachable(&store).is_empty());
        // The same for one deleted from the usual download folder.
        let store = Store::in_memory();
        let mut entry = saved(&usual.join("B (patreon)"));
        entry.asked.download_dir = None;
        store.add_history(&entry).unwrap();
        assert!(unreachable(&store).is_empty());
    }

    #[test]
    fn a_comic_on_a_drive_that_is_not_there_names_it() {
        let away = if cfg!(windows) {
            let gone = |l: &char| std::fs::metadata(format!("{l}:\\")).is_err();
            format!("{}:\\", ('D'..='Z').rev().find(gone).unwrap())
        } else {
            "/mnt/pdl-not-there".to_string()
        };
        let dir = tempfile::tempdir().unwrap();
        // No History says where downloads went: the record alone does.
        let store = Store::in_memory();
        let comic = Path::new(&away).join("comics/set.zip");
        store
            .record_file("h1", "patreon:7:1", &comic.to_string_lossy(), 1)
            .unwrap();
        let gallery = of_library(&store, dir.path().to_string_lossy().into_owned());
        assert_eq!(gallery.unreachable.len(), 1);
        assert_eq!(Path::new(&gallery.unreachable[0]), Path::new(&away));
    }

    #[test]
    fn folders_that_cannot_be_read_are_noted_and_named() {
        let dir = tempfile::tempdir().unwrap();
        // (A file in place of a folder cannot be read as one, on every system;
        // one that is not there at all holds nothing.)
        let closed = dir.path().join("closed");
        std::fs::write(&closed, "x").unwrap();
        let mut seen = look(&[closed.clone(), dir.path().join("none")]);
        assert_eq!(seen.unread, std::slice::from_ref(&closed));
        // A download elsewhere leaves it noted; one in it, or in the folder it
        // is in, looks again.
        seen.again(vec![dir.path().join("other")]);
        assert_eq!(seen.unread, std::slice::from_ref(&closed));
        let gallery = of_look(&Store::in_memory(), "", &[], seen.clone());
        assert_eq!(gallery.unreachable, [closed.to_string_lossy()]);
        let mut under = seen.clone();
        under.again(vec![dir.path().to_path_buf()]);
        assert!(under.unread.is_empty());
        std::fs::remove_file(&closed).unwrap();
        std::fs::create_dir(&closed).unwrap();
        seen.again(vec![closed]);
        assert!(seen.unread.is_empty());
    }

    #[test]
    fn the_systems_own_folders_are_not_looked_into() {
        let dir = tempfile::tempdir().unwrap();
        let own = [
            "System Volume Information",
            "$RECYCLE.BIN",
            "lost+found",
            "Android/data",
            "Android/obb",
        ];
        for folder in own.iter().chain(&["data", "Android/media"]) {
            let folder = dir.path().join(folder);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("a.png"), "a").unwrap();
        }
        let found = scan(&[dir.path().to_path_buf()]);
        let mut found: Vec<&Path> = found
            .iter()
            .map(|f| f.path.parent().unwrap().strip_prefix(dir.path()).unwrap())
            .collect();
        found.sort();
        assert_eq!(found, [Path::new("Android/media"), Path::new("data")]);
    }

    #[test]
    fn names_posts_and_creators_from_history_or_folders() {
        let dir = tempfile::tempdir().unwrap();
        let aster = dir.path().join("Pawchive/Aster Vale (patreon)");
        let post_a = aster.join("2026-11-01 Forest [1]");
        let post_b = dir.path().join("Kemono/Kemo (fanbox)/2026-10-02 Set [9]");
        for (folder, name) in [
            (&post_a, "10_b.png"),
            (&post_a, "2_a.png"),
            (&post_a, "clip.MP4"),
            (&post_a, "notes.txt"),
            (&post_b, "x.jpg"),
        ] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join(name), b"1234").unwrap();
        }
        let files = vec![
            (known("h1", "patreon:7:1", &post_a.join("10_b.png")), 5),
            (known("h2", "patreon:7:1", &post_a.join("2_a.png")), 6),
            (known("h3", "patreon:7:1", &post_a.join("clip.MP4")), 7),
            (known("h4", "patreon:7:1", &post_a.join("notes.txt")), 7),
            (known("h5", "fanbox@kemono:9:9", &post_b.join("x.jpg")), 9),
            (
                known("h6", "fanbox@kemono:9:9", &post_b.join("gone.png")),
                9,
            ),
        ];
        let mut h = HistoryEntry::sample("j", 1);
        h.title = "Forest Studies".into();
        h.creator = Some(CreatorInfo {
            service: "patreon".into(),
            id: "7".into(),
            name: "Aster".into(),
        });
        h.refs = vec![PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: "1".into(),
        }];
        let g = build(&files, &[h], &[], &[], |p| {
            std::fs::metadata(p).ok().map(|m| m.len())
        });
        assert_eq!((g.images, g.videos, g.bytes, g.missing), (3, 1, 16, 1));
        // Newest first; names from the history, else from the folders.
        assert_eq!(g.posts[0].title, "Set");
        assert_eq!(g.posts[0].creator_name, "Kemo");
        assert_eq!(g.posts[0].site, "kemono");
        assert_eq!(g.posts[1].title, "Forest Studies");
        assert_eq!(g.posts[1].creator_name, "Aster");
        let names: Vec<&str> = g.posts[1].files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["2_a.png", "10_b.png", "clip.MP4"]);
        assert_eq!(g.posts[1].files[2].kind, MediaKind::Video);
        assert_eq!(g.creators.len(), 2);
        assert_eq!(g.creators[1].images, 2);
        assert_eq!(g.creators[1].videos, 1);
    }

    #[test]
    fn shows_what_is_in_the_archives_of_posts() {
        use crate::inside::tests::pack;
        let dir = tempfile::tempdir().unwrap();
        let aster = dir.path().join("Pawchive/Aster Vale (patreon)");
        let png = [7u8; 40];
        let comic = aster.join("Aster Vale - 2026-11-01 Forest [1].cbz");
        pack(
            &comic,
            &[
                ("02_b.png", &png[..]),
                ("01_a.png", &png[..9]),
                ("content.txt*", b"Pines"),
            ],
        );
        // A split ZIP, whose parts are one post; a pack of the creator's; and
        // an archive that is none.
        for part in ["", " (part 2)"] {
            let name = format!("Aster Vale - 2026-11-02 Lake [2]{part}.zip");
            pack(&aster.join(name), &[(&*format!("p{part}.jpg"), &png[..])]);
        }
        pack(
            &aster.join("2026-11-03 Sea [3]/brushes.zip"),
            &[("layer.png", b"-")],
        );
        std::fs::write(aster.join("broken [4].zip"), b"-").unwrap();
        // One with a name of its own, which the app remembers, and one the app
        // made, by the marks in it.
        let own = aster.join("My name.zip");
        pack(&own, &[("a.png", b"-")]);
        let index = Index::in_memory();
        let shelf = |files: &[(KnownFile, i64)]| {
            let mut look = look(&[dir.path().to_path_buf()]);
            look.open_archives(&index);
            build_with(files, &[], &[], (&look.media, &look.texts), |_| None)
        };
        let recorded = known("h1", "patreon:7:1", &comic);
        let g = shelf(&[(recorded, 99)]);
        let titles: Vec<&str> = g.posts.iter().map(|p| &*p.title).collect();
        assert_eq!(titles, ["Lake", "Forest"]);
        let forest = &g.posts[1];
        assert_eq!((g.images, g.missing, forest.at), (4, 0, 99));
        assert_eq!(forest.creator_name, "Aster Vale");
        assert_eq!(forest.post_id, "1");
        assert_eq!(fold_path(Path::new(&forest.folder)), fold_path(&aster));
        assert_eq!(forest.posted, posted_of("2026-11-01"));
        let first = &forest.files[0];
        assert_eq!((first.name.as_str(), first.size), ("01_a.png", 9));
        let archive = PathBuf::from(first.archive.as_ref().unwrap());
        assert_eq!(fold_path(&archive), fold_path(&comic));
        assert_ne!(first.hash, forest.files[1].hash);
        assert_eq!(g.posts[0].files.len(), 2);
        assert_eq!(g.texts.len(), 1);
        assert_eq!(g.texts[0].0, forest.key);
        // It is served, and shrunk, out of the archive.
        let at = &g.found.iter().find(|(id, _)| *id == first.hash).unwrap().1;
        assert_eq!(serve_file(at, None).body, &png[..9]);
        assert_eq!(serve_file(at, Some("bytes=2-3")).body, &png[2..4]);
        assert!(make_thumbnail(at, &dir.path().join("t.jpg")).is_err());
        let mut lost = at.clone();
        lost.path = dir.path().join("gone.cbz");
        assert!(make_thumbnail(&lost, &dir.path().join("t.jpg")).is_err());
        // A text whose name belongs to a post says so itself; an archive that
        // goes away on the way is passed over.
        let mut seen = look(&[dir.path().to_path_buf()]);
        let brushes = |f: &Found| name_of(&f.path) == "brushes.zip";
        let at = seen.archives.iter().position(brushes).unwrap();
        seen.archives[at].path = lost.path;
        seen.open_archives(&Index::in_memory());
        seen.own(&[], |_| Some("patreon:7:1".into()));
        let g2 = build_with(&[], &[], &[], (&seen.media, &seen.texts), |_| None);
        let keys: Vec<&str> = g2.texts.iter().map(|(key, _)| &**key).collect();
        assert_eq!(keys, ["patreon:7:1"]);
        // Only new and changed ones are opened again; one that is gone is
        // forgotten.
        assert_eq!(index.archives().len(), 6);
        std::fs::remove_file(&own).unwrap();
        pack(&comic, &[("01_a.png", &png[..])]);
        assert_eq!(shelf(&[]).images, 3);
        assert_eq!(index.archives().len(), 5);
    }

    /// Names in an archive that lead elsewhere, or that look like a post's
    /// folder, do not say whose it is.
    #[test]
    fn the_names_in_an_archive_do_not_say_whose_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let comic = dir.path().join("Aster (patreon)").join("Set [5].cbz");
        let names = ["/x/Other (fanbox)/P [9]/a.png", "Part [1]/b.png", "c.png"];
        crate::inside::tests::pack(&comic, &names.map(|n| (n, &b"-"[..])));
        let mut look = look(&[dir.path().to_path_buf()]);
        look.open_archives(&Index::in_memory());
        let g = build_with(&[], &[], &[], (&look.media, &look.texts), |_| None);
        assert_eq!(g.posts.len(), 1);
        let post = &g.posts[0];
        assert_eq!((&*post.service, &*post.post_id), ("patreon", "5"));
        assert_eq!(post.files.len(), 3);
    }

    #[test]
    fn what_was_left_half_done_is_removed_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        for name in [".a.jpg.1.part", ".b.mp4", "c.jpg"] {
            std::fs::write(dir.path().join(name), b"-").unwrap();
        }
        tidy_thumbs(dir.path());
        tidy_thumbs(&dir.path().join("none"));
        let left = std::fs::read_dir(dir.path()).unwrap().flatten();
        let left: Vec<_> = left.map(|e| e.file_name()).collect();
        assert_eq!(left, ["c.jpg"]);
    }

    #[test]
    fn files_seen_on_the_way_are_not_asked_for_again() {
        let dir = tempfile::tempdir().unwrap();
        let away = tempfile::tempdir().unwrap();
        for (folder, name) in [(&dir, "a.png"), (&dir, "b.png"), (&away, "c.png")] {
            std::fs::write(folder.path().join(name), b"123").unwrap();
        }
        let comic = dir.path().join("Set [5].cbz");
        crate::inside::tests::pack(&comic, &[("1.png", b"-"), ("2.png", b"-")]);
        let mut look = look(&[dir.path().to_path_buf()]);
        look.open_archives(&Index::in_memory());
        let sizes = Sizes::of(&look);
        assert_eq!(sizes.get(&dir.path().join("a.png")), Some(3));
        assert_eq!(sizes.get(&away.path().join("c.png")), Some(3));
        assert_eq!(sizes.get(&away.path().join("d.png")), None);
        assert_eq!(sizes.get(away.path()), None);
        // Only what the library has no record of is looked up, an archive once.
        let recorded = known("h", "p:1:1", &dir.path().join("a.png"));
        let asked = std::cell::RefCell::new(Vec::new());
        look.own(&[(recorded, 1)], |path| {
            asked.borrow_mut().push(name_of(path));
            Some("p:1:2".into())
        });
        let mut asked = asked.into_inner();
        asked.sort();
        assert_eq!(asked, ["Set [5].cbz", "b.png"]);
        assert_eq!(look.media.iter().filter(|f| f.post.is_some()).count(), 3);
    }

    #[test]
    fn the_name_of_an_archive_tells_the_post() {
        for (name, stem) in [
            ("Set [5].zip", "Set [5]"),
            ("Vol. 1 [5] (part 12).cbz", "Vol. 1 [5]"),
            ("Set (part one).zip", "Set (part one)"),
        ] {
            assert_eq!(stem_of(Path::new(name)), stem);
        }
        assert_eq!(without_creator("Aster - 2026 A", "Aster"), "2026 A");
        assert_eq!(without_creator("Asterisk", "Aster"), "Asterisk");
    }

    #[test]
    fn posts_have_the_titles_and_days_of_the_site() {
        let mut g = build(
            &[
                (
                    known(
                        "h1",
                        "patreon:7:1",
                        Path::new("/d/2026-01-01 A_ b [1]/a.png"),
                    ),
                    5,
                ),
                (
                    known("h2", "patreon:7:2", Path::new("/d/2026-01-02 C [2]/b.png")),
                    5,
                ),
            ],
            &[],
            &[],
            &[],
            |_| Some(1),
        );
        let named = Details {
            title: "A: b".into(),
            posted: Some(12),
        };
        let blank = Details::default();
        let details = HashMap::from([("patreon:7:1".into(), named), ("patreon:7:2".into(), blank)]);
        name_posts(&mut g, &details);
        assert_eq!(
            (g.posts[0].title.as_str(), g.posts[0].posted),
            ("A: b", Some(12))
        );
        assert_eq!(g.posts[1].title, "C");
        assert_eq!(g.posts[1].posted, posted_of("2026-01-02"));
        name_posts(&mut g, &HashMap::new());
        assert_eq!(g.posts[0].title, "A: b");
    }

    #[test]
    fn the_thumbnail_of_a_photo_stands_as_it_was_taken() {
        let dir = tempfile::tempdir().unwrap();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut jpeg)
            .encode_image(&image::RgbImage::new(60, 30))
            .unwrap();
        // Exif with nothing but "turn a quarter to the right".
        let mut exif = b"\xff\xe1\x00\x22Exif\0\0II*\0\x08\0\0\0\x01\0".to_vec();
        exif.extend(b"\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0");
        jpeg.splice(2..2, exif);
        let (src, dest) = (dir.path().join("a.jpg"), dir.path().join("t.jpg"));
        std::fs::write(&src, jpeg).unwrap();
        make_thumbnail(&at(&src), &dest).unwrap();
        assert_eq!(image::image_dimensions(&dest).unwrap(), (240, 480));
    }

    #[test]
    fn pictures_that_move_are_told_from_those_that_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let webp = |flags: u8| [b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0".as_slice(), &[flags]].concat();
        for (name, bytes, moves) in [
            ("a.gif", b"GIF89a".to_vec(), true),
            ("b.webp", webp(2), true),
            ("c.webp", webp(16), false),
            ("d.jpg", b"\xff\xd8\xff".to_vec(), false),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(is_animated(&path), moves, "{name}");
        }
        assert!(!is_animated(&dir.path().join("gone.gif")));
    }

    #[test]
    fn places_found_files_by_their_folders() {
        let base = Path::new("/dl");
        let p = place_of(&base.join("Kemono/Kemo (fanbox)/2026-10-02 Set [9]/x.jpg"));
        assert_eq!(p.service.as_deref(), Some("fanbox@kemono"));
        assert_eq!(p.site, Some(Site::Kemono));
        assert_eq!(p.creator.as_deref(), Some("Kemo"));
        assert_eq!(p.post_id.as_deref(), Some("9"));
        assert_eq!(p.title, "Set");
        // Unpacked archives and outside links sit below the post folder.
        let p =
            place_of(&base.join("Pawchive/Aster (patreon)/2026-11-01 Forest [1]/Links/pack/a.png"));
        assert_eq!(
            (p.post_id.as_deref(), p.service.as_deref()),
            (Some("1"), Some("patreon"))
        );
        // The old layout had no site folder: Pawchive.
        let p = place_of(&base.join("Aster (patreon)/2026-11-01 Forest [1]/a.png"));
        assert_eq!(
            (p.site, p.service.as_deref()),
            (Some(Site::Pawchive), Some("patreon"))
        );
        // Anything else is one group per folder.
        let p = place_of(&base.join("misc/wallpapers/a.png"));
        assert_eq!(
            (p.post_id, p.service, p.title.as_str()),
            (None, None, "wallpapers")
        );
        assert_eq!(p.creator.as_deref(), Some("misc"));
    }

    #[test]
    fn paths_compare_with_one_slash_and_any_case_only_where_it_does_not_count() {
        assert_eq!(fold_text("C:\\Art\\", true), "c:/art");
        assert_eq!(fold_text("/home/Art/", false), "/home/Art");
    }

    #[test]
    fn scans_folders_once_and_skips_hidden_ones() {
        let dir = tempfile::tempdir().unwrap();
        let post = dir.path().join("Pawchive/A (patreon)/2026-01-01 T [5]");
        std::fs::create_dir_all(&post).unwrap();
        std::fs::create_dir_all(dir.path().join(".pawchive-staging/job")).unwrap();
        for f in ["a.png", "b.MP4", "c.txt"] {
            std::fs::write(post.join(f), b"x").unwrap();
        }
        std::fs::write(dir.path().join(".pawchive-staging/job/d.png"), b"x").unwrap();
        // The root and a folder inside it: scanned once.
        let roots = roots(vec![
            dir.path().to_path_buf(),
            post.clone(),
            PathBuf::from("/nope"),
        ]);
        assert_eq!(roots, vec![dir.path().to_path_buf()]);
        let found = scan(&roots);
        let mut names: Vec<String> = found.iter().map(|f| name_of(&f.path)).collect();
        names.sort();
        assert_eq!(names, ["a.png", "b.MP4"]);
        assert!(is_hash(&found[0].id()));
        assert_ne!(found[0].id(), found[1].id());
    }

    #[test]
    fn reads_folder_names() {
        assert_eq!(
            title_from_folder("2026-11-23 Bull (Bull) [175803858]", "175803858"),
            "Bull (Bull)"
        );
        assert_eq!(title_from_folder("Just a name", "5"), "Just a name");
        assert_eq!(title_from_folder("2026-11-23", "5"), "2026-11-23");
        assert_eq!(
            creator_from_folder("Aster Vale (patreon)", "patreon").as_deref(),
            Some("Aster Vale")
        );
        assert_eq!(creator_from_folder("Aster Vale", "patreon"), None);
    }

    #[test]
    fn serves_ranges_of_videos_and_whole_images() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("v.mp4");
        std::fs::write(&video, (0..100u8).collect::<Vec<_>>()).unwrap();
        let part = serve_file(&at(&video), Some("bytes=10-19"));
        assert_eq!(part.status, 206);
        assert_eq!(part.body, (10..20u8).collect::<Vec<_>>());
        assert!(part
            .headers
            .contains(&("Content-Range", "bytes 10-19/100".to_string())));
        let open = serve_file(&at(&video), Some("bytes=90-"));
        assert_eq!(open.body.len(), 10);
        let tail = serve_file(&at(&video), Some("bytes=-5"));
        assert_eq!(tail.body, (95..100u8).collect::<Vec<_>>());
        assert_eq!(serve_file(&at(&video), Some("bytes=500-")).status, 416);
        assert_eq!(serve_file(&at(&video), None).status, 200);
        // A long range is answered a chunk at a time, never the whole file.
        let len = CHUNK * 3;
        assert_eq!(
            read_range(&format!("bytes=0-{}", len - 1), len),
            Range::Span(0, CHUNK - 1)
        );
        assert_eq!(
            read_range(&format!("bytes=-{len}"), len),
            Range::Span(len - CHUNK, len - 1)
        );
        assert_eq!(read_range("bytes=5-2", len), Range::Unreadable);
        assert_eq!(read_range("bytes=x-", len), Range::Unreadable);
        assert_eq!(read_range("lines=0-1", len), Range::Unreadable);
        assert_eq!(
            read_range(&format!("bytes={len}-"), len),
            Range::Unsatisfiable
        );
        assert_eq!(read_range("bytes=-0", len), Range::Unsatisfiable);
        assert_eq!(read_range(" bytes= 3 - 4 , 9-9", len), Range::Span(3, 4));
        // A file that shrank after it was measured: an error, not a short body.
        let short = read_exactly(&video, 90, 20).unwrap_err();
        assert_eq!(short.kind(), std::io::ErrorKind::UnexpectedEof);
        assert_eq!(read_exactly(&video, 90, 10).unwrap().len(), 10);

        let image = dir.path().join("i.png");
        std::fs::write(&image, b"png").unwrap();
        let whole = serve_file(&at(&image), None);
        assert_eq!(
            (whole.status, whole.body.as_slice()),
            (200, b"png".as_slice())
        );
        assert!(whole
            .headers
            .contains(&("Content-Type", "image/png".to_string())));
        // Never anything that is not an image or a video.
        let text = dir.path().join("secret.txt");
        std::fs::write(&text, b"x").unwrap();
        assert_eq!(serve_file(&at(&text), None).status, 403);
        assert!(is_hash(&"a".repeat(64)));
        assert!(!is_hash("../etc/passwd"));
    }

    #[test]
    fn makes_thumbnails_over_the_backdrop() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("big.png");
        let mut img = image::RgbaImage::new(1200, 600);
        for p in img.pixels_mut() {
            *p = image::Rgba([255, 0, 0, 0]);
        }
        img.save(&src).unwrap();
        let dest = thumb_path(&dir.path().join("thumbs"), &"AB".repeat(32));
        make_thumbnail(&at(&src), &dest).unwrap();
        let thumb = image::open(&dest).unwrap().to_rgb8();
        assert_eq!(
            (thumb.width(), thumb.height()),
            (THUMB_SIZE, THUMB_SIZE / 2)
        );
        // Fully transparent red becomes the backdrop, not black or red.
        let px = thumb.get_pixel(10, 10);
        assert!(px[0] < 40 && px[2] > 20, "{px:?}");
        assert!(can_thumbnail(&src));
        assert!(!can_thumbnail(Path::new("a.mp4")));
        assert_eq!(serve_thumb(&dest).status, 200);
    }

    /// A long comic strip is thumbnailed like any picture; a decompression
    /// bomb (a tiny file that claims gigapixels) is refused, not decoded.
    #[test]
    fn thumbnails_tall_strips_but_not_bombs() {
        let dir = tempfile::tempdir().unwrap();
        let strip = dir.path().join("strip.png");
        image::RgbImage::new(400, 20_000).save(&strip).unwrap();
        let dest = dir.path().join("strip.jpg");
        make_thumbnail(&at(&strip), &dest).unwrap();
        let thumb = image::open(&dest).unwrap();
        assert_eq!(thumb.height(), THUMB_SIZE);
        assert!((9..=10).contains(&thumb.width()), "{}", thumb.width());

        // A PNG header for 60000 x 60000 RGBA (14 GB once decoded).
        let bomb = dir.path().join("bomb.png");
        let mut ihdr = b"IHDR".to_vec();
        ihdr.extend_from_slice(&60_000u32.to_be_bytes());
        ihdr.extend_from_slice(&60_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(&ihdr);
        png.extend_from_slice(&crc32(&ihdr).to_be_bytes());
        png.extend_from_slice(b"\0\0\0\x0aIDAT");
        std::fs::write(&bomb, png).unwrap();
        let refused = make_thumbnail(&at(&bomb), &dir.path().join("bomb.jpg"));
        assert_eq!(refused, Err("too large".into()));
        assert!(!dir.path().join("bomb.jpg").exists());

        // A picture that was cut short.
        let whole = std::fs::read(&strip).unwrap();
        std::fs::write(&strip, &whole[..whole.len() / 2]).unwrap();
        assert!(make_thumbnail(&at(&strip), &dir.path().join("half.jpg")).is_err());
        assert!(!dir.path().join("half.jpg").exists());
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for b in bytes {
            crc ^= u32::from(*b);
            for _ in 0..8 {
                crc = if crc & 1 == 1 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    fn found(path: &Path, size: u64, modified: i64) -> Found {
        Found {
            path: path.to_path_buf(),
            size,
            modified,
            post: None,
            piece: None,
        }
    }

    /// A folder template without the service, and no record of the files.
    #[test]
    fn a_creator_has_the_name_of_their_folder() {
        let folder = Path::new("/dl/David Revoy/2020 Pepper [21]");
        let files = [found(&folder.join("01.png"), 1, 1)];
        let g = build(&[], &[], &[], &files, |_| Some(1));
        assert_eq!(g.posts[0].creator_name, "David Revoy");
        assert_eq!(g.posts[0].title, "2020 Pepper");
    }

    /// Not the day it was downloaded: a PDF goes by it.
    #[test]
    fn a_post_has_the_day_its_folder_or_files_are_named_with() {
        let posted = |path: &str| {
            let recorded = [(known("h", "patreon:7:1", Path::new(path)), 9)];
            let g = build(&recorded, &[], &[], &[], |_| Some(1));
            let seen = build(&[], &[], &[], &[found(Path::new(path), 1, 9)], |_| Some(1));
            assert_eq!(seen.posts[0].posted, g.posts[0].posted, "{path}");
            assert_eq!(g.posts[0].at, 9);
            let at = chrono::DateTime::from_timestamp_millis(g.posts[0].posted?)?;
            Some(at.date_naive().to_string())
        };
        let day = Some("2026-12-17".to_string());
        assert_eq!(posted("/dl/A (patreon)/2026-12-17 Kit [1]/1.png"), day);
        assert_eq!(posted("/dl/A (patreon)/Kit [1]/2026-12-17 a.png"), day);
        for other in [
            "Kit [1]/1.png",
            "2026-13-41 Kit [1]/1.png",
            "２０２６-12 [1]/1.png",
        ] {
            assert_eq!(posted(&format!("/dl/A (patreon)/{other}")), None);
        }
    }

    /// One folder for all posts of a creator: the files are told apart by the
    /// posts that own their names, whether the library has a record or not.
    #[test]
    fn files_in_a_creators_folder_stay_with_their_posts() {
        let flat = Path::new("/dl/Pawchive/Aster (patreon)");
        let recorded = flat.join("01.png");
        let files = vec![(known("h1", "patreon:7:1", &recorded), 5)];
        let owned = |name: &str, post: &str| Found {
            post: Some(post.to_string()),
            ..found(&flat.join(name), 1, 10)
        };
        let all = [
            owned("02.png", "patreon:7:1"),
            owned("03.png", "patreon:7:2"),
            owned("04.png", "patreon:7:3"),
            // The file of an outside link, one nobody knows of, and one
            // whose record makes no sense.
            owned("05.png", "link:abc"),
            found(&flat.join("06.png"), 1, 10),
            owned("07.png", "nonsense"),
        ];
        let history = [HistoryEntry {
            title: "Sea".into(),
            refs: vec![crate::jobs::model::PostRef {
                service: "patreon".into(),
                creator_id: "7".into(),
                post_id: "2".into(),
            }],
            ..HistoryEntry::sample("h", 1)
        }];
        let g = build(&files, &history, &[], &all, |_| Some(10));
        let one = ("patreon:7", "Aster", 4);
        let c = &g.creators[0];
        assert_eq!((c.key.as_str(), c.name.as_str(), c.posts), one);
        assert_eq!(g.creators.len(), 1);
        let mut posts: Vec<_> = g
            .posts
            .iter()
            .map(|p| (p.post_id.as_str(), p.title.as_str(), p.files.len()))
            .collect();
        posts.sort_unstable();
        assert_eq!(
            posts,
            [
                ("", "Aster (patreon)", 3),
                ("1", "1", 2),
                ("2", "Sea", 1),
                ("3", "3", 1)
            ]
        );
    }

    #[test]
    fn files_only_in_the_folders_join_recorded_posts_and_known_creators() {
        let base = Path::new("/dl");
        let recorded = base.join("Pawchive/Aster (patreon)/2026-01-01 Forest [1]/01.png");
        let files = vec![(known("h1", "patreon:7:1", &recorded), 5)];
        let same_post = base.join("Pawchive/Aster (patreon)/2026-01-01 Forest [1]/02.mp4");
        let new_post = base.join("Pawchive/Aster (patreon)/2026-01-02 Sea [2]/a.png");
        let watched = base.join("Pawchive/Moss (fanbox)/2026-01-03 Fen [3]/a.png");
        let stranger = base.join("Pawchive/Nobody (fanbox)/2026-01-04 Hill [4]/a.png");
        let loose = base.join("misc/wallpapers/w.png");
        let text = base.join("misc/notes.txt");
        let all = [
            found(&recorded, 100, 1),
            found(&same_post, 2, 20),
            found(&new_post, 3, 30),
            found(&watched, 4, 40),
            found(&stranger, 5, 50),
            found(&loose, 6, 60),
            found(&text, 7, 70),
        ];
        let watch = vec![("fanbox".to_string(), "8".to_string(), " MOSS ".to_string())];
        let g = build(&files, &[], &watch, &all, |_| Some(10));
        // The recorded file is not listed twice, the text file not at all.
        assert_eq!((g.images, g.videos, g.bytes, g.missing), (5, 1, 30, 0));
        assert_eq!(g.found.len(), 5);
        let post = |key: &str| {
            g.posts
                .iter()
                .find(|p| p.key == key)
                .unwrap_or_else(|| panic!("{key}: {:#?}", g.posts))
        };
        // Joined to the recorded post, which is as new as its newest file.
        let first = post("patreon:7:1");
        assert_eq!((first.files.len(), first.at), (2, 20));
        assert_eq!(first.files[1].hash, all[1].id());
        // Another post of a creator the library knows.
        assert_eq!(post("patreon:7:2").creator_key, "patreon:7");
        assert_eq!(post("patreon:7:2").title, "Sea");
        // A creator only the watchlist knows.
        assert_eq!(post("fanbox:8:3").creator_id, "8");
        // A creator nobody knows stands under the folder's name.
        let odd = post("folder:fanbox:nobody:4");
        assert_eq!(
            (odd.creator_key.as_str(), odd.creator_id.as_str()),
            ("folder:fanbox:nobody", "")
        );
        assert_eq!(odd.creator_name, "Nobody");
        // Not laid out by the app: a group of its folder, under the one above.
        let other = post(&format!(
            "folder:{}",
            fold_path(&base.join("misc/wallpapers"))
        ));
        assert_eq!(
            other.creator_key,
            format!("folder:{}", fold_path(&base.join("misc")))
        );
        assert_eq!(
            (other.creator_name.as_str(), other.title.as_str()),
            ("misc", "wallpapers")
        );
        assert_eq!(g.creators.len(), 4);
        assert_eq!(g.creators[0].key, other.creator_key);
        assert_eq!(g.creators[3].posts, 2);
    }

    #[test]
    fn odd_records_and_history_do_not_name_posts_wrongly() {
        let base = Path::new("/dl");
        let files = vec![
            // Not `service:creator:post`: left out.
            (known("h0", "patreon:7", &base.join("x/a.png")), 1),
            // A folder named only by its id, without a creator folder.
            (known("h1", "patreon:7:5", &base.join("[5]/a.png")), 2),
            (known("h2", "patreon:7:6", &base.join("Six/a.png")), 3),
        ];
        // A creator download is named after its creator, and a download of
        // several posts after none: neither is a post's title.
        let mut all = HistoryEntry::sample("a", 1);
        all.title = "Aster".into();
        all.creator = Some(CreatorInfo {
            service: "patreon".into(),
            id: "7".into(),
            name: "Aster".into(),
        });
        all.refs = vec![PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: "5".into(),
        }];
        let mut blank = HistoryEntry::sample("b", 2);
        blank.title = "  ".into();
        blank.creator = None;
        blank.refs = vec![PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: "6".into(),
        }];
        let g = build(&files, &[all, blank], &[], &[], |_| Some(1));
        assert_eq!(g.posts.len(), 2);
        assert_eq!(g.posts[0].title, "Six");
        assert_eq!(g.posts[1].title, "5");
        assert_eq!(g.posts[1].creator_name, "Aster");
    }

    #[test]
    fn numbers_in_names_sort_as_numbers() {
        let mut names = vec![
            "p10.png",
            "P2.png",
            "a",
            "a2",
            "a10",
            "99999999999999999999999.png",
            "3.png",
        ];
        names.sort_by_cached_key(|name| natural(name));
        assert_eq!(
            names,
            [
                "3.png",
                "99999999999999999999999.png",
                "a",
                "a2",
                "a10",
                "P2.png",
                "p10.png"
            ]
        );
    }

    #[test]
    fn each_kind_of_file_is_served_as_its_type() {
        let dir = tempfile::tempdir().unwrap();
        let types = [
            ("png", "image/png"),
            ("JPG", "image/jpeg"),
            ("jpeg", "image/jpeg"),
            ("jfif", "image/jpeg"),
            ("gif", "image/gif"),
            ("webp", "image/webp"),
            ("bmp", "image/bmp"),
            ("avif", "image/avif"),
            ("mp4", "video/mp4"),
            ("m4v", "video/mp4"),
            ("webm", "video/webm"),
            ("mov", "video/quicktime"),
            ("mkv", "video/x-matroska"),
            ("ogv", "video/ogg"),
        ];
        for (ext, mime_type) in types {
            let path = dir.path().join(format!("f.{ext}"));
            std::fs::write(&path, b"x").unwrap();
            let served = serve_file(&at(path), None);
            assert_eq!(served.status, 200, "{ext}");
            assert!(
                served
                    .headers
                    .contains(&("Content-Type", mime_type.to_string())),
                "{ext}: {:?}",
                served.headers
            );
        }
        assert_eq!(mime(Path::new("a.txt")), "application/octet-stream");
        assert_eq!(kind_of(Path::new("no-extension")), None);
        assert_eq!(
            serve_file(&at(dir.path().join("gone.png")), None).status,
            404
        );
        assert_eq!(serve_thumb(&dir.path().join("gone.jpg")).status, 404);
    }

    #[test]
    fn a_long_video_starts_with_one_chunk_and_a_huge_image_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let sized = |name: &str, len: u64| {
            let path = dir.path().join(name);
            File::create(&path).unwrap().set_len(len).unwrap();
            path
        };
        let video = sized("long.mp4", WHOLE_VIDEO + 1);
        for range in [None, Some("lines=1-2")] {
            let served = serve_file(&at(&video), range);
            assert_eq!(served.status, 206, "{range:?}");
            assert_eq!(served.body.len() as u64, CHUNK);
            assert!(served.headers.contains(&(
                "Content-Range",
                format!("bytes 0-{}/{}", CHUNK - 1, WHOLE_VIDEO + 1)
            )));
        }
        let huge = serve_file(&at(sized("huge.png", WHOLE_MAX + 1)), None);
        assert_eq!((huge.status, huge.body.len()), (413, 0));
        assert_eq!(read_range("bytes=1", 10), Range::Unreadable);
        assert_eq!(read_range("bytes=-x", 10), Range::Unreadable);
        assert_eq!(read_range("bytes=1-x", 10), Range::Unreadable);
        // A last byte too big for a number is "to the end".
        assert_eq!(
            read_range("bytes=1-99999999999999999999999", 10),
            Range::Span(1, 9)
        );
        // More than there is memory for: refused, not an abort.
        let err = read_exactly(&video, 0, u64::MAX).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::OutOfMemory);
    }

    #[test]
    fn a_file_there_is_no_memory_for_may_be_asked_again() {
        use std::io::ErrorKind;
        assert_eq!(status_of(ErrorKind::OutOfMemory), 503);
        assert_eq!(status_of(ErrorKind::PermissionDenied), 500);
    }

    #[test]
    fn big_images_are_read_whole_a_few_at_a_time() {
        use std::time::Duration;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.png");
        File::create(&path)
            .unwrap()
            .set_len(WHOLE_VIDEO + 1)
            .unwrap();
        let turns: Vec<BigRead> = (0..BIG_READS_AT_ONCE).map(|_| BigRead::wait()).collect();
        let (send, receive) = std::sync::mpsc::channel();
        let reader = std::thread::spawn(move || {
            let served = serve_file(&at(path), None);
            send.send((served.status, served.body.len() as u64))
                .unwrap();
        });
        // Every turn is taken: nothing is answered meanwhile.
        assert!(receive.recv_timeout(Duration::from_millis(300)).is_err());
        drop(turns);
        assert_eq!(
            receive.recv_timeout(Duration::from_secs(30)).unwrap(),
            (200, WHOLE_VIDEO + 1)
        );
        reader.join().unwrap();
    }

    /// A file that is there but cannot be read gets an error, whole or in part.
    #[cfg(windows)]
    #[test]
    fn a_file_another_program_holds_is_an_error() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("held.png");
        std::fs::write(&path, b"12345").unwrap();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        for range in [None, Some("bytes=1-2")] {
            let served = serve_file(&at(&path), range);
            assert_eq!((served.status, served.body.len()), (500, 0), "{range:?}");
        }
        drop(held);
        assert_eq!(serve_file(&at(&path), Some("bytes=1-2")).body, b"23");
    }

    #[test]
    fn a_thumbnail_that_cannot_be_made_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("a.png");
        image::RgbImage::new(4, 4).save(&src).unwrap();
        let broken = dir.path().join("broken.png");
        std::fs::write(&broken, b"not a picture").unwrap();
        let out = dir.path().join("out");
        assert!(make_thumbnail(&at(dir.path().join("gone.png")), &out.join("t.jpg")).is_err());
        assert!(make_thumbnail(&at(&broken), &out.join("t.jpg")).is_err());
        assert!(!out.exists());
        assert_eq!(
            make_thumbnail(&at(&src), Path::new("")),
            Err("no folder".into())
        );
        // The thumbnail folder is a file.
        assert!(make_thumbnail(&at(&src), &broken.join("t.jpg")).is_err());
        assert_eq!(std::fs::read(&broken).unwrap(), b"not a picture");
        // A name too long for the file written aside.
        assert!(make_thumbnail(&at(&src), &out.join("n".repeat(250))).is_err());
        // A folder has the thumbnail's name: the file written aside goes.
        let taken = out.join("t.jpg");
        std::fs::create_dir_all(taken.join("inside")).unwrap();
        assert!(make_thumbnail(&at(&src), &taken).is_err());
        let left: Vec<String> = std::fs::read_dir(&out)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["t.jpg"]);
        assert!(taken.join("inside").is_dir());
    }

    #[test]
    fn a_scan_stops_at_its_limits() {
        let dir = tempfile::tempdir().unwrap();
        let mut deep = dir.path().to_path_buf();
        for level in 1..=SCAN_DEPTH + 1 {
            deep = deep.join("d");
            std::fs::create_dir_all(&deep).unwrap();
            std::fs::write(deep.join(format!("{level}.png")), b"x").unwrap();
        }
        let found = scan(&[dir.path().to_path_buf(), dir.path().join("gone")]);
        assert_eq!(found.len(), SCAN_DEPTH);
        assert!(!found
            .iter()
            .any(|f| name_of(&f.path) == format!("{}.png", SCAN_DEPTH + 1)));
        // Only so many entries are looked at.
        let flat = tempfile::tempdir().unwrap();
        for name in ["a.png", "b.png"] {
            std::fs::write(flat.path().join(name), b"x").unwrap();
        }
        assert_eq!(look_within(&[flat.path().to_path_buf()], 1).media.len(), 1);
        assert_eq!(look_within(&[dir.path().to_path_buf()], 0).media.len(), 0);
        // A root listed twice is read once.
        let twice = [dir.path().to_path_buf(), dir.path().to_path_buf()];
        assert_eq!(scan(&twice).len(), SCAN_DEPTH);
    }

    #[cfg(windows)]
    #[test]
    fn a_name_that_is_not_text_is_no_picture() {
        use std::os::windows::ffi::OsStringExt;
        // "a." and half of a character pair.
        let name = std::ffi::OsString::from_wide(&[0x61, 0x2e, 0xd800]);
        assert_eq!(kind_of(Path::new(&name)), None);
        assert_eq!(post_id_of("2026 no opening bracket]"), None);
    }

    #[test]
    fn files_without_names_to_go_by_are_still_listed() {
        let base = Path::new("/dl/Pawchive/Aster (patreon)");
        // A post folder that is only the post's id, and a file at the very
        // top of a drive.
        let only_id = base.join("[12]/a.png");
        let top = PathBuf::from("/w.png");
        let all = [found(&only_id, 1, 2), found(&top, 1, 1)];
        let g = build(&[], &[], &[], &all, |_| Some(1));
        assert_eq!((g.images, g.posts.len()), (2, 2));
        assert_eq!(g.posts[0].title, "[12]");
        assert_eq!(g.posts[1].files[0].name, "w.png");

        // A recorded file with no folder that names its creator.
        let recorded = [(known("h", "patreon:7:1", Path::new("/a.png")), 1)];
        let g = build(&recorded, &[], &[], &[], |_| Some(1));
        assert_eq!(g.posts[0].creator_name, "7");
    }

    #[test]
    fn a_creator_download_of_one_post_does_not_name_the_post() {
        let path = Path::new("/dl/Aster (patreon)/2026-01-01 Forest [1]/a.png");
        let mut h = HistoryEntry::sample("a", 1);
        h.title = "Aster".into();
        h.creator = Some(CreatorInfo {
            service: "patreon".into(),
            id: "7".into(),
            name: "Aster".into(),
        });
        h.refs = vec![PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: "1".into(),
        }];
        let files = [(known("h", "patreon:7:1", path), 1)];
        // A download of several posts names none of them either.
        let mut several = HistoryEntry::sample("b", 2);
        several.title = "Two posts".into();
        several.refs = vec![h.refs[0].clone(), h.refs[0].clone()];
        let g = build(&files, &[h, several], &[], &[], |_| Some(1));
        assert_eq!(g.posts[0].title, "Forest");
    }

    #[test]
    fn posts_and_creators_of_one_moment_keep_a_steady_order() {
        let files: Vec<(KnownFile, i64)> = [("b", "2"), ("a", "1")]
            .iter()
            .map(|(creator, post)| {
                let path = PathBuf::from(format!("/dl/{creator} (patreon)/P [{post}]/a.png"));
                (known(post, &format!("patreon:{creator}:{post}"), &path), 5)
            })
            .collect();
        let g = build(&files, &[], &[], &[], |_| Some(1));
        let posts: Vec<&str> = g.posts.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(posts, ["patreon:a:1", "patreon:b:2"]);
        let creators: Vec<&str> = g.creators.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(creators, ["a", "b"]);
    }

    /// Keeps every other program from reading a file until dropped, though it
    /// can still be opened.
    #[cfg(windows)]
    pub fn locked(path: &Path) -> File {
        locked_from(path, 0, u32::MAX)
    }

    /// Only that part of it.
    #[cfg(windows)]
    pub fn locked_from(path: &Path, start: u32, length: u32) -> File {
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
        let done = unsafe { LockFile(file.as_raw_handle().cast(), start, 0, length, 0) };
        assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
        file
    }

    #[cfg(windows)]
    #[test]
    fn a_file_that_opens_but_cannot_be_read_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.png");
        std::fs::write(&path, b"12345").unwrap();
        let held = locked(&path);
        assert!(read_exactly(&path, 0, 5).is_err());
        assert!(make_thumbnail(&at(&path), &dir.path().join("out/t.jpg")).is_err());
        drop(held);
        assert!(!dir.path().join("out").exists());
        // A place no file can have.
        assert!(read_exactly(&path, u64::MAX, 1).is_err());
    }

    /// A read that panicked must not stop the big pictures after it.
    #[test]
    fn turns_go_on_after_a_reader_panicked() {
        use std::{sync::atomic::Ordering, time::Duration};
        let turns: Vec<BigRead> = (0..BIG_READS_AT_ONCE).map(|_| BigRead::wait()).collect();
        let before = BIG_WAITS.load(Ordering::SeqCst);
        let waiter = std::thread::spawn(|| drop(BigRead::wait()));
        while BIG_WAITS.load(Ordering::SeqCst) == before {
            std::thread::sleep(Duration::from_millis(5));
        }
        // The lock is free again only once that one waits.
        let panicked = std::thread::spawn(|| {
            let _busy = BIG_READS.lock().unwrap_or_else(|e| e.into_inner());
            panic!("a reader fails");
        });
        assert!(panicked.join().is_err());
        drop(turns);
        waiter.join().unwrap();
        drop(BigRead::wait());
        BIG_READS.clear_poison();
    }
}

#[cfg(test)]
mod timing {
    use super::*;

    /// Not a test: `cargo test --lib gallery::timing -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn thumbnail_speed() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("big.png");
        let mut img = image::RgbaImage::new(3000, 3000);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = image::Rgba([(x % 251) as u8, (y % 241) as u8, ((x ^ y) % 239) as u8, 255]);
        }
        img.save(&src).unwrap();
        let jpg = dir.path().join("big.jpg");
        image::DynamicImage::ImageRgba8(img)
            .to_rgb8()
            .save(&jpg)
            .unwrap();
        for (name, path) in [("png", &src), ("jpg", &jpg)] {
            let t = std::time::Instant::now();
            make_thumbnail(
                &Media::file(path),
                &dir.path().join(format!("t-{name}.jpg")),
            )
            .unwrap();
            let size = std::fs::metadata(path).unwrap().len() / 1024;
            println!("{name} {size} KiB: thumbnail in {:?}", t.elapsed());
            let t = std::time::Instant::now();
            let served = serve_file(&Media::file(path), None);
            println!(
                "{name}: served whole in {:?} ({} KiB)",
                t.elapsed(),
                served.body.len() / 1024
            );
        }
    }

    /// Not a test: how long a library of 200,000 files takes to read. The
    /// files are made in LIBRARY_AT once, and stay there for the next time.
    #[test]
    #[ignore]
    fn library_speed() {
        let root = PathBuf::from(std::env::var("LIBRARY_AT").unwrap());
        let mut files = Vec::new();
        for post in 0..10_000 {
            let creator = post % 200;
            let folder = root.join(format!(
                "Pawchive/Creator {creator} (patreon)/2026-{:02}-{:02} Post number {post} [{post}]",
                post % 12 + 1,
                post % 28 + 1
            ));
            let make = !folder.exists();
            if make {
                std::fs::create_dir_all(&folder).unwrap();
            }
            for n in 0..20 {
                let path = folder.join(format!("{n:02}_picture.jpg"));
                if make {
                    std::fs::write(&path, b"x").unwrap();
                }
                let hash = format!("{:064x}", post * 100 + n);
                let post = format!("patreon:{creator}:{post}");
                files.push((known_file(hash, post, &path), 1_700_000_000_000));
            }
        }
        let timed = |what: &str, t: std::time::Instant| println!("{what}: {:?}", t.elapsed());
        for round in 0..2 {
            println!("round {round}");
            let t = std::time::Instant::now();
            let found = scan(std::slice::from_ref(&root));
            timed("scan", t);
            for (what, files) in [("recorded", &files[..]), ("found", &[])] {
                let t = std::time::Instant::now();
                let look = Look {
                    media: found.clone(),
                    ..Default::default()
                };
                let sizes = Sizes::of(&look);
                let gallery = build(files, &[], &[], &found, |p| sizes.get(p));
                timed(&format!("build, {what}"), t);
                let t = std::time::Instant::now();
                let text = serde_json::to_string(&gallery).unwrap();
                timed("to JSON", t);
                println!(
                    "{} posts, {} MB",
                    gallery.posts.len(),
                    text.len() / 1_000_000
                );
                if round == 1 && what == "recorded" {
                    std::fs::write(root.join("gallery.json"), text).unwrap();
                }
            }
        }
    }

    /// Not a test: what listing a library of 50,000 files costs, half of them
    /// recorded. LIBRARY_AT is a folder for them, kept for the next time.
    /// `cargo test --release --lib listing_speed -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn listing_speed() {
        let root = PathBuf::from(std::env::var("LIBRARY_AT").unwrap());
        let files = root.join("files");
        let store = Store::open(&root.join("library.db")).unwrap();
        let new = !files.exists();
        for post in 0..2_500 {
            let creator = post % 100;
            let folder = files.join(format!(
                "Pawchive/Creator {creator} (patreon)/2026-{:02}-{:02} Post number {post} [{post}]",
                post % 12 + 1,
                post % 28 + 1
            ));
            if !new {
                continue;
            }
            std::fs::create_dir_all(&folder).unwrap();
            for n in 0..20 {
                let path = folder.join(format!("{n:02}_picture.jpg"));
                std::fs::write(&path, b"x").unwrap();
                if post % 2 == 0 {
                    let hash = format!("{:064x}", post * 100 + n);
                    let key = format!("patreon:{creator}:{post}");
                    let at = 1_700_000_000_000;
                    store
                        .record_file(&hash, &key, &path.to_string_lossy(), at)
                        .unwrap();
                }
            }
        }
        let listing = crate::listing::Listing::new(&root);
        let folder = files.to_string_lossy().into_owned();
        let one = files.join("Pawchive/Creator 1 (patreon)/2026-02-02 Post number 1 [1]");
        for round in 0..3 {
            let t = std::time::Instant::now();
            let found = look(&roots(vec![files.clone()]));
            println!("round {round}: look at the folders {:?}", t.elapsed());
            drop(found);
            let t = std::time::Instant::now();
            let gallery = listing.now(&store, &folder, None);
            println!(
                "round {round}: the whole listing, and kept {:?}",
                t.elapsed()
            );
            let t = std::time::Instant::now();
            listing.now(&store, &folder, Some(vec![one.clone()]));
            println!("round {round}: after a download {:?}", t.elapsed());
            let t = std::time::Instant::now();
            let kept = listing.kept().unwrap();
            println!("round {round}: the kept one read {:?}", t.elapsed());
            let t = std::time::Instant::now();
            let text = serde_json::to_string(&kept).unwrap();
            println!(
                "round {round}: to the window {:?}, {} files, {} MB",
                t.elapsed(),
                gallery.images + gallery.videos,
                text.len() / 1_000_000
            );
        }
    }

    fn known_file(hash: String, post: String, path: &Path) -> KnownFile {
        KnownFile {
            hash,
            post,
            path: path.to_string_lossy().into_owned(),
        }
    }

    #[test]
    fn reads_post_and_creator_names_only_in_the_apps_own_shape() {
        assert_eq!(post_id_of("2026-01-01 Set [ab-1_2.3] "), Some("ab-1_2.3"));
        for name in ["Set", "Set []", "Set [a b]", "[1] Set"] {
            assert_eq!(post_id_of(name), None, "{name}");
        }
        assert_eq!(
            creator_and_service("Aster (vale) (Patreon)"),
            Some(("Aster (vale)".into(), "patreon".into()))
        );
        for name in ["Aster", "Aster (x)", "Aster (two words)", " (patreon)"] {
            assert_eq!(creator_and_service(name), None, "{name}");
        }
    }

    #[test]
    fn scans_each_folder_once() {
        let dir = tempfile::tempdir().unwrap();
        let at = |rel: &str| dir.path().join(rel);
        for rel in ["a/b", "ab"] {
            std::fs::create_dir_all(at(rel)).unwrap();
        }
        let kept = roots(vec![
            at("ab"),
            at("a/b"),
            at("a"),
            at("a"),
            at("missing"),
            PathBuf::from("a"),
        ]);
        assert_eq!(kept, [at("a"), at("ab")]);
    }
}
