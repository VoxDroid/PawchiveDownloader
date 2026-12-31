//! Which files make up one archive: the usual ways it is split into parts.

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use super::{Kind, Split};

/// What the name of a file says about the archive it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub kind: Kind,
    pub split: Split,
    /// The name without what marks the part.
    pub stem: String,
    /// Its place, from 0. The `.zip` that ends `.z01`, `.z02`... comes last.
    pub number: u32,
    /// How many digits its number is written with.
    width: usize,
}

/// The place of the `.zip` of a set, after all its `.z01`, `.z02`...
const LAST: u32 = u32::MAX;

fn number(text: &str) -> Option<u32> {
    let digits = !text.is_empty() && text.len() <= 5 && text.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| text.parse().ok()).flatten()
}

/// Reads an archive name; None for any other file.
pub fn part_of(name: &str) -> Option<Part> {
    // (Only the case changes: the places in both stay the same.)
    let lower = name.to_ascii_lowercase();
    let (head, ext) = lower.rsplit_once('.')?;
    let part = |kind, split, stem: usize, number, width| {
        Some(Part {
            kind,
            split,
            stem: name[..stem].to_string(),
            number,
            width,
        })
    };
    match ext {
        "zip" => part(Kind::Zip, Split::Spanned, head.len(), LAST, 0),
        "7z" => part(Kind::SevenZ, Split::Single, head.len(), 0, 0),
        "rar" => {
            let numbered = head.rsplit_once(".part").and_then(|(base, digits)| {
                let n = number(digits)?.checked_sub(1)?;
                Some((base.len(), n, digits.len()))
            });
            match numbered {
                Some((stem, n, width)) => part(Kind::Rar, Split::RarPart, stem, n, width),
                None => part(Kind::Rar, Split::RarOld, head.len(), 0, 0),
            }
        }
        _ => {
            let letter = ext.get(..1)?;
            let rest = &ext[1..];
            match (letter, number(rest)) {
                ("z", Some(n)) if rest.len() >= 2 && n > 0 => {
                    part(Kind::Zip, Split::Spanned, head.len(), n - 1, rest.len())
                }
                ("r", Some(n)) if rest.len() == 2 => {
                    part(Kind::Rar, Split::RarOld, head.len(), n + 1, 0)
                }
                ("s", Some(n)) if rest.len() == 2 => {
                    part(Kind::Rar, Split::RarOld, head.len(), n + 101, 0)
                }
                _ => {
                    let n = number(ext).filter(|n| ext.len() >= 3 && *n > 0)?;
                    let (stem, inner) = head.rsplit_once('.')?;
                    let kind = match inner {
                        "zip" => Kind::Zip,
                        "7z" => Kind::SevenZ,
                        _ => return None,
                    };
                    part(kind, Split::Numbered, stem.len(), n - 1, ext.len())
                }
            }
        }
    }
}

/// The name without the number the app puts before file names (`01_`).
fn unnumbered(stem: &str) -> &str {
    match stem.split_once('_') {
        Some((n, rest)) if n.len() <= 3 && number(n).is_some() && !rest.is_empty() => rest,
        _ => stem,
    }
}

impl Part {
    /// The name of the folder it is unpacked into. The parts of one archive
    /// can carry numbers of their own (`01_x.part1.rar`, `02_x.part2.rar`).
    pub(super) fn folder_name(&self) -> &str {
        match (self.split, self.number) {
            (Split::Single, _) | (Split::Spanned, LAST) | (Split::RarOld, 0) => &self.stem,
            _ => unnumbered(&self.stem),
        }
    }

    /// The name of the part that follows this one.
    pub(super) fn after(&self) -> String {
        self.name_of(self.number.saturating_add(1))
    }

    /// The name part `number` of the same archive would have.
    fn name_of(&self, number: u32) -> String {
        let (stem, w) = (&self.stem, self.width);
        let ext = if self.kind == Kind::Zip { "zip" } else { "7z" };
        match (self.split, number) {
            (Split::Single, _) => format!("{stem}.7z"),
            (Split::Spanned, LAST) => format!("{stem}.zip"),
            (Split::Spanned, n) => format!("{stem}.z{:02}", n + 1),
            (Split::Numbered, n) => format!("{stem}.{ext}.{:0w$}", n + 1),
            (Split::RarPart, n) => format!("{stem}.part{:0w$}.rar", n + 1),
            (Split::RarOld, 0) => format!("{stem}.rar"),
            (Split::RarOld, n @ 1..=100) => format!("{stem}.r{:02}", n - 1),
            (Split::RarOld, n) => format!("{stem}.s{:02}", n - 101),
        }
    }

    /// Whether both are parts of archives that are split alike.
    fn alike(&self, other: &Part) -> bool {
        self.kind == other.kind && self.split == other.split
    }
}

/// An archive as far as its parts are there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Set {
    pub kind: Kind,
    pub split: Split,
    /// Those that are there, in order.
    pub parts: Vec<PathBuf>,
    /// The name of the first part that is not.
    pub missing: Option<String>,
}

/// Puts the parts of one archive in order and says which is the first one not
/// there, as far as their numbers tell.
fn build(target: &Part, mut files: Vec<(Part, PathBuf)>) -> Set {
    // (Of two with one number, the first given wins.)
    files.sort_by_key(|(part, _)| part.number);
    files.dedup_by_key(|(part, _)| part.number);
    let numbered = files.iter().filter(|(part, _)| part.number != LAST);
    let gap = numbered
        .zip(0..)
        .find_map(|((part, _), n)| (part.number != n).then_some(n));
    let ends = files.last().is_some_and(|(part, _)| part.number == LAST);
    let missing = gap.or((target.split == Split::Spanned && !ends).then_some(LAST));
    Set {
        kind: target.kind,
        split: target.split,
        missing: missing.map(|n| target.name_of(n)),
        parts: files.into_iter().map(|(_, path)| path).collect(),
    }
}

/// The parts among `files` that belong to the archive of `target`. Their names
/// must be the same; where that finds less, the number the app puts before a
/// name is left aside, as long as no two then claim one place.
fn gather(target: &Part, files: &[(Part, PathBuf)]) -> Set {
    let pick = |same: &dyn Fn(&Part) -> bool| -> Vec<(Part, PathBuf)> {
        let belongs = files.iter().filter(|(p, _)| p.alike(target) && same(p));
        belongs.cloned().collect()
    };
    let lower = |stem: &str| stem.to_lowercase();
    let exact = pick(&|p| lower(&p.stem) == lower(&target.stem));
    let loose = pick(&|p| lower(unnumbered(&p.stem)) == lower(unnumbered(&target.stem)));
    let mut places: Vec<u32> = loose.iter().map(|(p, _)| p.number).collect();
    places.sort_unstable();
    let count = places.len();
    places.dedup();
    let unclear = places.len() < count;
    // A `.zip` alone is a whole one: others named alike are no parts of it.
    let whole = |list: &[(Part, PathBuf)]| {
        target.split == Split::Spanned && list.iter().all(|(p, _)| p.number == LAST)
    };
    if unclear || whole(&loose) || loose.len() <= exact.len() {
        build(target, exact)
    } else {
        build(target, loose)
    }
}

/// The archive that `files` make up with `target`, a part with that name among
/// them; the names are those the parts had where they came from.
pub fn set_among(target: &str, files: &[(String, PathBuf)]) -> Option<Set> {
    let target = part_of(target)?;
    let files: Vec<(Part, PathBuf)> = files
        .iter()
        .filter_map(|(name, path)| Some((part_of(name)?, path.clone())))
        .collect();
    let set = gather(&target, &files);
    (!set.parts.is_empty()).then(|| complete(set))
}

/// The files with archive names in the folder of `path`.
pub fn neighbors(path: &Path) -> Vec<(String, PathBuf)> {
    let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
    let entries = fs::read_dir(folder.unwrap_or(Path::new(".")));
    let files = entries.into_iter().flatten().flatten().filter_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        let file = entry.path().is_file();
        (file && part_of(&name).is_some()).then(|| (name, entry.path()))
    });
    let mut files: Vec<_> = files.collect();
    files.sort();
    files
}

/// The archive the file at `path` is (a part of), with the parts beside it.
pub fn set_of(path: &Path) -> Option<Set> {
    set_in(path, &neighbors(path))
}

/// `set_of`, with the files beside it read already.
pub fn set_in(path: &Path, neighbors: &[(String, PathBuf)]) -> Option<Set> {
    let name = path.file_name()?.to_string_lossy();
    let part = part_of(&name)?;
    let set = set_among(&name, neighbors);
    // Where another file of its name won its place (or it is gone), it
    // stands for itself.
    let holds = |set: &Set| set.parts.iter().any(|p| p == path);
    Some(
        set.filter(holds)
            .unwrap_or_else(|| complete(build(&part, vec![(part.clone(), path.to_path_buf())]))),
    )
}

/// Where the numbers of the parts give no gap, what is in them can still tell
/// that there are more.
fn complete(mut set: Set) -> Set {
    // A `.zip` that is on the first disk is whole, whatever lies beside it.
    if set.split == Split::Spanned && set.parts.len() > 1 {
        let zip = set
            .parts
            .last()
            .filter(|p| is_zip(p) && zip_disk(p) == Some(0));
        if let Some(zip) = zip.cloned() {
            (set.parts, set.missing) = (vec![zip], None);
        }
    }
    if set.missing.is_none() {
        let next = set.parts.last().and_then(|last| {
            let name = last.file_name().unwrap_or_default().to_string_lossy();
            part_of(&name).and_then(|part| wants_more(&set, &part, last))
        });
        set.missing = next;
    }
    set
}

/// The name of the part after the last one, when the archive goes on there.
/// `path` is the last part there, and `last` what its name says.
fn wants_more(set: &Set, last: &Part, path: &Path) -> Option<String> {
    let next = |n: u32| Some(last.name_of(n));
    match (set.split, set.kind) {
        (Split::RarPart | Split::RarOld, _) => {
            let more = super::rar::goes_on(path);
            more.then(|| next(last.number.saturating_add(1))).flatten()
        }
        (Split::Numbered, Kind::SevenZ) => {
            let there: u64 = set.parts.iter().filter_map(|p| size_of(p)).sum();
            let short = seven_size(&set.parts[0]).is_some_and(|whole| there < whole);
            short.then(|| next(last.number.saturating_add(1))).flatten()
        }
        // Its list of files is at its end.
        (Split::Numbered, _) => {
            let ends = has_zip_end(path);
            (!ends)
                .then(|| next(last.number.saturating_add(1)))
                .flatten()
        }
        // Its end says on which disk it is: the parts before it.
        (Split::Spanned, _) => {
            let disks = zip_disk(path)?;
            let there = u32::try_from(set.parts.len()).unwrap_or(u32::MAX) - 1;
            (disks > there).then(|| next(there)).flatten()
        }
        (Split::Single, _) => None,
    }
}

fn is_zip(path: &Path) -> bool {
    let ext = path.extension();
    ext.is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

fn size_of(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().map(|m| m.len())
}

/// The size a 7z archive is to have, as its first bytes say.
fn seven_size(first: &Path) -> Option<u64> {
    let mut head = [0; 32];
    fs::File::open(first).ok()?.read_exact(&mut head).ok()?;
    let le = |at: usize| {
        let mut word = [0; 8];
        word.copy_from_slice(&head[at..at + 8]);
        u64::from_le_bytes(word)
    };
    let sized = head.starts_with(b"7z\xbc\xaf\x27\x1c");
    let whole = 32u64.checked_add(le(12));
    whole.and_then(|w| w.checked_add(le(20))).filter(|_| sized)
}

/// The end of a file, and how far into the file it begins.
fn tail(path: &Path, most: u64) -> Option<Vec<u8>> {
    let len = size_of(path).unwrap_or(0);
    let mut bytes = Vec::new();
    let read = fs::File::open(path).and_then(|mut file| {
        let from = SeekFrom::Start(len.saturating_sub(most));
        let there = file.seek(from);
        there.and_then(|_| file.take(most).read_to_end(&mut bytes))
    });
    read.ok().map(|_| bytes)
}

/// Where the closing record of a ZIP starts in `bytes`, its end.
pub(super) fn zip_end(bytes: &[u8]) -> Option<usize> {
    let last = bytes.len().checked_sub(22)?;
    (0..=last).rev().find(|&at| {
        let comment = u16::from_le_bytes([bytes[at + 20], bytes[at + 21]]);
        bytes[at..].starts_with(b"PK\x05\x06") && at + 22 + usize::from(comment) == bytes.len()
    })
}

/// The longest a closing record with its comment can be.
pub(super) const ZIP_END: u64 = 22 + 0xffff;

fn has_zip_end(path: &Path) -> bool {
    tail(path, ZIP_END).is_some_and(|bytes| zip_end(&bytes).is_some())
}

/// The number of the disk the closing record of a ZIP is on.
fn zip_disk(path: &Path) -> Option<u32> {
    let bytes = tail(path, ZIP_END)?;
    let at = zip_end(&bytes)?;
    let disk = u16::from_le_bytes([bytes[at + 4], bytes[at + 5]]);
    // (More than 65,534 disks are given elsewhere; nobody splits so far.)
    (disk != u16::MAX).then_some(u32::from(disk))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(name: &str) -> (Kind, Split, String, u32) {
        let part = part_of(name).unwrap();
        (part.kind, part.split, part.stem, part.number)
    }

    #[test]
    fn the_usual_names_are_read() {
        use Kind::{Rar, SevenZ, Zip};
        use Split::{Numbered, RarOld, RarPart, Single, Spanned};
        for (name, kind, split, stem, n) in [
            ("a.ZIP", Zip, Spanned, "a", LAST),
            ("A b.z01", Zip, Spanned, "A b", 0),
            ("a.z100", Zip, Spanned, "a", 99),
            ("a.zip.002", Zip, Numbered, "a", 1),
            ("a.7z", SevenZ, Single, "a", 0),
            ("a.7z.001", SevenZ, Numbered, "a", 0),
            ("a.rar", Rar, RarOld, "a", 0),
            ("a.r00", Rar, RarOld, "a", 1),
            ("a.s00", Rar, RarOld, "a", 101),
            ("a.part1.rar", Rar, RarPart, "a", 0),
            ("a.PART012.RAR", Rar, RarPart, "a", 11),
            ("a.part.rar", Rar, RarOld, "a.part", 0),
            ("a.part0.rar", Rar, RarOld, "a.part0", 0),
        ] {
            assert_eq!(read(name), (kind, split, stem.into(), n), "{name}");
        }
        for name in [
            "a",
            "a.txt",
            "a.cbz",
            "a.001",
            "a.tar.001",
            "a.z0",
            "a.z00",
            "a.r1",
            "a.zip.000",
            "a.zip.01",
            "001",
            "a.é",
            "a.",
        ] {
            assert_eq!(part_of(name), None, "{name}");
        }
    }

    #[test]
    fn missing_parts_are_named_as_their_neighbors_are() {
        let missing = |target: &str, names: &[&str]| {
            let target = part_of(target).unwrap();
            let files: Vec<_> = names
                .iter()
                .map(|n| (part_of(n).unwrap(), PathBuf::from(n)))
                .collect();
            gather(&target, &files).missing
        };
        assert_eq!(
            missing("a.part02.rar", &["a.part02.rar"]).unwrap(),
            "a.part01.rar"
        );
        assert_eq!(
            missing("a.part1.rar", &["a.part1.rar", "a.part3.rar"]).unwrap(),
            "a.part2.rar"
        );
        assert_eq!(missing("a.r01", &["a.r01", "a.r00"]).unwrap(), "a.rar");
        assert_eq!(missing("a.rar", &["a.rar", "a.r01"]).unwrap(), "a.r00");
        assert_eq!(missing("a.z02", &["a.z02", "a.zip"]).unwrap(), "a.z01");
        assert_eq!(missing("a.z01", &["a.z01"]).unwrap(), "a.zip");
        assert_eq!(missing("a.zip.002", &["a.zip.002"]).unwrap(), "a.zip.001");
        assert_eq!(
            missing("a.7z.003", &["a.7z.001", "a.7z.003"]).unwrap(),
            "a.7z.002"
        );
        assert_eq!(missing("a.zip", &["a.zip"]), None);
        for (n, name) in [(101, "a.s00"), (1, "a.r00"), (0, "a.rar")] {
            assert_eq!(part_of("a.rar").unwrap().name_of(n), name);
        }
        assert_eq!(part_of("a.7z").unwrap().name_of(0), "a.7z");
    }

    #[test]
    fn parts_numbered_by_the_app_belong_together() {
        let set = |target: &str, names: &[&str]| {
            let files: Vec<_> = names
                .iter()
                .map(|n| (part_of(n).unwrap(), n.into()))
                .collect();
            let set = gather(&part_of(target).unwrap(), &files);
            let parts: Vec<String> = set.parts.iter().map(|p| p.display().to_string()).collect();
            (parts.join(" "), set.missing)
        };
        let (parts, missing) = set(
            "02_Set.part2.rar",
            &["02_Set.part2.rar", "01_set.part1.rar", "x.part1.rar"],
        );
        assert_eq!(
            (parts.as_str(), missing),
            ("01_set.part1.rar 02_Set.part2.rar", None)
        );
        // Two of one place: which belongs is not to be guessed.
        let (parts, missing) = set(
            "02_a.part2.rar",
            &["02_a.part2.rar", "01_a.part1.rar", "07_a.part1.rar"],
        );
        assert_eq!(parts, "02_a.part2.rar");
        assert_eq!(missing.unwrap(), "02_a.part1.rar");
        // Two whole ZIPs of one name stay two.
        assert_eq!(set("01_a.zip", &["01_a.zip", "02_a.zip"]).0, "01_a.zip");
        assert_eq!(set("01_a.zip", &["01_a.zip", "a.zip"]).0, "01_a.zip");
        assert_eq!(part_of("01_a.zip").unwrap().folder_name(), "01_a");
        assert_eq!(part_of("01_a.part1.rar").unwrap().folder_name(), "a");
        for stem in ["_a.z01", "x_a.z01", "2024_a.z01", "1_.z01"] {
            let part = part_of(stem).unwrap();
            assert_eq!(part.folder_name(), part.stem, "{stem}");
        }
    }
}

#[cfg(test)]
mod sizes {
    use super::*;

    #[test]
    fn what_a_7z_says_it_is_long_is_read_only_from_one() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.7z.001");
        assert_eq!(seven_size(&file), None);
        fs::write(&file, "short").unwrap();
        assert_eq!(seven_size(&file), None);
        fs::write(&file, [7; 32]).unwrap();
        assert_eq!(seven_size(&file), None);
        let mut head = b"7z\xbc\xaf\x27\x1c".to_vec();
        head.resize(32, 0xff);
        fs::write(&file, &head).unwrap();
        assert_eq!(seven_size(&file), None);
        assert_eq!(tail(&dir.path().join("none"), 10), None);
    }
}
