//! A stand-in for the AI tagger, at the boundary `addons` uses it through.
//! It does nothing; the real one takes its place.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use crate::addons::Work;
use crate::core::Core;

pub mod model;

pub struct Tagger;

impl Tagger {
    pub fn start(_core: &Arc<Core>) -> Arc<Tagger> {
        Arc::new(Tagger)
    }

    /// Some: the verified model, switched on: work. None: stop and free it.
    pub fn set_model(&self, _model: Option<PathBuf>) {}

    pub fn pause(&self, _paused: bool) {}

    pub fn work(&self) -> Option<Work> {
        None
    }

    /// Something is new in the Library.
    pub fn kick(&self) {}

    pub fn set_on_change(&self, _on_change: Box<dyn Fn() + Send + Sync>) {}

    pub fn size_on_disk(&self) -> u64 {
        0
    }

    pub fn has_tags(&self) -> bool {
        false
    }

    pub fn remove_data(&self) -> std::io::Result<()> {
        Ok(())
    }

    /// Returns when the thread has ended.
    pub fn shutdown(&self) {}

    pub fn posts_with(&self, _tags: &[String]) -> HashSet<String> {
        HashSet::new()
    }

    pub fn of_files(&self, _files: &[String]) -> HashMap<String, Vec<String>> {
        HashMap::new()
    }

    /// For each of the posts, which of the tags it has.
    pub fn of_posts(&self, _posts: &[String], _tags: &[String]) -> HashMap<String, Vec<String>> {
        HashMap::new()
    }

    pub fn forget_places(&self) {}
}
