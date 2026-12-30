//! What is inside the ZIPs and comics of the download folders, for the
//! Library. Nothing is unpacked: pictures and videos are stored in them as
//! they are, so a piece of the archive is the file.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zip::result::ZipError;
use zip::CompressionMethod;

use crate::gallery::{kind_of, MediaKind};
use crate::jobs::{archive, extract};

/// Entries of one archive that are looked at: a hostile one can claim millions.
const MOST_ENTRIES: usize = 20_000;
/// The most that is unpacked in memory of one entry: a picture somebody
/// packed, or a text.
const MOST_UNPACKED: u64 = 256 * 1024 * 1024;
/// A text longer than this is not read for the search: no post has one.
pub const MOST_TEXT: u64 = 4 * 1024 * 1024;

/// A file in an archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Piece {
    pub name: String,
    pub size: u64,
    /// Where it begins in the archive when it is stored as it is, else which
    /// entry it is.
    pub at: At,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum At {
    Byte(u64),
    Entry(usize),
}

impl Piece {
    /// Writes all of it out, a little at a time.
    #[cfg(any(target_os = "android", test))]
    pub fn copy_to(&self, archive: &Path, out: &mut impl Write) -> std::io::Result<()> {
        use std::io::{copy, Seek, SeekFrom};
        let first = match self.at {
            At::Entry(n) => return unpack(archive, n, self.size, out),
            At::Byte(first) => first,
        };
        let mut file = File::open(archive)?;
        let part = file.seek(SeekFrom::Start(first));
        match part.and_then(|_| copy(&mut file.take(self.size), out))? {
            all if all == self.size => Ok(()),
            _ => Err(std::io::ErrorKind::UnexpectedEof.into()),
        }
    }
}

/// What the Library wants of an archive.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contents {
    /// The app made it: it is one post's.
    pub ours: bool,
    /// Pictures and videos.
    pub media: Vec<Piece>,
    /// The texts of the post.
    pub texts: Vec<Piece>,
}

/// Whether this can be an archive of the app.
pub fn is_archive(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip") || is_comic(path))
}

pub fn is_comic(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("cbz"))
}

/// Lists an archive. An error when it cannot be read (now); one that is no
/// archive holds nothing.
pub fn list(path: &Path) -> std::io::Result<Contents> {
    let file = File::open(path)?;
    let len = file.metadata().map_or(0, |m| m.len());
    let mut zip = match zip::ZipArchive::new(BufReader::new(file)) {
        Ok(zip) => zip,
        Err(ZipError::Io(e)) if archive::of_the_disk(&e) => return Err(e),
        Err(_) => return Ok(Contents::default()),
    };
    let mut names = HashSet::new();
    let mut out = Contents {
        ours: is_comic(path),
        ..Default::default()
    };
    for n in 0..zip.len().min(MOST_ENTRIES) {
        let entry = match zip.by_index_raw(n) {
            Ok(entry) => entry,
            // (Not the archive's fault: what was seen so far is not all.)
            Err(ZipError::Io(e)) if archive::of_the_disk(&e) => return Err(e),
            Err(_) => continue,
        };
        out.ours |= archive::is_ours(entry.comment());
        let said = entry.name().ok();
        let mut name = extract::entry_name(entry.name_raw(), said.as_deref());
        // (A Mac puts a hidden twin of each file in its archives.)
        let hidden = |part: &str| part.starts_with('.') || part == "__MACOSX";
        if entry.encrypted() || name.split(['/', '\\']).any(hidden) {
            continue;
        }
        while !names.insert(name.clone()) {
            name = format!("{n}/{name}");
        }
        // What it says of its size is not believed past the archive's end.
        let size = entry.size();
        let within = |start: u64| start.checked_add(size).is_some_and(|end| end <= len);
        let at = match (entry.compression(), entry.data_start()) {
            (CompressionMethod::Stored, Some(start))
                if size == entry.compressed_size() && within(start) =>
            {
                At::Byte(start)
            }
            (CompressionMethod::Deflated, _) if size <= MOST_UNPACKED => At::Entry(n),
            // (Packed in a way the app cannot read, or not true.)
            _ => continue,
        };
        let stored = matches!(at, At::Byte(_));
        let piece = Piece { size, name, at };
        match kind_of(Path::new(&piece.name)) {
            Some(MediaKind::Image) => out.media.push(piece),
            // (A packed video cannot be played from the middle.)
            Some(MediaKind::Video) if stored => out.media.push(piece),
            Some(MediaKind::Video) => {}
            None if size <= MOST_TEXT && crate::words::is_text(&piece.name) => {
                out.texts.push(piece)
            }
            None => {}
        }
    }
    Ok(out)
}

/// A picture or video of the Library: a file, or a piece of an archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Media {
    pub path: PathBuf,
    pub piece: Option<Piece>,
}

impl Media {
    pub fn file(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        Media { path, piece: None }
    }

    /// The name that says what it is.
    pub fn name(&self) -> &Path {
        match &self.piece {
            Some(piece) => Path::new(&piece.name),
            None => &self.path,
        }
    }

    pub fn size(&self) -> std::io::Result<u64> {
        let len = std::fs::metadata(&self.path)?.len();
        Ok(self.piece.as_ref().map_or(len, |p| p.size))
    }

    /// `want` bytes of it from `start` on. Fails rather than aborting the app
    /// when the memory is not there, and when there are fewer.
    pub fn read(&self, start: u64, want: u64) -> std::io::Result<Vec<u8>> {
        use std::io::ErrorKind;
        let read = crate::gallery::read_exactly;
        let Some(piece) = &self.piece else {
            return read(&self.path, start, want);
        };
        // Never what comes after it in the archive.
        let end = start.saturating_add(want);
        if end > piece.size {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        match piece.at {
            At::Byte(first) => read(&self.path, first + start, want),
            At::Entry(n) => {
                let mut all = Vec::new();
                all.try_reserve_exact(piece.size as usize + 1)
                    .map_err(|_| ErrorKind::OutOfMemory)?;
                unpack(&self.path, n, piece.size, &mut all)?;
                // (Cut down where it is: there is one of it in memory.)
                all.truncate(end as usize);
                all.drain(..start as usize);
                Ok(all)
            }
        }
    }

    /// All of it.
    pub fn whole(&self) -> std::io::Result<Vec<u8>> {
        self.read(0, self.size()?)
    }
}

/// A picture or video as a file, for what reads only files: one in an archive
/// is written out for that long.
#[cfg(target_os = "android")]
pub struct OnDisk {
    pub path: PathBuf,
    made: bool,
}

#[cfg(target_os = "android")]
impl Drop for OnDisk {
    fn drop(&mut self) {
        if self.made {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[cfg(target_os = "android")]
impl Media {
    pub fn on_disk(&self, folder: &Path) -> std::io::Result<OnDisk> {
        let Some(piece) = &self.piece else {
            let path = self.path.clone();
            return Ok(OnDisk { path, made: false });
        };
        let ending = self.name().extension().unwrap_or_default();
        let name = format!(
            ".{:016x}.{}",
            rand::random::<u64>(),
            ending.to_string_lossy()
        );
        let out = OnDisk {
            path: folder.join(name),
            made: true,
        };
        std::fs::create_dir_all(folder)?;
        piece.copy_to(&self.path, &mut File::create(&out.path)?)?;
        Ok(out)
    }
}

/// Unpacks an entry that is `size` long: one that is not is an error, found
/// out no later than one byte past it.
fn unpack(archive: &Path, n: usize, size: u64, out: &mut impl Write) -> std::io::Result<()> {
    let file = BufReader::new(File::open(archive)?);
    let mut zip = zip::ZipArchive::new(file)?;
    let entry = zip.by_index(n)?;
    let copied = std::io::copy(&mut entry.take(size + 1), out)?;
    match copied {
        all if all == size => Ok(()),
        _ => Err(std::io::ErrorKind::InvalidData.into()),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    /// An archive with these entries: stored, or packed where the name ends
    /// with `*`, or with a password where it ends with `!`.
    pub fn pack(path: &Path, entries: &[(&str, &[u8])]) {
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let packed = stored.compression_method(CompressionMethod::Deflated);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for (name, bytes) in entries {
            let how = match name.chars().last() {
                Some('*') => packed,
                Some('!') => stored.with_aes_encryption(zip::AesMode::Aes256, "secret"),
                _ => stored,
            };
            zip.start_file(name.trim_end_matches(['*', '!']), how)
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn it_lists_pictures_videos_and_texts_and_reads_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Set [5].CBZ");
        pack(
            &path,
            &[
                ("01_a.png", b"picture one"),
                ("sub/02_b.jpg*", b"picture two, two, two, two"),
                ("clip.mp4", b"0123456789"),
                ("packed.mp4*", b"0123456789"),
                ("locked.png!", b"no"),
                ("content.txt*", b"Rain"),
                ("notes.pdf", b"-"),
                (".hidden.png", b"-"),
                ("__MACOSX/01_a.png", b"-"),
            ],
        );
        let held = list(&path).unwrap();
        assert!(held.ours);
        let names: Vec<&str> = held.media.iter().map(|p| &*p.name).collect();
        assert_eq!(names, ["01_a.png", "sub/02_b.jpg", "clip.mp4"]);
        assert_eq!(held.texts[0].name, "content.txt");
        let of = |piece: &Piece| Media {
            path: path.clone(),
            piece: Some(piece.clone()),
        };
        let [first, second, clip] = [0, 1, 2].map(|n| of(&held.media[n]));
        assert_eq!(first.whole().unwrap(), b"picture one");
        assert_eq!(second.whole().unwrap(), b"picture two, two, two, two");
        assert_eq!(second.read(8, 3).unwrap(), b"two");
        assert!(second.read(20, 30).is_err());
        assert_eq!(
            (clip.size().unwrap(), clip.read(3, 4).unwrap()),
            (10, b"3456".to_vec())
        );
        for piece in &held.media {
            let mut out = Vec::new();
            piece.copy_to(&path, &mut out).unwrap();
            assert_eq!(out, of(piece).whole().unwrap());
            // No room left.
            assert!(piece.copy_to(&path, &mut &mut [0u8; 4][..]).is_err());
            let gone = dir.path().join("gone.cbz");
            assert!(piece.copy_to(&gone, &mut out).is_err());
        }
        assert!(clip.read(4, 9).is_err() && clip.read(u64::MAX, 9).is_err());
        let mut cut = held.media[2].clone();
        cut.size = 9_999;
        assert!(cut.copy_to(&path, &mut Vec::new()).is_err());
        // One that is longer than it says is not read on.
        let mut more = second.clone();
        more.piece.as_mut().unwrap().size = 5;
        assert!(more.whole().is_err());
        // One no memory is large enough for is an error, not the app's end.
        more.piece.as_mut().unwrap().size = u64::MAX / 2;
        let why = more.read(0, 1).unwrap_err();
        assert_eq!(why.kind(), std::io::ErrorKind::OutOfMemory);
        assert_eq!(second.name(), Path::new("sub/02_b.jpg"));
        assert_eq!(of(&held.texts[0]).whole().unwrap(), b"Rain");
        // The same list, after it was kept.
        let kept: Contents = serde_json::from_str(&serde_json::to_string(&held).unwrap()).unwrap();
        assert_eq!(kept, held);
    }

    /// Entries that say they are huge, or that cannot be found.
    #[test]
    fn odd_entries_are_passed_over() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Set [5].zip");
        let three: [(&str, &[u8]); 3] = [("a.png", b"-"), ("b.png*", b"-"), ("c.png", b"-")];
        pack(&path, &three);
        let mut bytes = std::fs::read(&path).unwrap();
        let find = |bytes: &[u8], mark: &[u8], n: usize| {
            let at = bytes.windows(4).enumerate().filter(|(_, w)| *w == mark);
            at.map(|(at, _)| at).nth(n).unwrap()
        };
        let first = find(&bytes, b"PK\x03\x04", 0);
        bytes[first] = b'x';
        let second = find(&bytes, b"PK\x01\x02", 1);
        bytes[second + 24..second + 28].copy_from_slice(&u32::MAX.wrapping_sub(9).to_le_bytes());
        std::fs::write(&path, bytes).unwrap();
        let names: Vec<_> = list(&path)
            .unwrap()
            .media
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["c.png"]);
    }

    /// Sizes and ways of packing that are not true, or that the app cannot read.
    #[test]
    fn an_archive_is_not_believed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.cbz");
        let four: [(&str, &[u8]); 4] = [
            ("a.png", b"-"),
            ("b.png", b"-"),
            ("c.png*", b"-"),
            ("d.png", b"-"),
        ];
        pack(&path, &four);
        let mut bytes = std::fs::read(&path).unwrap();
        let entries: Vec<usize> = (0..bytes.len() - 4)
            .filter(|at| bytes[*at..].starts_with(b"PK\x01\x02"))
            .collect();
        // Longer than it is kept, both longer than the archive, a method of
        // another program.
        let long = 5_000u32.to_le_bytes();
        bytes[entries[0] + 24..][..4].copy_from_slice(&long);
        bytes[entries[1] + 20..][..4].copy_from_slice(&long);
        bytes[entries[1] + 24..][..4].copy_from_slice(&long);
        bytes[entries[2] + 10] = 12;
        std::fs::write(&path, bytes).unwrap();
        let media = list(&path).unwrap().media;
        let names: Vec<&str> = media.iter().map(|p| &*p.name).collect();
        assert_eq!(names, ["d.png"]);
        // A text nobody wrote.
        let long = vec![b'a'; MOST_TEXT as usize + 1];
        pack(&path, &[("content.txt*", &long), ("post.json", b"{}")]);
        let texts = list(&path).unwrap().texts;
        assert_eq!(texts.len(), 1);
    }

    /// Names in letters that are not UTF-8 stay apart, also from one that
    /// reads the same.
    #[test]
    fn names_in_other_letters_stay_apart() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.cbz");
        // (In the letters of old archives 0x82 is an e with an accent.)
        pack(
            &path,
            &[("@.png", b"-"), ("#.png", b"-"), ("\u{e9}.png", b"-")],
        );
        let mut bytes = std::fs::read(&path).unwrap();
        for at in 0..bytes.len() - 5 {
            match &bytes[at..at + 5] {
                b"@.png" => bytes[at] = 0x82,
                b"#.png" => bytes[at] = 0x83,
                _ => {}
            }
        }
        std::fs::write(&path, bytes).unwrap();
        let media = list(&path).unwrap().media;
        let names: Vec<&str> = media.iter().map(|p| &*p.name).collect();
        assert_eq!(names, ["\u{e9}.png", "\u{e2}.png", "2/\u{e9}.png"]);
    }

    /// Its bytes are kept by another program.
    #[test]
    #[cfg(windows)]
    fn an_archive_the_disk_does_not_give_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.zip");
        pack(&path, &[("a.png", b"-")]);
        let held = crate::gallery::tests::locked(&path);
        assert!(list(&path).is_err());
        drop(held);
        assert_eq!(list(&path).unwrap().media.len(), 1);
        // Only where the first one begins: the list at the end is read.
        let far = vec![b'-'; 1 << 20];
        pack(&path, &[("a.png", b"-"), ("b.png", &far)]);
        let held = crate::gallery::tests::locked_from(&path, 0, 1);
        assert!(list(&path).is_err());
        drop(held);
        assert_eq!(list(&path).unwrap().media.len(), 2);
    }

    #[test]
    fn what_is_no_archive_holds_nothing_and_what_cannot_be_read_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let odd = dir.path().join("odd.zip");
        std::fs::write(&odd, b"not an archive").unwrap();
        assert_eq!(list(&odd).unwrap(), Contents::default());
        assert!(list(&dir.path().join("gone.zip")).is_err());
        assert!(is_archive(&odd) && !is_comic(&odd));
        assert!(is_archive(Path::new("a.CBZ")) && !is_archive(Path::new("zip")));
        let lost = Media {
            path: odd,
            piece: Some(Piece {
                name: "a.png".into(),
                size: 3,
                at: At::Entry(0),
            }),
        };
        assert!(lost.whole().is_err());
        // An entry the archive does not have, and an archive that is gone.
        let real = dir.path().join("real.zip");
        pack(&real, &[("a.png*", b"aaaaaaaaaaaaaaaaaaaaaaaa")]);
        let piece = |path: &Path, n| Media {
            path: path.to_path_buf(),
            piece: Some(Piece {
                name: "a.png".into(),
                size: 24,
                at: At::Entry(n),
            }),
        };
        assert!(piece(&real, 0).whole().is_ok());
        assert!(piece(&real, 7).whole().is_err());
        assert!(piece(&dir.path().join("gone.zip"), 0).read(0, 1).is_err());
        // A picture whose packed bytes are damaged.
        let mut bytes = std::fs::read(&real).unwrap();
        bytes[36..40].fill(0xff);
        std::fs::write(&real, bytes).unwrap();
        assert!(piece(&real, 0).whole().is_err());
        assert!(Media::file(dir.path().join("gone.png")).whole().is_err());
    }
}
