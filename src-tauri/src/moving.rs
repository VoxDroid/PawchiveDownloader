//! Moves followed creators and favorites to another site that has the same
//! creators under the same numbers, with everything set for them.

use std::collections::{BTreeMap, HashSet};

use serde::Serialize;

use crate::jobs::engine::now_ms;
use crate::pawchive::directory::Directory;
use crate::pawchive::urls::{qualify, split_service, Site};
use crate::store::records::{watch_key, FavoriteKind};
use crate::store::Store;
use crate::watch::Watcher;

/// The names of the creators, each once.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Moved {
    /// These can be moved, or were.
    pub ready: Vec<String>,
    /// Followed on the other site as well: nothing to do.
    pub already: Vec<String>,
    /// The other site does not have them, so they stay.
    pub missing: Vec<String>,
}

/// Looks up which creators of one site the other one has too, and with
/// `apply` moves them there. A favorite post stays: only its creator is known
/// to be on the other site. Needs the other site's creator list loaded.
pub fn creators(
    store: &Store,
    watcher: &Watcher,
    directory: &Directory,
    (from, to): (Site, Site),
    apply: bool,
) -> Result<Moved, String> {
    let target = |service: &str| (split_service(service).0 == from).then(|| qualify(to, service));
    let watched = store.list_watch();
    let mut favorites = store.list_favorites();
    favorites.retain(|f| f.kind == FavoriteKind::Creator);
    let followed: HashSet<&String> = watched.iter().map(|e| &e.key).collect();
    let starred: HashSet<String> = favorites.iter().map(|f| f.key.clone()).collect();

    // Each creator with their name, and whether something can be moved.
    let mut people: BTreeMap<(String, String), (String, bool)> = BTreeMap::new();
    let mut add = |service: String, id: &str, name: &str, free: bool| {
        let person = (service, id.to_string());
        let known = people
            .entry(person)
            .or_insert_with(|| (name.to_string(), false));
        known.1 |= free;
    };
    for entry in &watched {
        if let Some(service) = target(&entry.service) {
            let key = watch_key(&service, &entry.creator_id, entry.tag.as_deref());
            let free = !followed.contains(&key);
            add(service, &entry.creator_id, &entry.name, free);
        }
    }
    for favorite in &favorites {
        if let Some(service) = target(&favorite.service) {
            let free = !starred.contains(&favorite.on(&service).key);
            add(service, &favorite.creator_id, &favorite.title, free);
        }
    }

    let mut result = Moved::default();
    let mut ready = HashSet::new();
    for ((service, id), (name, free)) in people {
        let there = directory.with_id(&id);
        let list = if !there.iter().any(|hit| hit.service == service) {
            &mut result.missing
        } else if free {
            ready.insert((service, id));
            &mut result.ready
        } else {
            &mut result.already
        };
        list.push(name);
    }
    if !apply {
        return Ok(result);
    }

    let goes = |service: &str, id: &str| {
        target(service).filter(|service| ready.contains(&(service.clone(), id.to_string())))
    };
    for (service, id) in &ready {
        let old = format!("{}:{id}", qualify(from, service));
        store.copy_marks(&old, &format!("{service}:{id}"))?;
    }
    // For changes that waited in the browser since before: the old entry was
    // taken off the list now, and the new one put on it.
    let now = now_ms();
    watcher.update_then(
        |entries| {
            let mut keys: HashSet<String> = entries.iter().map(|e| e.key.clone()).collect();
            let mut left = Vec::new();
            for entry in entries.iter_mut() {
                if let Some(service) = goes(&entry.service, &entry.creator_id) {
                    let key = watch_key(&service, &entry.creator_id, entry.tag.as_deref());
                    if keys.insert(key) {
                        left.push(entry.key.clone());
                        entry.move_to(&service);
                        entry.added_at = now;
                    }
                }
            }
            left
        },
        |left| {
            let _ = watcher.note_removed(left, now);
        },
    )?;
    for favorite in favorites {
        if let Some(service) = goes(&favorite.service, &favorite.creator_id) {
            let moved = favorite.on(&service);
            if !starred.contains(&moved.key) {
                // (The new one first: a failure in between loses nothing.)
                store.add_favorite(&moved)?;
                store.remove_favorites(&[favorite.key])?;
            }
        }
    }
    Ok(result)
}
