//! Moving to another device: noting files that are here already, and carrying
//! the record of what was downloaded in a backup.
//!
//! Neither one ever replaces a record whose file is there. A backup names
//! files by their place under the download folder, which differs from one
//! device to the next, and what it says is not trusted: only such a place is
//! taken, and only when a file is there.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::{err, texts_in, write_texts, KnownFile, Result, Store, TEXT_KINDS};
use crate::gallery::fold_path;
use crate::jobs::extract::{is_there, is_unpacked};
use crate::jobs::model::PostRef;
use crate::naming::sanitize::is_device_name;

/// A post and the contents it has: it counts as downloaded once every one of
/// them is known.
#[derive(Debug, Clone, PartialEq)]
pub struct WholePost {
    /// `service:creator:post`.
    pub key: String,
    pub title: String,
    pub hashes: Vec<String>,
}

/// What was taken into the library.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Remembered {
    /// Files it did not know where they are.
    pub files: u32,
    /// Posts that count as downloaded now.
    pub posts: u32,
}

/// What a backup says of one file: its place under the download folder, its
/// content, its post, when it was saved and its size (none for an archive that
/// was unpacked and deleted).
#[derive(Debug, Deserialize)]
struct FileRow<'a>(
    #[serde(borrow)] Cow<'a, str>,
    #[serde(borrow)] Cow<'a, str>,
    #[serde(borrow)] Cow<'a, str>,
    i64,
    Option<u64>,
);

/// A downloaded post: its key, title and when.
#[derive(Debug, Deserialize)]
struct PostRow<'a>(
    #[serde(borrow)] Cow<'a, str>,
    #[serde(borrow)] Cow<'a, str>,
    i64,
);

/// The kinds of text saved with a post.
#[derive(Debug, Deserialize)]
struct TextRow<'a>(#[serde(borrow)] Cow<'a, str>, #[serde(borrow)] Cow<'a, str>);

/// A post that was opened, and when.
#[derive(Debug, Deserialize)]
struct SeenRow<'a>(#[serde(borrow)] Cow<'a, str>, i64);

/// A file of an outside link: its place under the download folder, its post,
/// what its host calls it, its size there now (none for an archive that was
/// unpacked and deleted), its size when saved, when that was, and what the
/// record calls its link.
#[derive(Debug, Deserialize)]
struct OutsideRow<'a>(
    #[serde(borrow)] Cow<'a, str>,
    #[serde(borrow)] Cow<'a, str>,
    #[serde(borrow)] Cow<'a, str>,
    Option<u64>,
    u64,
    i64,
    #[serde(borrow)] Cow<'a, str>,
);

/// A link that is through: its post, what the record calls it, the filters it
/// was fetched with, when to look again and when it was noted.
#[derive(Debug, Deserialize)]
struct LinkRow<'a>(
    #[serde(borrow)] Cow<'a, str>,
    #[serde(borrow)] Cow<'a, str>,
    #[serde(borrow)] Cow<'a, str>,
    i64,
    i64,
);

/// The record of what was downloaded, as a backup has it.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct LibraryRows<'a> {
    #[serde(borrow)]
    files: Vec<FileRow<'a>>,
    #[serde(borrow)]
    copies: Vec<FileRow<'a>>,
    #[serde(borrow)]
    posts: Vec<PostRow<'a>>,
    #[serde(borrow)]
    texts: Vec<TextRow<'a>>,
    #[serde(borrow)]
    seen: Vec<SeenRow<'a>>,
    #[serde(borrow)]
    outside: Vec<OutsideRow<'a>>,
    #[serde(borrow)]
    links: Vec<LinkRow<'a>>,
}

/// How a restored record went.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Restored {
    /// Files the backup names, and those of them that are here.
    pub files: u32,
    pub found: u32,
    /// Posts that count as downloaded now.
    pub posts: u32,
}

/// Downloaded files a backup says nothing of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct LeftOut {
    /// Not in the download folder, or named as other systems cannot.
    pub outside: u32,
    /// Not where they were saved: deleted, or on a drive that is not there.
    pub gone: u32,
}

/// Whether a name can be a file's or a folder's on every system.
fn portable_name(name: &str) -> bool {
    !name.is_empty()
        && name.encode_utf16().count() <= 255
        // (So `.` and `..` are none.)
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|c| c < ' ' || "<>:\"/\\|?*".contains(c))
        && !is_device_name(name)
}

/// Whether this is a place under a folder, with `/` between its names: not
/// absolute, not leading out of it, and a name on every system.
fn portable(place: &str) -> bool {
    place.len() <= 4096 && place.split('/').all(portable_name)
}

/// The place of a file under `dir`, when it is under it and another device
/// could have it there.
fn place_under(dir: &str, path: &str) -> Option<String> {
    let names = |p| str::split(p, std::path::is_separator).filter(|n| !n.is_empty());
    let same = |a: &str, b: &str| fold_path(Path::new(a)) == fold_path(Path::new(b));
    let mut rest = names(path);
    for name in names(dir) {
        if !rest.next().is_some_and(|n| same(n, name)) {
            return None;
        }
    }
    let place = rest.collect::<Vec<_>>().join("/");
    portable(&place).then_some(place)
}

/// The files of a folder and their sizes.
type Listed = HashMap<OsString, u64>;

/// Looks whether files are there, reading each folder once: asking for every
/// file of a large library by itself takes many times as long.
#[derive(Default)]
struct Folders {
    listed: HashMap<PathBuf, Option<Listed>>,
    /// Folders that are not there, so nothing in them is looked for: a backup
    /// can name thousands of posts of a creator who was not copied.
    absent: HashSet<PathBuf>,
    /// Files just seen to be there, not to be asked for again.
    seen: HashSet<PathBuf>,
    /// What was just found in files, by their folded paths.
    hold: HashMap<String, String>,
}

impl Folders {
    /// The files of a folder, none where there is no such folder.
    fn list(folder: &Path) -> Option<Listed> {
        let file = |e: std::fs::DirEntry| {
            let meta = e.metadata().ok().filter(|m| m.is_file())?;
            Some((e.file_name(), meta.len()))
        };
        match std::fs::read_dir(folder) {
            Ok(entries) => Some(entries.flatten().filter_map(file).collect()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(_) => Some(Listed::new()),
        }
    }

    /// The size of a file, none when it is not there.
    fn size_of(&mut self, path: &Path) -> Option<u64> {
        let (folder, name) = (path.parent()?, path.file_name()?);
        if !self.listed.contains_key(folder) {
            let known = folder.ancestors().any(|f| self.absent.contains(f));
            let list = if known { None } else { Self::list(folder) };
            if list.is_none() && !known {
                let above = folder.ancestors().take_while(|f| !f.exists());
                self.absent.extend(above.last().map(PathBuf::from));
            }
            self.listed.insert(folder.to_path_buf(), list);
        }
        // A name the list does not have as written is asked for: in another
        // case, behind a link, or in a folder that cannot be listed.
        let listed = self.listed[folder].as_ref()?;
        listed.get(name).copied().or_else(|| {
            let meta = std::fs::metadata(path).ok().filter(|m| m.is_file())?;
            Some(meta.len())
        })
    }

    /// Whether a saved file is still there (see `is_there`).
    fn has_saved(&mut self, path: &Path) -> bool {
        self.seen.contains(path) || self.size_of(path).is_some() || is_unpacked(path)
    }
}

/// A place and the size of the file it had.
type Place<'a> = (&'a str, Option<u64>);

/// The files at these places under `dir` that are there and as large as they
/// were: one that was cut short on its way is none. Several folders are looked
/// into at once.
fn files_at<'a>(dir: &Path, mut places: Vec<Place<'a>>) -> HashMap<Place<'a>, Option<String>> {
    // (Those of one folder after each other.)
    places.sort_unstable();
    let each = places.len().div_ceil(8).max(1);
    std::thread::scope(|scope| {
        let parts: Vec<_> = places
            .chunks(each)
            .map(|part| {
                scope.spawn(move || {
                    let mut folders = Folders::default();
                    let found = part.iter().map(|&(place, size)| {
                        let mut path = dir.to_path_buf();
                        path.extend(place.split('/'));
                        let there = portable(place)
                            && match size {
                                Some(size) => folders.size_of(&path) == Some(size),
                                None => folders.has_saved(&path),
                            };
                        // (Spelled as the app notes paths, or what looks
                        // for one later would miss it.)
                        let path = there.then(|| super::native(&path.to_string_lossy()));
                        ((place, size), path)
                    });
                    found.collect::<Vec<_>>()
                })
            })
            .collect();
        parts
            .into_iter()
            .flat_map(|part| part.join().unwrap())
            .collect()
    })
}

/// The post a file name belongs to.
fn owner_in(conn: &Connection, path: &str) -> rusqlite::Result<Option<String>> {
    conn.prepare_cached("SELECT post FROM names WHERE path = ?1")?
        .query_row([fold_path(Path::new(path))], |r| r.get(0))
        .optional()
}

/// The record of a content: its post and where it is.
fn record_in(conn: &Connection, hash: &str) -> rusqlite::Result<Option<(String, String)>> {
    conn.prepare_cached("SELECT post, path FROM files WHERE hash = ?1")?
        .query_row([hash], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()
}

/// The copies of a content a post has. (Not those of all posts: a banner can be
/// in thousands.)
fn copies_of(conn: &Connection, hash: &str, post: &str) -> rusqlite::Result<Vec<(String, String)>> {
    let sql = "SELECT post, path FROM file_copies WHERE hash = ?1 AND post = ?2";
    let mut stmt = conn.prepare_cached(sql)?;
    let rows = stmt.query_map([hash, post], |r| Ok((r.get(0)?, r.get(1)?)))?;
    rows.collect()
}

/// Whether a record is right: its file is there, nobody else's by now, and
/// was not just found to be another.
fn holds(
    conn: &Connection,
    folders: &mut Folders,
    hash: &str,
    (post, path): (&str, &str),
) -> rusqlite::Result<bool> {
    let owned = owner_in(conn, path)?.is_none_or(|o| o == post);
    let other = |now: &String| now != hash;
    let changed = folders.hold.get(&fold_path(Path::new(path)));
    Ok(owned && !changed.is_some_and(other) && folders.has_saved(Path::new(path)))
}

/// Writes down the record of a content, or a copy of it.
fn write_record(
    conn: &Connection,
    copy: bool,
    file: (&str, &str, &str),
    at: i64,
) -> rusqlite::Result<()> {
    let (hash, post, path) = file;
    let sql = match copy {
        true => "INSERT OR REPLACE INTO file_copies (hash, post, path, at) VALUES (?1, ?2, ?3, ?4)",
        false => "INSERT OR REPLACE INTO files (hash, post, path, at) VALUES (?1, ?2, ?3, ?4)",
    };
    conn.prepare_cached(sql)?
        .execute(params![hash, post, path, at])
        .map(|_| ())
}

/// Takes note of a file that was looked at: its content is what was said.
/// Whether it was news.
fn note(
    conn: &Connection,
    folders: &mut Folders,
    file: &KnownFile,
    at: i64,
) -> rusqlite::Result<bool> {
    let KnownFile { hash, post, path } = file;
    let owner = owner_in(conn, path)?;
    let here = |of: &(String, String)| {
        fold_path(Path::new(&of.1)) == fold_path(Path::new(path))
            && owner.as_ref().is_none_or(|o| *o == of.0)
    };
    let record = record_in(conn, hash)?;
    let copies = copies_of(conn, hash, post)?;
    let theirs = match &owner {
        Some(owner) if owner != post => copies_of(conn, hash, owner)?,
        _ => vec![],
    };
    if record.iter().chain(&copies).chain(&theirs).any(here) {
        return Ok(false);
    }
    let right = match &record {
        Some((post, path)) => holds(conn, folders, hash, (post, path))?.then_some(post),
        None => None,
    };
    let copy = match right {
        None => false,
        Some(first) => {
            // Another post's file: this one is a copy the post has itself,
            // unless it has one already.
            let mut has = false;
            for of in &copies {
                has |= holds(conn, folders, hash, (&of.0, &of.1))?;
            }
            if first == post || has {
                return Ok(false);
            }
            true
        }
    };
    write_record(conn, copy, (hash, post, path), at)?;
    conn.prepare_cached(super::OWN)?
        .execute([&fold_path(Path::new(path)), post])?;
    Ok(true)
}

/// Takes a record of a backup whose file is there, where nothing says
/// otherwise here. Whether the post has the file.
fn take(
    conn: &Connection,
    folders: &mut Folders,
    copy: bool,
    file: (&str, &str, &str),
    at: i64,
) -> rusqlite::Result<bool> {
    let (hash, post, path) = file;
    // Another post's file is there now.
    if owner_in(conn, path)?.is_some_and(|o| o != post) {
        return Ok(false);
    }
    // It is recorded already. (By an old version, which noted no owner, maybe
    // for another post: then it stays that one's.)
    let record = record_in(conn, hash)?;
    let same = |of: &(String, String)| fold_path(Path::new(&of.1)) == fold_path(Path::new(path));
    if record.iter().any(same) || copies_of(conn, hash, post)?.iter().any(same) {
        return Ok(true);
    }
    let right = match &record {
        Some((post, path)) => holds(conn, folders, hash, (post, path))?,
        None => false,
    };
    write_record(conn, copy || right, file, at)?;
    conn.prepare_cached("INSERT OR IGNORE INTO names (path, post) VALUES (?1, ?2)")?
        .execute([&fold_path(Path::new(path)), post])?;
    Ok(true)
}

/// Whether a post counts as downloaded already.
fn has_post(conn: &Connection, key: &str) -> rusqlite::Result<bool> {
    conn.prepare_cached("SELECT 1 FROM posts WHERE key = ?1")?
        .exists([key])
}

fn add_post(conn: &Connection, key: &str, title: &str, at: i64) -> rusqlite::Result<()> {
    conn.prepare_cached("INSERT INTO posts (key, title, at) VALUES (?1, ?2, ?3)")?
        .execute(params![key, title, at])
        .map(|_| ())
}

/// Whether every file of a post is known: saved somewhere, or with
/// `own_copies` (complete folders) saved for this post.
fn all_known(
    conn: &Connection,
    folders: &mut Folders,
    post: &WholePost,
    own_copies: bool,
) -> rusqlite::Result<bool> {
    for hash in &post.hashes {
        let mut of = record_in(conn, hash)?.into_iter().collect::<Vec<_>>();
        if own_copies {
            of.extend(copies_of(conn, hash, &post.key)?);
            of.retain(|(p, _)| *p == post.key);
        }
        let mut known = false;
        for (post, path) in &of {
            known |= holds(conn, folders, hash, (post, path))?;
        }
        if !known {
            return Ok(false);
        }
    }
    Ok(!post.hashes.is_empty())
}

impl Store {
    /// Notes files that are on this device, at the places they are, and marks
    /// the posts whose files are all known then. With `keep` false nothing is
    /// written: it only says what would be.
    pub fn remember(
        &self,
        files: &[(KnownFile, i64)],
        posts: &[WholePost],
        own_copies: bool,
        now: i64,
        keep: bool,
    ) -> Result<Remembered> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(err)?;
        let mut done = Remembered::default();
        let mut folders = Folders::default();
        let paths = files.iter().map(|(f, _)| PathBuf::from(&f.path));
        folders.seen.extend(paths);
        let hold = files.iter().map(|(f, _)| f);
        let hold = hold.map(|f| (fold_path(Path::new(&f.path)), f.hash.clone()));
        folders.hold = hold.collect();
        for (file, at) in files {
            done.files += u32::from(note(&tx, &mut folders, file, *at).map_err(err)?);
        }
        for post in posts {
            let new = !has_post(&tx, &post.key).map_err(err)?;
            if new && all_known(&tx, &mut folders, post, own_copies).map_err(err)? {
                // (First: without a word of its texts it would count as one
                // downloaded before they were noted.)
                texts_in(&tx, &post.key)
                    .and_then(|texts| write_texts(&tx, &post.key, &texts))
                    .and_then(|()| add_post(&tx, &post.key, &post.title, now))
                    .map_err(err)?;
                done.posts += 1;
            }
        }
        // (Dropped otherwise, which takes it all back.)
        if keep {
            tx.commit().map_err(err)?;
        }
        Ok(done)
    }

    /// Writes the record of what was downloaded as a backup has it, one row at
    /// a time. Files that are not there any more or not under `dir` are left
    /// out, and the marks of their posts with them: another device could not
    /// have them. Says how many there are of both.
    pub fn write_library(&self, dir: &str, out: &mut dyn Write) -> io::Result<LeftOut> {
        let conn = self.conn.lock();
        let mut folders = Folders::default();
        let by = std::hash::RandomState::new();
        let mut outside: HashSet<String> = HashSet::new();
        let mut gone: HashSet<String> = HashSet::new();
        // What each post has, by content, and what it lacks. (As numbers: there
        // can be hundreds of thousands.)
        let mut has: HashSet<u64> = HashSet::new();
        let mut lost: Vec<(u64, String)> = Vec::new();
        let of = |hash: &str, post: &str| std::hash::BuildHasher::hash_one(&by, (hash, post));
        let sql = io::Error::other::<rusqlite::Error>;
        for (name, table) in [("{\"files\":[", "files"), ("],\"copies\":[", "file_copies")] {
            out.write_all(name.as_bytes())?;
            let select = format!("SELECT hash, post, path, at FROM {table}");
            let mut stmt = conn.prepare(&select).map_err(sql)?;
            let mut rows = stmt.query([]).map_err(sql)?;
            let mut comma = "";
            while let Some(row) = rows.next().map_err(sql)? {
                let text = |n| row.get::<_, String>(n).map_err(sql);
                let (hash, post, path) = (text(0)?, text(1)?, text(2)?);
                let at: i64 = row.get(3).map_err(sql)?;
                // A file of another post has the name by now.
                if owner_in(&conn, &path)
                    .map_err(sql)?
                    .is_some_and(|o| o != post)
                {
                    lost.push((of(&hash, &post), post));
                    continue;
                }
                let size = folders.size_of(Path::new(&path));
                if size.is_none() && !is_unpacked(Path::new(&path)) {
                    gone.insert(path);
                    lost.push((of(&hash, &post), post));
                    continue;
                }
                let Some(place) = place_under(dir, &path) else {
                    outside.insert(path);
                    lost.push((of(&hash, &post), post));
                    continue;
                };
                has.insert(of(&hash, &post));
                out.write_all(comma.as_bytes())?;
                comma = ",";
                serde_json::to_writer(&mut *out, &(place, hash, post, at, size))?;
            }
        }
        // A post that has the same content at another place lacks nothing.
        lost.retain(|(what, _)| !has.contains(what));
        let left: HashSet<String> = lost.into_iter().map(|(_, post)| post).collect();
        out.write_all(b"],\"posts\":[")?;
        let mut stmt = conn
            .prepare("SELECT key, title, at FROM posts")
            .map_err(sql)?;
        let mut rows = stmt.query([]).map_err(sql)?;
        let mut comma = "";
        while let Some(row) = rows.next().map_err(sql)? {
            let text = |n| row.get::<_, String>(n).map_err(sql);
            let (key, title) = (text(0)?, text(1)?);
            if left.contains(&key) {
                continue;
            }
            let at: i64 = row.get(2).map_err(sql)?;
            out.write_all(comma.as_bytes())?;
            comma = ",";
            serde_json::to_writer(&mut *out, &(key, title, at))?;
        }
        out.write_all(b"],\"texts\":[")?;
        let mut stmt = conn.prepare("SELECT post, kinds FROM texts").map_err(sql)?;
        let mut rows = stmt.query([]).map_err(sql)?;
        let mut comma = "";
        while let Some(row) = rows.next().map_err(sql)? {
            let text = |n| row.get::<_, String>(n).map_err(sql);
            out.write_all(comma.as_bytes())?;
            comma = ",";
            serde_json::to_writer(&mut *out, &(text(0)?, text(1)?))?;
        }
        out.write_all(b"],\"seen\":[")?;
        let mut stmt = conn.prepare("SELECT key, at FROM seen").map_err(sql)?;
        let mut rows = stmt.query([]).map_err(sql)?;
        let mut comma = "";
        while let Some(row) = rows.next().map_err(sql)? {
            let key: String = row.get(0).map_err(sql)?;
            let at: i64 = row.get(1).map_err(sql)?;
            out.write_all(comma.as_bytes())?;
            comma = ",";
            serde_json::to_writer(&mut *out, &(key, at))?;
        }
        // The files of outside links. A post that lacks one here is not told
        // which of its links are through: they are looked at again.
        let mut lacking: HashSet<String> = HashSet::new();
        out.write_all(b"],\"outside\":[")?;
        let select = "SELECT post, file, path, size, at, link FROM outside WHERE path <> ''";
        let mut stmt = conn.prepare(select).map_err(sql)?;
        let mut rows = stmt.query([]).map_err(sql)?;
        let mut comma = "";
        while let Some(row) = rows.next().map_err(sql)? {
            let text = |n| row.get::<_, String>(n).map_err(sql);
            let (post, file, path) = (text(0)?, text(1)?, text(2)?);
            let size: i64 = row.get(3).map_err(sql)?;
            let at: i64 = row.get(4).map_err(sql)?;
            let link = text(5)?;
            let there = folders.size_of(Path::new(&path));
            if there.is_none() && !is_unpacked(Path::new(&path)) {
                gone.insert(path);
                lacking.insert(post);
                continue;
            }
            let Some(place) = place_under(dir, &path) else {
                outside.insert(path);
                lacking.insert(post);
                continue;
            };
            out.write_all(comma.as_bytes())?;
            comma = ",";
            let size = size.max(0) as u64;
            serde_json::to_writer(&mut *out, &(place, post, file, there, size, at, link))?;
        }
        out.write_all(b"],\"links\":[")?;
        let select = "SELECT post, file, mark, until, at FROM outside WHERE path = ''";
        let mut stmt = conn.prepare(select).map_err(sql)?;
        let mut rows = stmt.query([]).map_err(sql)?;
        let mut comma = "";
        while let Some(row) = rows.next().map_err(sql)? {
            let text = |n| row.get::<_, String>(n).map_err(sql);
            let number = |n| row.get::<_, i64>(n).map_err(sql);
            let post = text(0)?;
            if lacking.contains(&post) {
                continue;
            }
            out.write_all(comma.as_bytes())?;
            comma = ",";
            let row = (post, text(1)?, text(2)?, number(3)?, number(4)?);
            serde_json::to_writer(&mut *out, &row)?;
        }
        out.write_all(b"]}")?;
        Ok(LeftOut {
            outside: outside.len() as u32,
            gone: gone.len() as u32,
        })
    }

    /// Takes over the record of a backup: a file only when it is at its place
    /// under `dir`, a downloaded post only when none of the files recorded for
    /// it is missing.
    /// All of it or nothing.
    pub fn restore_library(&self, rows: &LibraryRows, dir: &Path) -> Result<Restored> {
        let all = || rows.files.iter().chain(&rows.copies);
        let places = rows.places();
        // (Looked for before the library is held.)
        let found = files_at(dir, places.iter().copied().collect());
        let shared: HashSet<Place> = rows.outside.iter().map(|f| (&*f.0, f.3)).collect();
        let shared = files_at(dir, shared.into_iter().collect());
        let mut done = Restored {
            files: places.len() as u32,
            found: found.values().flatten().count() as u32,
            posts: 0,
        };
        let mut conn = self.conn.lock();
        let tx = conn.transaction().map_err(err)?;
        let mut folders = Folders::default();
        folders
            .seen
            .extend(found.values().flatten().map(PathBuf::from));
        let mut files: HashSet<(&str, &str)> = HashSet::new();
        for (list, copy) in [(&rows.files, false), (&rows.copies, true)] {
            for FileRow(place, hash, post, at, size) in list {
                let Some(path) = &found[&(&**place, *size)] else {
                    continue;
                };
                if hash.is_empty() || PostRef::from_key(post).is_none() {
                    continue;
                }
                let at = (*at).clamp(0, super::LAST_TIME);
                if take(&tx, &mut folders, copy, (hash, post, path), at).map_err(err)? {
                    files.insert((hash, post));
                }
            }
        }
        // Posts with a file that is here, and posts with one that is not, nor
        // the same at another place, or with one of their links that is not.
        let here: HashSet<&str> = files.iter().map(|(_, post)| *post).collect();
        let lacks = all().filter(|f| !files.contains(&(&*f.1, &*f.2)));
        let unlinked = rows.outside.iter();
        let unlinked = unlinked.filter(|f| shared[&(&*f.0, f.3)].is_none());
        let missing = lacks.map(|f| &*f.2).chain(unlinked.map(|f| &*f.1));
        let missing: HashSet<&str> = missing.collect();
        let whole = done.found == done.files;
        // (A post with no file named has them under others, or none.)
        let takes = |key: &str| {
            !missing.contains(key)
                && (whole || here.contains(key))
                && PostRef::from_key(key).is_some()
        };
        // (The texts first: a post here without any counts as having all.)
        for TextRow(key, kinds) in rows.texts.iter().filter(|t| takes(&t.0)) {
            let kinds = kinds.split_whitespace();
            let kinds = kinds.filter(|k| TEXT_KINDS.contains(k));
            texts_in(&tx, key)
                .and_then(|mut all| {
                    all.extend(kinds.map(str::to_string));
                    write_texts(&tx, key, &all)
                })
                .map_err(err)?;
        }
        for PostRow(key, title, at) in rows.posts.iter().filter(|p| takes(&p.0)) {
            if !has_post(&tx, key).map_err(err)? {
                add_post(&tx, key, title, (*at).clamp(0, super::LAST_TIME)).map_err(err)?;
                done.posts += 1;
            }
        }
        for SeenRow(key, at) in &rows.seen {
            tx.prepare_cached("INSERT OR IGNORE INTO seen (key, at) VALUES (?1, ?2)")
                .and_then(|mut s| s.execute(params![key, (*at).clamp(0, super::LAST_TIME)]))
                .map_err(err)?;
        }
        restore_outside(&tx, rows, &shared).map_err(err)?;
        tx.commit().map_err(err)?;
        Ok(done)
    }
}

/// Takes over what a backup says of outside links: a file that is at its
/// place, and a link of a post that lacks none of its files. A record whose
/// file is here stays as it is.
fn restore_outside(
    conn: &Connection,
    rows: &LibraryRows,
    found: &HashMap<Place, Option<String>>,
) -> rusqlite::Result<()> {
    let mut known = conn.prepare("SELECT path FROM outside WHERE post = ?1 AND file = ?2")?;
    let mut add = conn.prepare(
        "INSERT OR REPLACE INTO outside (post, file, path, size, at, mark, until, link)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    // Whose a file is comes along; what a newer note says stays.
    let mut own = conn.prepare("INSERT OR IGNORE INTO names (path, post) VALUES (?1, ?2)")?;
    let mut lacking: HashSet<&str> = HashSet::new();
    for OutsideRow(place, post, file, there, size, at, link) in &rows.outside {
        let Some(path) = &found[&(&**place, *there)] else {
            lacking.insert(post);
            continue;
        };
        if PostRef::from_key(post).is_none() || file.is_empty() || file.starts_with("link:") {
            continue;
        }
        // (A name that was only in the way is the other file's.)
        if !file.starts_with("kept:") && !link.is_empty() {
            own.execute([&fold_path(Path::new(path)), &**link])?;
        }
        let old: Option<String> = known
            .query_row([&**post, &**file], |r| r.get(0))
            .optional()?;
        if !old.is_some_and(|old| is_there(Path::new(&old))) {
            let size = (*size).min(i64::MAX as u64) as i64;
            let at = (*at).clamp(0, super::LAST_TIME);
            add.execute(params![post, file, path, size, at, "", 0, link])?;
        }
    }
    for LinkRow(post, file, mark, until, at) in &rows.links {
        let wanted = !lacking.contains(&**post)
            && PostRef::from_key(post).is_some()
            && file.starts_with("link:")
            && !known.exists([&**post, &**file])?;
        if wanted {
            let until = (*until).clamp(0, super::LAST_TIME);
            let at = (*at).clamp(0, super::LAST_TIME);
            add.execute(params![post, file, "", 0, at, mark, until, ""])?;
        }
    }
    Ok(())
}

impl LibraryRows<'_> {
    /// The files it names: each place under the download folder once.
    fn places(&self) -> HashSet<Place<'_>> {
        let all = self.files.iter().chain(&self.copies);
        all.map(|f| (&*f.0, f.4)).collect()
    }

    /// The same with the files of shared links.
    fn all_places(&self) -> HashSet<Place<'_>> {
        let shared = self.outside.iter().map(|f| (&*f.0, f.3));
        self.places().into_iter().chain(shared).collect()
    }

    /// How many downloaded files it names.
    pub fn named(&self) -> usize {
        self.all_places().len()
    }

    /// How many of the files are at their places under this folder.
    pub fn found_under(&self, dir: &Path) -> usize {
        let found = files_at(dir, self.all_places().into_iter().collect());
        found.values().flatten().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(path: &Path) -> String {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"x").unwrap();
        path.to_string_lossy().into_owned()
    }

    fn file(hash: &str, post: &str, path: &str) -> (KnownFile, i64) {
        let (hash, post, path) = (hash.into(), post.into(), path.into());
        (KnownFile { hash, post, path }, 3)
    }

    fn post(key: &str, hashes: &[&str]) -> WholePost {
        WholePost {
            key: key.into(),
            title: "T".into(),
            hashes: hashes.iter().map(|h| h.to_string()).collect(),
        }
    }

    fn records(store: &Store) -> Vec<(String, String, String)> {
        let mut all: Vec<_> = store
            .list_saved_files()
            .into_iter()
            .map(|(k, _)| (k.hash, k.post, k.path))
            .collect();
        all.sort();
        all
    }

    const A: &str = "patreon:7:1";
    const B: &str = "patreon:7:2";

    #[test]
    fn a_right_record_stays_and_a_wrong_one_gives_way() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::in_memory();
        let there = put(&dir.path().join("there.png"));
        let here = put(&dir.path().join("here.png"));
        let third = put(&dir.path().join("third.png"));
        let note = |post: &str, path: &str| {
            let files = [file("h", post, path)];
            store.remember(&files, &[], false, 9, true).unwrap().files
        };
        store.record_file("h", A, &there, 1).unwrap();
        // The same post's second copy adds nothing; nor does the same place.
        assert_eq!(note(A, &here), 0);
        assert_eq!(note(A, &there), 0);
        assert_eq!(note(B, &there), 0);
        // Another post's is a copy, once.
        assert_eq!(note(B, &here), 1);
        assert_eq!(note(B, &here), 0);
        assert_eq!(note(B, &third), 0);
        assert_eq!(store.path_of("h"), Some(there.clone()));
        let both = [
            ("h".into(), A.into(), there.clone()),
            ("h".into(), B.into(), here.clone()),
        ];
        let mut both = both.to_vec();
        both.sort();
        assert_eq!(records(&store), both);
        // A record whose name another post has by now is no record.
        store.own(Path::new(&there), "patreon:7:9").unwrap();
        assert_eq!(note(A, &third), 1);
        assert_eq!(store.path_of("h"), Some(third.clone()));
        // Nor is one whose file is gone.
        std::fs::remove_file(&third).unwrap();
        let fourth = put(&dir.path().join("fourth.png"));
        assert_eq!(note(A, &fourth), 1);
        assert_eq!(store.path_of("h"), Some(fourth.clone()));
        assert_eq!(store.owner_of(Path::new(&fourth)).as_deref(), Some(A));
    }

    #[test]
    fn a_post_counts_as_downloaded_once_all_its_files_are_known() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::in_memory();
        let one = put(&dir.path().join("1.png"));
        let files = [file("h1", A, &one)];
        let posts = [
            post(A, &["h1"]),
            post(B, &["h1"]),
            post("patreon:7:3", &["h1", "h2"]),
            post("patreon:7:4", &[]),
        ];
        // Looking only: it says what would be, and nothing is.
        let looked = store.remember(&files, &posts, false, 9, false).unwrap();
        assert_eq!(looked, Remembered { files: 1, posts: 2 });
        assert!(records(&store).is_empty());
        assert!(store.known_posts(&[A.into(), B.into()]).is_empty());
        // With complete folders only the post that has the copy.
        let own = store.remember(&files, &posts, true, 9, false).unwrap();
        assert_eq!(own, Remembered { files: 1, posts: 1 });
        let done = store.remember(&files, &posts, false, 9, true).unwrap();
        assert_eq!(done, looked);
        let keys: Vec<String> = posts.iter().map(|p| p.key.clone()).collect();
        assert_eq!(store.known_posts(&keys), [A.into(), B.into()].into());
        // Nothing is said of their texts, and a post marked already stays.
        assert!(store.texts_of(A).is_empty());
        store.record_texts(A, &["text"]).unwrap();
        let again = store.remember(&files, &posts, false, 10, true).unwrap();
        assert_eq!(again, Remembered::default());
        assert_eq!(store.texts_of(A), ["text".to_string()].into());
    }

    #[test]
    fn only_places_under_a_folder_that_every_system_takes() {
        for good in [
            "a.png",
            "Art/Aster (patreon)/01_a.png",
            "com10/x",
            ".nomedia",
        ] {
            assert!(portable(good), "{good}");
        }
        let long = "a".repeat(256);
        let deep = "a/".repeat(2100) + "a";
        for bad in [
            "",
            "/a",
            "a/",
            "a//b",
            ".",
            "..",
            "a/../b",
            "../a",
            "C:",
            "C:/Windows/x",
            "a\\b",
            "..\\..\\x",
            "\\\\server\\share",
            "a./b",
            "a /b",
            "con",
            "x/NUL.txt",
            "lpt1 .png",
            "a:b",
            "a<b",
            "a|b",
            "a?b",
            "a*b",
            "a\"b",
            "a\u{1}b",
            &long,
            &deep,
        ] {
            assert!(!portable(bad), "{bad:?}");
        }
        let under = |dir: &str, path: &str| place_under(dir, path);
        assert_eq!(
            under("/d/Art", "/d/Art/a/b.png").as_deref(),
            Some("a/b.png")
        );
        assert_eq!(under("/d/Art/", "/d/Art//b.png").as_deref(), Some("b.png"));
        assert_eq!(under("/d/Art", "/d/Art2/b.png"), None);
        assert_eq!(under("/d/Art", "/d/Art"), None);
        assert_eq!(under("/d/Art", "/d/b.png"), None);
        assert_eq!(under("/d/Art", "/d/Art/../b.png"), None);
        assert_eq!(under("/d/Art", "/d/Art/con.png"), None);
        #[cfg(windows)]
        {
            assert_eq!(
                under("C:/d/art", r"C:\d\Art\x\b.png").as_deref(),
                Some("x/b.png")
            );
            assert_eq!(under(r"C:\d", r"D:\d\b.png"), None);
        }
    }

    /// A library with downloads, as it is written to a backup.
    fn library(dir: &Path) -> (Store, String, u32) {
        let store = Store::in_memory();
        let old = dir.join("old");
        let at = |name: &str| put(&old.join(name));
        store.record_file("h1", A, &at("Aster/1.png"), 1).unwrap();
        store.record_file("h2", B, &at("Aster/2.png"), 2).unwrap();
        store
            .record_copy("h1", B, &at("Aster/copy.png"), 3)
            .unwrap();
        // Outside the download folder: left out, and its post's mark with it.
        let away = put(&dir.join("away/3.png"));
        store.record_file("h3", "patreon:7:3", &away, 4).unwrap();
        // A file of another post has the name by now.
        let taken = at("Aster/taken.png");
        store.record_file("h4", "patreon:7:4", &taken, 5).unwrap();
        store.own(Path::new(&taken), "patreon:7:9").unwrap();
        for key in [A, B, "patreon:7:3", "patreon:7:5"] {
            store.record_texts(key, &[]).unwrap();
            store.record_post(key, "T", 6).unwrap();
        }
        store.record_texts(A, &["text", "links"]).unwrap();
        store
            .record_post("patreon:7:6", "Before texts were noted", 6)
            .unwrap();
        store.mark_seen("patreon:7:8", 7).unwrap();
        let mut out = Vec::new();
        let outside = store
            .write_library(old.to_str().unwrap(), &mut out)
            .unwrap();
        (store, String::from_utf8(out).unwrap(), outside.outside)
    }

    fn restore(store: &Store, text: &str, dir: &Path) -> Restored {
        let rows: LibraryRows = serde_json::from_str(text).unwrap();
        store.restore_library(&rows, dir).unwrap()
    }

    #[test]
    fn a_backup_carries_the_record_to_another_folder() {
        let dir = tempfile::tempdir().unwrap();
        let (_, text, outside) = library(dir.path());
        assert_eq!(outside, 1);
        assert!(text.contains("\"Aster/1.png\""), "{text}");
        assert!(!text.contains("away") && !text.contains("taken"), "{text}");

        // All of it was copied.
        let new = dir.path().join("new");
        for name in ["Aster/1.png", "Aster/2.png", "Aster/copy.png"] {
            put(&new.join(name));
        }
        let store = Store::in_memory();
        let done = restore(&store, &text, &new);
        assert_eq!(
            done,
            Restored {
                files: 3,
                found: 3,
                posts: 4
            }
        );
        let native = |name: &str| {
            let mut path = new.clone();
            path.extend(name.split('/'));
            path.to_string_lossy().into_owned()
        };
        assert_eq!(store.path_of("h1"), Some(native("Aster/1.png")));
        assert_eq!(store.known_hashes(&["h1".into(), "h2".into()]).len(), 2);
        assert!(!store.known_in(B, &["h1".into()]).is_empty());
        assert_eq!(store.path_of("h3"), None);
        assert_eq!(store.path_of("h4"), None);
        let keys: Vec<String> = (1..=6).map(|n| format!("patreon:7:{n}")).collect();
        let known = store.known_posts(&keys);
        let marked: Vec<_> = keys.iter().filter(|k| known.contains(*k)).collect();
        assert_eq!(marked, [A, B, "patreon:7:5", "patreon:7:6"]);
        let texts = ["text".to_string(), "links".to_string()];
        assert_eq!(store.texts_of(A), texts.into());
        assert!(store.texts_of(B).is_empty());
        // One from before they were noted still has all.
        assert_eq!(store.texts_of("patreon:7:6").len(), TEXT_KINDS.len());
        assert!(!store.seen_posts(&["patreon:7:8".into()]).is_empty());
        // Again, nothing changes.
        let before = records(&store);
        assert_eq!(restore(&store, &text, &new).posts, 0);
        assert_eq!(records(&store), before);
    }

    /// The files of outside links come along, and what says that a link is
    /// through only with all the files of its post.
    #[test]
    fn a_backup_carries_the_record_of_outside_links() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old");
        let store = Store::in_memory();
        let at = |name: &str| old.join(name);
        for name in ["a.bin", "b.bin"] {
            put(&at(name));
        }
        // Unpacked and deleted: only its folder is left.
        std::fs::create_dir_all(at("set")).unwrap();
        put(&dir.path().join("away.bin"));
        let note = |post: &str, file: &str, path: &Path, size: u64| {
            store
                .record_outside(post, "l", file, path, size, 7)
                .unwrap();
        };
        note(A, "Mega:1", &at("a.bin"), 1);
        note(A, "Mega:2", &at("set.zip"), 40);
        note(B, "Mega:3", &at("b.bin"), 1);
        note("patreon:7:3", "Mega:4", &at("deleted.bin"), 1);
        note("patreon:7:4", "Mega:5", &dir.path().join("away.bin"), 1);
        let link = "https://mega.nz/folder/x#k".to_string();
        for post in [A, B, "patreon:7:3", "patreon:7:4", "patreon:7:5"] {
            store.record_link(post, &link, "m", 9, 8).unwrap();
        }
        let mut out = Vec::new();
        let left = store.write_library(old.to_str().unwrap(), &mut out);
        assert_eq!(
            left.unwrap(),
            LeftOut {
                outside: 1,
                gone: 1
            }
        );
        let text = String::from_utf8(out).unwrap();

        // One of them did not come along.
        let new = dir.path().join("new");
        let refusing = Store::in_memory();
        refusing.refuse("outside");
        put(&new.join("a.bin"));
        std::fs::create_dir_all(new.join("set")).unwrap();
        let rows: LibraryRows = serde_json::from_str(&text).unwrap();
        assert_eq!(rows.found_under(&new), 2);
        let why = refusing.restore_library(&rows, &new).unwrap_err();
        assert!(why.contains("refused"), "{why}");
        let other = Store::in_memory();
        restore(&other, &text, &new);
        let through = |store: &Store, post: &str| store.outside_complete(post, &[&link], "m", 1);
        assert!(through(&other, A) && through(&other, "patreon:7:5"));
        assert!(!through(&other, B) && !through(&other, "patreon:7:3"));
        assert!(!through(&other, "patreon:7:4"));
        assert_eq!(other.outside_places("Mega:2")[0].size, 40);
        assert!(other.outside_places("Mega:3").is_empty());

        // What a row cannot mean is passed over.
        let odd = format!(
            "{{\"outside\":[[\"a.bin\",\"nobody\",\"f\",1,1,1,\"\"],[\"a.bin\",\"{A}\",\"\",1,1,1,\"\"],
              [\"a.bin\",\"{A}\",\"link:y\",1,1,1,\"\"]]}}"
        );
        let empty = Store::in_memory();
        restore(&empty, &odd, &new);
        assert!(empty.outside_places("f").is_empty());
        assert!(empty.outside_places("link:y").is_empty());

        // A record whose file is here stays; one whose file is gone gives way.
        let here = dir.path().join("here.bin");
        put(&here);
        other.record_outside(A, "l", "Mega:1", &here, 1, 1).unwrap();
        other
            .record_outside(A, "l", "Mega:2", &dir.path().join("no.bin"), 1, 1)
            .unwrap();
        restore(&other, &text, &new);
        assert_eq!(other.outside_places("Mega:1")[0].at, 1);
        assert_eq!(other.outside_places("Mega:2")[0].size, 40);

        // What came along still says which link it was of.
        assert!(other.has_link_files(A, "l"));
        std::fs::remove_dir_all(new.join("set")).unwrap();
        other.record_link(A, "l", "", 0, 9).unwrap();
        assert!(other.outside_places("Mega:2").is_empty());
        assert_eq!(other.outside_places("Mega:1").len(), 1);
    }

    /// What is restored of outside files is spelled as the app spells paths
    /// and says whose each is, never over a newer word; a post that lacks one
    /// is not told as downloaded.
    #[test]
    fn a_restored_outside_file_is_found_and_has_its_link() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old");
        let store = Store::in_memory();
        let note = |post: &str, file: &str, name: &str| {
            put(&old.join(name));
            store
                .record_outside(post, "l", file, &old.join(name), 1, 7)
                .unwrap();
        };
        note(A, "Mega:1", "Links/a.bin");
        note(B, "Mega:2", "Links/b.bin");
        put(&old.join("c.bin"));
        store
            .record_kept(A, "l", "Mega:3", &old.join("c.bin"), 5, 7)
            .unwrap();
        for post in [A, B] {
            store.record_texts(post, &["outside"]).unwrap();
            store.record_post(post, "T", 6).unwrap();
        }
        let mut out = Vec::new();
        store
            .write_library(old.to_str().unwrap(), &mut out)
            .unwrap();
        let text = String::from_utf8(out).unwrap();
        let new = dir.path().join("new");
        for name in ["Links/a.bin", "c.bin"] {
            put(&new.join(name));
        }
        // (A folder written with the other slash.)
        let slashed = PathBuf::from(new.to_string_lossy().replace('\\', "/"));
        let other = Store::in_memory();
        restore(&other, &text, &slashed);
        let at = new.join("Links").join("a.bin");
        let places = other.outside_places("Mega:1");
        assert_eq!(places[0].path, at.to_string_lossy());
        let link = Some(super::super::outside::link_row("l"));
        assert_eq!(other.owner_of(&at), link);
        // (The name that was in the way is the other file's.)
        assert_eq!(other.owner_of(&new.join("c.bin")), None);
        let known = other.known_posts(&[A.into(), B.into()]);
        assert_eq!(known, HashSet::from([A.to_string()]));
        other.own(&at, "patreon:7:9").unwrap();
        restore(&other, &text, &slashed);
        assert_eq!(other.owner_of(&at).as_deref(), Some("patreon:7:9"));
    }

    #[test]
    fn only_what_is_there_is_taken_from_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let (_, text, _) = library(dir.path());
        let new = dir.path().join("new");
        put(&new.join("Aster/1.png"));
        let store = Store::in_memory();
        let done = restore(&store, &text, &new);
        // The second post lacks a file, so neither it nor the posts with no
        // file named count.
        assert_eq!(
            done,
            Restored {
                files: 3,
                found: 1,
                posts: 1
            }
        );
        assert_eq!(store.path_of("h2"), None);
        assert_eq!(store.known_posts(&[B.into()]), HashSet::new());
        assert!(store.texts_of(B).is_empty());
        assert_eq!(store.texts_of("patreon:7:6"), HashSet::new());

        // Nothing copied at all.
        let empty = Store::in_memory();
        let done = restore(&empty, &text, &dir.path().join("none"));
        assert_eq!((done.found, done.posts), (0, 0));
        assert!(records(&empty).is_empty());
    }

    /// What was deleted long ago does not count, neither in the backup nor
    /// against the posts that have no part in it.
    #[test]
    fn files_that_are_gone_are_not_in_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old");
        let store = Store::in_memory();
        let kept = put(&old.join("kept.png"));
        store.record_file("h1", A, &kept, 1).unwrap();
        let gone = old.join("gone.png");
        store
            .record_file("h2", B, &gone.to_string_lossy(), 1)
            .unwrap();
        for key in [A, B, "patreon:7:5"] {
            store.record_post(key, "T", 6).unwrap();
        }
        let mut out = Vec::new();
        let dir_text = old.to_str().unwrap();
        let left = store.write_library(dir_text, &mut out).unwrap();
        assert_eq!((left.outside, left.gone), (0, 1));
        let text = String::from_utf8(out).unwrap();
        let new = Store::in_memory();
        let done = restore(&new, &text, &old);
        assert_eq!((done.files, done.found, done.posts), (1, 1, 2));
        assert!(new.known_posts(&[B.into()]).is_empty());
        assert_eq!(new.known_posts(&["patreon:7:5".into()]).len(), 1);
    }

    /// A post was saved again at another place, and one of the two is gone.
    #[test]
    fn a_post_that_has_a_file_twice_lacks_nothing_without_one() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("old");
        let text = |store: &Store| {
            let mut out = Vec::new();
            let left = store.write_library(old.to_str().unwrap(), &mut out);
            (left.unwrap(), String::from_utf8(out).unwrap())
        };
        let store = Store::in_memory();
        let kept = put(&old.join("kept.png"));
        store.record_file("h1", A, &kept, 1).unwrap();
        let gone = old.join("gone.png").to_string_lossy().into_owned();
        store.record_copy("h1", A, &gone, 1).unwrap();
        let away = put(&dir.path().join("away.png"));
        store.record_copy("h1", A, &away, 1).unwrap();
        // (The copy of another post says nothing for this one.)
        store.record_copy("h1", B, &gone, 1).unwrap();
        for key in [A, B] {
            store.record_post(key, "T", 6).unwrap();
        }
        store.sql("DELETE FROM names");
        let (left, said) = text(&store);
        let (outside, lost) = (1, 1);
        assert_eq!(
            left,
            LeftOut {
                outside,
                gone: lost
            }
        );
        let new = Store::in_memory();
        assert_eq!(restore(&new, &said, &old).posts, 1);
        assert_eq!(new.known_posts(&[A.into(), B.into()]).len(), 1);
        // One of the two did not come along.
        put(&old.join("gone.png"));
        let (_, said) = text(&store);
        std::fs::remove_file(old.join("gone.png")).unwrap();
        let new = Store::in_memory();
        restore(&new, &said, &old);
        assert_eq!(new.known_posts(&[A.into(), B.into()]).len(), 1);
    }

    /// Two files that took each other's names are noted as they are now.
    #[test]
    fn files_that_changed_places_are_noted_anew() {
        let dir = tempfile::tempdir().unwrap();
        let [one, two] = ["1.png", "2.png"].map(|n| put(&dir.path().join(n)));
        let store = Store::in_memory();
        store.record_file("h1", A, &one, 1).unwrap();
        store.record_file("h2", A, &two, 1).unwrap();
        let now = [file("h1", A, &two), file("h2", A, &one)];
        let done = store.remember(&now, &[], false, 1, true).unwrap();
        assert_eq!(done.files, 2);
        assert_eq!(store.path_of("h1"), Some(two));
        assert_eq!(store.path_of("h2"), Some(one));
        assert_eq!(store.remember(&now, &[], false, 1, true).unwrap().files, 0);
    }

    /// Another post's file is where the backup has one: the post lacks it.
    #[test]
    fn a_post_whose_file_is_anothers_does_not_count() {
        let dir = tempfile::tempdir().unwrap();
        let place = put(&dir.path().join("a.png"));
        let store = Store::in_memory();
        store.record_file("h", B, &place, 1).unwrap();
        let text =
            format!("{{\"files\":[[\"a.png\",\"k\",\"{A}\",1,1]],\"posts\":[[\"{A}\",\"T\",1]]}}");
        assert_eq!(restore(&store, &text, dir.path()).posts, 0);
        assert!(store.known_posts(&[A.into()]).is_empty());
        // One an old version recorded, without a word of whose it is.
        store.sql("DELETE FROM names");
        restore(&store, &text.replace("\"k\"", "\"h\""), dir.path());
        assert!(!store.known_in(B, &["h".into()]).is_empty());
        // And in a backup, of a post that lost its file to another.
        store.own(Path::new(&place), A).unwrap();
        store.record_post(B, "T", 1).unwrap();
        let mut out = Vec::new();
        let root = dir.path().to_str().unwrap();
        store.write_library(root, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains(B), "{text}");
    }

    /// A copy that was cut short on its way is not the file.
    #[test]
    fn a_file_of_another_size_is_not_taken() {
        let dir = tempfile::tempdir().unwrap();
        put(&dir.path().join("a.png"));
        let far = i64::MAX;
        let row = |size: &str| {
            format!("{{\"files\":[[\"a.png\",\"h\",\"{A}\",{far},{size}]],\"posts\":[[\"{A}\",\"T\",-5]]}}")
        };
        let store = Store::in_memory();
        assert_eq!(restore(&store, &row("9"), dir.path()).found, 0);
        assert!(records(&store).is_empty());
        // (Times no clock has are brought into reach.)
        assert_eq!(restore(&store, &row("1"), dir.path()).found, 1);
        assert_eq!(store.list_saved_files()[0].1, super::super::LAST_TIME);
        // Without a size it is enough that it is there.
        let other = Store::in_memory();
        assert_eq!(restore(&other, &row("null"), dir.path()).found, 1);
        let text = row("1");
        let rows: LibraryRows = serde_json::from_str(&text).unwrap();
        assert_eq!(rows.found_under(dir.path()), 1);
        assert!(rows.named() >= 1);
        assert_eq!(rows.found_under(&dir.path().join("none")), 0);
    }

    /// A banner that is in every post must not make it slow.
    #[test]
    fn a_content_many_posts_have_is_remembered_quickly() {
        let dir = tempfile::tempdir().unwrap();
        let files: Vec<_> = (0..3000)
            .map(|n| {
                let path = dir.path().join(format!("{n}.png"));
                file("h", &format!("patreon:7:{n}"), &path.to_string_lossy())
            })
            .collect();
        let store = Store::in_memory();
        let began = std::time::Instant::now();
        let done = store.remember(&files, &[], true, 1, true).unwrap();
        assert_eq!(done.files, 3000);
        assert!(began.elapsed().as_secs() < 20, "{:?}", began.elapsed());
        assert_eq!(store.remember(&files, &[], true, 1, true).unwrap().files, 0);
    }

    #[test]
    fn a_backup_never_replaces_a_record_that_is_right() {
        let dir = tempfile::tempdir().unwrap();
        let (_, text, _) = library(dir.path());
        let new = dir.path().join("new");
        for name in ["Aster/1.png", "Aster/2.png", "Aster/copy.png"] {
            put(&new.join(name));
        }
        let store = Store::in_memory();
        let mine = put(&dir.path().join("mine.png"));
        store.record_file("h1", "patreon:9:9", &mine, 1).unwrap();
        // Another post saved its own file where the backup has one.
        let second = new.join("Aster").join("2.png");
        store.own(&second, "patreon:9:8").unwrap();
        store.record_post(A, "Mine", 1).unwrap();
        restore(&store, &text, &new);
        assert_eq!(store.path_of("h1"), Some(mine));
        assert_eq!(store.path_of("h2"), None);
        assert_eq!(store.owner_of(&second).as_deref(), Some("patreon:9:8"));
        // What the backup says of the content is there beside it.
        assert!(!store.known_in(A, &["h1".into()]).is_empty());
        // A post marked already without a word of texts keeps having all.
        assert_eq!(store.texts_of(A).len(), TEXT_KINDS.len());

        // A record whose file is gone gives way.
        let dead = Store::in_memory();
        dead.record_file("h1", A, "gone.png", 1).unwrap();
        restore(&dead, &text, &new);
        assert!(dead.path_of("h1").unwrap().ends_with("1.png"));
    }

    #[test]
    fn a_backup_leads_nowhere_outside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let new = dir.path().join("new");
        put(&new.join("ok.png"));
        let secret = put(&dir.path().join("secret.png"));
        let quoted = serde_json::to_string(&secret).unwrap();
        let slashed = quoted.replace("\\\\", "/");
        let rows: Vec<String> = [
            "\"../secret.png\"",
            "\"a/../../secret.png\"",
            "\"..\\\\secret.png\"",
            &quoted,
            &slashed,
            "\"\"",
        ]
        .iter()
        .enumerate()
        .map(|(n, place)| format!("[{place},\"h{n}\",\"{A}\",1,null]"))
        .collect();
        let odd = "[\"ok.png\",\"\",\"patreon:7:1\",1,1],[\"ok.png\",\"k\",\"nobody\",1,1]";
        let text = format!(
            "{{\"files\":[{},{odd}],\"posts\":[[\"nobody\",\"T\",1],[\"{A}\",\"T\",1]],\
             \"texts\":[[\"{B}\",\"text nonsense\"]]}}",
            rows.join(",")
        );
        let store = Store::in_memory();
        let done = restore(&store, &text, &new);
        assert_eq!(done.found, 1);
        assert!(records(&store).is_empty());
        assert!(store.known_posts(&["nobody".into()]).is_empty());
        // (The posts named with a missing file get no mark.)
        assert!(store.known_posts(&[A.into()]).is_empty());
        // A backup of an older version has none of these.
        let none = restore(&store, "{}", &new);
        assert_eq!(none, Restored::default());
    }

    #[test]
    fn a_library_that_cannot_be_written_or_read_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let (store, text, _) = library(dir.path());
        let new = dir.path().join("new");
        put(&new.join("Aster/1.png"));
        for table in ["files", "posts", "texts", "seen"] {
            let fresh = Store::in_memory();
            fresh.refuse(table);
            let rows: LibraryRows = serde_json::from_str(&text).unwrap();
            let why = fresh.restore_library(&rows, &new).unwrap_err();
            assert!(why.contains("refused"), "{table}: {why}");
            assert!(records(&fresh).is_empty());
        }
        for table in ["files", "file_copies", "posts", "texts", "seen", "outside"] {
            store.break_reads(table, true);
            let old = dir.path().join("old");
            let written = store.write_library(old.to_str().unwrap(), &mut Vec::new());
            assert!(written.is_err(), "{table}");
            store.break_reads(table, false);
        }
        let empty = Store::in_memory();
        empty.refuse("names");
        let files = [file("h", A, &put(&new.join("a.png")))];
        assert!(empty.remember(&files, &[], false, 1, true).is_err());
    }

    #[test]
    fn a_folder_that_cannot_be_listed_is_asked_file_by_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        put(&file);
        let mut folders = Folders::default();
        assert!(folders.size_of(&file).is_some());
        assert!(folders.size_of(&dir.path().join("gone/a.png")).is_none());
        // Of what is not there, only the first is looked at.
        let away = dir.path().join("creator");
        for post in 0..3 {
            let path = away.join(format!("{post}/a.png"));
            assert!(folders.size_of(&path).is_none());
        }
        assert!(folders.absent.contains(&away) && folders.absent.len() == 2);
        // A file where a folder should be.
        assert!(folders.size_of(&file.join("b.png")).is_none());
        for odd in ["", "a/.."] {
            assert!(folders.size_of(Path::new(odd)).is_none());
        }
        #[cfg(windows)]
        assert_eq!(folders.size_of(&dir.path().join("A.PNG")), Some(1));
    }

    /// A library that knows a file of the backup already, at another place.
    fn knowing(dir: &Path) -> Store {
        let store = Store::in_memory();
        let mine = put(&dir.join("mine.png"));
        store.record_file("h1", B, &mine, 1).unwrap();
        store
            .record_copy("h1", A, &put(&dir.join("copy.png")), 1)
            .unwrap();
        store
    }

    /// Every way the library can fail to be read or written is an error, and
    /// nothing is half done.
    #[test]
    fn a_library_that_fails_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let (_, text, _) = library(dir.path());
        let new = dir.path().join("new");
        for name in ["Aster/1.png", "Aster/2.png", "Aster/copy.png"] {
            put(&new.join(name));
        }
        let third = put(&new.join("third.png"));
        let blob = |table: &str, what: &str| format!("UPDATE {table} SET {what} = x'00'");
        let owner_of_mine = "UPDATE names SET post = x'00' WHERE path LIKE '%/mine.png'";
        let owner_of_copy = "UPDATE names SET post = x'00' WHERE path LIKE '%/copy.png'";
        let damage = [
            blob("files", "post"),
            owner_of_mine.to_string(),
            "ALTER TABLE files DROP COLUMN at".to_string(),
            "DROP TABLE names; CREATE TABLE names (path TEXT, post TEXT)".to_string(),
            "DROP TABLE file_copies".to_string(),
            "DROP TABLE names".to_string(),
        ];
        let restore_fails = |store: &Store, what: &str| {
            let rows: LibraryRows = serde_json::from_str(&text).unwrap();
            assert!(store.restore_library(&rows, &new).is_err(), "{what}");
        };
        // (One post has the content as its own copy already, one has not.)
        let files = [file("h1", "patreon:7:3", &third)];
        let posts = [post("patreon:7:4", &["h1"])];
        for what in &damage {
            let store = knowing(dir.path());
            store.sql(what);
            let done = store.remember(&files, &posts, true, 1, true);
            assert!(done.is_err() || what.contains("DROP COLUMN"), "{what}");
        }
        for what in [
            owner_of_mine.to_string(),
            "DROP TABLE file_copies".to_string(),
            blob("files", "path"),
        ] {
            let store = knowing(dir.path());
            store.sql(&what);
            restore_fails(&store, &what);
        }
        // The copy of the post noted is looked at, too.
        let store = knowing(dir.path());
        store.sql(owner_of_copy);
        let own = [file("h1", A, &third)];
        assert!(store.remember(&own, &[], false, 1, true).is_err());
        assert!(store
            .remember(&[], &[post(A, &["h1"])], true, 1, true)
            .is_err());
        let store = knowing(dir.path());
        store.sql(&blob("file_copies", "path"));
        assert!(store.remember(&own, &[], false, 1, true).is_err());
        // The name belongs to a post whose copies cannot be read.
        let store = knowing(dir.path());
        store.own(Path::new(&third), A).unwrap();
        store.sql(&blob("file_copies", "path"));
        assert!(store.remember(&files, &[], false, 1, true).is_err());
        // A content not known yet: its record cannot be written.
        for (table, column) in [("files", "at"), ("posts", "title")] {
            let store = Store::in_memory();
            store.sql(&format!("ALTER TABLE {table} DROP COLUMN {column}"));
            let files = [file("h9", A, &third)];
            let posts = [post(A, &["h9"])];
            assert!(store.remember(&files, &posts, false, 1, true).is_err());
            restore_fails(&store, table);
        }
        for table in ["names", "file_copies", "posts"] {
            let store = knowing(dir.path());
            store.refuse(table);
            restore_fails(&store, table);
        }
    }

    #[test]
    fn a_change_that_cannot_be_started_or_kept_is_an_error() {
        let store = Store::in_memory();
        let rows = LibraryRows::default();
        store.sql("BEGIN");
        assert!(store.remember(&[], &[], false, 1, true).is_err());
        assert!(store.restore_library(&rows, Path::new("x")).is_err());
        store.sql("ROLLBACK");
        // A rule that is only looked at as the change is kept.
        store.sql(
            "PRAGMA foreign_keys = ON;
             CREATE TABLE parent (id INTEGER PRIMARY KEY);
             CREATE TABLE child (of INTEGER REFERENCES parent DEFERRABLE INITIALLY DEFERRED);
             CREATE TRIGGER late AFTER INSERT ON seen BEGIN INSERT INTO child VALUES (1); END;
             CREATE TRIGGER later AFTER INSERT ON files BEGIN INSERT INTO child VALUES (1); END;",
        );
        let text = "{\"seen\":[[\"a\",1]]}";
        let rows: LibraryRows = serde_json::from_str(text).unwrap();
        let why = store.restore_library(&rows, Path::new("x")).unwrap_err();
        assert!(why.contains("FOREIGN KEY"), "{why}");
        let dir = tempfile::tempdir().unwrap();
        let files = [file("h", A, &put(&dir.path().join("a.png")))];
        assert!(store.remember(&files, &[], false, 1, true).is_err());
    }

    /// Takes so many bytes and then no more, as a full disk does.
    struct Full(usize);

    impl Write for Full {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.0 < buf.len() {
                return Err(io::Error::other("full"));
            }
            self.0 -= buf.len();
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_backup_that_cannot_be_written_whole_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let (store, text, _) = library(dir.path());
        let old = dir.path().join("old");
        let old = old.to_str().unwrap();
        // (A second copy, so that list has a comma, too.)
        let again = put(&dir.path().join("old/again.png"));
        store.record_copy("h2", A, &again, 1).unwrap();
        store.mark_seen("patreon:7:9", 1).unwrap();
        for (file, name) in [("Mega:1", "old/shared.bin"), ("Mega:2", "old/more.bin")] {
            let at = put(&dir.path().join(name));
            store
                .record_outside(A, "l", file, Path::new(&at), 1, 1)
                .unwrap();
            store.record_link(A, file, "", 0, 1).unwrap();
        }
        let mut whole = Vec::new();
        store.write_library(old, &mut whole).unwrap();
        assert!(whole.len() > text.len());
        for room in 0..whole.len() {
            assert!(store.write_library(old, &mut Full(room)).is_err(), "{room}");
        }
        assert!(store.write_library(old, &mut Full(whole.len())).is_ok());
        assert!(Full(0).flush().is_ok());
    }

    /// Rows that cannot be read, whatever is wrong with them.
    #[test]
    fn a_row_that_cannot_be_read_stops_the_backup() {
        let fails = "abs(-9223372036854775808)";
        let tables: [(&str, &[&str]); 5] = [
            ("files", &["hash", "post", "path", "at"]),
            ("file_copies", &["hash", "post", "path", "at"]),
            ("posts", &["key", "title", "at"]),
            ("texts", &["post", "kinds"]),
            ("seen", &["key", "at"]),
        ];
        for (table, columns) in tables {
            // Each value of the wrong kind in turn, then a row that is none.
            for wrong in 0..=columns.len() {
                let store = Store::in_memory();
                let values: Vec<String> = columns
                    .iter()
                    .enumerate()
                    .map(|(n, column)| {
                        let value = match (n == wrong, *column) {
                            (true, _) => "x'00'",
                            _ if wrong == columns.len() => fails,
                            (_, "at") => "1",
                            _ => "'a'",
                        };
                        format!("{value} AS {column}")
                    })
                    .collect();
                store.sql(&format!(
                    "DROP TABLE {table}; CREATE VIEW {table} AS SELECT {}",
                    values.join(", ")
                ));
                let written = store.write_library("/d", &mut Vec::new());
                assert!(written.is_err(), "{table} {wrong}");
            }
        }
        let columns = [
            "post", "file", "path", "size", "mark", "until", "at", "link",
        ];
        let of_a_file = ("'a'", &["post", "file", "path", "size", "at", "link"][..]);
        let of_a_link = ("''", &["post", "file", "mark", "until", "at"][..]);
        for (path, read) in [of_a_file, of_a_link] {
            for wrong in 0..=read.len() {
                let store = Store::in_memory();
                let values = columns.map(|column| {
                    let value = match column {
                        _ if read.get(wrong) == Some(&column) => "x'00'",
                        "at" if wrong == read.len() => fails,
                        "path" => path,
                        "size" | "until" | "at" => "1",
                        _ => "'a'",
                    };
                    format!("{value} AS {column}")
                });
                store.sql(&format!(
                    "DROP TABLE outside; CREATE VIEW outside AS SELECT {}",
                    values.join(", ")
                ));
                let written = store.write_library("/d", &mut Vec::new());
                assert!(written.is_err(), "outside {path} {wrong}");
            }
        }
        // Only the list of the links that are through cannot be asked for.
        let store = Store::in_memory();
        store.sql("ALTER TABLE outside DROP COLUMN mark");
        assert!(store.write_library("/d", &mut Vec::new()).is_err());
        // Whose a name is cannot be read.
        let store = Store::in_memory();
        store.record_file("h", A, "/d/a.png", 1).unwrap();
        store.sql("UPDATE names SET post = x'00'");
        assert!(store.write_library("/d", &mut Vec::new()).is_err());
    }

    /// A statement is made ready once and kept: these fail as it is made, on
    /// a library that has not run it yet.
    #[test]
    fn a_table_that_is_not_as_it_should_be_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let found = [file("h", A, &put(&dir.path().join("a.png")))];
        let posts = [post(A, &["h"])];
        let damaged = |what: &str| {
            let store = Store::in_memory();
            store.sql(what);
            store
        };
        for what in [
            "ALTER TABLE files DROP COLUMN path",
            "DROP TABLE posts",
            "DROP TABLE names; CREATE TABLE names (path TEXT, post TEXT)",
        ] {
            let done = damaged(what).remember(&found, &posts, true, 1, true);
            assert!(done.is_err(), "{what}");
        }
        // With no file to note, the posts are looked at first.
        for what in ["DROP TABLE files", "DROP TABLE file_copies"] {
            let done = damaged(what).remember(&[], &posts, true, 1, true);
            assert!(done.is_err(), "{what}");
        }
        let restored = |what: &str, text: &str| {
            let rows: LibraryRows = serde_json::from_str(text).unwrap();
            damaged(what).restore_library(&rows, dir.path())
        };
        let files = format!("{{\"files\":[[\"a.png\",\"h\",\"{A}\",1,1]]}}");
        for what in [
            "DROP TABLE names",
            // Looked into, but not written to.
            "DROP TABLE names; CREATE VIEW names AS SELECT 'a' AS path, 'b' AS post WHERE 0",
        ] {
            assert!(restored(what, &files).is_err(), "{what}");
        }
        let marks = format!("{{\"posts\":[[\"{A}\",\"T\",1]]}}");
        assert!(restored("DROP TABLE posts", &marks).is_err());

        // Whose a restored outside file is cannot be noted.
        let text = format!("{{\"outside\":[[\"a.png\",\"{A}\",\"f\",1,1,1,\"link:x\"]]}}");
        for what in [
            "DROP TABLE names",
            "CREATE TRIGGER taken BEFORE INSERT ON names BEGIN SELECT RAISE(ABORT, 'no'); END",
        ] {
            assert!(restored(what, &text).is_err(), "{what}");
        }

        // The record of outside links: gone, without the columns of a link,
        // with a row that cannot be read, or taking no more.
        let short = "DROP TABLE outside;
                     CREATE TABLE outside (post TEXT, file TEXT, path TEXT, size, at)";
        assert!(restored("DROP TABLE outside", "{}").is_err());
        assert!(restored(short, "{}").is_err());
        assert!(damaged(short).write_library("/d", &mut Vec::new()).is_err());
        let file = format!("{{\"outside\":[[\"a.png\",\"{A}\",\"f\",1,1,1,\"\"]]}}");
        let unread = format!(
            "INSERT INTO outside (post, file, path, size, at) VALUES ('{A}', 'f', x'00', 1, 1)"
        );
        assert!(restored(&unread, &file).is_err());
        let link = format!("{{\"links\":[[\"{A}\",\"link:x\",\"\",0,1]]}}");
        let unread = format!(
            "DROP TABLE outside;
             CREATE VIEW outside AS SELECT '{A}' AS post, 'link:x' AS file,
                 abs(-9223372036854775808) AS path, 1 AS size, 1 AS at,
                 '' AS mark, 0 AS until, '' AS link;
             CREATE TRIGGER taken INSTEAD OF INSERT ON outside BEGIN SELECT 1; END"
        );
        assert!(restored(&unread, &link).is_err());
        let store = Store::in_memory();
        store.refuse("outside");
        let rows: LibraryRows = serde_json::from_str(&link).unwrap();
        assert!(store.restore_library(&rows, dir.path()).is_err());
    }
}
