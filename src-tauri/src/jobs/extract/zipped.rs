//! Reading ZIP archives, whole or split.

use std::fs;
use std::io::{self, Read, Seek, SeekFrom, Write};

use chrono::TimeZone;
use zip::result::{ZipError, ZipResult};

use super::joined::{Joined, Source};
use super::out::Out;
use super::sets::{zip_end, Set, ZIP_END};
use super::{entry_name, Split, Why};

pub(super) type Zip = zip::ZipArchive<Box<dyn Source>>;

pub(super) fn open(set: &Set) -> ZipResult<Zip> {
    let source: Box<dyn Source> = match set.split {
        Split::Spanned if set.parts.len() > 1 => Box::new(spanned(set)?),
        Split::Numbered => Box::new(Joined::of(&set.parts)?),
        _ => Box::new(fs::File::open(&set.parts[0])?),
    };
    zip::ZipArchive::new(source)
}

fn broken() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "not a split ZIP archive")
}

fn le(bytes: &[u8], at: usize, len: usize) -> u64 {
    let part = at.checked_add(len).and_then(|end| bytes.get(at..end));
    let mut all = [0; 8];
    if let Some(part) = part {
        all[..len].copy_from_slice(part);
    }
    u64::from_le_bytes(all)
}

/// Up to `len` bytes from `at`: what is not there is left out.
fn bytes_at(all: &mut Joined, at: u64, len: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    let from = all.seek(SeekFrom::Start(at));
    let _ = from.and_then(|_| all.take(len).read_to_end(&mut bytes));
    bytes
}

/// `.z01`, `.z02`... and `.zip` as one archive. Its list of files says where
/// each is by disk and place on it; the list is written anew, by place in the
/// parts joined.
fn spanned(set: &Set) -> io::Result<Joined> {
    let mut all = Joined::of(&set.parts)?;
    let mut starts = Vec::new();
    let mut total = 0u64;
    for part in &set.parts {
        starts.push(total);
        total += fs::metadata(part).map_or(0, |m| m.len());
    }
    let start_of = |disk: u64| -> io::Result<u64> {
        // (A number of four bytes at most.)
        starts.get(disk as usize).copied().ok_or_else(broken)
    };
    let tail_from = total.saturating_sub(ZIP_END + 20);
    let tail = bytes_at(&mut all, tail_from, ZIP_END + 20);
    let end = zip_end(&tail).ok_or_else(broken)?;
    // Where the list is: its disk, its place there, its size.
    let mut disk = le(&tail, end + 6, 2);
    let mut size = le(&tail, end + 12, 4);
    let mut offset = le(&tail, end + 16, 4);
    let locator = end
        .checked_sub(20)
        .filter(|at| tail[*at..].starts_with(b"PK\x06\x07"));
    if let Some(locator) = locator {
        let at = start_of(le(&tail, locator + 4, 4))?;
        let at = at.saturating_add(le(&tail, locator + 8, 8));
        // (One that is cut short reads as zeros: an empty list.)
        let record = bytes_at(&mut all, at, 56);
        disk = le(&record, 20, 4);
        size = le(&record, 40, 8);
        offset = le(&record, 48, 8);
    }
    let list_at = start_of(disk)?.checked_add(offset).ok_or_else(broken)?;
    // (Far more than the most entries with long names.)
    if size > 256 * 1024 * 1024 || list_at.saturating_add(size) > total {
        return Err(broken());
    }
    let list = bytes_at(&mut all, list_at, size);
    let (list, count) = relisted(&list, &start_of)?;

    all.cut(list_at);
    let listed = list.len() as u64;
    let mut close = list;
    // The closing records of a large ZIP, which hold any size and place.
    close.extend_from_slice(b"PK\x06\x06");
    close.extend_from_slice(&44u64.to_le_bytes());
    close.extend_from_slice(&[45, 0, 45, 0]);
    close.extend_from_slice(&[0; 8]);
    close.extend_from_slice(&count.to_le_bytes());
    close.extend_from_slice(&count.to_le_bytes());
    close.extend_from_slice(&listed.to_le_bytes());
    close.extend_from_slice(&list_at.to_le_bytes());
    close.extend_from_slice(b"PK\x06\x07\0\0\0\0");
    close.extend_from_slice(&(list_at + listed).to_le_bytes());
    close.extend_from_slice(&1u32.to_le_bytes());
    close.extend_from_slice(
        b"PK\x05\x06\0\0\0\0\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\0\0",
    );
    all.add_bytes(close);
    Ok(all)
}

/// The list of files with each place counted from the start of the first
/// part, and how many it lists.
fn relisted(list: &[u8], start_of: &dyn Fn(u64) -> io::Result<u64>) -> io::Result<(Vec<u8>, u64)> {
    let (mut out, mut count, mut at) = (Vec::new(), 0u64, 0);
    while list.get(at..at + 4) == Some(b"PK\x01\x02") {
        let head = list.get(at..at + 46).ok_or_else(broken)?;
        let [name, extra, comment] = [28, 30, 32].map(|field| le(head, field, 2) as usize);
        let next_record = at + 46 + name + extra + comment;
        let rest = list.get(at + 46..next_record).ok_or_else(broken)?;
        let (name_bytes, rest) = rest.split_at(name);
        let (extra_bytes, comment_bytes) = rest.split_at(extra);
        // The large values of this record are in an extra field, in order,
        // each only when its own place in the head says so.
        let (mut kept, mut large, mut i) = (Vec::new(), &[][..], 0);
        while i + 4 <= extra_bytes.len() {
            let len = le(extra_bytes, i + 2, 2) as usize;
            let field = extra_bytes.get(i..i + 4 + len).ok_or_else(broken)?;
            match le(field, 0, 2) {
                1 => large = &field[4..],
                _ => kept.extend_from_slice(field),
            }
            i += 4 + len;
        }
        let mut from = 0;
        let mut next = |full: bool, len: usize, small: u64| -> u64 {
            if !full {
                return small;
            }
            let value = le(large, from, len);
            from += len;
            value
        };
        let sizes = [24, 20].map(|field| le(head, field, 4));
        let unpacked = next(sizes[0] == 0xffff_ffff, 8, sizes[0]);
        let packed = next(sizes[1] == 0xffff_ffff, 8, sizes[1]);
        let place = le(head, 42, 4);
        let place = next(place == 0xffff_ffff, 8, place);
        let disk = le(head, 34, 2);
        let disk = next(disk == 0xffff, 4, disk);
        let place = start_of(disk)?.saturating_add(place);
        let mut values = Vec::new();
        for (full, value) in [(sizes[0], unpacked), (sizes[1], packed)] {
            if full == 0xffff_ffff {
                values.extend_from_slice(&value.to_le_bytes());
            }
        }
        values.extend_from_slice(&place.to_le_bytes());
        let extra = kept.len() + 4 + values.len();
        // (Too long a one, and the list cannot be read.)
        let extra = u16::try_from(extra).unwrap_or(u16::MAX);
        let mut head = head.to_vec();
        head[30..32].copy_from_slice(&extra.to_le_bytes());
        head[34..36].copy_from_slice(&[0, 0]);
        head[42..46].copy_from_slice(&[0xff; 4]);
        out.extend_from_slice(&head);
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(&kept);
        out.extend_from_slice(&[1, 0]);
        out.extend_from_slice(&(values.len() as u16).to_le_bytes());
        out.extend_from_slice(&values);
        out.extend_from_slice(comment_bytes);
        count += 1;
        at = next_record;
    }
    Ok((out, count))
}

fn entry<'a>(
    zip: &'a mut Zip,
    i: usize,
    password: Option<&str>,
) -> ZipResult<zip::read::ZipFile<'a, Box<dyn Source>>> {
    match password {
        Some(p) => zip.by_index_decrypt(i, p.as_bytes()),
        None => zip.by_index(i),
    }
}

/// Whether anything in it is locked, and the smallest such file, which tells
/// whether a password fits. (An empty one seems to open with any.)
pub(super) fn locked(zip: &mut Zip) -> Option<usize> {
    (0..zip.len())
        .filter_map(|i| {
            let entry = zip.by_index_raw(i).ok().filter(|f| f.encrypted())?;
            Some((entry.size() == 0, entry.size(), i))
        })
        .min()
        .map(|(_, _, i)| i)
}

/// Where the file that tries a password goes: nowhere. Stop and Pause work
/// while it is read, and it is read no longer than the archive says it is.
struct Probe<'a> {
    out: &'a Out,
    left: u64,
}

impl Write for Probe<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.out.go_on()?;
        let left = self.left.checked_sub(buf.len() as u64);
        self.left = left.ok_or_else(|| io::Error::other("longer than the archive says"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Why the archive could not be read, in the words the app has.
pub(super) fn why(error: ZipError) -> Why {
    match error {
        ZipError::InvalidPassword => Why::Locked,
        ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) => Why::Locked,
        other => Why::Damaged(other.to_string()),
    }
}

/// When a file was last changed, as the archive says it: in local time.
fn changed(entry: &zip::read::ZipFile<'_, Box<dyn Source>>) -> Option<i64> {
    entry.last_modified().and_then(|at| {
        let [month, day, hour, minute, second] =
            [at.month(), at.day(), at.hour(), at.minute(), at.second()].map(u32::from);
        let day = (at.year().into(), month, day);
        let local = chrono::Local.with_ymd_and_hms(day.0, day.1, day.2, hour, minute, second);
        local.earliest().map(|at| at.timestamp_millis())
    })
}

pub(super) fn unpack(set: &Set, password: Option<&str>, out: &mut Out) -> Result<(), Why> {
    let mut zip = open(set).map_err(why)?;
    if let Some(i) = locked(&mut zip) {
        let password = password.ok_or(Why::Locked)?;
        let read = entry(&mut zip, i, Some(password)).and_then(|mut f| {
            let left = f.size().min(out.limits().total);
            io::copy(&mut f, &mut Probe { out, left }).map_err(ZipError::Io)
        });
        read.map_err(|_| out.why().unwrap_or(Why::Locked))?;
    }
    let mut total = 0u64;
    for i in 0..zip.len() {
        total = total.saturating_add(zip.by_index_raw(i).map_err(why)?.size());
    }
    out.declare(total, zip.len())?;
    for i in 0..zip.len() {
        let mut entry = entry(&mut zip, i, password).map_err(why)?;
        // (A link is nothing to make from a stranger's archive.)
        if entry.is_symlink() {
            continue;
        }
        let name = entry_name(entry.name_raw(), entry.name().ok().as_deref());
        // (By the name as it is meant: the last byte of 表 in Shift-JIS is a \.)
        let made = if name.ends_with(['/', '\\']) {
            out.folder(&name)
        } else {
            let at = changed(&entry);
            out.file(&name, at).and_then(|sink| {
                sink.map_or(Ok(()), |mut sink| {
                    io::copy(&mut entry, &mut sink).map(|_| ())
                })
            })
        };
        made.map_err(|e| out.why().unwrap_or_else(|| Why::Damaged(e.to_string())))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_is_tried_no_further_than_the_archive_says() {
        let dir = tempfile::tempdir().unwrap();
        let want = crate::jobs::extract::Want::default();
        let out = Out::new(&dir.path().join("a"), &want, Default::default());
        let out = out.unwrap();
        let mut probe = Probe { out: &out, left: 3 };
        assert!(probe.write_all(b"123").is_ok() && probe.flush().is_ok());
        assert!(probe.write_all(b"4").is_err());
    }
}
