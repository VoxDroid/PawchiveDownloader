//! Writing what comes out of an archive. Everything goes into a folder of its
//! own first and only moves into place once all of it is there, so that a
//! failed or stopped archive leaves nothing; no file is ever written over, and
//! nothing lands outside the folder.

use std::cell::RefCell;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use super::{Want, Why, MAX_ENTRIES, MAX_TOTAL, MEMORY};
use crate::jobs::transfer::{numbered, set_date};
use crate::naming::sanitize::sanitize_segment;

/// What names of this kind begin with: a folder or file not yet whole.
const HALF: &str = ".unpacking-";

/// The most an archive may bring.
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    pub total: u64,
    pub entries: usize,
    /// For the dictionaries that are needed at once.
    pub memory: usize,
}

impl Default for Limits {
    /// Stops archives that unpack to absurd sizes (zip bombs).
    fn default() -> Self {
        Limits {
            total: MAX_TOTAL,
            entries: MAX_ENTRIES,
            memory: MEMORY,
        }
    }
}

/// What all files being written count towards.
struct Room {
    want: Want,
    folder: PathBuf,
    limits: Limits,
    written: u64,
    declared: u64,
    looked: u64,
    /// Why the writing was stopped, when it was not the archive.
    why: Option<Why>,
}

impl Room {
    fn fail(&mut self, why: Why) -> io::Error {
        let text = why.to_string();
        self.why.get_or_insert(why);
        io::Error::other(text)
    }

    /// Counts `bytes` about to be written, and says when to stop.
    fn take(&mut self, bytes: u64) -> io::Result<()> {
        if (self.want.stop)() {
            return Err(self.fail(Why::Stopped));
        }
        self.written = self.written.saturating_add(bytes);
        if self.written > self.limits.total {
            return Err(self.fail(Why::Damaged("the archive unpacks to too much".into())));
        }
        // The bytes actually unpacked count, not the size the archive claims:
        // it can claim little and fill the drive.
        if self.written - self.looked >= self.want.look_every {
            self.looked = self.written;
            self.room_for(0)?;
        }
        (self.want.progress)(self.written, self.declared);
        Ok(())
    }

    /// That the drive has `more` bytes and what is to stay free.
    fn room_for(&mut self, more: u64) -> io::Result<()> {
        let need = more.saturating_add(self.want.reserve);
        match (self.want.free)(&self.folder) {
            Some(free) if free < need => Err(self.fail(Why::NoRoom { need, free })),
            _ => Ok(()),
        }
    }
}

/// One file being written.
pub(super) struct Sink {
    file: fs::File,
    room: Rc<RefCell<Room>>,
}

impl Write for Sink {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.room.borrow_mut().take(buf.len() as u64)?;
        let written = self.file.write_all(buf);
        written.map_err(|e| self.room.borrow_mut().fail(Why::Disk(e.to_string())))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What the names of this run of the app begin with.
fn mine() -> String {
    format!("{HALF}{}-", std::process::id())
}

/// Deletes what an app that was closed in the middle left half unpacked.
fn clear_halves(folder: &Path) {
    let ours = mine();
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let numbers = name
            .strip_prefix(HALF)
            .and_then(|rest| rest.strip_suffix(".part"));
        let half = numbers.is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit() || b == b'-'));
        if half && !name.starts_with(&ours) {
            let path = entry.path();
            let _ = fs::remove_file(&path).or_else(|_| fs::remove_dir_all(&path));
        }
    }
}

/// Where an entry goes inside the folder, or None when it would leave it.
/// Every part is cleaned like any file name, so a name Windows cannot hold
/// (`a:b`, `CON`) is saved under a valid one instead of failing the archive.
pub(super) fn entry_path(name: &str) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in name.split(['/', '\\']) {
        match part.trim() {
            "" | "." => continue,
            ".." => return None,
            // (Cleaned, no name starts with a dot: none is taken for one of
            // the app's own half unpacked ones.)
            p => out.push(sanitize_segment(p, "_")),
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

/// Makes the folders of `relative` under `root` and says where they are. A
/// file or a link in the way is left as it is: the folder gets a number then,
/// and nothing is ever written through a link.
fn folders(root: &Path, relative: &Path) -> io::Result<PathBuf> {
    let mut at = root.to_path_buf();
    for name in relative.components() {
        let wanted = at.join(name);
        let mut n = 0;
        at = loop {
            let folder = numbered(&wanted, n);
            match fs::symlink_metadata(&folder) {
                Ok(there) if there.is_dir() => break folder,
                Ok(_) if n < 500 => n += 1,
                Ok(_) => return Err(io::Error::other("no free name for an unpacked folder")),
                Err(_) => {
                    fs::create_dir(&folder)?;
                    break folder;
                }
            }
        };
    }
    Ok(at)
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
            return patiently(|| fs::rename(part, &to));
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
    let size = |file: &fs::File| {
        file.metadata()
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len())
    };
    let (left, there) = (size(&a), size(&b));
    if left.is_none() || left != there {
        return Ok(false);
    }
    same_bytes(&mut a, &mut b, left.unwrap_or_default())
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

/// A date of an archive, when it can be one: not before files had dates,
/// not the empty one of a ZIP, not in days to come.
fn sensible(at: i64) -> bool {
    // (1980-01-02.)
    at > 315_619_200_000 && at < chrono::Utc::now().timestamp_millis() + 2 * 86_400_000
}

/// Tries again for a few seconds: on Windows a virus scanner or the search
/// index opens new files for a moment, and then they and their folder cannot
/// be moved or deleted.
fn patiently(mut step: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for pause in 1..20 {
        match step() {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                std::thread::sleep(Duration::from_millis(pause * 20));
            }
            done => return done,
        }
    }
    step()
}

/// Everything one archive brings, on its way into `folder`.
pub(super) struct Out {
    folder: PathBuf,
    /// Where it is put together first: inside the folder when that is there,
    /// beside it when not.
    staging: PathBuf,
    room: Rc<RefCell<Room>>,
    folders: Vec<PathBuf>,
    /// Each file, below the folder, with its date in the archive.
    files: Vec<(PathBuf, Option<i64>)>,
    entries: usize,
}

impl Out {
    pub(super) fn new(folder: &Path, want: &Want, limits: Limits) -> Result<Out, Why> {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let there = fs::metadata(folder).ok();
        if there.as_ref().is_some_and(|m| !m.is_dir()) {
            return Err(Why::Disk("a file has the name of the folder".into()));
        }
        let name = format!("{}{}.part", mine(), NEXT.fetch_add(1, Ordering::Relaxed));
        let beside = folder.parent().unwrap_or(Path::new(""));
        clear_halves(beside);
        let staging = if there.is_some() {
            clear_halves(folder);
            folder.join(&name)
        } else {
            folder.with_file_name(&name)
        };
        let out = Out {
            folder: folder.to_path_buf(),
            room: Rc::new(RefCell::new(Room {
                want: want.clone(),
                // (The staging folder is there while the drive is asked.)
                folder: staging.clone(),
                limits,
                written: 0,
                declared: 0,
                looked: 0,
                why: None,
            })),
            staging,
            folders: Vec::new(),
            files: Vec::new(),
            entries: 0,
        };
        fs::create_dir_all(&out.staging).map_err(disk)?;
        Ok(out)
    }

    /// Takes back all that was written, for another try.
    pub(super) fn reset(&mut self) -> Result<(), Why> {
        let emptied = patiently(|| fs::remove_dir_all(&self.staging));
        emptied
            .and_then(|()| patiently(|| fs::create_dir(&self.staging)))
            .map_err(disk)?;
        self.folders.clear();
        self.files.clear();
        self.entries = 0;
        let mut room = self.room.borrow_mut();
        (room.written, room.looked, room.why) = (0, 0, None);
        Ok(())
    }

    /// The most it may bring.
    pub(super) fn limits(&self) -> Limits {
        self.room.borrow().limits
    }

    /// An error when the user wants it stopped.
    pub(super) fn go_on(&self) -> io::Result<()> {
        let mut room = self.room.borrow_mut();
        if (room.want.stop)() {
            return Err(room.fail(Why::Stopped));
        }
        Ok(())
    }

    /// Why the writing was stopped, when it was not the archive.
    pub(super) fn why(&self) -> Option<Why> {
        self.room.borrow().why.clone()
    }

    /// What the archive says it has, before anything is written.
    pub(super) fn declare(&mut self, total: u64, entries: usize) -> Result<(), Why> {
        let mut room = self.room.borrow_mut();
        if entries > room.limits.entries {
            return Err(Why::Damaged("too many entries".into()));
        }
        if total > room.limits.total {
            return Err(Why::Damaged("the archive unpacks to too much".into()));
        }
        room.declared = total;
        let fits = room.room_for(total);
        fits.map_err(|_| room.why.clone().unwrap_or(Why::Stopped))
    }

    fn count(&mut self) -> io::Result<()> {
        self.entries += 1;
        let mut room = self.room.borrow_mut();
        if self.entries > room.limits.entries {
            return Err(room.fail(Why::Damaged("too many entries".into())));
        }
        drop(room);
        self.go_on()
    }

    fn fail(&self, error: io::Error) -> io::Error {
        self.room.borrow_mut().fail(Why::Disk(error.to_string()))
    }

    /// A folder of the archive.
    pub(super) fn folder(&mut self, name: &str) -> io::Result<()> {
        self.count()?;
        let staging = &self.staging;
        let Some(relative) = entry_path(name).filter(|r| inside(staging, r).is_some()) else {
            return Ok(());
        };
        folders(staging, &relative).map_err(|e| self.fail(e))?;
        self.folders.push(relative);
        Ok(())
    }

    /// A file of the archive, to write into; None for a name that would leave
    /// the folder.
    pub(super) fn file(&mut self, name: &str, date: Option<i64>) -> io::Result<Option<Sink>> {
        self.count()?;
        let staging = &self.staging;
        let Some(relative) = entry_path(name).filter(|r| inside(staging, r).is_some()) else {
            return Ok(None);
        };
        seam!("unpack", self.staging.display());
        let made = self.create(&relative);
        let (file, path) = made.map_err(|e| self.fail(e))?;
        let relative = path.strip_prefix(&self.staging).unwrap_or(&relative);
        self.files.push((relative.to_path_buf(), date));
        Ok(Some(Sink {
            file,
            room: Rc::clone(&self.room),
        }))
    }

    /// A file the archive holds only as a copy of, or a hard link to, one
    /// that came before it: written out as a file of its own, which counts
    /// like any other.
    pub(super) fn copy(&mut self, name: &str, date: Option<i64>, of: &str) -> io::Result<()> {
        let of = entry_path(of);
        let made = self.files.iter().find(|(at, _)| Some(at) == of.as_ref());
        let Some(from) = made.map(|(at, _)| self.staging.join(at)) else {
            let why = "a file it holds only as a copy of another cannot be made";
            return Err(self.room.borrow_mut().fail(Why::Damaged(why.into())));
        };
        match self.file(name, date) {
            Ok(Some(mut sink)) => {
                let copied = fs::File::open(from).and_then(|mut f| io::copy(&mut f, &mut sink));
                // (A reason the sink gave itself stays.)
                copied.map(|_| ()).map_err(|e| self.fail(e))
            }
            other => other.map(|_| ()),
        }
    }

    /// A new file under the first free name: two entries can have one name.
    fn create(&self, relative: &Path) -> io::Result<(fs::File, PathBuf)> {
        let parent = relative.parent().unwrap_or(Path::new(""));
        let folder = folders(&self.staging, parent)?;
        let wanted = folder.join(relative.file_name().unwrap_or_default());
        let free = (0..500).map(|n| numbered(&wanted, n));
        let free = free.into_iter().find(|p| fs::symlink_metadata(p).is_err());
        let path = free.ok_or_else(|| io::Error::other("no free name for an unpacked file"))?;
        let new = fs::File::options()
            .write(true)
            .create_new(true)
            .open(&path)?;
        Ok((new, path))
    }

    /// Moves everything into the folder, and gives the files their dates.
    pub(super) fn finish(mut self) -> Result<PathBuf, Why> {
        let date = self.room.borrow().want.date;
        for (relative, own) in &self.files {
            if let Some(at) = date.or(own.filter(|at| sensible(*at))) {
                let _ = set_date(&self.staging.join(relative), at);
            }
        }
        // As a whole where the folder is new: there is none, or a whole one.
        let mut made = false;
        if fs::symlink_metadata(&self.folder).is_err() {
            seam!("unpack-move", self.folder.display());
            match patiently(|| fs::rename(&self.staging, &self.folder)) {
                Ok(()) => return Ok(std::mem::take(&mut self.folder)),
                // (What was put together is gone.)
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(disk(e)),
                // Something in it is still held: the files go one by one.
                Err(_) => made = fs::create_dir(&self.folder).is_ok(),
            }
        }
        let merged = self.merge();
        merged.map_err(|e| {
            // (No half folder: it was made just now.)
            made.then(|| fs::remove_dir_all(&self.folder));
            disk(e)
        })?;
        Ok(std::mem::take(&mut self.folder))
    }

    fn merge(&self) -> io::Result<()> {
        for relative in &self.folders {
            folders(&self.folder, relative)?;
        }
        for (relative, _) in &self.files {
            let parent = relative.parent().unwrap_or(Path::new(""));
            let to = folders(&self.folder, parent)?;
            let name = relative.file_name().unwrap_or_default();
            place(&self.staging.join(relative), &to.join(name))?;
        }
        Ok(())
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        // (Gone already where it became the folder.)
        let _ = fs::remove_dir_all(&self.staging);
    }
}

fn disk(error: io::Error) -> Why {
    Why::Disk(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_placed_outside_the_folder() {
        let folder = Path::new("pack");
        let inner = Path::new("art").join("a.txt");
        assert_eq!(inside(folder, &inner), Some(folder.join(&inner)));
        // A path of its own would replace the folder's.
        assert_eq!(inside(folder, &std::env::temp_dir()), None);
    }

    #[test]
    fn a_name_that_would_leave_the_folder_is_left_out() {
        assert_eq!(
            entry_path("a//./b/c.txt"),
            Some(PathBuf::from("a").join("b").join("c.txt"))
        );
        assert_eq!(entry_path("../x"), None);
        assert_eq!(entry_path(r"a\..\..\x"), None);
        assert_eq!(entry_path("/"), None);
        // Absolute names and drives stay inside.
        let under = Path::new("C_").join("x");
        assert_eq!(entry_path(r"C:\x"), Some(under));
        assert_eq!(entry_path("/etc/x"), Some(Path::new("etc").join("x")));
        // (What the app unpacks into goes by names with a dot in front.)
        let taken = entry_path(".unpacking-1-0.part").unwrap();
        assert!(!taken.to_string_lossy().starts_with('.'), "{taken:?}");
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

    /// The app was closed while it unpacked: what is half there goes, but not
    /// what this one is unpacking, nor files of the user.
    #[test]
    fn what_was_left_half_unpacked_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let ours = format!("{}7.part", mine());
        for name in [
            ".unpacking-0-3.part",
            ".unpacking-7.part",
            &ours,
            ".unpacking-0-3.txt",
            ".unpacking-mine.part",
        ] {
            fs::write(dir.path().join(name), "x").unwrap();
        }
        let folder = dir.path().join(".unpacking-1-2.part");
        fs::create_dir_all(folder.join("in")).unwrap();
        clear_halves(dir.path());
        clear_halves(&dir.path().join("none"));
        let left = |name: &str| dir.path().join(name).exists();
        assert!(!left(".unpacking-0-3.part") && !left(".unpacking-7.part") && !folder.exists());
        assert!(left(&ours) && left(".unpacking-0-3.txt") && left(".unpacking-mine.part"));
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

    fn new(folder: &Path, limits: Limits, want: &Want) -> Out {
        Out::new(folder, want, limits).unwrap()
    }

    fn write(out: &mut Out, name: &str) {
        let mut sink = out.file(name, None).unwrap().unwrap();
        sink.write_all(b"words").unwrap();
    }

    /// The folder cannot be moved as a whole: the files go into it one by one.
    #[test]
    fn a_folder_that_cannot_be_moved_is_filled_file_by_file() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("a");
        let mut out = new(&folder, Limits::default(), &Want::default());
        write(&mut out, "one");
        let there = folder.clone();
        let step = move |_: &str| {
            fs::create_dir_all(&there).unwrap();
            fs::write(there.join("theirs"), "theirs").unwrap();
        };
        let _step = crate::seam::testing::at("unpack-move", folder.display(), step);
        assert_eq!(out.finish(), Ok(folder.clone()));
        assert_eq!(fs::read(folder.join("one")).unwrap(), b"words");
        assert_eq!(fs::read(folder.join("theirs")).unwrap(), b"theirs");
    }

    /// Windows: a file a scanner holds, which others may or may not move.
    #[cfg(windows)]
    fn held(path: &Path, share: u32, for_ms: Option<u64>) -> Option<fs::File> {
        use std::os::windows::fs::OpenOptionsExt;
        let file = fs::File::options().read(true).share_mode(share).open(path);
        let file = file.unwrap();
        let Some(ms) = for_ms else {
            return Some(file);
        };
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            drop(file);
        });
        None
    }

    #[cfg(windows)]
    #[test]
    fn a_file_held_for_a_moment_does_not_lose_the_unpacking() {
        let dir = tempfile::tempdir().unwrap();
        // Held for a while, held for good, and held so that it cannot move.
        for (name, share, for_ms, fine) in [
            ("a", 0, Some(300), true),
            ("b", 7, None, true),
            ("c", 1, None, false),
        ] {
            let folder = dir.path().join(name);
            let mut out = new(&folder, Limits::default(), &Want::default());
            write(&mut out, "one");
            let _held = held(&out.staging.join("one"), share, for_ms);
            assert_eq!(out.finish().is_ok(), fine, "{name}");
            // Never half a folder.
            assert_eq!(folder.join("one").exists(), fine, "{name}");
            assert_eq!(folder.exists(), fine, "{name}");
        }
        let mut out = new(&dir.path().join("d"), Limits::default(), &Want::default());
        write(&mut out, "one");
        // (The sink is gone, the scanner is not.)
        held(&out.staging.join("one"), 1, Some(300));
        assert_eq!(out.reset(), Ok(()));
    }

    #[test]
    fn a_copy_is_made_only_of_a_file_that_came_before() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("a");
        let mut out = new(&folder, Limits::default(), &Want::default());
        write(&mut out, "one");
        out.copy("two", None, "one").unwrap();
        out.copy("../three", None, "one").unwrap();
        assert!(out.copy("four", None, "none").is_err());
        assert!(matches!(out.why(), Some(Why::Damaged(_))));
        assert_eq!(fs::read(out.staging.join("two")).unwrap(), b"words");
    }

    #[test]
    fn writing_stops_at_the_limits_and_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let limits = Limits {
            total: 3,
            entries: 1,
            ..Default::default()
        };
        let mut out = new(&dir.path().join("a"), limits, &Want::default());
        let mut sink = out.file("one", None).unwrap().unwrap();
        assert!(sink.write_all(b"12345").is_err());
        assert!(out.file("two", None).is_err());
        // The first reason counts.
        let much = Why::Damaged("the archive unpacks to too much".into());
        assert_eq!(out.why(), Some(much));
        out.reset().unwrap();
        out.folder("..").unwrap();
        assert!(out.folder("d").is_err());
        assert_eq!(out.why(), Some(Why::Damaged("too many entries".into())));

        let asked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop = std::sync::Arc::clone(&asked);
        let want = Want {
            stop: std::sync::Arc::new(move || stop.load(Ordering::Relaxed)),
            ..Want::default()
        };
        let mut out = new(&dir.path().join("b"), Limits::default(), &want);
        let mut sink = out.file("one", None).unwrap().unwrap();
        sink.write_all(b"a").unwrap();
        asked.store(true, Ordering::Relaxed);
        assert!(sink.write_all(b"b").is_err());
        assert_eq!(out.why(), Some(Why::Stopped));
    }

    #[test]
    fn what_the_drive_refuses_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let taken = dir.path().join("file");
        fs::write(&taken, "x").unwrap();
        let under = Out::new(&taken.join("a"), &Want::default(), Limits::default());
        assert!(matches!(under.err(), Some(Why::Disk(_))));

        // A file that cannot be written to.
        let mut out = new(&dir.path().join("a"), Limits::default(), &Want::default());
        let mut sink = out.file("one", None).unwrap().unwrap();
        sink.file = fs::File::open(&taken).unwrap();
        assert!(sink.write_all(b"b").is_err());
        assert!(matches!(out.why(), Some(Why::Disk(_))));

        // What is put together is taken away under it.
        let mut out = new(&dir.path().join("b"), Limits::default(), &Want::default());
        fs::remove_dir_all(&out.staging).unwrap();
        assert!(out.folder("d").is_err());
        assert!(out.file("one", None).is_err());
        assert!(matches!(out.finish(), Err(Why::Disk(_))));
    }

    #[test]
    fn no_free_name_ends_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("a");
        fs::create_dir(&folder).unwrap();
        for n in 0..=500 {
            fs::write(numbered(&folder.join("d"), n), "").unwrap();
        }
        assert!(folders(&folder, Path::new("d")).is_err());
        // A folder of the archive, and a file in one, that have no place.
        for (entry, is_folder) in [("d", true), ("d/x", false)] {
            let mut out = new(&folder, Limits::default(), &Want::default());
            if is_folder {
                out.folder(entry).unwrap();
            } else {
                out.file(entry, None).unwrap().unwrap();
            }
            assert!(matches!(out.finish(), Err(Why::Disk(_))), "{entry}");
        }
        // A file that went away before it was put in place.
        let mut out = new(&folder, Limits::default(), &Want::default());
        out.file("gone", None).unwrap().unwrap();
        fs::remove_file(out.staging.join("gone")).unwrap();
        assert!(matches!(out.finish(), Err(Why::Disk(_))));
        // More entries of one name than there are numbers.
        let mut out = new(&dir.path().join("b"), Limits::default(), &Want::default());
        for _ in 0..500 {
            out.file("same", None).unwrap().unwrap();
        }
        assert!(out.file("same", None).is_err());
    }
}
