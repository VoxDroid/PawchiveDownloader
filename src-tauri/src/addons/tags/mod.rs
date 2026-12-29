//! AI tags for the Library: a model that was fetched as an add-on looks at the
//! saved pictures, on this computer, and notes simple tags to search for.
//!
//! `model.rs` is the calculation, `filter.rs` says which tags may come out of
//! it and which pictures get none, `picture.rs` makes what the model is given,
//! `store.rs` keeps aitags.db and `worker.rs` does the work on a thread of its
//! own. `Tagger` is all the rest of the app sees.
//!
//! Whether the tags are shown (the add-on's switch) is the caller's to say:
//! what is asked here is answered from what is kept.

pub mod filter;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub mod model;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod offsets;
mod picture;
mod store;
mod tables;
#[cfg(test)]
mod whole;
mod worker;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;

use parking_lot::{Condvar, Mutex, RwLock};

use super::{Wait, Work};
use crate::core::Core;

/// What the app asks of the thread.
#[derive(Default)]
struct Control {
    /// The verified model, while the add-on is installed and on.
    model: Option<PathBuf>,
    /// Goes up when what a round found must not be kept any more.
    generation: u64,
    paused: bool,
    /// There may be something new in the Library.
    kick: bool,
    /// The last round could not go on: no memory for the model, or no place
    /// for the tags.
    trouble: bool,
    quit: bool,
    work: Option<Work>,
}

type OnChange = Arc<dyn Fn() + Send + Sync>;

struct Shared {
    control: Mutex<Control>,
    wake: Condvar,
    /// Stops the calculation, between two of its blocks.
    stop: AtomicBool,
    store: Mutex<store::Store>,
    on_change: RwLock<Option<OnChange>>,
}

impl Shared {
    /// (Never called with a lock held: who is told asks back.)
    fn changed(&self) {
        let told = self.on_change.read().clone();
        if let Some(told) = told {
            told();
        }
    }
}

pub struct Tagger {
    shared: Arc<Shared>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Tagger {
    /// Starts the thread; it does nothing until it has a model.
    pub fn start(core: &Arc<Core>) -> Arc<Tagger> {
        Self::with(
            &core.data_dir,
            Box::new(worker::Library::new(core)),
            Box::new(worker::open_model),
            worker::Timing::default(),
        )
    }

    fn with(
        data_dir: &Path,
        around: Box<dyn worker::Surroundings>,
        open: worker::Open,
        timing: worker::Timing,
    ) -> Arc<Tagger> {
        let shared = Arc::new(Shared {
            control: Default::default(),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
            store: Mutex::new(store::Store::new(data_dir)),
            on_change: RwLock::new(None),
        });
        let worker = worker::Worker::new(Arc::clone(&shared), around, open, timing);
        let thread = std::thread::Builder::new()
            .name("ai-tags".into())
            .spawn(move || worker.run())
            .expect("a thread can be started");
        Arc::new(Tagger {
            shared,
            thread: Mutex::new(Some(thread)),
        })
    }

    /// `Some`: the model is verified and the add-on is on, so work. `None`:
    /// stop, and free the weights.
    pub fn set_model(&self, model: Option<PathBuf>) {
        {
            let mut control = self.shared.control.lock();
            if control.model == model {
                return;
            }
            control.model = model;
            self.restart(&mut control);
        }
        self.shared.changed();
    }

    /// Ends the round that is going on, so nothing of it is kept.
    fn restart(&self, control: &mut Control) {
        control.generation += 1;
        control.work = None;
        control.trouble = false;
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.wake.notify_all();
    }

    /// The picture that is being looked at is finished, then nothing.
    pub fn pause(&self, paused: bool) {
        {
            let mut control = self.shared.control.lock();
            if control.paused == paused {
                return;
            }
            control.paused = paused;
            if !paused && control.trouble {
                // Going on is trying again.
                self.restart(&mut control);
            }
            if let Some(work) = &mut control.work {
                match paused {
                    true => work.waiting = Some(Wait::Paused),
                    false => work.waiting = None,
                }
            }
            self.shared.wake.notify_all();
        }
        self.shared.changed();
    }

    /// How far it is. None while it has no model, or has not looked yet and
    /// nothing keeps it from that.
    pub fn work(&self) -> Option<Work> {
        let control = self.shared.control.lock();
        control.model.as_ref()?;
        let over_all = match (control.paused, control.trouble) {
            (true, _) => Some(Wait::Paused),
            (_, true) => Some(Wait::Trouble),
            _ => return control.work,
        };
        let work = control.work.unwrap_or_default();
        Some(Work {
            waiting: over_all,
            ..work
        })
    }

    /// There is something new in the Library.
    pub fn kick(&self) {
        self.shared.control.lock().kick = true;
        self.shared.wake.notify_all();
    }

    /// Told when the progress or the tags changed (from any thread).
    pub fn set_on_change(&self, told: Box<dyn Fn() + Send + Sync>) {
        *self.shared.on_change.write() = Some(Arc::from(told));
    }

    /// The bytes the tags take on disk.
    pub fn size_on_disk(&self) -> u64 {
        self.shared.store.lock().size()
    }

    pub fn has_tags(&self) -> bool {
        self.shared.store.lock().has_tags()
    }

    /// Stops the work, lets go of the model and deletes the tags.
    pub fn remove_data(&self) -> std::io::Result<()> {
        {
            let mut control = self.shared.control.lock();
            control.model = None;
            self.restart(&mut control);
        }
        let removed = self.shared.store.lock().remove();
        self.shared.changed();
        removed
    }

    /// Ends the thread, also in the middle of a picture, and waits for it.
    pub fn shutdown(&self) {
        {
            let mut control = self.shared.control.lock();
            control.quit = true;
            self.shared.stop.store(true, Ordering::Relaxed);
            self.shared.wake.notify_all();
        }
        let thread = self.thread.lock().take();
        // (The thread itself can be the one that lets go of the last of the app.)
        let other = thread.filter(|t| t.thread().id() != std::thread::current().id());
        if let Some(thread) = other {
            let _ = thread.join();
        }
    }

    /// The posts with a picture that has one of these tags.
    pub fn posts_with(&self, tags: &[String]) -> HashSet<String> {
        self.shared.store.lock().posts_with(&known(tags))
    }

    /// The tags of files of the Library, by their ids.
    pub fn of_files(&self, ids: &[String]) -> HashMap<String, Vec<String>> {
        self.shared.store.lock().of_files(&strs(ids))
    }

    /// Which of `tags` the pictures of each of `posts` have.
    pub fn of_posts(&self, posts: &[String], tags: &[String]) -> HashMap<String, Vec<String>> {
        self.shared
            .store
            .lock()
            .of_posts(&strs(posts), &known(tags))
    }

    /// Forgets which files and posts there were (the library forgot them).
    /// The tags stay with the pictures' contents.
    pub fn forget_places(&self) {
        {
            let mut control = self.shared.control.lock();
            if control.model.is_some() {
                self.restart(&mut control);
            }
        }
        self.shared.store.lock().forget_places();
    }
}

impl Drop for Tagger {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn strs(texts: &[String]) -> Vec<&str> {
    texts.iter().map(String::as_str).collect()
}

/// Those that are tags of the table: nothing else is ever looked up.
fn known(tags: &[String]) -> Vec<&'static str> {
    tags.iter().filter_map(|t| filter::known(t)).collect()
}
