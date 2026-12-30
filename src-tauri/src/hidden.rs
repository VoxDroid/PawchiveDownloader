//! Creators hidden from the lists of the sites (search, recent and popular).
//! Nothing else is touched: not their downloads, favorites or watch entries.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::store::Store;

const KEY: &str = "creators.hidden";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hidden {
    pub service: String,
    pub creator_id: String,
    pub name: String,
    pub at: i64,
}

impl Hidden {
    /// `service:id`, as the lists are matched.
    pub fn key(&self) -> String {
        format!("{}:{}", self.service, self.creator_id)
    }
}

pub fn list(store: &Store) -> Vec<Hidden> {
    store.get(KEY).unwrap_or_default()
}

pub fn keys(store: &Store) -> HashSet<String> {
    list(store).iter().map(Hidden::key).collect()
}

/// Hides these, the ones not hidden yet. Says how many that were.
pub fn hide(store: &Store, creators: &[Hidden]) -> Result<u32, String> {
    let added = store.change(KEY, |all: &mut Vec<Hidden>| {
        let mut have: HashSet<String> = all.iter().map(Hidden::key).collect();
        let new = creators.iter().filter(|c| have.insert(c.key())).cloned();
        let new: Vec<Hidden> = new.collect();
        let count = new.len() as u32;
        all.splice(0..0, new);
        count
    });
    added.map_err(|e| e.to_string())
}

pub fn show(store: &Store, service: &str, creator_id: &str) -> Result<(), String> {
    let gone = store.change(KEY, |all: &mut Vec<Hidden>| {
        all.retain(|c| c.service != service || c.creator_id != creator_id);
    });
    gone.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::rig;

    fn one(service: &str, id: &str) -> Hidden {
        Hidden {
            service: service.into(),
            creator_id: id.into(),
            name: id.into(),
            at: 1,
        }
    }

    #[test]
    fn creators_are_hidden_once_and_shown_again() {
        let rig = rig();
        let store = &rig.core.store;
        let all = [one("patreon", "1"), one("patreon", "1"), one("fanbox", "2")];
        assert_eq!(hide(store, &all), Ok(2));
        assert_eq!(hide(store, &all), Ok(0));
        assert!(keys(store).contains("fanbox:2"));
        assert_eq!(show(store, "patreon", "1"), Ok(()));
        assert_eq!(list(store), [one("fanbox", "2")]);
    }

    /// What cannot be read now is not an empty list: nothing is put in its
    /// place.
    #[test]
    fn nothing_is_lost_when_the_list_cannot_be_read_or_kept() {
        let rig = rig();
        let store = &rig.core.store;
        hide(store, &[one("patreon", "1")]).unwrap();
        store.break_reads("kv", true);
        assert!(hide(store, &[one("patreon", "2")]).is_err());
        assert!(show(store, "patreon", "1").is_err());
        store.break_reads("kv", false);
        store.refuse("kv");
        assert!(hide(store, &[one("patreon", "2")]).is_err());
        assert!(show(store, "patreon", "1").is_err());
        store.sql("DROP TRIGGER no_INSERT_kv; DROP TRIGGER no_UPDATE_kv");
        assert_eq!(list(store), [one("patreon", "1")]);
        // What is damaged stays as it is.
        store.sql("UPDATE kv SET value = 'nonsense' WHERE key = 'creators.hidden'");
        assert!(hide(store, &[one("patreon", "2")]).is_err());
    }
}
