//! Reading RAR archives, of one part or many. The library only gives what is
//! in them: where it goes and every byte written is the app's doing.

use std::cell::RefCell;
use std::io::{self, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use rars::{Archive, ArchiveReadOptions, ArchiveReader, Error, ErrorKind, ExtractedLink};

use super::out::Out;
use super::sets::{part_of, Set};
use super::{entry_name, Why, MAX_TOTAL, MEMORY};

fn options(password: Option<&str>) -> ArchiveReadOptions<'_> {
    ArchiveReadOptions::with_optional_password(password.map(str::as_bytes))
        .with_threads(1)
        .with_max_header_count(1_000_000)
        .with_max_header_bytes(64 * 1024 * 1024)
        .with_max_rar50_dictionary_bytes(MEMORY as u64)
        .with_max_reader_workspace_bytes(MEMORY as u64 * 3 / 2)
        .with_max_total_output_bytes(MAX_TOTAL)
}

/// Reads the lists of files of all parts, with `password` where the names
/// are locked too.
pub(super) fn open(set: &Set, password: Option<&str>) -> Result<Vec<Archive>, Error> {
    let parts = set.parts.iter();
    parts
        .map(|part| ArchiveReader::read_path_with_options(part, options(password)))
        .collect()
}

/// Whether the part says that another follows. (With locked names only
/// unpacking can tell.)
pub(super) fn goes_on(part: &Path) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        let archive = ArchiveReader::read_path_with_options(part, options(None));
        archive.is_ok_and(|a| a.has_next_volume() == Some(true))
    }))
    .unwrap_or(false)
}

/// The files of the whole set, each once.
fn members(archives: &[Archive]) -> Result<Vec<rars::ArchiveMember>, Error> {
    if archives.len() > 1 {
        rars::volume_members(archives)
    } else {
        Ok(archives.iter().flat_map(Archive::members).collect())
    }
}

/// Whether anything in it is locked.
pub(super) fn locked(archives: &[Archive]) -> bool {
    let inside = |a: &Archive| a.members().any(|m| m.meta.is_encrypted);
    let names = archives.iter().any(Archive::has_encrypted_headers);
    names || archives.iter().any(inside)
}

/// Why the archive could not be read, in the words the app has.
pub(super) fn why(set: &Set, error: &Error) -> Why {
    if matches!(error.root_cause(), Error::MissingVolume) {
        return next_missing(set);
    }
    match error.kind() {
        ErrorKind::PasswordRequired | ErrorKind::BadPassword => Why::Locked,
        _ => Why::Damaged(error.to_string()),
    }
}

/// The part after the last one there is, as missing.
fn next_missing(set: &Set) -> Why {
    let last = set.parts.last().and_then(|p| p.file_name());
    let last = last.and_then(|n| part_of(&n.to_string_lossy()));
    Why::Missing(last.map(|p| p.after()).unwrap_or_default())
}

pub(super) fn unpack(set: &Set, password: Option<&str>, out: &mut Out) -> Result<(), Why> {
    let said = |e: Error| why(set, &e);
    let archives = open(set, password).map_err(said)?;
    if password.is_none() && locked(&archives) {
        return Err(Why::Locked);
    }
    // With locked names nothing told before that more follows; and where a
    // file ends with its part, reading would not notice.
    if archives.last().and_then(Archive::has_next_volume) == Some(true) {
        return Err(next_missing(set));
    }
    members(&archives).map_err(said).and_then(|files| {
        let sizes = files.iter().map(|f| f.meta.unpacked_size);
        out.declare(sizes.fold(0, u64::saturating_add), files.len())
    })?;
    let at = |meta: &rars::ExtractedEntryMeta| {
        let at = meta.modified.map(|t| t.unix_seconds().saturating_mul(1000));
        (entry_name(meta.name_bytes(), None), at)
    };
    let shared = RefCell::new(out);
    let write = |meta: &rars::ExtractedEntryMeta| -> rars::Result<Box<dyn Write>> {
        let (name, at) = at(meta);
        let mut out = shared.borrow_mut();
        let made = if meta.is_directory {
            out.folder(&name).map(|()| None)
        } else {
            out.file(&name, at)
        };
        Ok(match made? {
            Some(sink) => Box::new(sink),
            None => Box::new(io::sink()),
        })
    };
    // A symbolic link is never made. A copy or a hard link holds no data of
    // its own: it is made from the file it repeats.
    let link = |meta: &rars::ExtractedEntryMeta, link: ExtractedLink<'_>| -> rars::Result<()> {
        if link.is_symlink() {
            return Ok(());
        }
        let (name, at) = at(meta);
        let of = entry_name(link.target(), None);
        shared
            .borrow_mut()
            .copy(&name, at, &of)
            .map_err(Error::from)
    };
    let options = options(password);
    let read = match archives.as_slice() {
        [one] if !one.is_volume() => one.extract_with_links(options, write, link),
        all => rars::extract_volumes_with_links(all, options, write, link),
    };
    let out = shared.into_inner();
    read.map_err(|e| out.why().unwrap_or_else(|| why(set, &e)))
}
