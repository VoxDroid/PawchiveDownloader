//! Reading 7z archives, whole or split.

use std::fs;
use std::io;
use std::time::SystemTime;

use sevenz_rust2::{Archive, ArchiveEntry, ArchiveReader, Coder, Error, Password};

use super::joined::{Joined, Source};
use super::out::Out;
use super::sets::Set;
use super::{Split, Why, MEMORY};

pub(super) type Seven = ArchiveReader<Box<dyn Source>>;

/// Reads its list of files, with `password` where the names are locked too.
pub(super) fn open(set: &Set, password: Option<&str>) -> Result<Seven, Error> {
    let source: Box<dyn Source> = match set.split {
        Split::Numbered => Box::new(Joined::of(&set.parts)?),
        _ => Box::new(fs::File::open(&set.parts[0])?),
    };
    let password = password.map_or_else(Password::empty, Password::from);
    let mut reader = ArchiveReader::new_with_memory_limit(source, password, MEMORY / 1024)?;
    reader.set_thread_count(1);
    Ok(reader)
}

/// Whether what is in it is locked.
pub(super) fn locked(archive: &Archive) -> bool {
    (0..archive.files.len()).any(|i| archive.is_file_encrypted(i))
}

/// Why the archive could not be read, in the words the app has.
pub(super) fn why(error: Error) -> Why {
    match error {
        Error::PasswordRequired | Error::MaybeBadPassword(_) => Why::Locked,
        Error::MaxMemLimited { .. } => Why::Damaged("needs too much memory".into()),
        other => Why::Damaged(other.to_string()),
    }
}

/// Why it could not be read, where it may be locked: what no password could
/// cause is said as it is, everything else may be the password's fault.
pub(super) fn behind_password(error: Error, locked: bool) -> Why {
    match error {
        Error::UnsupportedCompressionMethod(_)
        | Error::UnsupportedVersion { .. }
        | Error::Unsupported(_)
        | Error::MaxMemLimited { .. } => why(error),
        _ if locked => Why::Locked,
        _ => why(error),
    }
}

/// The most memory the dictionaries of one block take together. The reader
/// holds each one to the limit, not their sum.
fn dictionaries(archive: &Archive) -> u64 {
    let size = |coder: &Coder| {
        let properties = coder.properties();
        let long = |at: usize| {
            let bytes = properties.get(at..at + 4);
            bytes.map(|b| b.iter().rev().fold(0, |n, b| n << 8 | u64::from(*b)))
        };
        match coder.encoder_method_id() {
            // LZMA and PPMd write it out, LZMA2 as a power of two.
            [3, 1, 1] | [3, 4, 1] => long(1),
            [0x21] => properties.first().map(|p| {
                let p = u32::from(*p).min(39);
                u64::from(2 | (p & 1)) << (p / 2 + 11)
            }),
            _ => None,
        }
        .unwrap_or(0)
    };
    let blocks = archive.blocks.iter();
    let each = blocks.map(|b| b.coders.iter().map(size).sum::<u64>());
    each.max().unwrap_or(0)
}

/// A link of the computer it was made on (`ln -s`), which holds no file.
fn is_link(entry: &ArchiveEntry) -> bool {
    let unix = entry.windows_attributes;
    entry.has_windows_attributes && unix & 0x8000 != 0 && (unix >> 16) & 0o170_000 == 0o120_000
}

fn changed(entry: &ArchiveEntry) -> Option<i64> {
    let at = SystemTime::from(entry.last_modified_date);
    let since = at.duration_since(SystemTime::UNIX_EPOCH).ok();
    let at = since.and_then(|since| i64::try_from(since.as_millis()).ok());
    at.filter(|_| entry.has_last_modified_date)
}

pub(super) fn unpack(set: &Set, password: Option<&str>, out: &mut Out) -> Result<(), Why> {
    let mut reader = open(set, password).map_err(|e| behind_password(e, password.is_some()))?;
    let archive = reader.archive();
    let encrypted = locked(archive);
    if encrypted && password.is_none() {
        return Err(Why::Locked);
    }
    if dictionaries(archive) > out.limits().memory as u64 {
        return Err(Why::Damaged("needs too much memory".into()));
    }
    let sizes = archive.files.iter().map(|f| f.size);
    out.declare(sizes.fold(0, u64::saturating_add), archive.files.len())?;
    let read = reader.for_each_entries(|entry, content| {
        // (Also before what is only passed over.)
        out.go_on()?;
        // (A link is never made, and an anti item only says to delete.)
        let wanted = (!entry.is_anti_item && !is_link(entry)).then_some(entry);
        let made = wanted.map_or(Ok(()), |entry| {
            if entry.is_directory {
                return out.folder(&entry.name);
            }
            out.file(&entry.name, changed(entry)).and_then(|sink| {
                sink.map_or(Ok(()), |mut sink| io::copy(content, &mut sink).map(|_| ()))
            })
        });
        made.map_err(Error::from).map(|()| true)
    });
    read.map_err(|e| out.why().unwrap_or_else(|| behind_password(e, encrypted)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_known_and_dates_only_when_given() {
        let mut entry = ArchiveEntry {
            has_windows_attributes: true,
            windows_attributes: 0o120_000 << 16 | 0x8000,
            ..Default::default()
        };
        assert!(is_link(&entry));
        entry.windows_attributes = 0o100_000 << 16 | 0x8000;
        assert!(!is_link(&entry));
        assert_eq!(changed(&entry), None);
    }
}
