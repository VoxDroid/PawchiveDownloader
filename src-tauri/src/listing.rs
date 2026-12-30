//! The Library's listing, kept: on disk, to be there at once the next time,
//! and in memory what the folders held, so that after a download only the
//! folders it saved in are looked at again. And the thumbnails, which are not
//! kept longer than their pictures.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use parking_lot::Mutex;
use sha2::{Digest, Sha256};

use crate::gallery::{self, fold_path, Gallery, Look};
use crate::store::Store;

pub struct Listing {
    file: PathBuf,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The folders looked in the last time, and what they held.
    look: Option<(Vec<PathBuf>, Look)>,
    /// The revision that is on disk.
    written: String,
}

/// Changes when the listing does.
fn revision_of(text: &str) -> String {
    hex::encode(&Sha256::digest(text.as_bytes())[..16])
}

/// Whether `folder` is one of `roots`, or in one.
fn within(folder: &Path, roots: &[PathBuf]) -> bool {
    let folder = fold_path(folder);
    roots.iter().any(|root| {
        let rest = folder.strip_prefix(&fold_path(root));
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

impl Listing {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            file: data_dir.join("listing.json"),
            state: Default::default(),
        }
    }

    /// The Library as it is on disk now. `saved` are folders that downloads
    /// wrote in: only they are looked at again, when the rest was looked at
    /// before. One at a time. Blocking.
    pub fn now(&self, store: &Store, download_dir: &str, saved: Option<Vec<PathBuf>>) -> Gallery {
        let mut state = self.state.lock();
        let history = store.list_history();
        let roots = gallery::folders(&history, download_dir);
        let look = match (saved, &mut state.look) {
            (Some(mut saved), Some((before, look))) if *before == roots => {
                // (Only what a look at all of them would find.)
                saved.retain(|folder| within(folder, &roots));
                look.again(saved);
                look.clone()
            }
            _ => {
                let look = gallery::look(&roots);
                state.look = Some((roots, look.clone()));
                look
            }
        };
        let mut gallery = gallery::of_look(store, download_dir, &history, look);
        // (Writing the app's own records as text cannot fail.)
        let text = serde_json::to_string(&gallery).unwrap_or_default();
        gallery.revision = revision_of(&text);
        if gallery.revision != state.written && self.write(&gallery, &text) {
            state.written.clone_from(&gallery.revision);
        }
        gallery
    }

    /// Where the found files are, and the listing: a line each. Written aside
    /// and moved in, so it is never half there.
    fn write(&self, gallery: &Gallery, text: &str) -> bool {
        let found = serde_json::to_string(&gallery.found).unwrap_or_default();
        let part = self.file.with_extension("part");
        let written = std::fs::write(&part, format!("{found}\n{text}"))
            .and_then(|()| std::fs::rename(&part, &self.file));
        if written.is_err() {
            let _ = std::fs::remove_file(part);
        }
        written.is_ok()
    }

    /// The listing of the last time; None when there is none to be read.
    pub fn kept(&self) -> Option<Gallery> {
        let all = std::fs::read_to_string(&self.file).ok()?;
        let (found, text) = all.split_once('\n')?;
        let mut gallery: Gallery = serde_json::from_str(text).ok()?;
        gallery.found = serde_json::from_str(found).ok()?;
        gallery.revision = revision_of(text);
        Some(gallery)
    }

    /// Forgets it all: what it came from was forgotten.
    pub fn forget(&self) {
        let mut state = self.state.lock();
        *state = State::default();
        let _ = std::fs::remove_file(&self.file);
    }
}

/// The thumbnails in `dir`, by the ids of their pictures, with their sizes.
fn thumbnails(dir: &Path) -> impl Iterator<Item = (PathBuf, String, u64)> {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries.filter_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        let id = name.strip_suffix(".jpg")?;
        // (Only what the app made: nothing else in the folder is touched.)
        let id = gallery::is_hash(id).then(|| id.to_string())?;
        let size = entry.metadata().map_or(0, |m| m.len());
        Some((entry.path(), id, size))
    })
}

/// The room the thumbnails take, in bytes.
pub fn thumbnails_size(dir: &Path) -> u64 {
    thumbnails(dir).map(|(.., size)| size).sum()
}

/// Removes every thumbnail. They are made again when they are asked for.
pub fn clear_thumbnails(dir: &Path) {
    for (path, ..) in thumbnails(dir) {
        let _ = std::fs::remove_file(path);
    }
}

/// Removes the thumbnails of pictures that are not in the listing any more:
/// a deleted picture must not live on in one. Not from a listing that is not
/// whole: a drive that is away has its pictures still.
pub fn prune_thumbnails(dir: &Path, gallery: &Gallery) {
    if gallery.cut || !gallery.unreachable.is_empty() {
        return;
    }
    let files = gallery.posts.iter().flat_map(|p| &p.files);
    let there: HashSet<String> = files.map(|f| f.hash.to_ascii_lowercase()).collect();
    for (path, id, _) in thumbnails(dir) {
        if !there.contains(&id) {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn names(gallery: &Gallery) -> Vec<String> {
        let files = gallery.posts.iter().flat_map(|p| &p.files);
        let mut names: Vec<String> = files.map(|f| f.name.clone()).collect();
        names.sort();
        names
    }

    fn lists(listing: &Listing, root: &Path, saved: Option<Vec<PathBuf>>) -> Vec<String> {
        let store = Store::in_memory();
        names(&listing.now(&store, &root.to_string_lossy(), saved))
    }

    #[test]
    fn after_a_download_only_where_it_saved_is_looked_at_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dl");
        let (a, b) = (root.join("A [1]"), root.join("B [2]"));
        write(&a.join("one.png"), "1");
        write(&b.join("two.png"), "2");
        let listing = Listing::new(dir.path());
        assert_eq!(lists(&listing, &root, None), ["one.png", "two.png"]);
        write(&a.join("new.png"), "n");
        write(&b.join("unseen.png"), "u");
        std::fs::remove_file(a.join("one.png")).unwrap();
        // Of the folder that was saved in all is read again; the other stays.
        let saved = Some(vec![a.clone(), dir.path().join("elsewhere")]);
        write(&dir.path().join("elsewhere/no.png"), "no");
        assert_eq!(lists(&listing, &root, saved), ["new.png", "two.png"]);
        // Without one, all of it.
        assert_eq!(
            lists(&listing, &root, None),
            ["new.png", "two.png", "unseen.png"]
        );
        // A folder that is gone takes its files with it.
        std::fs::remove_dir_all(&b).unwrap();
        assert_eq!(lists(&listing, &root, Some(vec![b])), ["new.png"]);
        // Another download folder: all of it is looked at.
        let other = dir.path().join("other");
        write(&other.join("three.png"), "3");
        assert_eq!(lists(&listing, &other, Some(vec![])), ["three.png"]);
    }

    #[test]
    fn the_listing_is_there_the_next_time_and_changes_its_revision_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("dl");
        write(&root.join("A [1]/one.png"), "1");
        let listing = Listing::new(dir.path());
        assert!(listing.kept().is_none());
        let store = Store::in_memory();
        let folder = root.to_string_lossy().into_owned();
        let first = listing.now(&store, &folder, None);
        assert_eq!(listing.now(&store, &folder, None).revision, first.revision);
        // Read by another run of the app, with where its files are.
        let kept = Listing::new(dir.path()).kept().unwrap();
        assert_eq!(kept.revision, first.revision);
        assert_eq!(kept.posts, first.posts);
        assert_eq!(kept.found, first.found);
        assert_eq!(kept.found.len(), 1);
        write(&root.join("A [1]/two.png"), "2");
        let next = listing.now(&store, &folder, None);
        assert_ne!(next.revision, first.revision);
        assert_eq!(names(&listing.kept().unwrap()), ["one.png", "two.png"]);
        // With where its files are unreadable it is no listing either.
        let file = dir.path().join("listing.json");
        let whole = std::fs::read_to_string(&file).unwrap();
        write(&file, &format!("?{whole}"));
        assert!(listing.kept().is_none());
        listing.forget();
        assert!(listing.kept().is_none());
        // What cannot be read is no listing.
        for bad in ["", "[]\n{", "{\n{}"] {
            write(&dir.path().join("listing.json"), bad);
            assert!(listing.kept().is_none(), "{bad:?}");
        }
    }

    #[test]
    fn a_listing_that_cannot_be_written_is_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        // A folder has its name.
        std::fs::create_dir_all(dir.path().join("listing.json/in")).unwrap();
        let listing = Listing::new(dir.path());
        let store = Store::in_memory();
        let gallery = listing.now(&store, &dir.path().join("dl").to_string_lossy(), None);
        assert!(!gallery.revision.is_empty());
        assert!(listing.state.lock().written.is_empty());
        assert!(!dir.path().join("listing.part").exists());
    }

    #[test]
    fn thumbnails_go_with_their_pictures() {
        let dir = tempfile::tempdir().unwrap();
        let thumbs = dir.path().join("thumbs");
        let (here, gone) = ("a".repeat(64), "b".repeat(64));
        let at = |name: &str| thumbs.join(name);
        for id in [&here, &gone] {
            write(&at(&format!("{id}.jpg")), "123");
        }
        // Not thumbnails: left alone.
        for other in ["notes.txt", "short.jpg", ".half.part"] {
            write(&at(other), "x");
        }
        assert_eq!(thumbnails_size(&thumbs), 6);
        let root = dir.path().join("dl");
        write(&root.join("A [1]/one.png"), "1");
        let mut gallery =
            Listing::new(dir.path()).now(&Store::in_memory(), &root.to_string_lossy(), None);
        gallery.posts[0].files[0].hash = here.to_ascii_uppercase();
        // With a drive away, or half a look, nothing goes.
        gallery.unreachable = vec!["E:".into()];
        prune_thumbnails(&thumbs, &gallery);
        gallery.unreachable.clear();
        gallery.cut = true;
        prune_thumbnails(&thumbs, &gallery);
        assert_eq!(thumbnails_size(&thumbs), 6);
        gallery.cut = false;
        prune_thumbnails(&thumbs, &gallery);
        assert!(at(&format!("{here}.jpg")).exists());
        assert!(!at(&format!("{gone}.jpg")).exists());
        clear_thumbnails(&thumbs);
        assert_eq!(thumbnails_size(&thumbs), 0);
        for other in ["notes.txt", "short.jpg", ".half.part"] {
            assert!(at(other).exists(), "{other}");
        }
        // No folder, no thumbnails.
        assert_eq!(thumbnails_size(&dir.path().join("none")), 0);
    }
}
