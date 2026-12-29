//! Writes ZIP archives from files fetched into a staging folder. Archives use
//! ZIP64 where needed, so there is no 4 GiB limit; they can optionally be
//! split into parts of a maximum size. Media is stored as is (it is already
//! compressed), text is deflated.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::jobs::transfer::part_path;
use crate::pawchive::types::FileCategory;

pub enum EntryData {
    File(PathBuf),
    Text(String),
}

pub struct ArchiveEntry {
    pub name: String,
    pub data: EntryData,
    pub category: FileCategory,
}

impl ArchiveEntry {
    fn size(&self) -> u64 {
        match &self.data {
            EntryData::File(p) => std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
            EntryData::Text(t) => t.len() as u64,
        }
    }
}

/// `Name.zip` for the first part, `Name (part 2).zip` and so on after it.
pub fn part_name(target: &Path, part: u32) -> PathBuf {
    if part <= 1 {
        return target.to_path_buf();
    }
    let (stem, ending) = split_name(target);
    target.with_file_name(format!("{stem} (part {part}){ending}"))
}

/// `Name` and `.zip` (or `.cbz`).
fn split_name(target: &Path) -> (String, String) {
    let text = |s: &std::ffi::OsStr| s.to_string_lossy().into_owned();
    let ending = target.extension().map(|e| format!(".{}", text(e)));
    (
        target.file_stem().map(text).unwrap_or_default(),
        ending.unwrap_or_default(),
    )
}

/// The name of an entry with `mark` added to it, in the same folder.
fn marked(name: &str, mark: &str) -> String {
    let (folder, file) = name.split_at(name.rfind('/').map_or(0, |at| at + 1));
    let (stem, ending) = split_name(Path::new(file));
    format!("{folder}{stem} ({mark}){ending}")
}

/// Unique names inside one archive (`a.png`, `a (1).png`).
fn unique_name(name: &str, used: &mut HashSet<String>) -> String {
    let mut candidate = name.to_string();
    let mut n = 1;
    while !used.insert(candidate.to_lowercase()) {
        candidate = marked(name, &n.to_string());
        n += 1;
    }
    candidate
}

/// The parts of the archive `target` that are there, in order. Any of them
/// can be gone, also the first.
pub fn parts(target: &Path) -> Vec<PathBuf> {
    let (stem, ending) = split_name(target);
    let number = |name: &str| -> Option<u32> {
        let n = name.strip_prefix(&stem)?.strip_prefix(" (part ")?;
        let n = n.strip_suffix(&ending)?.strip_suffix(')')?;
        n.parse().ok().filter(|n| *n > 1)
    };
    let mut found: Vec<(u32, PathBuf)> =
        std::fs::read_dir(target.parent().unwrap_or(Path::new("")))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| Some((number(&e.file_name().to_string_lossy())?, e.path())))
            .collect();
    found.push((1, target.to_path_buf()));
    found.retain(|(_, p)| p.is_file());
    found.sort();
    found.into_iter().map(|(_, p)| p).collect()
}

/// A file that is in an archive already.
#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub archive: PathBuf,
    index: usize,
    pub name: String,
    /// Of its content (sha256); None when that cannot be read.
    pub hash: Option<String>,
    /// The content is damaged.
    pub broken: bool,
    /// The name this text of the app was to have (it can be numbered).
    pub text: Option<String>,
    /// What it is called when the archive is written anew.
    pub rename: Option<String>,
    /// The app put it there.
    pub ours: bool,
}

/// Puts the pages a comic keeps in the order the post has now. `pages` are
/// the names of its files, with what the comic has of each. One the post does
/// not have any more stays, beside the page that has its number now.
pub fn renumber(kept: &mut [Kept], pages: &[(&str, Option<&Kept>)]) {
    let mut taken: HashSet<String> = pages.iter().map(|(name, _)| name.to_lowercase()).collect();
    taken.extend(kept.iter().map(|k| k.name.to_lowercase()));
    let mut left: Vec<_> = pages.iter().collect();
    for k in kept.iter_mut().filter(|k| k.text.is_none()) {
        // Two pages can be the same picture: each takes one of them.
        let same = |has: &Kept| has == k || (k.hash.is_some() && has.hash == k.hash);
        if let Some(at) = left.iter().position(|(_, has)| has.is_some_and(same)) {
            k.rename = Some(left.remove(at).0.to_string());
        } else if pages
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(&k.name))
        {
            let name = (1..)
                .map(|n| marked(&k.name, &format!("older {n}")))
                .find(|name| taken.insert(name.to_lowercase()));
            k.rename = name;
        }
    }
}

/// Whether the disk is why a file could not be read, not what is in it.
pub fn of_the_disk(error: &std::io::Error) -> bool {
    error.raw_os_error().is_some()
}

/// Marks a text the app wrote itself, in the comment of its entry: it may be
/// replaced by a newer one. Nothing else in an archive ever is.
const TEXT_MARK: &str = "text of the app: ";
/// Marks a file of a post: an archive that has one was made by the app.
const FILE_MARK: &str = "file of the post";

/// Whether the comment of an entry says that the app put it there.
pub fn is_ours(comment: &str) -> bool {
    comment.starts_with(TEXT_MARK) || comment == FILE_MARK
}

/// What an archive holds, read to the last byte. None when it is no archive
/// that can be read; an error when it cannot be opened right now.
pub fn contents(archive: &Path) -> std::io::Result<Option<Vec<Kept>>> {
    let file = File::open(archive)?;
    let mut zip = match zip::ZipArchive::new(BufReader::new(file)) {
        Ok(zip) => zip,
        // The disk, not the archive.
        Err(ZipError::Io(e)) if e.kind() != std::io::ErrorKind::UnexpectedEof => return Err(e),
        Err(_) => return Ok(None),
    };
    let mut found = Vec::new();
    for index in 0..zip.len() {
        let mut kept = Kept {
            archive: archive.to_path_buf(),
            index,
            name: String::new(),
            hash: None,
            broken: false,
            text: None,
            rename: None,
            ours: false,
        };
        if let Ok(entry) = zip.by_index_raw(index) {
            kept.name = String::from_utf8_lossy(entry.name_raw()).into_owned();
            kept.text = entry.comment().strip_prefix(TEXT_MARK).map(str::to_string);
            kept.ours = is_ours(entry.comment());
        }
        match zip.by_index(index) {
            Ok(mut entry) => {
                let mut hasher = Sha256::new();
                match std::io::copy(&mut entry, &mut hasher) {
                    Ok(_) => kept.hash = Some(hex::encode(hasher.finalize())),
                    Err(e) if of_the_disk(&e) => return Err(e),
                    Err(_) => kept.broken = true,
                }
            }
            Err(ZipError::Io(e)) if of_the_disk(&e) => return Err(e),
            // One with a password stays unread. None of ours has any: what
            // says so there is damaged.
            Err(ZipError::UnsupportedArchive(_)) => kept.broken = kept.ours,
            Err(_) => kept.broken = true,
        }
        found.push(kept);
    }
    Ok(Some(found))
}

/// Gives a damaged file, or one in the way of an archive, another name.
pub fn set_aside(file: &Path) -> std::io::Result<PathBuf> {
    let (stem, ending) = split_name(file);
    let aside = file.with_file_name(format!("{stem} (damaged){ending}"));
    let mut free = aside.clone();
    let mut n = 0;
    while free.exists() {
        n += 1;
        free = crate::jobs::transfer::numbered(&aside, n);
    }
    std::fs::rename(file, &free)?;
    Ok(free)
}

/// What was written.
#[derive(Debug)]
pub struct Built {
    pub files: Vec<PathBuf>,
    pub bytes: u64,
    /// Which of the files each entry went into.
    pub places: Vec<usize>,
}

/// Writes entries to the archive `target`. Nothing that is there is lost:
/// with `kept` (what the archive has and shall keep) it is written anew as a
/// whole; else the entries go into parts whose names are free. Every file is
/// written as `<name>.part` and renamed when complete; when one cannot be,
/// the others go again. `max_part_bytes` of 0 means a single file.
pub fn build(
    target: &Path,
    kept: Option<&[Kept]>,
    entries: &[ArchiveEntry],
    max_part_bytes: u64,
    on_bytes: impl FnMut(u64),
) -> std::io::Result<Built> {
    // (An empty path has no parent; making "" does nothing.)
    std::fs::create_dir_all(target.parent().unwrap_or(Path::new("")))?;
    let mut files = Vec::new();
    let built = write(target, kept, entries, max_part_bytes, on_bytes, &mut files);
    if built.is_err() {
        // (The last one had not taken its name yet.)
        if let Some(last) = files.pop() {
            let _ = std::fs::remove_file(part_path(&last));
        }
        for file in &files {
            let _ = std::fs::remove_file(file);
        }
    }
    let (bytes, places) = built?;
    Ok(Built {
        files,
        bytes,
        places,
    })
}

/// Gives the size, and which file each entry went into. `files` are those
/// begun, the last one being written.
fn write(
    target: &Path,
    kept: Option<&[Kept]>,
    entries: &[ArchiveEntry],
    max_part_bytes: u64,
    mut on_bytes: impl FnMut(u64),
    files: &mut Vec<PathBuf>,
) -> std::io::Result<(u64, Vec<usize>)> {
    let mut total = 0;
    let mut places = Vec::new();
    let mut used = HashSet::new();
    let mut part = 0u32;
    let mut open = |files: &mut Vec<PathBuf>| -> std::io::Result<_> {
        let path = loop {
            part += 1;
            let path = part_name(target, part);
            if kept.is_some() || !path.is_file() {
                break path;
            }
        };
        files.push(path.clone());
        let file = File::create(part_path(&path))?;
        let zip = ZipWriter::new(BufWriter::with_capacity(1 << 20, file));
        Ok((path, zip))
    };
    let (mut path, mut zip) = open(files)?;
    let mut in_part = 0;
    let mut current_size = 0u64;
    let kept = kept.unwrap_or_default();
    // (All of them are in the archive that is written anew.)
    if let Some(first) = kept.first() {
        let file = BufReader::new(File::open(&first.archive)?);
        let mut from = zip::ZipArchive::new(file).map_err(std::io::Error::other)?;
        zip.set_raw_comment(from.comment().into())
            .map_err(std::io::Error::other)?;
        for old in kept {
            let entry = match from.by_index_raw(old.index) {
                Ok(entry) => entry,
                // Not even its place in the archive can be read: there is
                // nothing left of it to keep.
                Err(ZipError::InvalidArchive(_)) if old.broken => continue,
                Err(e) => return Err(std::io::Error::other(e)),
            };
            current_size += entry.size();
            // (Two can be meant to have one name now.)
            let name = old.rename.as_ref().unwrap_or(&old.name);
            let free = unique_name(name, &mut used);
            let copied = if free == old.name {
                zip.raw_copy_file(entry)
            } else {
                zip.raw_copy_file_rename(entry, free)
            };
            copied.map_err(std::io::Error::other)?;
        }
    }
    for entry in entries {
        let size = entry.size();
        if max_part_bytes > 0 && in_part > 0 && current_size + size > max_part_bytes {
            close(zip, &path)?;
            total += current_size;
            (path, zip) = open(files)?;
            current_size = 0;
            in_part = 0;
            used.clear();
        }
        let method = match entry.category {
            FileCategory::Text | FileCategory::Document | FileCategory::Other => {
                CompressionMethod::Deflated
            }
            _ => CompressionMethod::Stored,
        };
        let mut options = SimpleFileOptions::default()
            .compression_method(method)
            .large_file(size >= 0xFFFF_0000)
            .unix_permissions(0o644)
            .into_full_options();
        options = options.with_file_comment(match entry.data {
            EntryData::Text(_) => format!("{TEXT_MARK}{}", entry.name),
            EntryData::File(_) => FILE_MARK.to_string(),
        });
        zip.start_file(unique_name(&entry.name, &mut used), options)
            .map_err(std::io::Error::other)?;
        match &entry.data {
            EntryData::Text(text) => zip.write_all(text.as_bytes())?,
            EntryData::File(p) => {
                let mut f = File::open(p)?;
                std::io::copy(&mut f, &mut zip)?;
            }
        }
        places.push(files.len() - 1);
        current_size += size;
        in_part += 1;
        on_bytes(size);
    }
    close(zip, &path)?;
    Ok((total + current_size, places))
}

fn close(zip: ZipWriter<BufWriter<File>>, path: &Path) -> std::io::Result<()> {
    let mut inner = zip.finish().map_err(std::io::Error::other)?;
    inner.flush()?;
    crate::jobs::transfer::synced(inner.get_ref().sync_all())?;
    drop(inner);
    std::fs::rename(part_path(path), path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::transfer::synced;
    use std::io::Read;

    fn names(path: &Path) -> Vec<String> {
        let mut archive = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
        (0..archive.len())
            .map(|i| archive.by_index(i).unwrap().name().unwrap().to_string())
            .collect()
    }

    #[test]
    fn builds_single_and_split_archives() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.bin");
        std::fs::write(&a, vec![7u8; 1000]).unwrap();
        let entries = vec![
            ArchiveEntry {
                name: "img.png".into(),
                data: EntryData::File(a.clone()),
                category: FileCategory::Image,
            },
            ArchiveEntry {
                name: "img.png".into(),
                data: EntryData::File(a.clone()),
                category: FileCategory::Image,
            },
            ArchiveEntry {
                name: "content.txt".into(),
                data: EntryData::Text("hello".into()),
                category: FileCategory::Text,
            },
        ];
        let target = dir.path().join("out/Post.zip");
        let mut seen = 0;
        let built = build(&target, None, &entries, 0, |b| seen += b).unwrap();
        let (files, total) = (built.files, built.bytes);
        assert_eq!(files, vec![target.clone()]);
        assert_eq!(total, 2005);
        assert_eq!(seen, 2005);
        assert_eq!(names(&target), ["img.png", "img (1).png", "content.txt"]);
        let mut archive = zip::ZipArchive::new(File::open(&target).unwrap()).unwrap();
        let mut text = String::new();
        archive
            .by_name("content.txt")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "hello");

        let split = dir.path().join("Split.zip");
        let built = build(&split, None, &entries, 1500, |_| {}).unwrap();
        let files = built.files;
        assert_eq!(built.places, [0, 1, 1]);
        assert_eq!(files.len(), 2);
        assert_eq!(files[1], dir.path().join("Split (part 2).zip"));
        assert_eq!(names(&files[1]), ["img.png", "content.txt"]);
        assert!(!crate::jobs::transfer::part_path(&split).exists());
    }

    fn file_entry(name: &str, path: &Path) -> ArchiveEntry {
        ArchiveEntry {
            name: name.into(),
            data: EntryData::File(path.to_path_buf()),
            category: FileCategory::Image,
        }
    }

    #[test]
    fn repeated_names_without_an_extension_are_numbered() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.bin");
        std::fs::write(&a, b"abc").unwrap();
        let entries = [
            file_entry("readme", &a),
            file_entry("README", &a),
            file_entry("readme", &a),
        ];
        let target = dir.path().join("x.zip");
        build(&target, None, &entries, 0, |_| {}).unwrap();
        assert_eq!(names(&target), ["readme", "README (1)", "readme (2)"]);
        assert_eq!(part_name(&target, 1), target);
    }

    #[test]
    fn a_failed_build_reports_it_and_makes_no_archive() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.bin");
        std::fs::write(&a, vec![1u8; 100]).unwrap();
        let entries = [file_entry("1.png", &a), file_entry("2.png", &a)];
        // A file the archive needs is gone.
        let target = dir.path().join("gone.zip");
        let missing = [file_entry("1.png", &dir.path().join("nothing"))];
        let err = build(&target, None, &missing, 0, |_| {}).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
        assert!(!target.exists());
        // The folder cannot be made: a file is in the way.
        assert!(build(&a.join("x.zip"), None, &entries, 0, |_| {}).is_err());
        // The first part cannot be started.
        let target = dir.path().join("first.zip");
        std::fs::create_dir(dir.path().join("first.zip.part")).unwrap();
        assert!(build(&target, None, &entries, 0, |_| {}).is_err());
        assert!(!target.exists());
        // Nor the second: the first goes again, it would be half of it.
        let target = dir.path().join("split.zip");
        std::fs::create_dir(dir.path().join("split (part 2).zip.part")).unwrap();
        assert!(build(&target, None, &entries, 150, |_| {}).is_err());
        assert!(!target.exists());
        assert!(!dir.path().join("split (part 2).zip").exists());
        // A folder has the archive's name.
        let target = dir.path().join("taken.zip");
        std::fs::create_dir_all(target.join("inside")).unwrap();
        assert!(build(&target, None, &entries, 0, |_| {}).is_err());
        assert!(target.join("inside").is_dir());
        assert_eq!(std::fs::read(&a).unwrap().len(), 100);
    }

    #[test]
    fn an_archive_gets_more_and_keeps_what_it_has() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        std::fs::write(at("a"), b"first").unwrap();
        std::fs::write(at("b"), b"second").unwrap();
        let target = at("x.zip");
        let text = |t: &str| ArchiveEntry {
            name: "content.txt".into(),
            data: EntryData::Text(t.into()),
            category: FileCategory::Text,
        };
        build(
            &target,
            None,
            &[file_entry("1.png", &at("a")), text("hi")],
            0,
            |_| {},
        )
        .unwrap();
        let has = contents(&target).unwrap().unwrap();
        assert_eq!(has[0].name, "1.png");
        assert_eq!(has[0].hash, Some(hex::encode(Sha256::digest(b"first"))));
        assert!(has.iter().all(|k| !k.broken && k.archive == target));
        assert_eq!(
            (&has[0].text, has[1].text.as_deref()),
            (&None, Some("content.txt"))
        );
        // The same name again is another file: it gets a number.
        let more = [file_entry("1.png", &at("b"))];
        let built = build(&target, Some(&has), &more, 0, |_| {}).unwrap();
        assert_eq!(built.files, std::slice::from_ref(&target));
        assert_eq!((built.bytes, built.places), (13, vec![0]));
        assert_eq!(names(&target), ["1.png", "content.txt", "1 (1).png"]);
        let now = contents(&target).unwrap().unwrap();
        assert_eq!(now[..2], has[..]);
        // What cannot be added leaves the archive as it was.
        let before = std::fs::read(&target).unwrap();
        let gone = [file_entry("2.png", &at("nothing"))];
        assert!(build(&target, Some(&now), &gone, 0, |_| {}).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), before);
        assert!(!part_path(&target).exists());
        // Without what it has, what is new goes next to it.
        let built = build(&target, None, &more, 0, |_| {}).unwrap();
        assert_eq!(built.files, [at("x (part 2).zip")]);
        assert_eq!(std::fs::read(&target).unwrap(), before);
    }

    #[test]
    fn a_drive_that_loses_the_bytes_is_an_error_and_one_without_sync_is_not() {
        use std::io::{Error, ErrorKind};
        assert!(synced(Ok(())).is_ok());
        assert!(synced(Err(ErrorKind::Unsupported.into())).is_ok());
        #[cfg(windows)]
        for code in [1, 50] {
            assert!(synced(Err(Error::from_raw_os_error(code))).is_ok());
        }
        let full: Error = ErrorKind::StorageFull.into();
        assert_eq!(
            synced(Err(full)).unwrap_err().kind(),
            ErrorKind::StorageFull
        );
    }

    #[test]
    fn finds_the_parts_that_are_there_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("x.zip");
        assert!(parts(&target).is_empty());
        assert!(parts(&dir.path().join("no folder/x.zip")).is_empty());
        for name in ["part 10", "part 2", "part 1", "part x", "damaged"] {
            std::fs::write(dir.path().join(format!("x ({name}).zip")), b"").unwrap();
        }
        for other in ["y (part 3).zip", "x (part 5).txt", "x (part 6.zip"] {
            std::fs::write(dir.path().join(other), b"").unwrap();
        }
        std::fs::create_dir(dir.path().join("x (part 4).zip")).unwrap();
        let of = |n: u32| part_name(&target, n);
        assert_eq!(parts(&target), [of(2), of(10)]);
        std::fs::write(&target, b"").unwrap();
        assert_eq!(parts(&target), [target.clone(), of(2), of(10)]);
    }

    #[test]
    fn tells_damage_from_a_disk_that_does_not_answer() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        assert!(contents(&at("nothing.zip")).is_err());
        std::fs::write(at("text.zip"), b"no archive").unwrap();
        assert_eq!(contents(&at("text.zip")).unwrap(), None);
        // A flipped byte in the middle of the first file.
        std::fs::write(at("a"), vec![7u8; 100]).unwrap();
        let target = at("x.zip");
        let both = [file_entry("1.png", &at("a")), file_entry("2.png", &at("a"))];
        build(&target, None, &both, 0, |_| {}).unwrap();
        let mut bytes = std::fs::read(&target).unwrap();
        let spot = bytes.windows(9).position(|w| w == [7u8; 9]).unwrap();
        bytes[spot + 50] = 8;
        std::fs::write(&target, &bytes).unwrap();
        let has = contents(&target).unwrap().unwrap();
        assert!(has[0].broken && has[0].hash.is_none());
        assert!(!has[1].broken && has[1].hash.is_some());
        // Files that are in the way are kept under names of their own.
        assert_eq!(set_aside(&target).unwrap(), at("x (damaged).zip"));
        std::fs::write(&target, b"again").unwrap();
        assert_eq!(set_aside(&target).unwrap(), at("x (damaged) (1).zip"));
        assert_eq!(std::fs::read(at("x (damaged).zip")).unwrap(), bytes);
        assert!(set_aside(&target).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn an_archive_that_cannot_be_read_now_is_not_taken_for_damaged() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("x.zip");
        std::fs::write(dir.path().join("a"), b"a").unwrap();
        let one = [file_entry("1.png", &dir.path().join("a"))];
        build(&target, None, &one, 0, |_| {}).unwrap();
        let lock = locked_from(&target, 0);
        assert!(contents(&target).is_err());
        drop(lock);
        assert_eq!(contents(&target).unwrap().unwrap().len(), 1);
        // Nor is a file in it.
        std::fs::write(dir.path().join("a"), vec![7u8; 200_000]).unwrap();
        build(&target, None, &one, 0, |_| {}).unwrap();
        let target = dir.path().join("x (part 2).zip");
        let has = contents(&target).unwrap().unwrap();
        let lock = locked(&target, 90_000, 10);
        assert!(contents(&target).is_err());
        // It cannot be written anew either, and stays as it is.
        assert!(build(&target, Some(&has), &[], 0, |_| {}).is_err());
        drop(lock);
        assert_eq!(contents(&target).unwrap().unwrap(), has);
        // Nor is one whose beginning cannot be read.
        let two = [1, 2].map(|n| file_entry(&format!("{n}.png"), &dir.path().join("a")));
        let target = dir.path().join("two.zip");
        build(&target, None, &two, 0, |_| {}).unwrap();
        let _lock = locked(&target, 5, 10);
        assert!(contents(&target).is_err());
    }

    #[test]
    fn a_file_whose_place_in_the_archive_is_damaged_is_broken() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("x.zip");
        std::fs::write(dir.path().join("a"), b"first").unwrap();
        std::fs::write(dir.path().join("b"), b"second").unwrap();
        let two = [
            file_entry("1.png", &dir.path().join("a")),
            file_entry("2.png", &dir.path().join("b")),
        ];
        build(&target, None, &two, 0, |_| {}).unwrap();
        // The list at the end is sound, what it points to is not.
        let mut bytes = std::fs::read(&target).unwrap();
        let starts: Vec<usize> = (0..bytes.len() - 4)
            .filter(|&i| bytes[i..i + 4] == *b"PK\x03\x04")
            .collect();
        bytes[starts[1]] = b'X';
        std::fs::write(&target, bytes).unwrap();
        let has = contents(&target).unwrap().unwrap();
        assert!(has[0].hash.is_some() && !has[0].broken);
        assert!(has[1].hash.is_none() && has[1].broken);
    }

    #[test]
    fn the_pages_of_a_comic_get_the_order_of_the_post() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("x.cbz");
        let file = |bytes: &str| {
            let path = dir.path().join(bytes);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let mut old: Vec<_> = [
            ("0001.png", "one"),
            ("0002.png", "two"),
            ("0003.png", "gone"),
        ]
        .iter()
        .map(|(name, bytes)| file_entry(name, &file(bytes)))
        .collect();
        old.push(ArchiveEntry {
            name: "ComicInfo.xml".into(),
            data: EntryData::Text("info".into()),
            category: FileCategory::Text,
        });
        build(&target, None, &old, 0, |_| {}).unwrap();
        // A page was put first, and the last one taken out.
        let has = contents(&target).unwrap().unwrap();
        let mut stay = has.clone();
        let pages = [
            ("0001.png", None),
            ("0002.png", Some(&has[0])),
            ("0003.png", Some(&has[1])),
        ];
        renumber(&mut stay, &pages);
        let new = [file_entry("0001.png", &file("new"))];
        build(&target, Some(&stay), &new, 0, |_| {}).unwrap();
        let mut zip = zip::ZipArchive::new(File::open(&target).unwrap()).unwrap();
        let mut found: Vec<_> = (0..zip.len())
            .map(|i| {
                let mut text = String::new();
                let mut entry = zip.by_index(i).unwrap();
                entry.read_to_string(&mut text).unwrap();
                (entry.name().unwrap().to_string(), text)
            })
            .collect();
        found.sort();
        let want = [
            ("0001.png", "new"),
            ("0002.png", "one"),
            ("0003 (older 1).png", "gone"),
            ("0003.png", "two"),
            ("ComicInfo.xml", "info"),
        ];
        assert_eq!(found, want.map(|(a, b)| (a.to_string(), b.to_string())));
        // The text is still known as the app's own.
        let texts = contents(&target).unwrap().unwrap();
        assert_eq!(texts.iter().filter(|k| k.text.is_some()).count(), 1);
    }

    #[test]
    fn a_file_with_a_password_is_kept_unread() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("x.zip");
        let mut w = ZipWriter::new(File::create(&target).unwrap());
        let locked =
            SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, "secret");
        w.start_file("locked.txt", locked).unwrap();
        w.write_all(b"in").unwrap();
        w.set_raw_comment((*b"a note").into()).unwrap();
        w.finish().unwrap();
        let has = contents(&target).unwrap().unwrap();
        assert!(has[0].hash.is_none() && !has[0].broken);
        std::fs::write(dir.path().join("a"), b"a").unwrap();
        let one = [file_entry("1.png", &dir.path().join("a"))];
        build(&target, Some(&has), &one, 0, |_| {}).unwrap();
        let mut zip = zip::ZipArchive::new(File::open(&target).unwrap()).unwrap();
        assert_eq!((zip.len(), zip.comment()), (2, &b"a note"[..]));
        let mut text = String::new();
        let mut entry = zip.by_index_decrypt(0, b"secret").unwrap();
        entry.read_to_string(&mut text).unwrap();
        assert_eq!(text, "in");
    }

    /// Keeps every other handle from reading or writing a file from this byte
    /// on, until dropped.
    #[cfg(windows)]
    fn locked_from(path: &Path, from: u32) -> std::fs::File {
        locked(path, from, u32::MAX)
    }

    #[cfg(windows)]
    fn locked(path: &Path, from: u32, length: u32) -> std::fs::File {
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
        let done = unsafe { LockFile(file.as_raw_handle().cast(), from, 0, length, 0) };
        assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
        file
    }

    #[test]
    fn a_part_that_cannot_take_its_name_stops_the_split() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.bin");
        std::fs::write(&a, vec![1u8; 100]).unwrap();
        let entries = [file_entry("1.png", &a), file_entry("2.png", &a)];
        let target = dir.path().join("x.zip");
        std::fs::create_dir_all(target.join("inside")).unwrap();
        assert!(build(&target, None, &entries, 150, |_| {}).is_err());
        assert!(target.join("inside").is_dir());
        assert!(!dir.path().join("x (part 2).zip").exists());
    }

    #[test]
    fn a_name_taken_gets_its_number_in_the_same_folder() {
        let mut used = HashSet::new();
        let names = ["sub/a.png", "sub/A.png", "a.png", "sub/a.png"];
        let got = names.map(|name| unique_name(name, &mut used));
        let want = ["sub/a.png", "sub/A (1).png", "a.png", "sub/a (2).png"];
        assert_eq!(got, want);
    }

    #[test]
    fn a_name_no_archive_can_hold_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let entries = [ArchiveEntry {
            name: "n".repeat(70_000),
            data: EntryData::Text("x".into()),
            category: FileCategory::Text,
        }];
        let target = dir.path().join("x.zip");
        assert!(build(&target, None, &entries, 0, |_| {}).is_err());
        assert!(!target.exists());
    }

    /// A disk that refuses the bytes part way through the writing leaves no
    /// archive under its name.
    #[cfg(windows)]
    #[test]
    fn a_disk_that_refuses_the_bytes_makes_no_archive() {
        let dir = tempfile::tempdir().unwrap();
        // Stored as it is, and larger than what is gathered before writing.
        let big = dir.path().join("big.bin");
        std::fs::write(&big, vec![7u8; 3 << 20]).unwrap();
        let small = dir.path().join("small.bin");
        std::fs::write(&small, b"x").unwrap();
        let mut noise = String::new();
        let mut seed = 1u64;
        while noise.len() < 6 << 20 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            noise.push_str(&format!("{seed:016x}"));
        }
        let text = |text: String| ArchiveEntry {
            name: "t.txt".into(),
            data: EntryData::Text(text),
            category: FileCategory::Text,
        };
        // What goes in after the first file, and from which byte on the disk
        // refuses (after that first file is in).
        let cases = [
            ("text", vec![text(noise)], 2 << 20),
            ("file", vec![file_entry("2.png", &big)], 2 << 20),
            ("patch", vec![text("x".into())], 0),
            ("end", vec![], 80),
        ];
        for (name, after, from) in cases {
            let target = dir.path().join(format!("{name}.zip"));
            let part = crate::jobs::transfer::part_path(&target);
            let mut entries = vec![file_entry("1.png", &small)];
            entries.extend(after);
            let mut lock = None;
            let built = build(&target, None, &entries, 0, |_| {
                lock.get_or_insert_with(|| locked_from(&part, from));
            });
            assert!(built.is_err(), "{name}");
            drop(lock);
            assert!(!target.exists(), "{name}");
        }
    }

    /// What cannot be found in an archive any more does not keep the rest
    /// from being saved.
    #[test]
    fn an_archive_with_faults_can_be_written_anew() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("z.zip");
        let text = |name: &str, words: &str| ArchiveEntry {
            name: name.into(),
            data: EntryData::Text(words.into()),
            category: FileCategory::Image,
        };
        let old = [text("sub/a.png", "one"), text("sub/b.png", "two")];
        build(&target, None, &old, 0, |_| {}).unwrap();
        let names = || {
            let has = contents(&target).unwrap().unwrap();
            build(&target, Some(&has), &[], 0, |_| {}).unwrap();
            let now = contents(&target).unwrap().unwrap();
            now.into_iter().map(|k| k.name).collect::<Vec<_>>()
        };
        assert_eq!(names(), ["sub/a.png", "sub/b.png"]);
        // The start of the second file is spoiled.
        let mut bytes = std::fs::read(&target).unwrap();
        let second = bytes.windows(4).rposition(|b| b == b"PK\x03\x04").unwrap();
        bytes[second] = 0;
        std::fs::write(&target, &bytes).unwrap();
        assert_eq!(names(), ["sub/a.png"]);
    }

    /// Two pages of a comic can be the same picture.
    #[test]
    fn both_of_two_same_pages_keep_their_place() {
        let page = |index: usize, name: &str| Kept {
            archive: PathBuf::from("c.cbz"),
            index,
            name: name.into(),
            hash: Some("same".into()),
            broken: false,
            text: None,
            rename: None,
            ours: true,
        };
        let has = [page(0, "0001.png"), page(1, "0002.png")];
        let mut stay = has.to_vec();
        let pages = [("0001.png", Some(&has[0])), ("0002.png", Some(&has[0]))];
        renumber(&mut stay, &pages);
        let names: Vec<_> = stay.iter().map(|k| k.rename.as_deref().unwrap()).collect();
        assert_eq!(names, ["0001.png", "0002.png"]);
    }

    #[test]
    fn a_name_that_only_looks_like_a_part_is_not_one() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        for name in [
            "z.zip",
            "z (part 2).zip",
            "z (part 3).rar",
            "z (part x).zip",
        ] {
            std::fs::write(at(name), "x").unwrap();
        }
        assert_eq!(parts(&at("z.zip")), [at("z.zip"), at("z (part 2).zip")]);
    }

    #[test]
    fn an_archive_that_cannot_be_read_again_is_not_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("z.zip");
        let text = ArchiveEntry {
            name: "a.txt".into(),
            data: EntryData::Text("words".into()),
            category: FileCategory::Text,
        };
        build(&target, None, &[text], 0, |_| {}).unwrap();
        let before = std::fs::read(&target).unwrap();
        let has = contents(&target).unwrap().unwrap().remove(0);
        let junk = dir.path().join("junk.zip");
        std::fs::write(&junk, "no archive").unwrap();
        // Gone, no archive any more, or without that file.
        let gone = Kept {
            archive: dir.path().join("gone.zip"),
            ..has.clone()
        };
        let spoiled = Kept {
            archive: junk,
            ..has.clone()
        };
        let missing = Kept { index: 9, ..has };
        for kept in [gone, spoiled, missing] {
            assert!(build(&target, Some(&[kept]), &[], 0, |_| {}).is_err());
            assert_eq!(std::fs::read(&target).unwrap(), before);
            // Nothing half written is left either.
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
        }
    }
}
