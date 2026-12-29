//! Add-ons: optional extras the user can get, switch off and remove. There is
//! one, AI tags, whose single file is a model. This module keeps the list, the
//! state of each and what the window is told; `tags` does the looking at
//! pictures.
//!
//! An add-on lives in `addons/<id>/`: `<version>/<file>` once it was checked,
//! `installed.json` saying what that was, and `get.json` while a Get is not
//! done. The state is never stored: it is read from those, from what runs now
//! and from the switches in the library.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::{Mutex, RwLock};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::jobs::transfer::{self, part_path};
use crate::logs::Logger;
use crate::net::throttle::Throttle;
use crate::pawchive::client::PawchiveClient;
use crate::settings::Settings;
use crate::store::Store;

mod get;
pub mod list;
pub mod tags;
mod tell;

use get::{Run, Stop};
use list::Addon;
use tags::Tagger;
use tell::Teller;

const RECEIPT: &str = "installed.json";
const PRESSED: &str = "get.json";
/// The key of the switches in the library.
const KEPT: &str = "addon:";

/// Why a Get stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Why {
    Full,
    CannotWrite,
    Network,
    Checksum,
    Gone,
}

/// What is wrong with what is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Damage {
    Files,
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum State {
    NotHere,
    Absent,
    Fetching {
        done: u64,
        total: u64,
        offline: bool,
    },
    /// Without a why: the user paused it.
    Paused {
        done: u64,
        total: u64,
        why: Option<Why>,
    },
    Checking,
    Ready,
    UpdateThere,
    Damaged {
        why: Damage,
    },
    /// Stuck: a file could not be deleted; it is tried again at the next start.
    Removing {
        stuck: bool,
    },
}

/// What the looking at pictures waits for, the first that holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Wait {
    Paused,
    Downloads,
    /// Files are being moved, checked or put in a PDF.
    Busy,
    Battery,
    /// It cannot work now, and tries again after a while: no memory for the
    /// model, or no place to keep what it finds.
    Trouble,
}

/// How far the looking at pictures is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Work {
    /// Pictures looked at, the failed ones too.
    pub done: u64,
    pub total: u64,
    pub failed: u64,
    pub waiting: Option<Wait>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonInfo {
    pub id: &'static str,
    pub version: u32,
    /// Bytes still to fetch.
    pub download: u64,
    /// Bytes on disk, what it found included.
    pub installed: u64,
    pub license: &'static str,
    pub source: &'static str,
    pub on: bool,
    /// An installed version or what it found is here.
    pub kept: bool,
    pub work: Option<Work>,
    #[serde(flatten)]
    pub state: State,
}

/// What the add-on asks of its tagger (`tags::Tagger`); tests put their own.
pub(crate) trait Worker: Send + Sync {
    fn set_model(&self, model: Option<PathBuf>);
    fn pause(&self, paused: bool);
    fn work(&self) -> Option<Work>;
    fn kick(&self);
    fn set_on_change(&self, on_change: Box<dyn Fn() + Send + Sync>);
    fn size_on_disk(&self) -> u64;
    fn has_tags(&self) -> bool;
    fn remove_data(&self) -> std::io::Result<()>;
    fn shutdown(&self);
    fn posts_with(&self, tags: &[String]) -> HashSet<String>;
    fn of_files(&self, files: &[String]) -> HashMap<String, Vec<String>>;
    fn of_posts(&self, posts: &[String], tags: &[String]) -> HashMap<String, Vec<String>>;
    fn forget_places(&self);
}

impl Worker for Tagger {
    fn set_model(&self, model: Option<PathBuf>) {
        Tagger::set_model(self, model);
    }
    fn pause(&self, paused: bool) {
        Tagger::pause(self, paused);
    }
    fn work(&self) -> Option<Work> {
        Tagger::work(self)
    }
    fn kick(&self) {
        Tagger::kick(self);
    }
    fn set_on_change(&self, on_change: Box<dyn Fn() + Send + Sync>) {
        Tagger::set_on_change(self, on_change);
    }
    fn size_on_disk(&self) -> u64 {
        Tagger::size_on_disk(self)
    }
    fn has_tags(&self) -> bool {
        Tagger::has_tags(self)
    }
    fn remove_data(&self) -> std::io::Result<()> {
        Tagger::remove_data(self)
    }
    fn shutdown(&self) {
        Tagger::shutdown(self);
    }
    fn posts_with(&self, tags: &[String]) -> HashSet<String> {
        Tagger::posts_with(self, tags)
    }
    fn of_files(&self, files: &[String]) -> HashMap<String, Vec<String>> {
        Tagger::of_files(self, files)
    }
    fn of_posts(&self, posts: &[String], tags: &[String]) -> HashMap<String, Vec<String>> {
        Tagger::of_posts(self, posts, tags)
    }
    fn forget_places(&self) {
        Tagger::forget_places(self);
    }
}

/// Which file a receipt or a Get is about.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Of {
    version: u32,
    size: u64,
    sha256: String,
}

impl From<&Addon> for Of {
    fn from(addon: &Addon) -> Self {
        Self {
            version: addon.version,
            size: addon.size,
            sha256: addon.sha256.to_string(),
        }
    }
}

/// A Get that was pressed and is not done. It goes on by itself only when
/// neither the user nor a failure stopped it, and only for the same file.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pressed {
    #[serde(flatten)]
    of: Of,
    paused: bool,
    why: Option<Why>,
}

/// The switches, kept in the library.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Kept {
    on: bool,
    work_paused: bool,
    /// Removing was asked for and is not done.
    removing: bool,
}

enum Phase {
    Idle,
    Fetching(Arc<Run>),
    Checking,
    Removing,
}

struct Inner {
    phase: Phase,
    pressed: Option<Pressed>,
    kept: Kept,
    /// The file is not what its receipt says.
    damaged: bool,
    /// The file's hash was checked since the app started.
    verified: bool,
}

/// What is on disk.
#[derive(Debug, PartialEq)]
enum Installed {
    Nothing,
    /// Another version than the list's.
    Old,
    Missing,
    Broken,
    Ready,
}

/// The parts of the app the add-ons use.
pub(crate) struct Shared {
    pub store: Arc<Store>,
    pub log: Arc<Logger>,
    pub client: Arc<PawchiveClient>,
    pub throttle: Arc<Throttle>,
    pub settings: Arc<RwLock<Settings>>,
    /// Cancelled when the app leaves.
    pub cancel: CancellationToken,
}

pub struct Addons {
    addon: RwLock<Addon>,
    /// The `addons` folder.
    dir: RwLock<PathBuf>,
    /// Where tests and development builds ask instead of the list's address.
    origin: Option<String>,
    /// Set by the app as people start it: only then is the list's address used.
    real: AtomicBool,
    /// Millisecond pauses instead of seconds (tests only).
    fast: bool,
    store: Arc<Store>,
    log: Arc<Logger>,
    client: Arc<PawchiveClient>,
    throttle: Arc<Throttle>,
    settings: Arc<RwLock<Settings>>,
    cancel: CancellationToken,
    inner: Mutex<Inner>,
    worker: RwLock<Option<Arc<dyn Worker>>>,
    /// The model the worker was last given. Held while it is given, so the
    /// last word counts.
    given: Mutex<Option<PathBuf>>,
    /// Held while files are fetched, checked or deleted.
    disk: tokio::sync::Mutex<()>,
    teller: Arc<Teller>,
    /// The room on the drive, in place of the real one.
    #[cfg(test)]
    room: Mutex<Option<u64>>,
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// Writes by way of a part file, so what is there is never half written.
fn write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    let text = serde_json::to_vec(value).unwrap_or_default();
    let part = part_path(path);
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("")))
        .and_then(|()| std::fs::write(&part, text))
        .and_then(|()| std::fs::rename(&part, path))
}

/// Bytes of the files in a folder and the folders in it.
fn size_in(folder: &Path) -> u64 {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .map(|e| {
            e.metadata().map_or(0, |m| {
                if m.is_dir() {
                    size_in(&e.path())
                } else {
                    m.len()
                }
            })
        })
        .sum()
}

/// Bytes of the add-on's own files, whole or in part; the notes beside them
/// are not worth counting.
fn files_in(home: &Path) -> u64 {
    let entries = std::fs::read_dir(home).into_iter().flatten().flatten();
    entries.map(|e| size_in(&e.path())).sum()
}

/// Deletes a folder with all in it; false when something stays.
fn delete(folder: &Path) -> bool {
    for left in (0..5).rev() {
        match std::fs::remove_dir_all(folder) {
            Ok(()) => return true,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return true,
            // A virus scanner can hold a file for a moment.
            Err(_) if left > 0 => std::thread::sleep(Duration::from_millis(200)),
            Err(_) => {}
        }
    }
    false
}

/// Where the add-on's file is once it is installed.
fn file_of(home: &Path, addon: &Addon) -> PathBuf {
    home.join(addon.version.to_string()).join(addon.file)
}

/// Bytes of the file that are here, whole or in part.
fn here_of(home: &Path, addon: &Addon) -> u64 {
    let file = file_of(home, addon);
    let size = |path: &Path| std::fs::metadata(path).ok().map(|m| m.len());
    let whole = size(&file).filter(|len| *len == addon.size);
    whole
        .or_else(|| size(&part_path(&file)))
        .unwrap_or(0)
        .min(addon.size)
}

fn look(home: &Path, addon: &Addon) -> Installed {
    let Some(receipt) = read_json::<Of>(&home.join(RECEIPT)) else {
        return Installed::Nothing;
    };
    if receipt.version != addon.version {
        return Installed::Old;
    }
    match std::fs::metadata(file_of(home, addon)) {
        Err(_) => Installed::Missing,
        Ok(m) if m.len() != addon.size || receipt != Of::from(addon) => Installed::Broken,
        Ok(_) => Installed::Ready,
    }
}

impl Inner {
    fn state(&self, home: &Path, addon: &Addon) -> State {
        // Before all else: nothing but Remove works on what is being removed.
        if matches!(self.phase, Phase::Removing) {
            return State::Removing { stuck: false };
        }
        if self.kept.removing {
            return State::Removing { stuck: true };
        }
        if !addon.here {
            return State::NotHere;
        }
        let total = addon.size;
        match &self.phase {
            Phase::Fetching(run) => {
                let arrived = run.progress.bytes.load(Ordering::Relaxed);
                let done = if arrived == 0 {
                    here_of(home, addon)
                } else {
                    arrived.min(total)
                };
                let offline = run.offline.load(Ordering::Relaxed);
                return State::Fetching {
                    done,
                    total,
                    offline,
                };
            }
            Phase::Checking => return State::Checking,
            _ => {}
        }
        let installed = look(home, addon);
        let good = installed == Installed::Ready && !self.damaged;
        if let Some(pressed) = self.pressed.as_ref().filter(|_| !good) {
            let done = here_of(home, addon);
            let why = pressed.why;
            return State::Paused { done, total, why };
        }
        match installed {
            Installed::Nothing => State::Absent,
            Installed::Old => State::UpdateThere,
            Installed::Missing => State::Damaged {
                why: Damage::Missing,
            },
            Installed::Ready if good => State::Ready,
            Installed::Ready | Installed::Broken => State::Damaged { why: Damage::Files },
        }
    }
}

impl Addons {
    pub(crate) fn new(
        data_dir: &Path,
        origin: Option<String>,
        fast: bool,
        shared: Shared,
    ) -> Arc<Self> {
        let Shared {
            store,
            log,
            client,
            throttle,
            settings,
            cancel,
        } = shared;
        let addon = list::AI_TAGS;
        let kept = store.get(&format!("{KEPT}{}", addon.id));
        let addons = Self {
            addon: RwLock::new(addon),
            dir: Default::default(),
            origin,
            real: Default::default(),
            fast,
            store,
            log,
            client,
            throttle,
            settings,
            cancel,
            inner: Mutex::new(Inner {
                phase: Phase::Idle,
                pressed: None,
                kept: kept.unwrap_or_default(),
                damaged: false,
                verified: false,
            }),
            worker: Default::default(),
            given: Default::default(),
            disk: Default::default(),
            teller: Default::default(),
            #[cfg(test)]
            room: Default::default(),
        };
        addons.set_dir(data_dir.join("addons"));
        Arc::new(addons)
    }

    /// Where the add-ons are kept. Set before anything runs.
    pub(crate) fn set_dir(&self, dir: PathBuf) {
        *self.dir.write() = dir;
        self.inner.lock().pressed = read_json(&self.home().join(PRESSED));
    }

    /// Lets the list's own address be used: only for the app as people start
    /// it, never in a build of the tests.
    pub(crate) fn use_real_address(&self, real: bool) {
        let real = real && !cfg!(any(test, coverage));
        self.real.store(real, Ordering::Relaxed);
    }

    fn real(&self) -> bool {
        self.real.load(Ordering::Relaxed)
    }

    /// Takes on the tagger.
    pub(crate) fn attach(&self, worker: Arc<dyn Worker>) {
        let teller = Arc::clone(&self.teller);
        worker.set_on_change(Box::new(move || teller.changed()));
        let paused = self.inner.lock().kept.work_paused;
        worker.pause(paused);
        *self.given.lock() = None;
        let old = self.worker.write().replace(worker);
        if let Some(old) = old {
            old.shutdown();
        }
    }

    fn worker(&self) -> Option<Arc<dyn Worker>> {
        self.worker.read().clone()
    }

    fn addon(&self) -> Addon {
        self.addon.read().clone()
    }

    /// The add-on's own folder.
    fn home(&self) -> PathBuf {
        self.dir.read().join(self.addon.read().id)
    }

    fn known(&self, id: &str) -> Result<Addon, String> {
        let addon = self.addon();
        if addon.id == id {
            Ok(addon)
        } else {
            Err("unknown-addon".into())
        }
    }

    fn free_space(&self, path: &Path) -> Option<u64> {
        #[cfg(test)]
        if let Some(room) = *self.room.lock() {
            return Some(room);
        }
        crate::power::free_space(path)
    }

    fn keep(&self, inner: &Inner) {
        let key = format!("{KEPT}{}", self.addon.read().id);
        if let Err(e) = self.store.set(&key, &inner.kept) {
            self.log
                .warn("The add-on's switches could not be saved", Some(e));
        }
    }

    /// Notes the Get beside its file, or that there is none. Kept there and
    /// not in the library: a copy of the data folder on another computer must
    /// not start a download of its own.
    fn note(&self, inner: &Inner) {
        let path = self.home().join(PRESSED);
        match &inner.pressed {
            Some(pressed) if write_json(&path, pressed).is_ok() => {}
            // (An older note would start at the next start what was stopped.)
            _ => drop(std::fs::remove_file(path)),
        }
    }

    /// Whether an installed version or anything it found is here.
    fn holds_something(&self) -> bool {
        self.receipt().is_some() || self.worker().is_some_and(|w| w.has_tags())
    }

    fn info(&self) -> AddonInfo {
        let addon = self.addon();
        let home = self.home();
        let worker = self.worker();
        let worker = worker.as_deref();
        let tags = worker.map_or(0, |w| w.size_on_disk());
        let work = worker.and_then(|w| w.work());
        let kept = self.holds_something();
        let (state, on) = {
            let inner = self.inner.lock();
            (inner.state(&home, &addon), inner.kept.on)
        };
        let here = match state {
            State::Fetching { done, .. } => done,
            // (A damaged file is fetched whole.)
            State::Damaged { why: Damage::Files } => 0,
            _ => here_of(&home, &addon),
        };
        let download = match state {
            State::Ready | State::Checking | State::NotHere => 0,
            _ => addon.size - here,
        };
        AddonInfo {
            id: addon.id,
            version: addon.version,
            download,
            installed: files_in(&home) + tags,
            license: addon.license,
            source: addon.source,
            on,
            kept,
            work: work.filter(|_| on && state == State::Ready),
            state,
        }
    }

    pub fn list(&self) -> Vec<AddonInfo> {
        vec![self.info()]
    }

    fn work(&self) -> Option<Work> {
        self.worker().and_then(|w| w.work())
    }

    fn changed(&self) {
        self.teller.changed();
    }

    /// Tells the window: `on_change` of the add-ons, `on_words` that the tags
    /// the Library shows changed.
    pub(crate) fn listen(
        self: &Arc<Self>,
        on_change: impl Fn(Vec<AddonInfo>) + Send + 'static,
        on_words: impl Fn() + Send + 'static,
    ) {
        let teller = Arc::clone(&self.teller);
        let of = Arc::downgrade(self);
        let every = if self.fast {
            Duration::from_millis(700)
        } else {
            Duration::from_secs(30)
        };
        std::thread::spawn(move || teller.run(of, on_change, on_words, every));
    }

    /// Gives the worker the model when it is to work, and nothing when not.
    /// A file not yet checked this run is checked first.
    fn apply(self: &Arc<Self>) {
        let worker = self.worker();
        let mut given = self.given.lock();
        let addon = self.addon();
        let home = self.home();
        let file = file_of(&home, &addon);
        let (model, check) = {
            let mut inner = self.inner.lock();
            let usable = inner.kept.on && inner.state(&home, &addon) == State::Ready;
            if usable && !inner.verified {
                inner.phase = Phase::Checking;
                (None, true)
            } else {
                (usable.then(|| file.clone()), false)
            }
        };
        if *given != model {
            if let Some(worker) = &worker {
                worker.set_model(model.clone());
            }
            *given = model;
        }
        drop(given);
        if check {
            self.changed();
            tokio::spawn(Arc::clone(self).check(file, addon));
        }
    }

    async fn check(self: Arc<Self>, file: PathBuf, addon: Addon) {
        {
            let _disk = self.disk.lock().await;
            let hash = transfer::sha256_file(file).await;
            let mut inner = self.inner.lock();
            // (Removed meanwhile.)
            if !matches!(inner.phase, Phase::Checking) {
                return;
            }
            inner.phase = Phase::Idle;
            match hash {
                Ok(hash) if hash == addon.sha256 => {
                    inner.verified = true;
                    // (Of a Get that ended without being noted.)
                    if inner.pressed.take().is_some() {
                        self.note(&inner);
                    }
                }
                // (It reads as missing.)
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => {
                    inner.damaged = true;
                    self.log.warn("The add-on's file is damaged", None);
                }
            }
        }
        self.changed();
        self.apply();
    }

    /// Starts fetching. The lock is held by the caller.
    fn begin(self: &Arc<Self>, inner: &mut Inner, addon: Addon) {
        let run = Run::new(self.cancel.child_token());
        inner.pressed = Some(Pressed {
            of: Of::from(&addon),
            paused: false,
            why: None,
        });
        self.note(inner);
        inner.phase = Phase::Fetching(Arc::clone(&run));
        tokio::spawn(Arc::clone(self).fetching(run, addon));
    }

    async fn fetching(self: Arc<Self>, run: Arc<Run>, addon: Addon) {
        {
            // (Held until the end is noted: Remove comes before or after both.)
            let _disk = self.disk.lock().await;
            let result = if run.cancel.is_cancelled() {
                Err(Stop::Cancelled)
            } else {
                get::fetch(&self, &addon, &run).await
            };
            let mut inner = self.inner.lock();
            let ours = matches!(&inner.phase, Phase::Fetching(now) if Arc::ptr_eq(now, &run));
            // Paused while the whole file was checked: it is in place now.
            let paused = matches!(inner.phase, Phase::Idle) && inner.pressed.is_some();
            // (Else removed or pressed again meanwhile.)
            if !ours && !(paused && result.is_ok()) {
                return;
            }
            inner.phase = Phase::Idle;
            match result {
                Ok(()) => {
                    inner.pressed = None;
                    inner.damaged = false;
                    inner.verified = true;
                    self.log.info("The add-on was installed");
                }
                // Leaving: the Get stays as it is and goes on at the next start.
                Err(Stop::Cancelled) => return,
                Err(Stop::Failed(why)) => {
                    if let Some(pressed) = &mut inner.pressed {
                        pressed.why = Some(why);
                    }
                    self.log.warn(
                        "The add-on could not be downloaded",
                        Some(format!("{why:?}")),
                    );
                }
            }
            self.note(&inner);
        }
        self.changed();
        self.apply();
    }

    /// Get, and also Resume, repair and update. Of one that is ready but
    /// cannot work it checks the file and lets it try again.
    pub(crate) fn get(self: &Arc<Self>, id: &str) -> Result<(), String> {
        let addon = self.known(id)?;
        let holds = self.holds_something();
        let troubled = self.work().and_then(|w| w.waiting) == Some(Wait::Trouble);
        {
            let mut inner = self.inner.lock();
            if inner.kept.removing {
                return Err("busy".into());
            }
            if !addon.here {
                return Err("not-supported".into());
            }
            if !matches!(inner.phase, Phase::Idle) {
                return Ok(());
            }
            if inner.state(&self.home(), &addon) == State::Ready {
                if !troubled {
                    return Ok(());
                }
                inner.verified = false;
            } else {
                // A first Get switches it on; a repair or an update leaves
                // the switch as it was.
                if !holds {
                    inner.kept.on = true;
                    self.keep(&inner);
                }
                self.begin(&mut inner, addon);
            }
        }
        self.apply();
        self.changed();
        Ok(())
    }

    pub(crate) fn pause(&self, id: &str) -> Result<(), String> {
        self.known(id)?;
        {
            let mut inner = self.inner.lock();
            if inner.kept.removing {
                return Ok(());
            }
            if let Phase::Fetching(run) = &inner.phase {
                run.cancel.cancel();
                inner.phase = Phase::Idle;
            }
            // (One that failed keeps saying why.)
            if let Some(pressed) = inner.pressed.as_mut().filter(|p| p.why.is_none()) {
                pressed.paused = true;
                self.note(&inner);
            }
        }
        self.changed();
        Ok(())
    }

    /// Changes a switch, unless the add-on is being removed.
    fn switch(&self, id: &str, change: impl FnOnce(&mut Kept)) -> Result<(), String> {
        self.known(id)?;
        let mut inner = self.inner.lock();
        if inner.kept.removing {
            return Err("busy".into());
        }
        change(&mut inner.kept);
        self.keep(&inner);
        Ok(())
    }

    pub(crate) fn set_on(self: &Arc<Self>, id: &str, on: bool) -> Result<(), String> {
        self.switch(id, |kept| kept.on = on)?;
        self.apply();
        self.teller.words();
        self.changed();
        Ok(())
    }

    pub(crate) fn work_pause(&self, id: &str, paused: bool) -> Result<(), String> {
        // (One after the other, so the last word counts for both.)
        let _given = self.given.lock();
        self.switch(id, |kept| kept.work_paused = paused)?;
        if let Some(worker) = self.worker() {
            worker.pause(paused);
        }
        self.changed();
        Ok(())
    }

    /// Stops what runs and deletes the add-on with all it found.
    pub(crate) async fn remove(self: &Arc<Self>, id: &str) -> Result<(), String> {
        self.known(id)?;
        {
            let mut inner = self.inner.lock();
            if matches!(inner.phase, Phase::Removing) {
                return Ok(());
            }
            if let Phase::Fetching(run) = &inner.phase {
                run.cancel.cancel();
            }
            inner.phase = Phase::Removing;
            inner.pressed = None;
            inner.damaged = false;
            inner.verified = false;
            // Noted first: an app closed now finishes this at its next start.
            inner.kept.removing = true;
            self.keep(&inner);
        }
        self.apply();
        self.teller.words();
        self.changed();
        let gone = {
            let _disk = self.disk.lock().await;
            let (worker, home) = (self.worker(), self.home());
            let work = move || {
                let tags = worker.is_none_or(|w| w.remove_data().is_ok());
                let files = delete(&home);
                // (The folder of all add-ons, when nothing else is in it.)
                let _ = home.parent().map(std::fs::remove_dir);
                tags && files
            };
            tokio::task::spawn_blocking(work).await.unwrap_or(false)
        };
        if let Some(worker) = self.worker().filter(|_| gone) {
            worker.pause(false);
        }
        {
            let mut inner = self.inner.lock();
            inner.phase = Phase::Idle;
            if gone {
                inner.kept = Kept::default();
                self.keep(&inner);
            }
        }
        if !gone {
            self.log
                .warn("Some of the add-on's files could not be deleted", None);
        }
        self.teller.words();
        self.changed();
        if gone {
            Ok(())
        } else {
            Err("remove-failed".into())
        }
    }

    /// At the start of the app: finishes a removal, goes on with a Get that
    /// was cut off, and checks what is installed.
    pub(crate) fn start(self: &Arc<Self>) {
        let addon = self.addon();
        if self.inner.lock().kept.removing {
            let addons = Arc::clone(self);
            tokio::spawn(async move { addons.remove(addon.id).await });
            return;
        }
        if !addon.here {
            return;
        }
        {
            let mut inner = self.inner.lock();
            match inner.pressed.clone() {
                // Of a file the list no longer has: what came of it is no use.
                Some(pressed) if pressed.of != Of::from(&addon) => {
                    let folder = self.home().join(pressed.of.version.to_string());
                    let _ = std::fs::remove_file(part_path(&folder.join(addon.file)));
                    let _ = std::fs::remove_dir(folder);
                    inner.pressed = None;
                    self.note(&inner);
                }
                Some(pressed) if !pressed.paused && pressed.why.is_none() => {
                    let idle = matches!(inner.phase, Phase::Idle);
                    if idle && inner.state(&self.home(), &addon) != State::Ready {
                        self.begin(&mut inner, addon);
                    }
                }
                _ => {}
            }
        }
        self.apply();
    }

    /// The connection settings changed: a running request is cut and goes on
    /// through the new ones.
    pub(crate) fn reconnect(&self) {
        if let Phase::Fetching(run) = &self.inner.lock().phase {
            run.cut();
        }
    }

    /// Something is new in the Library.
    pub(crate) fn kick(&self) {
        if let Some(worker) = self.worker() {
            worker.kick();
        }
    }

    /// Forgets where pictures are, when the library forgets its files.
    pub(crate) fn forget_places(&self) {
        if let Some(worker) = self.worker() {
            worker.forget_places();
        }
    }

    /// The tagger, while what it found may be shown: switched on and not
    /// being removed.
    fn readable(&self) -> Option<Arc<dyn Worker>> {
        let kept = self.inner.lock().kept.clone();
        self.worker().filter(|_| kept.on && !kept.removing)
    }

    /// The posts with a picture that has one of the tags.
    pub(crate) fn posts_with(&self, tags: &[String]) -> HashSet<String> {
        let worker = self.readable().filter(|_| !tags.is_empty());
        worker.map(|w| w.posts_with(tags)).unwrap_or_default()
    }

    /// The tags found in Library files.
    pub(crate) fn of_files(&self, files: &[String]) -> HashMap<String, Vec<String>> {
        let worker = self.readable();
        worker.map(|w| w.of_files(files)).unwrap_or_default()
    }

    /// Which of the tags each of the posts has.
    pub(crate) fn of_posts(
        &self,
        posts: &[String],
        tags: &[String],
    ) -> HashMap<String, Vec<String>> {
        let worker = self.readable().filter(|_| !tags.is_empty());
        worker.map(|w| w.of_posts(posts, tags)).unwrap_or_default()
    }

    /// Leaving the app: a Get stays as it is, and the tagger's thread ends.
    pub(crate) fn shutdown(&self) {
        self.teller.stop();
        let worker = self.worker.write().take();
        if let Some(worker) = worker {
            worker.shutdown();
        }
    }
}

impl Drop for Addons {
    fn drop(&mut self) {
        self.teller.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::atomic::{AtomicU64, AtomicUsize};
    use std::sync::mpsc;
    use std::time::Instant;

    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};

    use crate::core::Core;
    use crate::net::http::{ProxyMode, ProxySettings};
    use crate::testing::{block, core_in, events, rig, wait_until};

    const ID: &str = "ai-tags";

    // ---------------------------------------------------------- the server

    /// What the server was asked: the request line and the Range sent.
    #[derive(Clone, Debug)]
    struct Asked {
        line: String,
        range: Option<(u64, Option<u64>)>,
    }

    impl Asked {
        /// The question for the size, one byte long.
        fn probe(&self) -> bool {
            self.range == Some((0, Some(0)))
        }
        fn from(&self) -> u64 {
            self.range.map_or(0, |r| r.0)
        }
    }

    /// How the server answers one request.
    #[derive(Clone)]
    enum Reply {
        /// The file, or the piece of it that was asked for.
        File(Vec<u8>),
        /// The same, but only so many bytes of it arrive, and then the line
        /// is closed, or kept open with nothing more.
        Part(Vec<u8>, usize, bool),
        /// A status with these header lines and no body.
        Status(u16, &'static str),
        Page,
        /// Nothing at all, with the line kept open.
        Silence,
    }

    type Answers = Box<dyn Fn(&Asked, usize) -> Reply + Send + Sync>;

    struct Server {
        url: String,
        asked: Arc<Mutex<Vec<Asked>>>,
        answers: Arc<Mutex<Answers>>,
        /// Lines kept open close when this goes up.
        closed: Arc<AtomicBool>,
    }

    impl Drop for Server {
        fn drop(&mut self) {
            self.closed.store(true, Ordering::SeqCst);
        }
    }

    impl Server {
        fn start(answer: impl Fn(&Asked, usize) -> Reply + Send + Sync + 'static) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let asked: Arc<Mutex<Vec<Asked>>> = Default::default();
            let answers: Arc<Mutex<Answers>> = Arc::new(Mutex::new(Box::new(answer)));
            let closed: Arc<AtomicBool> = Default::default();
            let (log, how, done) = (asked.clone(), answers.clone(), closed.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    if done.load(Ordering::SeqCst) {
                        break;
                    }
                    let (log, how, done) = (log.clone(), how.clone(), done.clone());
                    std::thread::spawn(move || serve(stream, &log, &how, &done));
                }
            });
            Self {
                url,
                asked,
                answers,
                closed,
            }
        }

        fn serving(file: &[u8]) -> Self {
            let file = file.to_vec();
            Self::start(move |_, _| Reply::File(file.clone()))
        }

        fn now(&self, answer: impl Fn(&Asked, usize) -> Reply + Send + Sync + 'static) {
            *self.answers.lock() = Box::new(answer);
        }

        fn asked(&self) -> Vec<Asked> {
            self.asked.lock().clone()
        }

        /// The requests for the file itself.
        fn gets(&self) -> Vec<Asked> {
            self.asked().into_iter().filter(|a| !a.probe()).collect()
        }
    }

    fn serve(
        mut stream: TcpStream,
        log: &Mutex<Vec<Asked>>,
        how: &Mutex<Answers>,
        done: &AtomicBool,
    ) {
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        let Some(Ok(line)) = lines.next() else { return };
        let mut range = None;
        for header in lines.map_while(Result::ok).take_while(|l| !l.is_empty()) {
            let header = header.to_ascii_lowercase();
            if let Some(r) = header.strip_prefix("range: bytes=") {
                let (from, to) = r.split_once('-').unwrap();
                range = Some((from.parse().unwrap(), to.parse().ok()));
            }
        }
        let asked = Asked { line, range };
        let n = {
            let mut log = log.lock();
            log.push(asked.clone());
            log.len() - 1
        };
        let reply = (how.lock())(&asked, n);
        let hold = || {
            while !done.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let head = |status: u16, more: &str, length: usize| {
            format!("HTTP/1.1 {status} X\r\nContent-Length: {length}\r\nConnection: close\r\n{more}\r\n")
        };
        let file = |bytes: &[u8]| -> (String, Vec<u8>) {
            match asked.range {
                None => (head(200, "", bytes.len()), bytes.to_vec()),
                Some((from, to)) => {
                    let from = from as usize;
                    let end = to.map_or(bytes.len(), |to| to as usize + 1);
                    let total = bytes.len();
                    let range = format!("Content-Range: bytes {from}-{}/{total}\r\n", end - 1);
                    (head(206, &range, end - from), bytes[from..end].to_vec())
                }
            }
        };
        match reply {
            Reply::File(bytes) => {
                let (head, body) = file(&bytes);
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
            }
            Reply::Part(bytes, send, keep) => {
                let (head, body) = file(&bytes);
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body[..send.min(body.len())]);
                if keep && !asked.probe() {
                    hold();
                }
            }
            Reply::Status(status, more) => {
                let _ = stream.write_all(head(status, more, 0).as_bytes());
            }
            Reply::Page => {
                let page = head(200, "Content-Type: text/html\r\n", 2);
                let _ = stream.write_all(format!("{page}hi").as_bytes());
            }
            Reply::Silence => hold(),
        }
    }

    // ---------------------------------------------------------- the tagger

    #[derive(Default)]
    struct Fake {
        models: Mutex<Vec<Option<PathBuf>>>,
        pauses: Mutex<Vec<bool>>,
        work: Mutex<Option<Work>>,
        kicks: AtomicUsize,
        forgotten: AtomicUsize,
        removed: AtomicUsize,
        ended: AtomicUsize,
        /// Run when the places of pictures are to be forgotten.
        on_forget: Mutex<Option<Box<dyn Fn() + Send>>>,
        has_tags: AtomicBool,
        size: AtomicU64,
        /// Removing its data fails.
        stuck: AtomicBool,
        /// Removing its data waits for a word from here.
        gate: Mutex<Option<mpsc::Receiver<()>>>,
        told: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    }

    impl Fake {
        fn model(&self) -> Option<PathBuf> {
            self.models.lock().last().cloned().flatten()
        }

        fn works(&self, done: u64, total: u64) {
            *self.work.lock() = Some(Work {
                done,
                total,
                failed: 0,
                waiting: None,
            });
            (self.told.lock().as_ref().unwrap())();
        }
    }

    impl Worker for Fake {
        fn set_model(&self, model: Option<PathBuf>) {
            self.models.lock().push(model);
        }
        fn pause(&self, paused: bool) {
            self.pauses.lock().push(paused);
        }
        fn work(&self) -> Option<Work> {
            *self.work.lock()
        }
        fn kick(&self) {
            self.kicks.fetch_add(1, Ordering::SeqCst);
        }
        fn set_on_change(&self, on_change: Box<dyn Fn() + Send + Sync>) {
            *self.told.lock() = Some(on_change);
        }
        fn size_on_disk(&self) -> u64 {
            self.size.load(Ordering::SeqCst)
        }
        fn has_tags(&self) -> bool {
            self.has_tags.load(Ordering::SeqCst)
        }
        fn remove_data(&self) -> std::io::Result<()> {
            if let Some(gate) = self.gate.lock().take() {
                let _ = gate.recv();
            }
            self.removed.fetch_add(1, Ordering::SeqCst);
            if self.stuck.load(Ordering::SeqCst) {
                return Err(std::io::ErrorKind::PermissionDenied.into());
            }
            self.has_tags.store(false, Ordering::SeqCst);
            self.size.store(0, Ordering::SeqCst);
            Ok(())
        }
        fn shutdown(&self) {
            self.ended.fetch_add(1, Ordering::SeqCst);
        }
        fn posts_with(&self, tags: &[String]) -> HashSet<String> {
            tags.iter().map(|t| format!("post with {t}")).collect()
        }
        fn of_files(&self, files: &[String]) -> HashMap<String, Vec<String>> {
            let tags = vec!["sketch".to_string()];
            files.iter().map(|f| (f.clone(), tags.clone())).collect()
        }
        fn of_posts(&self, posts: &[String], tags: &[String]) -> HashMap<String, Vec<String>> {
            posts.iter().map(|p| (p.clone(), tags.to_vec())).collect()
        }
        fn forget_places(&self) {
            if let Some(look) = &*self.on_forget.lock() {
                look();
            }
            self.forgotten.fetch_add(1, Ordering::SeqCst);
        }
    }

    // ----------------------------------------------------------- the bench

    /// The bytes of a small stand-in for the model.
    fn model(seed: u8) -> Vec<u8> {
        (0..80_000u32).map(|i| (i % 251) as u8 ^ seed).collect()
    }

    /// Puts a file of this test in the list, in place of the real one.
    fn list(core: &Core, version: u32, bytes: &[u8]) {
        let sha = hex::encode(Sha256::digest(bytes));
        let mut addon = core.addons.addon.write();
        addon.version = version;
        addon.size = bytes.len() as u64;
        addon.sha256 = sha.leak();
    }

    /// An app on `dir` whose add-on comes from `origin`, with a tagger of the
    /// test's own. Started again on the same folder, it is the app's next run.
    struct Bench {
        core: Arc<Core>,
        tagger: Arc<Fake>,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            self.core.shutdown();
        }
    }

    impl Bench {
        fn new(dir: &Path, origin: &str) -> Self {
            Self::listed(dir, origin, 1, &model(0))
        }

        fn listed(dir: &Path, origin: &str, version: u32, bytes: &[u8]) -> Self {
            let core = core_in(dir, origin);
            list(&core, version, bytes);
            let tagger: Arc<Fake> = Default::default();
            core.addons.attach(tagger.clone());
            Self { core, tagger }
        }

        /// Ends this run of the app, with all its tasks.
        fn leave(self) {
            let addons = self.core.addons.clone();
            drop(self);
            wait_until("the tasks to end", || Arc::strong_count(&addons) == 1);
        }

        fn info(&self) -> AddonInfo {
            self.core.addons.list().remove(0)
        }

        fn state(&self) -> State {
            self.info().state
        }

        fn wait(&self, state: State) {
            wait_until(&format!("{state:?}"), || self.state() == state);
            // (The tagger is given the model just after the state says ready.)
            if state == State::Ready && self.info().on {
                wait_until("the model", || self.tagger.model().is_some());
            }
        }

        fn wait_why(&self, why: Why) {
            wait_until(
                &format!("{why:?}"),
                || matches!(self.state(), State::Paused { why: Some(w), .. } if w == why),
            );
        }

        fn start(&self) {
            let addons = self.core.addons.clone();
            block(async move { addons.start() });
        }

        fn get(&self) -> Result<(), String> {
            let addons = self.core.addons.clone();
            block(async move { addons.get(ID) })
        }

        fn set_on(&self, on: bool) -> Result<(), String> {
            let addons = self.core.addons.clone();
            block(async move { addons.set_on(ID, on) })
        }

        fn remove(&self) -> Result<(), String> {
            block(self.core.addons.remove(ID))
        }

        fn home(&self) -> PathBuf {
            self.core.addons.home()
        }

        fn file(&self) -> PathBuf {
            file_of(&self.home(), &self.core.addons.addon())
        }

        fn part(&self) -> PathBuf {
            part_path(&self.file())
        }

        fn part_len(&self) -> u64 {
            std::fs::metadata(self.part()).map_or(0, |m| m.len())
        }

        fn install(&self) {
            self.get().unwrap();
            self.wait(State::Ready);
        }

        /// Starts a Get that receives half the file and then nothing.
        fn half(&self, server: &Server) {
            let file = model(0);
            server.now(move |_, _| Reply::Part(file.clone(), 40_000, true));
            self.get().unwrap();
            wait_until("half the file", || self.part_len() == 40_000);
        }
    }

    const HALF: State = State::Paused {
        done: 40_000,
        total: 80_000,
        why: None,
    };

    // ------------------------------------------------------------ the tests

    #[test]
    fn nothing_is_asked_before_get_and_get_installs_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.start();
        let absent = AddonInfo {
            id: ID,
            version: 1,
            download: 80_000,
            installed: 0,
            license: "Apache-2.0",
            source: "huggingface.co",
            on: false,
            kept: false,
            work: None,
            state: State::Absent,
        };
        assert_eq!(app.info(), absent);
        assert!(server.asked().is_empty() && app.tagger.models.lock().is_empty());

        app.install();
        let info = app.info();
        assert_eq!((info.download, info.installed), (0, 80_000));
        assert!(info.on && info.kept);
        assert_eq!(std::fs::read(app.file()).unwrap(), model(0));
        assert!(app.file().ends_with("addons/ai-tags/1/model.onnx"));
        assert!(app.home().join(RECEIPT).is_file());
        assert!(!app.home().join(PRESSED).exists() && !app.part().exists());
        assert_eq!(app.tagger.model(), Some(app.file()));
        assert_eq!(app.tagger.models.lock().len(), 1, "given once");
        let lines: Vec<String> = server.gets().into_iter().map(|a| a.line).collect();
        assert_eq!(lines, ["GET /addons/ai-tags/model.onnx HTTP/1.1"]);
        // Pressed again, there is nothing to do.
        app.get().unwrap();
        assert_eq!((app.state(), server.asked().len()), (State::Ready, 2));
        // What the tagger found counts as the add-on's too.
        app.tagger.size.store(1_000, Ordering::SeqCst);
        assert_eq!(app.info().installed, 81_000);
    }

    #[test]
    fn two_presses_make_one_download() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        let held = app.core.addons.disk.blocking_lock();
        app.get().unwrap();
        app.get().unwrap();
        assert!(matches!(app.state(), State::Fetching { done: 0, .. }));
        drop(held);
        app.wait(State::Ready);
        assert_eq!(server.gets().len(), 1);
    }

    #[test]
    fn a_paused_get_goes_on_only_when_asked_and_where_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.half(&server);
        // (Longer than the time between two reports of a transfer.)
        std::thread::sleep(Duration::from_millis(300));
        let fetching = State::Fetching {
            done: 40_000,
            total: 80_000,
            offline: false,
        };
        app.wait(fetching);
        assert_eq!(app.info().download, 40_000);
        app.core.addons.pause(ID).unwrap();
        assert_eq!(app.state(), HALF);
        assert_eq!(
            (app.info().installed, app.info().download),
            (40_000, 40_000)
        );
        assert!(app.tagger.model().is_none());
        app.leave();

        server.now(|_, _| Reply::File(model(0)));
        let asked = server.asked().len();
        let app = Bench::new(dir.path(), &server.url);
        app.start();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!((app.state(), server.asked().len()), (HALF, asked));
        app.install();
        assert_eq!(server.asked().last().unwrap().from(), 40_000);
        assert_eq!(std::fs::read(app.file()).unwrap(), model(0));
    }

    #[test]
    fn a_get_cut_off_by_leaving_goes_on_at_the_next_start() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.half(&server);
        app.leave();

        server.now(|_, _| Reply::File(model(0)));
        let app = Bench::new(dir.path(), &server.url);
        // Until the start has had its turn it is shown as paused.
        assert_eq!(app.state(), HALF);
        app.start();
        app.wait(State::Ready);
        assert_eq!(server.asked().last().unwrap().from(), 40_000);
        assert_eq!(app.tagger.model(), Some(app.file()));
    }

    #[test]
    fn only_the_very_same_file_is_gone_on_with() {
        let other = model(7);
        // Another file of the same version, and another version.
        for (version, bytes) in [(1, other.clone()), (2, model(0))] {
            let dir = tempfile::tempdir().unwrap();
            let server = Server::serving(&model(0));
            let app = Bench::new(dir.path(), &server.url);
            app.half(&server);
            let part = app.part();
            app.leave();
            let asked = server.asked().len();
            let app = Bench::listed(dir.path(), &server.url, version, &bytes);
            app.start();
            std::thread::sleep(Duration::from_millis(100));
            assert_eq!((app.state(), server.asked().len()), (State::Absent, asked));
            assert!(!part.exists() && !app.home().join(PRESSED).exists());
        }
    }

    #[test]
    fn a_failed_get_never_starts_again_by_itself() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(|_, _| Reply::Status(404, ""));
        let app = Bench::new(dir.path(), &server.url);
        app.get().unwrap();
        app.wait_why(Why::Gone);
        // Pause changes nothing of why it stopped.
        app.core.addons.pause(ID).unwrap();
        app.wait_why(Why::Gone);
        app.leave();
        let asked = server.asked().len();
        for _ in 0..2 {
            let app = Bench::new(dir.path(), &server.url);
            app.start();
            std::thread::sleep(Duration::from_millis(100));
            app.wait_why(Why::Gone);
            assert_eq!(server.asked().len(), asked, "nothing by itself");
            app.leave();
        }
        server.now(|_, _| Reply::File(model(0)));
        Bench::new(dir.path(), &server.url).install();
    }

    #[test]
    fn with_no_connection_it_waits_for_one() {
        let dir = tempfile::tempdir().unwrap();
        // (Nothing can answer at port 0.)
        let app = Bench::new(dir.path(), "http://127.0.0.1:0");
        let tries = Arc::new(AtomicUsize::new(0));
        let count = tries.clone();
        let _step = crate::seam::testing::at("offline", dir.path().display(), move |_| {
            count.fetch_add(1, Ordering::SeqCst);
        });
        app.get().unwrap();
        wait_until("many tries", || tries.load(Ordering::SeqCst) > 20);
        let waits = |state| matches!(state, State::Fetching { offline: true, .. });
        wait_until("it waits", || waits(app.state()));
    }

    #[test]
    fn a_connection_that_comes_back_is_gone_on_with() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        // A proxy that is not there, until the step takes it away again.
        let proxy = |core: &Core, mode, url: &str| {
            let mut next = core.settings();
            next.proxy = ProxySettings {
                mode,
                url: url.into(),
            };
            core.apply_settings(next).unwrap();
        };
        proxy(&app.core, ProxyMode::Custom, "http://127.0.0.1:0");
        let (core, seen) = (app.core.clone(), Arc::new(Mutex::new(None)));
        let note = seen.clone();
        let _step = crate::seam::testing::at("offline", dir.path().display(), move |_| {
            *note.lock() = Some(core.addons.list().remove(0).state);
            proxy(&core, ProxyMode::None, "");
        });
        app.install();
        let waiting = State::Fetching {
            done: 0,
            total: 80_000,
            offline: true,
        };
        assert_eq!(*seen.lock(), Some(waiting));
    }

    #[test]
    fn pause_ends_the_wait_between_two_tries() {
        let dir = tempfile::tempdir().unwrap();
        let app = Bench::new(dir.path(), "http://127.0.0.1:0");
        let core = app.core.clone();
        let _step = crate::seam::testing::at("offline", dir.path().display(), move |_| {
            core.addons.pause(ID).unwrap();
        });
        app.get().unwrap();
        let paused = State::Paused {
            done: 0,
            total: 80_000,
            why: None,
        };
        app.wait(paused);
    }

    /// Pause comes while the file that arrived is checked and put in place.
    #[test]
    fn a_pause_at_the_very_end_does_not_keep_it_from_working() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        let (core, addon) = (app.core.clone(), app.core.addons.addon());
        app.get().unwrap();
        app.wait(State::Ready);
        // The state a pause leaves behind, and the run it comes too late for.
        let run = Run::new(CancellationToken::new());
        {
            let mut inner = core.addons.inner.lock();
            inner.verified = false;
            inner.pressed = Some(Pressed {
                of: Of::from(&addon),
                paused: true,
                why: None,
            });
        }
        block(Arc::clone(&core.addons).fetching(run.clone(), addon.clone()));
        assert!(core.addons.inner.lock().pressed.is_none());
        assert!(core.addons.inner.lock().verified);
        assert_eq!(app.tagger.model(), Some(app.file()));
        // The same of one that is only noticed at the next check.
        {
            let mut inner = core.addons.inner.lock();
            inner.phase = Phase::Checking;
            inner.pressed = Some(Pressed {
                of: Of::from(&addon),
                paused: true,
                why: None,
            });
        }
        block(Arc::clone(&core.addons).check(app.file(), addon.clone()));
        assert!(core.addons.inner.lock().pressed.is_none());
        assert!(!app.home().join(PRESSED).exists());
        // Removed meanwhile: it stays so.
        core.addons.inner.lock().verified = false;
        block(Arc::clone(&core.addons).fetching(run, addon));
        assert!(!core.addons.inner.lock().verified);
    }

    #[test]
    fn a_note_that_cannot_be_written_is_not_left_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let app = Bench::new(dir.path(), "http://127.0.0.1:0");
        let addons = &app.core.addons;
        let note = app.home().join(PRESSED);
        let mut inner = addons.inner.lock();
        inner.pressed = Some(Pressed {
            of: Of::from(&addons.addon()),
            paused: false,
            why: None,
        });
        addons.note(&inner);
        assert!(note.exists());
        // Nothing can be written beside it.
        std::fs::create_dir(part_path(&note)).unwrap();
        addons.note(&inner);
        assert!(!note.exists());
    }

    #[test]
    fn one_that_cannot_work_is_checked_and_tried_again_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.install();
        wait_until("the model", || app.tagger.model().is_some());
        let given = app.tagger.models.lock().len();
        // One that works is left alone.
        app.get().unwrap();
        assert_eq!(app.tagger.models.lock().len(), given);
        *app.tagger.work.lock() = Some(Work {
            waiting: Some(Wait::Trouble),
            ..Default::default()
        });
        app.get().unwrap();
        wait_until("given anew", || app.tagger.models.lock().len() == given + 2);
        assert_eq!(app.tagger.model(), Some(app.file()));
        // A file that went bad is found out.
        std::fs::write(app.file(), vec![0; model(0).len()]).unwrap();
        app.get().unwrap();
        app.wait(State::Damaged { why: Damage::Files });
        assert_eq!(app.tagger.model(), None);
    }

    #[test]
    fn pause_before_it_began_asks_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        let held = app.core.addons.disk.blocking_lock();
        app.get().unwrap();
        app.core.addons.pause(ID).unwrap();
        drop(held);
        wait_until("the task to end", || {
            Arc::strong_count(&app.core.addons) == 1
        });
        assert!(server.asked().is_empty());
    }

    #[test]
    fn a_change_of_proxy_cuts_the_request_and_goes_on_through_the_new_one() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(|_, _| Reply::Silence);
        let proxy = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.get().unwrap();
        wait_until("the first request", || !server.asked().is_empty());
        let mut next = app.core.settings();
        next.proxy = ProxySettings {
            mode: ProxyMode::Custom,
            url: proxy.url.clone(),
        };
        app.core.apply_settings(next).unwrap();
        app.wait(State::Ready);
        // A proxy is asked for the whole address.
        let line = format!("GET {}/addons/ai-tags/model.onnx HTTP/1.1", server.url);
        assert_eq!(proxy.gets()[0].line, line);
    }

    /// How a Get of a server that answers like this ends, and how often the
    /// file was asked for (the question for its size not counted).
    fn ends(answer: impl Fn(&Asked, usize) -> Reply + Send + Sync + 'static) -> (State, usize) {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(answer);
        let app = Bench::new(dir.path(), &server.url);
        app.get().unwrap();
        wait_until("the end", || {
            !matches!(
                app.state(),
                State::Fetching { .. } | State::Paused { why: None, .. }
            )
        });
        (app.state(), server.gets().len())
    }

    #[test]
    fn answers_that_are_not_the_file() {
        let failed = |why| State::Paused {
            done: 0,
            total: 80_000,
            why: Some(why),
        };
        for status in [401, 403, 404, 410, 451] {
            let end = ends(move |_, _| Reply::Status(status, ""));
            assert_eq!(end, (failed(Why::Gone), 1), "{status}");
        }
        // A network's sign-in page.
        assert_eq!(ends(|_, _| Reply::Page), (failed(Why::Network), 1));
        assert_eq!(
            ends(|_, _| Reply::Status(500, "")),
            (failed(Why::Network), 5)
        );
        // Told to wait, it does, but not for ever.
        let slow = || Reply::Status(429, "Retry-After: 1\r\n");
        let (state, gets) = ends(move |_, _| slow());
        assert_eq!((state, gets), (failed(Why::Network), 0), "at the question");
        // Passing troubles pass.
        let (state, _) = ends(move |a, n| match n {
            0 | 1 => slow(),
            2..5 if !a.probe() => Reply::Status(503, ""),
            _ => Reply::File(model(0)),
        });
        assert_eq!(state, State::Ready);
    }

    #[test]
    fn a_file_that_did_not_arrive_intact_is_fetched_once_more() {
        let broken = State::Paused {
            done: 0,
            total: 80_000,
            why: Some(Why::Checksum),
        };
        // Of the right size but other bytes, and of another size.
        for wrong in [model(1), vec![0; 90_000]] {
            let file = wrong.clone();
            let (state, gets) = ends(move |_, _| Reply::File(file.clone()));
            let asked = if wrong.len() == 80_000 { 2 } else { 0 };
            assert_eq!((state, gets), (broken, asked));
            // Wrong once: the question for the size, and the file where
            // that one was right.
            let (state, _) = ends(move |_, n| match n < asked.max(1) {
                true => Reply::File(wrong.clone()),
                false => Reply::File(model(0)),
            });
            assert_eq!(state, State::Ready);
        }
    }

    #[test]
    fn a_line_that_drops_goes_on_while_each_try_brings_something() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::start(|_, _| Reply::Part(model(0), 10_000, false));
        let app = Bench::new(dir.path(), &server.url);
        app.install();
        let from: Vec<u64> = server.gets().iter().map(Asked::from).collect();
        assert_eq!(from, (0..8).map(|n| n * 10_000).collect::<Vec<_>>());
        // One that brings nothing is given up on.
        let dropped = ends(|_, _| Reply::Part(model(0), 0, false));
        assert_eq!(dropped.1, 5);
        // As is a server that makes it start over every other time: what only
        // comes again is no progress.
        let again = ends(|a, _| match a.range {
            Some((from, None)) if from > 0 => Reply::Status(416, ""),
            _ => Reply::Part(model(0), 30_000, false),
        });
        assert_eq!(again.1, 5);
    }

    #[test]
    fn no_room_is_full_and_what_cannot_be_written_is_not() {
        const MB: u64 = 1024 * 1024;
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        // The file, and 200 MB or what is to be kept free, whichever is more.
        for (keep, room) in [(0, 200 * MB), (512, 512 * MB)] {
            app.core.settings.write().min_free_space_mb = keep;
            *app.core.addons.room.lock() = Some(room + 79_999);
            app.get().unwrap();
            app.wait_why(Why::Full);
        }
        assert!(server.asked().is_empty());
        *app.core.addons.room.lock() = Some(512 * MB + 80_000);
        app.install();

        // A file where a folder belongs: freeing space would not help.
        let dir = tempfile::tempdir().unwrap();
        let app = Bench::new(dir.path(), &server.url);
        std::fs::create_dir_all(app.home()).unwrap();
        std::fs::write(app.home().join("1"), "").unwrap();
        app.get().unwrap();
        app.wait_why(Why::CannotWrite);
        // A folder where the note of what was installed belongs.
        std::fs::remove_dir_all(app.home()).unwrap();
        std::fs::create_dir_all(app.home().join(RECEIPT)).unwrap();
        app.get().unwrap();
        app.wait_why(Why::CannotWrite);
        std::fs::remove_dir_all(app.home()).unwrap();
        // A folder where the part belongs.
        std::fs::create_dir_all(app.part()).unwrap();
        app.get().unwrap();
        app.wait_why(Why::CannotWrite);
    }

    #[test]
    fn a_file_that_cannot_be_read_or_put_in_place_cannot_be_written() {
        let server = Server::serving(&model(0));
        // Gone when its hash is taken, and its name taken by a folder.
        for gone in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let app = Bench::new(dir.path(), &server.url);
            let (part, file) = (app.part(), app.file());
            let _step = crate::seam::testing::at("hash", dir.path().display(), move |path| {
                if path.ends_with(".part") {
                    match gone {
                        true => std::fs::remove_file(&part).unwrap(),
                        false => std::fs::create_dir_all(file.join("in the way")).unwrap(),
                    }
                }
            });
            app.get().unwrap();
            app.wait_why(Why::CannotWrite);
        }
    }

    #[test]
    fn the_installed_file_is_checked_once_a_run() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.install();
        app.leave();

        let hashes = Arc::new(Mutex::new(Vec::new()));
        let note = hashes.clone();
        let app = Bench::new(dir.path(), &server.url);
        let core = app.core.clone();
        let _step = crate::seam::testing::at("hash", dir.path().display(), move |_| {
            let info = core.addons.list().remove(0);
            note.lock().push((info.state, info.download));
        });
        assert_eq!(app.state(), State::Ready, "by its size");
        app.start();
        wait_until("the check", || app.tagger.model().is_some());
        assert_eq!(app.state(), State::Ready);
        app.set_on(false).unwrap();
        assert!(app.tagger.model().is_none());
        app.set_on(true).unwrap();
        assert_eq!(app.tagger.model(), Some(app.file()), "not checked again");
        assert_eq!(*hashes.lock(), [(State::Checking, 0)]);
    }

    #[test]
    fn a_file_that_is_wrong_or_missing_is_got_again() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.install();
        let file = app.file();
        app.leave();
        let damaged = State::Damaged { why: Damage::Files };
        // Other bytes of the same size show only when the hash is taken; a
        // wrong size shows at once.
        for (bytes, at_once) in [(model(1), State::Ready), (vec![0; 7], damaged)] {
            std::fs::write(&file, bytes).unwrap();
            let app = Bench::new(dir.path(), &server.url);
            assert_eq!(app.state(), at_once);
            app.start();
            app.wait(damaged);
            assert!(app.tagger.model().is_none());
            assert_eq!((app.info().download, app.info().kept), (80_000, true));
            let gets = server.gets().len();
            app.install();
            assert_eq!(server.gets().len(), gets + 1);
            assert_eq!(app.tagger.model(), Some(file.clone()));
            app.leave();
        }
        std::fs::remove_file(&file).unwrap();
        let missing = State::Damaged {
            why: Damage::Missing,
        };
        let app = Bench::new(dir.path(), &server.url);
        app.start();
        assert_eq!(app.state(), missing);
        app.install();
        app.leave();

        // Taken away just as it is checked.
        let app = Bench::new(dir.path(), &server.url);
        let taken = file.clone();
        let _step = crate::seam::testing::at("hash", dir.path().display(), move |_| {
            std::fs::remove_file(&taken).unwrap();
        });
        app.start();
        app.wait(missing);
    }

    #[test]
    fn a_repair_that_fails_says_why_and_keeps_the_switch() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.install();
        app.set_on(false).unwrap();
        std::fs::remove_file(app.file()).unwrap();
        server.now(|_, _| Reply::Status(404, ""));
        app.get().unwrap();
        app.wait_why(Why::Gone);
        assert!(app.info().kept && !app.info().on);
        server.now(|_, _| Reply::File(model(0)));
        app.install();
        assert!(!app.info().on, "switched off stays so");
        assert!(app.tagger.model().is_none());
    }

    #[test]
    fn what_was_checked_between_putting_in_place_and_noting_it_is_not_fetched_again() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.install();
        std::fs::remove_file(app.home().join(RECEIPT)).unwrap();
        assert_eq!(app.state(), State::Absent);
        let asked = server.asked().len();
        app.install();
        assert_eq!(server.asked().len(), asked);
        // And a note that cannot be read is as none.
        std::fs::write(app.home().join(RECEIPT), "{").unwrap();
        assert_eq!(app.state(), State::Absent);
    }

    #[test]
    fn a_new_version_in_the_list_is_fetched_only_on_request() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.install();
        let first = app.home().join("1");
        app.tagger.has_tags.store(true, Ordering::SeqCst);
        app.leave();

        // The same file under a new version: moved over.
        let app = Bench::listed(dir.path(), &server.url, 2, &model(0));
        app.start();
        assert_eq!(app.state(), State::UpdateThere);
        assert!(app.tagger.model().is_none() && app.info().kept);
        assert_eq!(app.info().installed, 80_000);
        assert!(app.core.addons.readable().is_some(), "tags stay readable");
        let asked = server.asked().len();
        app.install();
        assert_eq!(server.asked().len(), asked);
        assert!(app.file().ends_with("2/model.onnx") && !first.exists());
        app.set_on(false).unwrap();
        app.leave();

        // Another file: fetched, and a failure keeps the old one.
        server.now(|_, _| Reply::Status(404, ""));
        let app = Bench::listed(dir.path(), &server.url, 3, &model(3));
        app.get().unwrap();
        app.wait_why(Why::Gone);
        assert!(app.home().join("2/model.onnx").is_file() && app.info().kept);
        server.now(|_, _| Reply::File(model(3)));
        app.install();
        assert!(!app.home().join("2").exists() && !app.info().on);
    }

    #[test]
    fn switching_is_kept_in_every_state_but_removing() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        let both = |app: &Bench| {
            for on in [true, false] {
                app.set_on(on).unwrap();
                assert_eq!(app.info().on, on, "{:?}", app.state());
            }
        };
        both(&app); // absent
        app.half(&server);
        both(&app); // fetching
        app.core.addons.pause(ID).unwrap();
        both(&app); // paused
        server.now(|_, _| Reply::File(model(0)));
        app.install();
        both(&app); // ready
        std::fs::remove_file(app.file()).unwrap();
        both(&app); // damaged
        app.core.addons.addon.write().here = false;
        both(&app); // not here
        app.core.addons.addon.write().here = true;
        app.core.addons.addon.write().version = 2;
        both(&app); // update there
                    // Kept in the library for the next run.
        app.set_on(true).unwrap();
        app.core.addons.work_pause(ID, true).unwrap();
        app.leave();
        let app = Bench::new(dir.path(), &server.url);
        assert!(app.info().on);
        assert_eq!(*app.tagger.pauses.lock(), [true]);
        app.core.addons.work_pause(ID, false).unwrap();
        assert_eq!(*app.tagger.pauses.lock(), [true, false]);
        // A library that takes no more: the switch still holds for this run.
        app.core.store.fill("kv", true);
        app.set_on(false).unwrap();
        assert!(!app.info().on);
        let entries = app.core.log.entries();
        assert!(entries
            .iter()
            .any(|e| e.message == "The add-on's switches could not be saved"));
    }

    #[test]
    fn remove_deletes_the_add_on_and_what_it_found() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.install();
        app.core.addons.work_pause(ID, true).unwrap();
        app.tagger.has_tags.store(true, Ordering::SeqCst);
        app.tagger.size.store(10, Ordering::SeqCst);
        app.remove().unwrap();
        assert_eq!(app.state(), State::Absent);
        let info = app.info();
        assert!(!info.on && !info.kept && info.installed == 0);
        assert!(!app.home().parent().unwrap().exists(), "the folder too");
        assert_eq!(app.tagger.removed.load(Ordering::SeqCst), 1);
        assert!(app.tagger.model().is_none());
        assert_eq!(app.tagger.pauses.lock().last(), Some(&false));
        // Nothing to delete is fine, and a new Get switches on again.
        app.remove().unwrap();
        app.install();
        assert!(app.info().on);
    }

    #[test]
    fn remove_stops_a_download_and_a_check_first() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.half(&server);
        app.remove().unwrap();
        assert_eq!(app.state(), State::Absent);
        assert!(!app.home().exists());

        server.now(|_, _| Reply::File(model(0)));
        app.install();
        app.leave();
        // While the hash is being taken: the step holds it until the removal
        // is under way.
        let app = Bench::new(dir.path(), &server.url);
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let _step = crate::seam::testing::at("hash", dir.path().display(), move |_| {
            let _ = gate.lock().recv_timeout(Duration::from_secs(10));
        });
        app.start();
        assert_eq!(app.state(), State::Checking);
        // Nothing to pause or to get while it is checked.
        app.core.addons.pause(ID).unwrap();
        app.get().unwrap();
        assert_eq!(app.state(), State::Checking);
        let addons = app.core.addons.clone();
        let removing = std::thread::spawn(move || block(addons.remove(ID)));
        app.wait(State::Removing { stuck: false });
        release.send(()).unwrap();
        removing.join().unwrap().unwrap();
        assert_eq!(app.state(), State::Absent);
        assert!(app.tagger.model().is_none());
    }

    #[test]
    fn while_removing_nothing_else_happens() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.install();
        let (release, gate) = mpsc::channel::<()>();
        *app.tagger.gate.lock() = Some(gate);
        let addons = app.core.addons.clone();
        let removing = std::thread::spawn(move || block(addons.remove(ID)));
        app.wait(State::Removing { stuck: false });
        assert_eq!(app.get(), Err("busy".into()));
        assert_eq!(app.set_on(true), Err("busy".into()));
        assert_eq!(app.core.addons.work_pause(ID, true), Err("busy".into()));
        app.core.addons.pause(ID).unwrap();
        app.remove().unwrap();
        assert!(app.core.addons.readable().is_none(), "no tags meanwhile");
        release.send(()).unwrap();
        removing.join().unwrap().unwrap();
    }

    #[test]
    fn a_removal_that_fails_stays_until_it_is_done() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.install();
        app.tagger.stuck.store(true, Ordering::SeqCst);
        assert_eq!(app.remove(), Err("remove-failed".into()));
        let stuck = State::Removing { stuck: true };
        assert_eq!(app.state(), stuck);
        // Before all else, whatever the system or the list says.
        app.core.addons.addon.write().here = false;
        assert_eq!(app.state(), stuck);
        app.core.addons.addon.write().here = true;
        assert_eq!(app.get(), Err("busy".into()));
        assert_eq!(app.set_on(true), Err("busy".into()));
        app.core.addons.pause(ID).unwrap();
        assert!(app.core.addons.readable().is_none());
        assert_eq!(app.state(), stuck);
        assert_eq!(app.remove(), Err("remove-failed".into()));
        app.leave();

        // The next start finishes it, before anything else.
        let asked = server.asked().len();
        let app = Bench::new(dir.path(), &server.url);
        assert_eq!(app.state(), stuck);
        app.start();
        app.wait(State::Absent);
        assert_eq!(app.tagger.removed.load(Ordering::SeqCst), 1);
        assert_eq!(server.asked().len(), asked);
        assert!(!app.info().on);
    }

    #[cfg(windows)]
    #[test]
    fn a_file_held_open_cannot_be_removed() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.install();
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(app.file())
            .unwrap();
        assert_eq!(app.remove(), Err("remove-failed".into()));
        assert_eq!(app.state(), State::Removing { stuck: true });
        drop(held);
        app.remove().unwrap();
        assert_eq!(app.state(), State::Absent);
    }

    #[test]
    fn where_it_does_not_run_nothing_runs_and_leftovers_can_go() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.half(&server);
        app.leave();
        let asked = server.asked().len();
        let app = Bench::new(dir.path(), &server.url);
        app.core.addons.addon.write().here = false;
        app.start();
        assert_eq!(app.state(), State::NotHere);
        assert_eq!((app.info().download, app.info().installed), (0, 40_000));
        assert_eq!(app.get(), Err("not-supported".into()));
        assert_eq!(server.asked().len(), asked);
        app.remove().unwrap();
        assert_eq!((app.state(), app.info().installed), (State::NotHere, 0));
    }

    #[test]
    fn an_unknown_add_on_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let app = Bench::new(dir.path(), "http://127.0.0.1:0");
        let addons = &app.core.addons;
        let unknown = Err("unknown-addon".to_string());
        assert_eq!(block(async { addons.get("x") }), unknown);
        assert_eq!(addons.pause("x"), unknown);
        assert_eq!(addons.set_on("x", true), unknown);
        assert_eq!(addons.work_pause("x", true), unknown);
        assert_eq!(block(addons.remove("x")), unknown);
    }

    #[test]
    fn only_the_app_as_people_start_it_knows_the_real_address() {
        let dir = tempfile::tempdir().unwrap();
        let app = Bench::new(dir.path(), "http://127.0.0.1:0");
        assert_eq!(
            app.core.addons.origin.as_deref(),
            Some("http://127.0.0.1:0")
        );
        // Not even when asked to in a build of the tests.
        app.core.addons.use_real_address(true);
        assert!(!app.core.addons.real());
    }

    #[test]
    fn tags_are_read_while_switched_on() {
        let rig = rig();
        let tagger: Arc<Fake> = Default::default();
        rig.core.addons.attach(tagger.clone());
        let tags = json!({ "Forest": ["forest"], "moss": [] });
        let search = json!({ "query": "forest moss", "tags": tags });
        let found = json!({ "query": "x", "posts": ["p"], "tags": ["forest"] });
        let files = json!({ "ids": ["f"] });
        let nothing = |rig: &crate::testing::Rig| {
            let hits = rig.ok("library_search", search.clone());
            assert_eq!(hits["posts"], json!([[], []]));
            assert_eq!(
                rig.ok("library_found_in", found.clone())["p"]["seen"],
                json!([])
            );
            assert_eq!(rig.ok("ai_tags", files.clone()), json!({}));
        };
        nothing(&rig);
        rig.ok("addon_set_on", json!({ "id": ID, "on": true }));
        // Absent: what is there is still read.
        assert_eq!(rig.ok("addons_list", json!({}))[0]["state"], "absent");
        let hits = rig.ok("library_search", search.clone());
        assert_eq!(hits["posts"], json!([["post with forest"], []]));
        assert_eq!(
            rig.ok("library_found_in", found.clone())["p"]["seen"],
            json!(["forest"])
        );
        assert_eq!(rig.ok("ai_tags", files.clone()), json!({ "f": ["sketch"] }));
        // Without tags asked for, the tagger is not asked for posts.
        let plain = json!({ "query": "x", "posts": ["p"] });
        assert_eq!(rig.ok("library_found_in", plain)["p"]["seen"], json!([]));
        rig.ok("addon_set_on", json!({ "id": ID, "on": false }));
        nothing(&rig);
    }

    #[test]
    fn the_commands_reach_the_add_on() {
        let rig = rig();
        let server = Server::serving(&model(0));
        let tagger: Arc<Fake> = Default::default();
        list(&rig.core, 1, &model(0));
        rig.core.addons.attach(tagger.clone());
        let id = json!({ "id": ID });
        rig.ok("addon_pause", id.clone());
        // (The rig's own server has no such file.)
        rig.ok("addon_get", id.clone());
        wait_until("the end", || {
            rig.ok("addons_list", json!({}))[0]["why"] == "gone"
        });
        let paused = json!({ "id": ID, "paused": true });
        rig.ok("addon_work_pause", paused);
        assert_eq!(tagger.pauses.lock().last(), Some(&true));
        rig.ok("addon_remove", id.clone());
        assert_eq!(rig.ok("addons_list", json!({}))[0]["state"], "absent");
        assert_eq!(rig.fail("addon_get", json!({ "id": "x" })), "unknown-addon");
        drop(server);

        // The Library's files forgotten, their places are too: only once the
        // library has forgotten, or they would be listed again.
        let store = Arc::clone(&rig.core.store);
        let record = move || {
            let hash = "a".repeat(64);
            store.record_file(&hash, "patreon:7:1", "a.png", 1).unwrap();
        };
        let store = Arc::clone(&rig.core.store);
        *tagger.on_forget.lock() = Some(Box::new(move || {
            assert!(store.list_known_files_with_time().is_empty());
        }));
        record();
        rig.ok("clear_history", json!({ "alsoKnownFiles": false }));
        assert_eq!(tagger.forgotten.load(Ordering::SeqCst), 0);
        rig.ok("clear_history", json!({ "alsoKnownFiles": true }));
        record();
        rig.ok("forget_known", json!({}));
        assert_eq!(tagger.forgotten.load(Ordering::SeqCst), 2);
        // Reading the Library may show something new.
        rig.ok("library_media", json!({}));
        assert_eq!(tagger.kicks.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn the_window_is_told_of_changes_and_of_new_tags() {
        let dir = tempfile::tempdir().unwrap();
        let app = Bench::new(dir.path(), "http://127.0.0.1:0");
        let (lists, listed) = mpsc::channel();
        let (words, worded) = mpsc::channel();
        app.core.addons.listen(
            move |list| drop(lists.send((Instant::now(), list))),
            move || {
                let _ = words.send(Instant::now());
            },
        );
        let wait = Duration::from_secs(10);
        // A switch is told of at once, and what can be seen of the tags.
        app.set_on(true).unwrap();
        let (first, list) = listed.recv_timeout(wait).unwrap();
        assert!(list[0].on);
        worded.recv_timeout(wait).unwrap();
        // Many changes at once make no more than four lists a second.
        for _ in 0..50 {
            app.core.addons.changed();
        }
        let (second, _) = listed.recv_timeout(wait).unwrap();
        assert!(second - first >= Duration::from_millis(250));
        // The tagger's progress: the first word at once, the next after a
        // while, the last at the end of the round.
        while listed.recv_timeout(Duration::from_millis(400)).is_ok() {}
        while worded.try_recv().is_ok() {}
        app.tagger.works(1, 9);
        let told = worded.recv_timeout(wait).unwrap();
        app.tagger.works(2, 9);
        let next = worded.recv_timeout(wait).unwrap();
        let apart = next - told;
        assert!(apart >= Duration::from_millis(650), "{apart:?}");
        app.tagger.works(9, 9);
        worded.recv_timeout(wait).unwrap();
        app.tagger.works(9, 9);
        assert!(worded.recv_timeout(Duration::from_millis(500)).is_err());
    }

    #[test]
    fn events_reach_the_page_with_the_shape_it_reads() {
        let server = block(wiremock::MockServer::start());
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), &server.uri());
        let tagger: Arc<Fake> = Default::default();
        core.addons.attach(tagger.clone());
        let app = crate::testing::app();
        let lists = events(&app, "addons");
        let words = events(&app, "library-words");
        crate::wire(app.handle(), &core);
        block(async { core.addons.set_on(ID, true) }).unwrap();
        let list: Value = lists.recv_timeout(Duration::from_secs(10)).unwrap();
        let shape = json!([{
            "id": "ai-tags", "version": 1, "download": 378_536_310, "installed": 0,
            "license": "Apache-2.0", "source": "huggingface.co", "on": true,
            "kept": false, "work": null, "state": "absent",
        }]);
        assert_eq!(list, shape);
        words.recv_timeout(Duration::from_secs(10)).unwrap();
        core.shutdown();
        // The states and their fields, and the work.
        let state = |state: State| serde_json::to_value(state).unwrap();
        assert_eq!(
            state(State::Paused {
                done: 1,
                total: 2,
                why: Some(Why::CannotWrite)
            }),
            json!({ "state": "paused", "done": 1, "total": 2, "why": "cannotWrite" })
        );
        assert_eq!(state(State::UpdateThere), json!({ "state": "updateThere" }));
        let work = Work {
            done: 1,
            total: 2,
            failed: 0,
            waiting: Some(Wait::Downloads),
        };
        assert_eq!(
            serde_json::to_value(work).unwrap(),
            json!({ "done": 1, "total": 2, "failed": 0, "waiting": "downloads" })
        );
    }

    #[test]
    fn work_is_shown_while_it_is_switched_on() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        let app = Bench::new(dir.path(), &server.url);
        app.install();
        app.tagger.works(1, 2);
        assert_eq!(app.info().work.map(|w| w.done), Some(1));
        app.set_on(false).unwrap();
        assert_eq!(app.info().work, None);
    }

    #[test]
    fn the_tagger_is_taken_over_once_and_ended_once() {
        let dir = tempfile::tempdir().unwrap();
        let app = Bench::new(dir.path(), "http://127.0.0.1:0");
        let next: Arc<Fake> = Default::default();
        app.core.addons.attach(next.clone());
        assert_eq!(app.tagger.ended.load(Ordering::SeqCst), 1);
        app.core.shutdown();
        app.core.shutdown();
        assert_eq!(next.ended.load(Ordering::SeqCst), 1);
    }

    /// As people run it: seconds between tries, and no milliseconds.
    #[test]
    fn a_get_at_the_app_s_own_pace() {
        let dir = tempfile::tempdir().unwrap();
        let server = Server::serving(&model(0));
        // (Its settings, without a proxy, as the other tests have them.)
        core_in(dir.path(), &server.url).shutdown();
        let core = Core::new(crate::core::CoreOptions {
            data_dir: dir.path().join("data"),
            log_file: None,
            origin_override: Some(server.url.clone()),
            in_memory: false,
            fast_timing: false,
        })
        .unwrap();
        list(&core, 1, &model(0));
        core.addons.listen(|_| {}, || {});
        block(async { core.addons.get(ID) }).unwrap();
        wait_until("the file", || core.addons.list()[0].state == State::Ready);
        core.shutdown();
    }

    /// The app's own tagger answers through the same words.
    #[test]
    fn the_tagger_of_the_app_is_one_the_add_on_can_use() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), "http://127.0.0.1:0");
        let tagger: Arc<dyn Worker> = Tagger::start(&core);
        tagger.set_on_change(Box::new(|| {}));
        tagger.pause(true);
        tagger.pause(false);
        tagger.set_model(None);
        tagger.kick();
        tagger.forget_places();
        assert_eq!(tagger.work(), None);
        assert!(!tagger.has_tags());
        assert_eq!(tagger.size_on_disk(), 0);
        let none: [String; 0] = [];
        assert!(tagger.posts_with(&none).is_empty());
        assert!(tagger.of_files(&none).is_empty());
        assert!(tagger.of_posts(&none, &none).is_empty());
        tagger.remove_data().unwrap();
        tagger.shutdown();
    }
}
