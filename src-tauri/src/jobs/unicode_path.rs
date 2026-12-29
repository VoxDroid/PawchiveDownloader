//! macOS SMB mounts can expose different Unicode spellings at each level.
//! Never rename an entry or follow a link found by a fallback lookup.
use std::{
    io,
    path::{Component, Path, PathBuf},
};
use unicode_normalization::UnicodeNormalization;

fn present(path: &Path) -> io::Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_symlink() => Err(io::Error::other("Unicode path contains a symbolic link")),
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
            if exists(&other)? {
                found = true;
                // A warm SMB lookup can accept both spellings even when
                // readdir lists only one. Prefer that spelling for mkdir.
                if !exact || (out.is_dir() && listed_only_as(&out, &other)?) {
                    out = other;
                }
                break;
            }
        }
        // Two workers may plan the same new post before either creates it.
        // Use its parent's spelling from the start, even before readdir sees it.
        if !found && decomposed && parts.peek().is_some() {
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
            let rel = Path::new(t)
                .strip_prefix(root)
                .map_err(|_| io::Error::other("Saved file outside download folder"))?;
            let actual = if rel == relative {
                full.clone()
            } else {
                resolve(root, rel, present)?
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
        assert!(paths(root, "a", Some("/elsewhere/a")).is_err());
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
