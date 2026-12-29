//! macOS SMB mounts can expose different Unicode spellings at each level.
//! Never rename an entry or follow a link found by a fallback lookup. (A
//! folder that is a link and has the planned name is used as it always was.)
use std::{
    io,
    path::{Component, Path, PathBuf},
};
use unicode_normalization::UnicodeNormalization;

fn present(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn listed_only_as(path: &Path, other: &Path) -> io::Result<bool> {
    let Some(parent) = path.parent() else {
        return Ok(false);
    };
    let mut found = false;
    for entry in std::fs::read_dir(parent)? {
        let name = entry?.file_name();
        if Some(name.as_os_str()) == path.file_name() {
            return Ok(false);
        }
        found |= Some(name.as_os_str()) == other.file_name();
    }
    Ok(found)
}

fn resolve(
    root: &Path,
    relative: &Path,
    exists: impl Fn(&Path) -> io::Result<bool>,
) -> io::Result<PathBuf> {
    let mut out = root.to_path_buf();
    let mut decomposed = false;
    let mut parts = relative.components().peekable();
    while let Some(c) = parts.next() {
        let Component::Normal(name) = c else {
            return Err(io::Error::other("Expected a relative download path"));
        };
        out.push(name);
        let Some(s) = name.to_str().filter(|s| !s.is_ascii()) else {
            continue;
        };
        let nfd: String = s.nfd().collect();
        let nfc: String = s.nfc().collect();
        if s == nfc && s == nfd {
            continue;
        }
        let exact = exists(&out)?;
        let mut found = exact;
        for alt in [&nfd, &nfc] {
            if alt == s {
                continue;
            }
            let other = out.with_file_name(alt);
            // (An error here is only about a name nobody planned: it can be too
            // long in this spelling.)
            if exists(&other).unwrap_or(false) && (exact || !other.is_symlink()) {
                found = true;
                // A warm SMB lookup can accept both spellings even when
                // readdir lists only one. Prefer that spelling for mkdir.
                if !exact || (out.is_dir() && listed_only_as(&out, &other).unwrap_or(false)) {
                    out = other;
                }
                break;
            }
        }
        // Two workers may plan the same new post before either creates it.
        // Use its parent's spelling from the start, even before readdir sees it.
        // (Where names have at most 255 bytes, the longer spelling can be too long.)
        if !found && decomposed && parts.peek().is_some() && nfd.len() <= 255 {
            out.set_file_name(&nfd);
        }
        if found && nfc != nfd {
            decomposed = out.file_name() == Some(std::ffi::OsStr::new(&nfd));
        }
    }
    Ok(out)
}

pub(super) fn paths(
    root: &Path,
    path: &str,
    target: Option<&str>,
) -> io::Result<(String, Option<String>)> {
    let relative = Path::new(path);
    let full = resolve(root, relative, present)?;
    let saved = match target {
        Some(t) => {
            // (One elsewhere is not looked for under this folder.)
            let actual = match Path::new(t).strip_prefix(root) {
                Ok(rel) if rel == relative => full.clone(),
                Ok(rel) => resolve(root, rel, present)?,
                Err(_) => PathBuf::from(t),
            };
            Some(actual.to_string_lossy().into_owned())
        }
        None => None,
    };
    let path = full.strip_prefix(root).map_err(io::Error::other)?;
    Ok((path.to_string_lossy().into_owned(), saved))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixed_levels_and_exact_precedence() {
        let root = Path::new("/share");
        let input = Path::new("かばん/cafe\u{301}/が.png");
        let known = [
            "/share/かは\u{3099}ん",
            "/share/かは\u{3099}ん/café",
            "/share/かは\u{3099}ん/café/か\u{3099}.png",
        ];
        let found = resolve(root, input, |p| Ok(known.iter().any(|s| p == Path::new(s)))).unwrap();
        assert_eq!(found, Path::new(known[2]));
        assert_eq!(
            resolve(root, input, |_| Ok(true)).unwrap(),
            root.join(input)
        );
        assert_eq!(
            resolve(root, input, |_| Ok(false)).unwrap(),
            root.join(input)
        );
    }
    #[test]
    fn bad_paths_and_io_errors_do_not_create_alternatives() {
        let root = Path::new("/share");
        for bad in ["../かばん", "/other"] {
            assert!(resolve(root, Path::new(bad), |_| Ok(false)).is_err());
        }
        assert!(resolve(root, Path::new("かばん"), |_| Err(io::Error::other(
            "offline"
        )))
        .is_err());
        let (_, target) = paths(root, "a", Some("/elsewhere/a")).unwrap();
        assert_eq!(target.as_deref(), Some("/elsewhere/a"));
    }
    /// Only the planned name has to be looked up without an error.
    #[test]
    fn an_error_with_the_other_spelling_changes_nothing() {
        let root = Path::new("/share");
        let name = Path::new("한국어/가.png");
        let odd = |p: &Path| match p.to_str().unwrap().nfc().eq(p.to_str().unwrap().chars()) {
            true => Ok(true),
            false => Err(io::Error::other("File name too long")),
        };
        assert_eq!(resolve(root, name, odd).unwrap(), root.join(name));
        // A new folder in one that is decomposed keeps its name when the other
        // would be too long.
        let parent = root.join("か\u{3099}");
        let long = "각".repeat(40);
        let path = format!("が/{long}/a.png");
        let found = resolve(root, Path::new(&path), |p| Ok(p == parent)).unwrap();
        assert_eq!(found, parent.join(long).join("a.png"));
    }
    /// A folder moved to another disk, with a link where it was.
    #[test]
    fn a_linked_folder_of_the_planned_name_is_used_and_no_other_link() {
        let t = tempfile::tempdir().unwrap();
        let (root, disk) = (t.path().join("root"), t.path().join("disk"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&disk).unwrap();
        std::os::unix::fs::symlink(&disk, root.join("かばん")).unwrap();
        let (path, _) = paths(&root, "かばん/a.png", None).unwrap();
        std::fs::write(root.join(path), b"new").unwrap();
        assert!(disk.join("a.png").is_file());
        // A link with only the other spelling, where the two are two names.
        let (planned, linked) = ("が", "か\u{3099}");
        std::os::unix::fs::symlink(&disk, root.join(linked)).unwrap();
        let apart = |p: &Path| Ok(p.file_name() == Some(linked.as_ref()));
        let found = resolve(&root, Path::new(planned), apart).unwrap();
        assert_eq!(found, root.join(planned));
    }
    #[test]
    fn two_lookups_can_alias_a_single_directory_entry() {
        let t = tempfile::tempdir().unwrap();
        let actual = t.path().join("かは\u{3099}ん");
        std::fs::create_dir(&actual).unwrap();
        assert!(listed_only_as(&t.path().join("かばん"), &actual).unwrap());
        assert!(!listed_only_as(&actual, &t.path().join("かばん")).unwrap());
    }
    #[test]
    fn new_subfolders_use_the_existing_parent_spelling() {
        let root = Path::new("/share");
        let existing = root.join("かは\u{3099}ん");
        let name = Path::new("かばん/ゲーム/が.png");
        let path = resolve(root, name, |p| Ok(p == existing)).unwrap();
        assert_eq!(path, existing.join("ケ\u{3099}ーム/が.png"));
    }
    #[test]
    fn saved_target_and_existing_file() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        let existing = root.join("かは\u{3099}ん");
        std::fs::create_dir(&existing).unwrap();
        std::fs::write(existing.join("a.txt"), b"keep").unwrap();
        let old = root.join("かばん/a.txt");
        let (rel, target) = paths(root, "かばん/a.txt", old.to_str()).unwrap();
        assert_eq!(root.join(rel), PathBuf::from(target.unwrap()));
        assert_eq!(std::fs::read(existing.join("a.txt")).unwrap(), b"keep");
        let (new, _) = paths(root, "かばん/b.txt", None).unwrap();
        std::fs::write(root.join(new), b"new").unwrap();
        assert!(existing.join("b.txt").is_file());
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
    }
}
