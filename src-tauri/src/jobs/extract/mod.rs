//! Unpacking downloaded archives (ZIP, 7z and RAR, whole or split into
//! parts) next to themselves. Nothing lands outside the folder or over a file,
//! and one that fails or is stopped leaves nothing behind.

use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;

mod joined;
mod out;
mod rar;
mod sets;
mod seven;
mod zipped;

pub use sets::{neighbors, part_of, set_among, set_in, set_of, Part, Set};

/// Stops archives that unpack to absurd sizes (zip bombs).
const MAX_TOTAL: u64 = 64 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 200_000;
/// The most memory an archive may ask for to be read (its dictionary): a phone
/// has less to give.
const MEMORY: usize = if cfg!(target_os = "android") {
    384 << 20
} else {
    1 << 30
};
/// Each is tried on the whole archive.
const MAX_PASSWORDS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Zip,
    SevenZ,
    Rar,
}

/// How an archive is split into parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Split {
    /// One `.7z`.
    Single,
    /// `.zip`, or `.z01`, `.z02`... and `.zip`.
    Spanned,
    /// `.zip.001`, `.7z.001`.
    Numbered,
    /// `.part1.rar`.
    RarPart,
    /// `.rar`, or `.rar`, `.r00`, `.r01`...
    RarOld,
}

/// Why an archive was not unpacked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Why {
    /// Locked, and none of the passwords tried opens it.
    Locked,
    /// A part is not there; this is its name.
    Missing(String),
    /// The drive has not enough room.
    NoRoom { need: u64, free: u64 },
    /// The user stopped it.
    Stopped,
    /// The archive is damaged, or is not one the app can read.
    Damaged(String),
    /// Writing failed.
    Disk(String),
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Why::Locked => f.write_str("it needs a password that was not given"),
            Why::Missing(name) => write!(f, "the part {name} is missing"),
            Why::NoRoom { need, free } => write!(
                f,
                "not enough room on the drive: {} MB needed, {} MB free",
                need / (1 << 20),
                free / (1 << 20)
            ),
            Why::Stopped => f.write_str("stopped"),
            Why::Damaged(what) | Why::Disk(what) => f.write_str(what),
        }
    }
}

/// How an archive is to be unpacked.
#[derive(Clone)]
pub struct Want {
    /// Tried in this order when it is locked.
    pub passwords: Vec<String>,
    /// The day the files get (epoch ms); without one, that of the archive.
    pub date: Option<i64>,
    /// The room to leave free on the drive.
    pub reserve: u64,
    pub free: fn(&Path) -> Option<u64>,
    /// The free space is looked at again after so much was written.
    pub look_every: u64,
    pub stop: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Bytes written so far, and all there are (0 where that is not known).
    pub progress: Arc<dyn Fn(u64, u64) + Send + Sync>,
}

impl Default for Want {
    fn default() -> Self {
        Want {
            passwords: Vec::new(),
            date: None,
            reserve: 0,
            free: crate::power::free_space,
            look_every: 16 << 20,
            stop: Arc::new(|| false),
            progress: Arc::new(|_, _| {}),
        }
    }
}

impl Set {
    /// The folder it is unpacked into.
    pub fn folder(&self) -> PathBuf {
        folder_for(&self.parts[0])
    }

    /// The name of its first part.
    pub fn name(&self) -> String {
        let name = self.parts[0].file_name();
        name.map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

fn name_part(file: &Path) -> Option<Part> {
    part_of(&file.file_name()?.to_string_lossy())
}

/// The folder an archive unpacks into: its name without the endings.
pub fn folder_for(archive: &Path) -> PathBuf {
    let stem = match name_part(archive) {
        Some(part) => Some(part.folder_name().to_string()),
        None => archive
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned()),
    };
    // (`...zip` would be the folder above.)
    let stem = stem.filter(|s| !s.trim_matches('.').is_empty());
    archive.with_file_name(stem.unwrap_or_else(|| "archive".into()))
}

/// Whether a saved file is still there. An archive that was unpacked and
/// deleted is, as long as its folder is.
pub fn is_there(file: &Path) -> bool {
    file.exists() || is_unpacked(file)
}

/// Whether only the folder of an archive is left.
pub fn is_unpacked(file: &Path) -> bool {
    name_part(file).is_some() && !file.exists() && folder_for(file).is_dir()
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

/// What can be told of an archive without unpacking it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    /// Something in it needs a password.
    pub locked: bool,
    pub damaged: bool,
}

/// A look at an archive whose parts are all there.
pub fn look(set: &Set) -> Info {
    let read = catch_unwind(AssertUnwindSafe(|| {
        seam!("unpack-read", set.parts[0].display());
        match set.kind {
            Kind::Zip => zipped::open(set)
                .map(|mut zip| zipped::locked(&mut zip).is_some())
                .map_err(zipped::why),
            Kind::SevenZ => seven::open(set, None)
                .map(|seven| seven::locked(seven.archive()))
                .map_err(seven::why),
            Kind::Rar => rar::open(set, None)
                .map(|parts| rar::locked(&parts))
                .map_err(|e| rar::why(set, &e)),
        }
    }));
    match read.unwrap_or_else(|_| Err(Why::Damaged(String::new()))) {
        Ok(locked) => Info {
            locked,
            damaged: false,
        },
        Err(why) => Info {
            locked: why == Why::Locked,
            damaged: matches!(why, Why::Damaged(_)),
        },
    }
}

/// Unpacks an archive into its folder, and says which that is. Blocking: run
/// it off the async threads.
pub fn unpack(set: &Set, want: &Want) -> Result<PathBuf, Why> {
    unpack_within(set, want, out::Limits::default())
}

/// `unpack` with the limits given.
fn unpack_within(set: &Set, want: &Want, limits: out::Limits) -> Result<PathBuf, Why> {
    if let Some(name) = &set.missing {
        return Err(Why::Missing(name.clone()));
    }
    let mut out = out::Out::new(&set.folder(), want, limits)?;
    let read = |password: Option<&str>, out: &mut out::Out| {
        // Archives come from strangers: a fault in a reader stays one archive's.
        catch_unwind(AssertUnwindSafe(|| {
            seam!("unpack-read", set.parts[0].display());
            match set.kind {
                Kind::Zip => zipped::unpack(set, password, out),
                Kind::SevenZ => seven::unpack(set, password, out),
                Kind::Rar => rar::unpack(set, password, out),
            }
        }))
        .unwrap_or_else(|_| Err(Why::Damaged("the archive cannot be read".into())))
    };
    let mut done = read(None, &mut out);
    for password in want.passwords.iter().take(MAX_PASSWORDS) {
        // (An empty one seems to open some files that it does not.)
        if done != Err(Why::Locked) {
            break;
        }
        if !password.is_empty() && !(want.stop)() {
            out.reset()?;
            done = read(Some(password), &mut out);
        }
    }
    if (want.stop)() && done.is_err() {
        return Err(Why::Stopped);
    }
    done?;
    out.finish()
}

#[cfg(test)]
mod tests;
