//! Unpacking downloaded ZIP archives next to themselves, trying the
//! passwords found in the post when an archive is encrypted.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use super::transfer::numbered;

/// Stops archives that unpack to absurd sizes (zip bombs).
const MAX_TOTAL: u64 = 64 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 200_000;

#[derive(Debug, PartialEq, Eq)]
pub enum Extracted {
    /// Unpacked into this folder.
    Done(PathBuf),
    /// Encrypted, and none of the known passwords opened it.
    NeedsPassword,
}

/// The folder an archive unpacks into: its name without `.zip`.
pub fn folder_for(archive: &Path) -> PathBuf {
    let stem = archive
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        // (`...zip` would be the folder above.)
        .filter(|s| !s.trim_matches('.').is_empty())
        .unwrap_or_else(|| "archive".into());
    archive.with_file_name(stem)
}

/// Whether a saved file is still there. A ZIP that was unpacked and deleted is,
/// as long as its folder is.
pub fn is_there(file: &Path) -> bool {
    file.exists() || is_unpacked(file)
}

/// Whether only the folder of an archive is left.
pub fn is_unpacked(file: &Path) -> bool {
    let zip = file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
    zip && !file.exists() && folder_for(file).is_dir()
}

/// An entry's path as the archive's maker meant it. Names not marked UTF-8
/// are often Shift-JIS (Japanese Windows writes them so); read as the old
/// DOS code page they turn into noise ("âCâëâXâg"). UTF-8 when the bytes are
/// UTF-8, else Shift-JIS when they read as Shift-JIS without a fault, else
/// what the ZIP library made of them.
pub fn entry_name(raw: &[u8], decoded: Option<&str>) -> String {
    if let Ok(text) = std::str::from_utf8(raw) {
        return text.to_string();
    }
    let (text, _, faults) = encoding_rs::SHIFT_JIS.decode(raw);
    if !faults {
        return text.into_owned();
    }
    decoded.map_or_else(|| String::from_utf8_lossy(raw).into_owned(), str::to_string)
}

/// Where an entry goes inside the folder, or None when it would leave it.
/// Every part is cleaned like any file name, so a name Windows cannot hold
/// (`a:b`, `CON`) is saved under a valid one instead of failing the archive.
fn entry_path(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in name.split(['/', '\\']) {
        match part.trim() {
            "" | "." => continue,
            ".." => return None,
            p => out.push(crate::naming::sanitize::sanitize_segment(p, "_")),
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// The place of an entry in `folder`: a second look, after `entry_path`,
/// that nothing is written outside it.
fn inside(folder: &Path, relative: &Path) -> Option<PathBuf> {
    let out = folder.join(relative);
    out.starts_with(folder).then_some(out)
}

fn open_entry<'a>(
    zip: &'a mut zip::ZipArchive<fs::File>,
    i: usize,
    password: Option<&str>,
) -> zip::result::ZipResult<zip::read::ZipFile<'a, fs::File>> {
    match password {
        Some(p) => zip.by_index_decrypt(i, p.as_bytes()),
        None => zip.by_index(i),
    }
}

/// What the names of the files begin with that this run of the app unpacks.
fn part_mark() -> String {
    format!(".unpacking-{}-", std::process::id())
}

/// The name of the file being unpacked, until it is whole: one of its own for
/// each archive, should two go to one folder.
fn part_name() -> String {
    static UNPACKED: AtomicU32 = AtomicU32::new(0);
    let n = UNPACKED.fetch_add(1, Ordering::Relaxed);
    format!("{}{n}.part", part_mark())
}

/// Deletes what an app that was closed in the middle left half unpacked.
fn clear_parts(folder: &Path) {
    let ours = part_mark();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let part = name.starts_with(".unpacking-") && name.ends_with(".part");
        if part && !name.starts_with(&ours) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Gives an unpacked file its name, or the first free numbered one: a file
/// that is there (changed since an earlier unpacking, or another entry whose
/// name is the same on this system) is never replaced. The same file is not
/// kept twice.
fn place(part: &Path, out: &Path) -> io::Result<()> {
    // (No real archive has so many of one name.)
    place_among(part, out, 500)
}

/// `place`, trying `names` names.
fn place_among(part: &Path, out: &Path, names: u32) -> io::Result<()> {
    for n in 0..names {
        let to = numbered(out, n);
        if fs::symlink_metadata(&to).is_err() {
            return fs::rename(part, &to);
        }
        // (Reads both files: an archive made to have hundreds of files of one
        // name and size would keep it busy for hours.)
        if n < 20 && same_content(part, &to).unwrap_or(false) {
            return fs::remove_file(part);
        }
    }
    Err(io::Error::other("no free name for an unpacked file"))
}

fn same_content(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut a, mut b) = (fs::File::open(a)?, fs::File::open(b)?);
    let (left, there) = (a.metadata()?.len(), b.metadata()?);
    if !there.is_file() || there.len() != left {
        return Ok(false);
    }
    same_bytes(&mut a, &mut b, left)
}

/// Whether the next `left` bytes of both are the same.
fn same_bytes(a: &mut impl Read, b: &mut impl Read, mut left: u64) -> io::Result<bool> {
    let (mut x, mut y) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    while left > 0 {
        let n = left.min(1 << 16) as usize;
        a.read_exact(&mut x[..n])?;
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
        left -= n as u64;
    }
    Ok(true)
}

/// Unpacks `archive` into `folder_for(archive)`. Entries can never land
/// outside that folder. Blocking: run it off the async threads.
pub fn extract_zip(archive: &Path, passwords: &[String]) -> io::Result<Extracted> {
    extract_within(archive, passwords, MAX_TOTAL, MAX_ENTRIES)
}

/// `extract_zip` with the limits given.
fn extract_within(
    archive: &Path,
    passwords: &[String],
    max_total: u64,
    max_entries: usize,
) -> io::Result<Extracted> {
    let file = fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file).map_err(io::Error::other)?;
    if zip.len() > max_entries {
        return Err(io::Error::other("too many entries"));
    }
    // Find a password that opens the smallest encrypted entry. (An empty one
    // seems to open with any.)
    let mut password: Option<String> = None;
    let encrypted = (0..zip.len())
        .filter_map(|i| {
            let entry = zip.by_index_raw(i).ok().filter(|f| f.encrypted())?;
            Some((entry.size() == 0, entry.size(), i))
        })
        .min()
        .map(|(_, _, i)| i);
    if let Some(i) = encrypted {
        let found = passwords.iter().find(|p| {
            open_entry(&mut zip, i, Some(p.as_str()))
                .and_then(|f| {
                    io::copy(&mut f.take(max_total), &mut io::sink())
                        .map_err(zip::result::ZipError::Io)
                })
                .is_ok()
        });
        match found {
            Some(p) => password = Some(p.clone()),
            None => return Ok(Extracted::NeedsPassword),
        }
    }
    let target = folder_for(archive);
    fs::create_dir_all(&target)?;
    clear_parts(&target);
    let part = target.join(part_name());
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut entry = open_entry(&mut zip, i, password.as_deref()).map_err(io::Error::other)?;
        let name = entry_name(entry.name_raw(), entry.name().ok().as_deref());
        let Some(out) = entry_path(&name).and_then(|relative| inside(&target, &relative)) else {
            continue;
        };
        // (By the name as it is meant: the last byte of 表 in Shift-JIS is a \.)
        if name.ends_with(['/', '\\']) {
            fs::create_dir_all(&out)?;
            continue;
        }
        // (Always in the folder: it is the folder with a name added.)
        fs::create_dir_all(out.parent().unwrap_or(&target))?;
        // The bytes actually unpacked count, not the size the archive
        // claims: a crafted archive can claim little and unpack to a full
        // disk. Under a name of its own until it is whole, so a file that
        // is there stays as it is.
        let room = max_total - total;
        seam!("unpack", part.display());
        let mut writer = fs::File::create(&part)?;
        let written = io::copy(&mut (&mut entry).take(room + 1), &mut writer).and_then(|n| {
            (n <= room)
                .then_some(n)
                .ok_or_else(|| io::Error::other("the archive unpacks to too much"))
        });
        drop(writer);
        let placed = written.and_then(|n| place(&part, &out).map(|()| n));
        if placed.is_err() {
            let _ = fs::remove_file(&part);
        }
        total += placed?;
    }
    Ok(Extracted::Done(target))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn make(path: &Path, password: Option<&str>) {
        let mut w = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let mut opts = SimpleFileOptions::default();
        if let Some(p) = password {
            opts = opts.with_aes_encryption(zip::AesMode::Aes256, p);
        }
        w.start_file("art/a.txt", opts).unwrap();
        w.write_all(b"hello").unwrap();
        w.start_file("../evil.txt", opts).unwrap();
        w.write_all(b"nope").unwrap();
        w.finish().unwrap();
    }

    /// A ZIP as Japanese Windows makes it: Shift-JIS names, not marked
    /// UTF-8 ("イラスト/表紙.txt" holding "cover", "差分 01.txt" holding "diff").
    const SJIS_ZIP: &str = "UEsDBBQAAAAAALhFgV3FhgiNBQAAAAUAAAARAAAAg0ODiYNYg2cvlVyOhi50eHRjb3ZlclBLAwQUAAAAAAC4RYFdq0dwRQQAAAAEAAAACwAAAI23laogMDEudHh0ZGlmZlBLAQIUABQAAAAAALhFgV3FhgiNBQAAAAUAAAARAAAAAAAAAAAAAACAAQAAAACDQ4OJg1iDZy+VXI6GLnR4dFBLAQIUABQAAAAAALhFgV2rR3BFBAAAAAQAAAALAAAAAAAAAAAAAACAATQAAACNt5WqIDAxLnR4dFBLBQYAAAAAAgACAHgAAABhAAAAAAA=";

    #[test]
    fn reads_japanese_names_and_cleans_every_name() {
        use base64::Engine;
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("set.zip");
        fs::write(
            &archive,
            base64::engine::general_purpose::STANDARD
                .decode(SJIS_ZIP)
                .unwrap(),
        )
        .unwrap();
        extract_zip(&archive, &[]).unwrap();
        assert_eq!(
            fs::read(dir.path().join("set/イラスト/表紙.txt")).unwrap(),
            b"cover"
        );
        assert_eq!(
            fs::read(dir.path().join("set/差分 01.txt")).unwrap(),
            b"diff"
        );

        // UTF-8 names stay as they are; names Windows cannot hold are
        // cleaned instead of failing the whole archive.
        let other = dir.path().join("odd.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&other).unwrap());
        for name in ["日本語/ok.txt", "a:b?.txt", "CON.txt", "sub/../../up.txt"] {
            w.start_file(name, SimpleFileOptions::default()).unwrap();
            w.write_all(b"x").unwrap();
        }
        w.finish().unwrap();
        extract_zip(&other, &[]).unwrap();
        assert!(dir.path().join("odd/日本語/ok.txt").exists());
        assert!(dir.path().join("odd/a_b_.txt").exists());
        assert!(dir.path().join("odd/_CON.txt").exists());
        assert!(!dir.path().join("up.txt").exists());
        assert!(!dir.path().join("odd/up.txt").exists());

        assert_eq!(entry_name(b"plain.txt", Some("plain.txt")), "plain.txt");
        assert_eq!(
            entry_path("a//./b/c.txt"),
            Some(PathBuf::from("a").join("b").join("c.txt"))
        );
        assert_eq!(entry_path("../x"), None);
        assert_eq!(entry_path("/"), None);
    }

    #[test]
    fn unpacks_safely_and_tries_passwords() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("Set 1.zip");
        make(&plain, None);
        assert_eq!(
            extract_zip(&plain, &[]).unwrap(),
            Extracted::Done(dir.path().join("Set 1"))
        );
        assert_eq!(
            fs::read(dir.path().join("Set 1/art/a.txt")).unwrap(),
            b"hello"
        );
        assert!(!dir.path().join("evil.txt").exists());

        let locked = dir.path().join("Locked.zip");
        make(&locked, Some("kitty"));
        assert_eq!(
            extract_zip(&locked, &["wrong".into()]).unwrap(),
            Extracted::NeedsPassword
        );
        assert!(matches!(
            extract_zip(&locked, &["wrong".into(), "kitty".into()]).unwrap(),
            Extracted::Done(_)
        ));
        assert_eq!(
            fs::read(dir.path().join("Locked/art/a.txt")).unwrap(),
            b"hello"
        );
    }

    fn zip_of(path: &Path, entries: &[(&str, &[u8])]) {
        let mut w = zip::ZipWriter::new(fs::File::create(path).unwrap());
        for (name, bytes) in entries {
            if name.ends_with('/') {
                w.add_directory(name.trim_end_matches('/'), SimpleFileOptions::default())
                    .unwrap();
            } else {
                w.start_file(*name, SimpleFileOptions::default()).unwrap();
                w.write_all(bytes).unwrap();
            }
        }
        w.finish().unwrap();
    }

    #[test]
    fn archives_past_the_limits_are_not_unpacked_whole() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("big.zip");
        zip_of(&archive, &[("a.txt", b"12345"), ("b.txt", b"67890")]);
        let err = extract_within(&archive, &[], 100, 1).unwrap_err();
        assert_eq!(err.to_string(), "too many entries");
        assert!(!dir.path().join("big").exists());
        // The size stops at the file that goes over, which is removed.
        let err = extract_within(&archive, &[], 8, 10).unwrap_err();
        assert_eq!(err.to_string(), "the archive unpacks to too much");
        assert_eq!(fs::read(dir.path().join("big/a.txt")).unwrap(), b"12345");
        assert!(!dir.path().join("big/b.txt").exists());
        assert!(archive.exists());
        assert!(matches!(
            extract_within(&archive, &[], 10, 2).unwrap(),
            Extracted::Done(_)
        ));
        assert_eq!(fs::read(dir.path().join("big/b.txt")).unwrap(), b"67890");
    }

    #[test]
    fn folders_are_made_and_problems_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("dirs.zip");
        zip_of(&archive, &[("empty/", b""), ("sub/a.txt", b"a")]);
        extract_zip(&archive, &[]).unwrap();
        assert!(dir.path().join("dirs/empty").is_dir());
        assert_eq!(fs::read(dir.path().join("dirs/sub/a.txt")).unwrap(), b"a");

        assert!(extract_zip(&dir.path().join("none.zip"), &[]).is_err());
        let junk = dir.path().join("junk.zip");
        fs::write(&junk, b"not a zip").unwrap();
        assert!(extract_zip(&junk, &[]).is_err());
        assert!(!dir.path().join("junk").exists());
        // A file has the folder's name.
        let taken = dir.path().join("taken.zip");
        zip_of(&taken, &[("a.txt", b"a")]);
        fs::write(dir.path().join("taken"), b"mine").unwrap();
        assert!(extract_zip(&taken, &[]).is_err());
        assert_eq!(fs::read(dir.path().join("taken")).unwrap(), b"mine");
        // A file where a folder is needed.
        for (name, entry, block) in [("one", "sub/", "one/sub"), ("two", "sub/a.txt", "two/sub")] {
            let archive = dir.path().join(format!("{name}.zip"));
            zip_of(&archive, &[(entry, b"x")]);
            fs::create_dir_all(dir.path().join(name)).unwrap();
            fs::write(dir.path().join(block), b"mine").unwrap();
            assert!(extract_zip(&archive, &[]).is_err(), "{name}");
            assert_eq!(fs::read(dir.path().join(block)).unwrap(), b"mine");
        }
        // A folder where a file goes: the file goes next to it.
        let three = dir.path().join("three.zip");
        zip_of(&three, &[("a.txt", b"x")]);
        fs::create_dir_all(dir.path().join("three/a.txt")).unwrap();
        extract_zip(&three, &[]).unwrap();
        assert_eq!(fs::read(dir.path().join("three/a (1).txt")).unwrap(), b"x");
    }

    #[test]
    fn names_that_read_as_neither_encoding_are_kept_as_the_library_read_them() {
        // Half of a pair in Shift-JIS, and no UTF-8.
        let raw = [b'a', 0x82];
        assert_eq!(entry_name(&raw, Some("a?")), "a?");
        assert_eq!(entry_name(&raw, None), "a\u{FFFD}");
        assert_eq!(folder_for(Path::new("..")), Path::new("..").join("archive"));
        assert_eq!(folder_for(Path::new("a/...zip")), Path::new("a/archive"));
    }

    /// A Shift-JIS name can end in a byte that is a backslash elsewhere (表).
    #[test]
    fn a_file_whose_name_ends_like_a_folder_is_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        w.start_file("xy", SimpleFileOptions::default()).unwrap();
        w.write_all(b"text").unwrap();
        w.finish().unwrap();
        let mut bytes = fs::read(&archive).unwrap();
        while let Some(at) = bytes.windows(2).position(|b| b == b"xy") {
            bytes[at..at + 2].copy_from_slice(&[0x95, 0x5C]);
        }
        fs::write(&archive, bytes).unwrap();
        extract_zip(&archive, &[]).unwrap();
        assert_eq!(fs::read(dir.path().join("a/表")).unwrap(), b"text");
    }

    /// An empty file opens with any password, so it does not tell which fits.
    #[test]
    fn an_empty_file_does_not_choose_the_password() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        for (name, body) in [("empty", ""), ("long", "a longer text"), ("short", "text")] {
            let options =
                SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, "right");
            w.start_file(name, options).unwrap();
            w.write_all(body.as_bytes()).unwrap();
        }
        w.finish().unwrap();
        let passwords = ["wrong".to_string(), "right".to_string()];
        let done = extract_zip(&archive, &passwords).unwrap();
        assert_eq!(done, Extracted::Done(dir.path().join("a")));
        let long = fs::read(dir.path().join("a/long")).unwrap();
        assert_eq!(long, b"a longer text");
    }

    #[test]
    fn files_locked_with_different_passwords_stop_the_unpacking() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("two.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        for (name, password) in [("a.txt", "one"), ("b.txt", "two")] {
            let options =
                SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, password);
            w.start_file(name, options).unwrap();
            w.write_all(b"hello").unwrap();
        }
        w.finish().unwrap();
        assert!(extract_zip(&archive, &["one".into()]).is_err());
        assert_eq!(fs::read(dir.path().join("two/a.txt")).unwrap(), b"hello");
        assert!(!dir.path().join("two/b.txt").exists());
        assert!(archive.exists());
    }

    #[test]
    fn a_file_that_is_there_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("pack.zip");
        let zip = |entries: &[(&str, &[u8])]| {
            let mut w = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
            for (name, body) in entries {
                w.start_file(*name, SimpleFileOptions::default()).unwrap();
                w.write_all(body).unwrap();
            }
            w.finish().unwrap();
        };
        let at = |name: &str| dir.path().join("pack").join(name);
        let big = vec![7u8; 200_000];
        zip(&[("a.txt", b"hello"), ("big.bin", &big), ("dir", b"file")]);
        fs::create_dir_all(at("dir")).unwrap();
        // The same archive again adds nothing.
        for _ in 0..2 {
            extract_zip(&archive, &[]).unwrap();
            assert_eq!(fs::read(at("a.txt")).unwrap(), b"hello");
            assert_eq!(fs::read(at("big.bin")).unwrap(), big);
            assert_eq!(fs::read(at("dir (1)")).unwrap(), b"file");
            assert_eq!(fs::read_dir(dir.path().join("pack")).unwrap().count(), 4);
        }
        // One changed since stays as it is, whatever its size.
        for mine in ["HELLO", "my own notes"] {
            fs::write(at("a.txt"), mine).unwrap();
            extract_zip(&archive, &[]).unwrap();
            assert_eq!(fs::read(at("a.txt")).unwrap(), mine.as_bytes());
            assert_eq!(fs::read(at("a (1).txt")).unwrap(), b"hello");
            assert!(!at("a (2).txt").exists());
        }
        // Two entries whose names are the same once cleaned both stay.
        zip(&[("1?.txt", b"one"), ("1*.txt", b"two")]);
        extract_zip(&archive, &[]).unwrap();
        let bodies: Vec<Vec<u8>> = fs::read_dir(dir.path().join("pack"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with('1'))
            .map(|p| fs::read(p).unwrap())
            .collect();
        assert_eq!(bodies.len(), 2, "{bodies:?}");
        let left =
            |e: io::Result<fs::DirEntry>| e.unwrap().path().extension() == Some("part".as_ref());
        assert!(!fs::read_dir(at("")).unwrap().any(left));
    }

    #[test]
    fn nothing_is_placed_outside_the_folder() {
        let folder = Path::new("pack");
        let inner = Path::new("art").join("a.txt");
        assert_eq!(inside(folder, &inner), Some(folder.join(&inner)));
        // A path of its own would replace the folder's.
        assert_eq!(inside(folder, &std::env::temp_dir()), None);
    }

    #[test]
    fn a_file_keeps_its_part_name_when_no_name_is_free() {
        let dir = tempfile::tempdir().unwrap();
        let (part, out) = (dir.path().join("x.part"), dir.path().join("a.txt"));
        fs::write(&part, "new").unwrap();
        fs::write(&out, "mine").unwrap();
        fs::write(dir.path().join("a (1).txt"), "also mine").unwrap();
        let error = place_among(&part, &out, 2).unwrap_err();
        assert_eq!(error.to_string(), "no free name for an unpacked file");
        assert_eq!(fs::read(&out).unwrap(), b"mine");
        assert_eq!(fs::read(&part).unwrap(), b"new");
        place_among(&part, &out, 3).unwrap();
        assert_eq!(fs::read(dir.path().join("a (2).txt")).unwrap(), b"new");
    }

    #[test]
    fn only_the_folder_of_an_archive_stands_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let [zip, picture] = ["a.ZIP", "b.png"].map(|name| dir.path().join(name));
        for folder in ["a", "b"] {
            fs::create_dir(dir.path().join(folder)).unwrap();
        }
        assert!(is_there(&zip) && is_unpacked(&zip));
        assert!(!is_there(&picture) && !is_unpacked(&picture));
        fs::write(&zip, "z").unwrap();
        assert!(is_there(&zip) && !is_unpacked(&zip));
    }

    /// The app was closed while it unpacked: what is half there goes, but not
    /// what this one is unpacking, nor files of the user.
    #[test]
    fn what_was_left_half_unpacked_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let ours = part_name();
        for name in [
            ".unpacking-0-3.part",
            ".unpacking-7.part",
            &ours,
            ".unpacking-0-3.txt",
        ] {
            fs::write(dir.path().join(name), "x").unwrap();
        }
        clear_parts(dir.path());
        clear_parts(&dir.path().join("none"));
        let left = |name: &str| dir.path().join(name).exists();
        assert!(!left(".unpacking-0-3.part") && !left(".unpacking-7.part"));
        assert!(left(&ours) && left(".unpacking-0-3.txt"));
    }

    #[test]
    fn only_the_first_files_of_a_name_are_compared() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("a.txt");
        for n in 0..=20 {
            fs::write(numbered(&out, n), format!("file {n:02}")).unwrap();
        }
        let part = dir.path().join("x.part");
        for (text, kept) in [("file 19", false), ("file 20", true)] {
            fs::write(&part, text).unwrap();
            place(&part, &out).unwrap();
            assert_eq!(dir.path().join("a (21).txt").exists(), kept, "{text}");
        }
    }

    #[test]
    fn files_that_cannot_be_read_are_not_taken_for_the_same() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("the drive is gone"))
            }
        }
        let whole = || io::Cursor::new(b"abc".to_vec());
        assert!(same_bytes(&mut whole(), &mut whole(), 3).unwrap());
        assert!(same_bytes(&mut Broken, &mut whole(), 3).is_err());
        assert!(same_bytes(&mut whole(), &mut Broken, 3).is_err());
        let dir = tempfile::tempdir().unwrap();
        let there = dir.path().join("a");
        fs::write(&there, "abc").unwrap();
        let gone = dir.path().join("b");
        assert!(same_content(&gone, &there).is_err());
        assert!(same_content(&there, &gone).is_err());
    }

    /// Something in the way of the file being written: the unpacking says so
    /// and leaves nothing looking whole.
    #[test]
    fn a_file_that_cannot_be_written_stops_the_unpacking() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("pack.zip");
        zip_of(&archive, &[("a.txt", b"hello")]);
        let folder = dir.path().join("pack");
        let _step = crate::seam::testing::at("unpack", folder.display(), |part| {
            fs::create_dir(part).unwrap();
        });
        assert!(extract_zip(&archive, &[]).is_err());
        assert!(!folder.join("a.txt").exists());
    }

    #[test]
    fn a_damaged_archive_is_an_error_and_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("bad.zip");
        let mut w = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        let stored =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        w.start_file("a.txt", stored).unwrap();
        w.write_all(b"the right bytes").unwrap();
        w.finish().unwrap();
        let mut bytes = fs::read(&archive).unwrap();
        let at = bytes.windows(5).position(|w| w == b"right").unwrap();
        bytes[at] = b'w';
        fs::write(&archive, &bytes).unwrap();
        assert!(extract_zip(&archive, &[]).is_err());
        assert_eq!(fs::read(&archive).unwrap(), bytes);
        // Nor is the damaged file left looking whole.
        assert_eq!(fs::read_dir(dir.path().join("bad")).unwrap().count(), 0);
    }
}
