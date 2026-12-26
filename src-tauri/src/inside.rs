//! What is inside the ZIPs and comics of the download folders, for the
//! Library. Nothing is unpacked: pictures and videos are stored in them as
//! they are, so a piece of the archive is the file.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zip::CompressionMethod;

use crate::gallery::{kind_of, MediaKind};
use crate::jobs::archive;

/// Entries of one archive that are looked at: a hostile one can claim millions.
const MOST_ENTRIES: usize = 20_000;
/// The most that is unpacked in memory of one entry: a picture somebody
/// packed, or a text.
const MOST_UNPACKED: u64 = 256 * 1024 * 1024;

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
    let file = BufReader::new(File::open(path)?);
    let mut zip = match zip::ZipArchive::new(file) {
        Ok(zip) => zip,
        Err(zip::result::ZipError::Io(e)) if archive::of_the_disk(&e) => return Err(e),
        Err(_) => return Ok(Contents::default()),
    };
    let mut out = Contents {
        ours: is_comic(path),
        ..Default::default()
    };
    for n in 0..zip.len().min(MOST_ENTRIES) {
        let Ok(entry) = zip.by_index_raw(n) else {
            continue;
        };
        out.ours |= archive::is_ours(entry.comment());
        let name = String::from_utf8_lossy(entry.name_raw()).into_owned();
        // (A Mac puts a hidden twin of each file in its archives.)
        let hidden = |part: &str| part.starts_with('.') || part == "__MACOSX";
        if entry.encrypted() || name.split(['/', '\\']).any(hidden) {
            continue;
        }
        let stored = entry.compression() == CompressionMethod::Stored;
        let at = match entry.data_start() {
            Some(start) if stored => At::Byte(start),
            _ if entry.size() <= MOST_UNPACKED => At::Entry(n),
            _ => continue,
        };
        let piece = Piece {
            size: entry.size(),
            name,
            at,
        };
        match kind_of(Path::new(&piece.name)) {
            Some(MediaKind::Image) => out.media.push(piece),
            // (A packed video cannot be played from the middle.)
            Some(MediaKind::Video) if stored => out.media.push(piece),
            Some(MediaKind::Video) => {}
            None if crate::words::is_text(&piece.name) => out.texts.push(piece),
            None => {}
        }
    }
    Ok(out)
}

/// A picture or video of the Library: a file, or a piece of an archive.
#[derive(Debug, Clone, PartialEq, Eq)]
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
        let read = crate::gallery::read_exactly;
        match self.piece.as_ref().map(|p| p.at) {
            None => read(&self.path, start, want),
            Some(At::Byte(first)) => read(&self.path, first + start, want),
            Some(At::Entry(n)) => {
                let whole = unpack(&self.path, n)?;
                let end = usize::try_from(start + want).unwrap_or(usize::MAX);
                let part = whole.get(start as usize..end);
                part.map(<[u8]>::to_vec)
                    .ok_or_else(|| std::io::ErrorKind::UnexpectedEof.into())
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
        if self.piece.is_none() {
            let path = self.path.clone();
            return Ok(OnDisk { path, made: false });
        }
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
        std::fs::write(&out.path, self.whole()?)?;
        Ok(out)
    }
}

/// An entry that is packed, in memory.
fn unpack(archive: &Path, n: usize) -> std::io::Result<Vec<u8>> {
    let file = BufReader::new(File::open(archive)?);
    let mut zip = zip::ZipArchive::new(file)?;
    let entry = zip.by_index(n)?;
    let mut out = Vec::new();
    // (More than it says it is: it stops there.)
    entry.take(MOST_UNPACKED).read_to_end(&mut out)?;
    Ok(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Write;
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
        assert_eq!(second.name(), Path::new("sub/02_b.jpg"));
        assert_eq!(of(&held.texts[0]).whole().unwrap(), b"Rain");
        // The same list, after it was kept.
        let kept: Contents = serde_json::from_str(&serde_json::to_string(&held).unwrap()).unwrap();
        assert_eq!(kept, held);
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
        assert!(Media::file(dir.path().join("gone.png")).whole().is_err());
    }
}
