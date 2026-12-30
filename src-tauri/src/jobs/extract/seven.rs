//! Reading 7z archives, whole or split.

use std::fs;
use std::io;
use std::time::SystemTime;

use sevenz_rust2::{Archive, ArchiveEntry, ArchiveReader, Error, Password};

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
    // With a password, whatever does not open may be the password's fault.
    let wrong = |e: Error| match password {
        Some(_) => Why::Locked,
        None => why(e),
    };
    let mut reader = open(set, password).map_err(wrong)?;
    let archive = reader.archive();
    let encrypted = locked(archive);
    if encrypted && password.is_none() {
        return Err(Why::Locked);
    }
    let sizes = archive.files.iter().map(|f| f.size);
    out.declare(sizes.fold(0, u64::saturating_add), archive.files.len())?;
    let read = reader.for_each_entries(|entry, content| {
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
    read.map_err(|e| {
        out.why().unwrap_or_else(|| match encrypted {
            true => Why::Locked,
            false => why(e),
        })
    })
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
