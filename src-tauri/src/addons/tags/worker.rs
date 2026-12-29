//! What is looked at, when, and when not: one thread of low priority goes
//! through the pictures of the Library in rounds, newest posts first. A
//! picture that was looked at is not looked at again, wherever it is moved,
//! and after a restart a round goes on where it stopped.

use std::collections::{HashMap, HashSet};
use std::io::{ErrorKind, Result};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::filter::{self, Tags};
use super::{picture, store, Shared, Wait, Work};
use crate::core::Core;
use crate::gallery::{can_thumbnail, Gallery, MediaKind};
use crate::inside::Media;

/// A picture of the Library.
pub(super) struct Picture {
    pub id: String,
    pub post: String,
    /// Another one when the file changed.
    pub mark: String,
    pub media: Media,
}

impl Picture {
    fn place(&self) -> store::Place<'_> {
        (&self.id, &self.post, &self.mark)
    }
}

/// What the Library has now.
#[derive(Default)]
pub(super) struct Listed {
    /// Of the newest post first.
    pub pictures: Vec<Picture>,
    /// All posts, those without a picture too.
    pub posts: HashSet<String>,
}

/// Lists what is there. Blocking, and may take long.
pub(super) type Listing = Box<dyn FnOnce() -> Listed + Send>;

/// The app around the thread.
pub(super) trait Surroundings: Send {
    /// None when the app is going.
    fn list(&self) -> Option<Listing>;
    /// What has to be let through first, besides a pause.
    fn waiting(&mut self) -> Option<Wait>;
    /// Goes up when downloads finish.
    fn finished(&self) -> u64;
    fn warn(&self, message: &str, detail: String);
}

/// What gives scores for a picture: the model, or a made-up one in tests.
pub(super) trait Scorer: Send + Sync {
    /// None when `stop` was set meanwhile.
    fn scores(&self, rgb: &[u8], threads: usize, stop: &AtomicBool) -> Option<Vec<f32>>;
}

pub(super) type Open = Box<dyn Fn(&Path, &AtomicBool) -> Result<Box<dyn Scorer>> + Send>;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Scorer for super::model::Model {
    fn scores(&self, rgb: &[u8], threads: usize, stop: &AtomicBool) -> Option<Vec<f32>> {
        self.scores_unless(rgb, threads, stop)
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(super) fn open_model(path: &Path, stop: &AtomicBool) -> Result<Box<dyn Scorer>> {
    let model = super::model::Model::open_unless(path, stop)?;
    Ok(Box::new(model))
}

/// Phones have no such add-on.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub(super) fn open_model(_: &Path, _: &AtomicBool) -> Result<Box<dyn Scorer>> {
    Err(ErrorKind::Unsupported.into())
}

#[derive(Clone, Copy)]
pub(super) struct Timing {
    /// After the start of the app, before the first round.
    pub first: Duration,
    /// Between the starts of two rounds that new downloads asked for.
    pub between: Duration,
    /// The weights are freed after this long without a picture.
    pub idle: Duration,
    /// How often it looks whether it may go on.
    pub poll: Duration,
    /// After a round that could not go on; longer each time it happens again.
    pub retry: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            first: Duration::from_secs(30),
            between: Duration::from_secs(60),
            idle: Duration::from_secs(60),
            poll: Duration::from_secs(2),
            retry: Duration::from_secs(60),
        }
    }
}

/// The longest pause after trouble, in times of the first one.
const MOST_RETRY: u32 = 64;

/// How often the power supply is asked about.
const BATTERY_EVERY: Duration = Duration::from_secs(10);

pub(super) struct Library {
    core: Weak<Core>,
    on_battery: fn() -> bool,
    asked: Option<(Instant, bool)>,
}

impl Library {
    pub fn new(core: &Arc<Core>) -> Self {
        Self {
            core: Arc::downgrade(core),
            on_battery: crate::power::on_battery,
            asked: None,
        }
    }

    fn battery(&mut self) -> bool {
        match self.asked {
            Some((at, answer)) if at.elapsed() < BATTERY_EVERY => answer,
            _ => {
                let answer = (self.on_battery)();
                self.asked = Some((Instant::now(), answer));
                answer
            }
        }
    }
}

impl Surroundings for Library {
    fn list(&self) -> Option<Listing> {
        let core = self.core.upgrade()?;
        Some(Box::new(move || {
            let folder = core.settings().download_dir;
            pictures(crate::gallery::of_library(&core.store, folder))
        }))
    }

    fn waiting(&mut self) -> Option<Wait> {
        let core = self.core.upgrade()?;
        let engine = &core.engine;
        if engine.active_count() > 0
            || (!engine.pending_folders().is_empty() && engine.hold().is_none())
        {
            Some(Wait::Downloads)
        } else if core.at_work() {
            Some(Wait::Busy)
        } else {
            self.battery().then_some(Wait::Battery)
        }
    }

    fn finished(&self) -> u64 {
        let core = self.core.upgrade();
        core.map_or(0, |core| core.engine.finished_total())
    }

    fn warn(&self, message: &str, detail: String) {
        if let Some(core) = self.core.upgrade() {
            core.log.warn(message, Some(detail));
        }
    }
}

/// The pictures of the Library that can be looked at.
fn pictures(gallery: Gallery) -> Listed {
    let posts = gallery.posts.iter().map(|p| p.key.clone()).collect();
    let found: HashMap<String, Media> = gallery.found.into_iter().collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for post in gallery.posts {
        for file in post.files {
            let looks = file.kind == MediaKind::Image
                && can_thumbnail(Path::new(&file.name))
                && file.size <= picture::MOST_BYTES;
            if looks && seen.insert((file.hash.clone(), post.key.clone())) {
                let media = found.get(&file.hash).cloned();
                let changed = gallery.sizes.changed(Path::new(&file.path));
                out.push(Picture {
                    media: media.unwrap_or_else(|| Media::file(file.path)),
                    // (A recorded file keeps its id when it changes.)
                    mark: format!("{}|{}|{changed:?}", file.size, file.at),
                    id: file.hash,
                    post: post.key.clone(),
                });
            }
        }
    }
    Listed {
        pictures: out,
        posts,
    }
}

/// Half the processor's cores, three at most.
fn threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    (cores / 2).clamp(1, 3)
}

/// The calling thread gives way to everything else.
fn low_priority() {
    #[cfg(windows)]
    {
        const BELOW_NORMAL: i32 = -1;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetCurrentThread() -> isize;
            fn SetThreadPriority(thread: isize, priority: i32) -> i32;
        }
        // SAFETY: the handle stands for this thread.
        unsafe { SetThreadPriority(GetCurrentThread(), BELOW_NORMAL) };
    }
    // (On Linux this is the thread's own, not the whole program's.)
    #[cfg(target_os = "linux")]
    // SAFETY: takes numbers only.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
    #[cfg(target_os = "macos")]
    // SAFETY: takes numbers only.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
}

/// The model, while it is in memory, and the threads it is worked out on.
struct Loaded {
    path: PathBuf,
    scorer: Box<dyn Scorer>,
    pool: rayon::ThreadPool,
    used: Instant,
}

/// What became of one picture.
enum Looked {
    /// A content that was looked at before.
    Known(String),
    /// What was found in a content, or that it could not be looked at.
    New(String, Tags, bool),
    /// The file cannot be read now; it is not noted.
    Gone,
    /// The round is over: stopped, or without a model.
    Stopped,
}

pub(super) struct Worker {
    shared: Arc<Shared>,
    around: Box<dyn Surroundings>,
    open: Open,
    timing: Timing,
    loaded: Option<Loaded>,
    /// What the last round was made for.
    generation: u64,
    finished: u64,
    round_at: Instant,
    /// Rounds in a row that could not go on, and until when it rests.
    fails: u32,
    rest: Instant,
}

impl Worker {
    pub fn new(
        shared: Arc<Shared>,
        around: Box<dyn Surroundings>,
        open: Open,
        timing: Timing,
    ) -> Self {
        Self {
            shared,
            around,
            open,
            timing,
            loaded: None,
            generation: 0,
            finished: 0,
            round_at: Instant::now(),
            fails: 0,
            rest: Instant::now(),
        }
    }

    pub fn run(mut self) {
        low_priority();
        let started = Instant::now();
        while let Some((generation, model)) = self.next(started + self.timing.first) {
            self.round(generation, &model);
        }
    }

    /// Waits for the next round: at once for a new model, a while after the
    /// last for new downloads or to try again. None when the app is going.
    fn next(&mut self, first: Instant) -> Option<(u64, PathBuf)> {
        let shared = Arc::clone(&self.shared);
        loop {
            // (Asked without the lock: it may be the last to hold the app.)
            let finished = self.around.finished();
            let mut control = shared.control.lock();
            if control.quit {
                return None;
            }
            self.unload(control.model.as_deref());
            let mut wait = self.timing.poll;
            if let Some(model) = &control.model {
                let fresh = control.generation != self.generation;
                let again = control.trouble && !control.paused;
                if fresh || control.kick || again || finished != self.finished {
                    let spaced = match fresh {
                        true => first,
                        false => first
                            .max(self.round_at + self.timing.between)
                            .max(self.rest),
                    };
                    let now = Instant::now();
                    if now >= spaced {
                        let round = (control.generation, model.clone());
                        control.kick = false;
                        if fresh {
                            (self.fails, self.rest) = (0, now);
                        }
                        self.generation = control.generation;
                        self.finished = finished;
                        self.round_at = now;
                        return Some(round);
                    }
                    wait = wait.min(spaced - now);
                }
            }
            shared.wake.wait_for(&mut control, wait);
        }
    }

    /// Frees the weights when they are not those wanted, or lie idle.
    fn unload(&mut self, wanted: Option<&Path>) {
        let idle = self.timing.idle;
        let keep = |l: &Loaded| wanted == Some(l.path.as_path()) && l.used.elapsed() < idle;
        if !self.loaded.as_ref().is_some_and(keep) {
            self.loaded = None;
        }
    }

    fn over(&self, generation: u64) -> bool {
        let control = self.shared.control.lock();
        control.quit || control.generation != generation
    }

    /// Waits while something that `counts` is in the way, and says what. False
    /// when the round is over.
    fn clear(&mut self, generation: u64, counts: fn(Wait) -> bool) -> bool {
        loop {
            let around = self.around.waiting();
            let (wait, changed) = {
                let mut control = self.shared.control.lock();
                if control.quit || control.generation != generation {
                    return false;
                }
                let paused = control.paused.then_some(Wait::Paused);
                let wait = paused.or(around).filter(|w| counts(*w));
                let before = control.work.and_then(|w| w.waiting);
                // (What it waits for says more than what was wrong before.)
                control.trouble &= wait.is_none();
                if wait.is_some() || control.work.is_some() {
                    control.work.get_or_insert_default().waiting = wait;
                }
                if wait.is_none() && control.work.is_some_and(|w| w.total == 0) {
                    // Nothing was counted yet.
                    control.work = None;
                }
                (wait, before != wait)
            };
            if changed {
                self.shared.changed();
            }
            if wait.is_none() {
                return true;
            }
            let idle = self.timing.idle;
            if self
                .loaded
                .as_ref()
                .is_some_and(|l| l.used.elapsed() >= idle)
            {
                self.loaded = None;
            }
            let mut control = self.shared.control.lock();
            if !control.quit && control.generation == generation {
                let wait = self.timing.poll;
                self.shared.wake.wait_for(&mut control, wait);
            }
        }
    }

    /// This round cannot go on: says so, and rests before the next.
    fn trouble(&mut self, generation: u64) {
        {
            let mut control = self.shared.control.lock();
            if control.quit || control.generation != generation {
                return;
            }
            control.trouble = true;
        }
        let times = 1 << self.fails.min(MOST_RETRY.ilog2());
        self.fails += 1;
        self.rest = Instant::now() + self.timing.retry * times;
        self.shared.changed();
    }

    /// It goes on after trouble.
    fn fine(&self, generation: u64) {
        let was = {
            let mut control = self.shared.control.lock();
            control.generation == generation && std::mem::take(&mut control.trouble)
        };
        if was {
            self.shared.changed();
        }
    }

    /// Makes the listing on a thread of its own, so the app can end while a
    /// slow drive is being read.
    fn list(&self, generation: u64) -> Option<Listed> {
        let listing = self.around.list()?;
        let (send, receive) = channel();
        std::thread::spawn(move || {
            low_priority();
            let _ = send.send(listing());
        });
        loop {
            match receive.recv_timeout(self.timing.poll.min(Duration::from_millis(100))) {
                Ok(list) => return Some(list),
                Err(RecvTimeoutError::Timeout) if !self.over(generation) => {}
                Err(_) => return None,
            }
        }
    }

    /// Asks or changes the store, while the round is still wanted. A file
    /// that cannot be used now is tried again after a rest.
    fn with_store<T>(
        &mut self,
        generation: u64,
        ask: impl FnOnce(&mut store::Store) -> store::Result<T>,
    ) -> Option<T> {
        let answer = {
            let mut store = self.shared.store.lock();
            if self.over(generation) {
                return None;
            }
            let answer = ask(&mut store);
            if answer.is_err() {
                // (Opened anew the next time: it may be damaged or was away.)
                store.close();
            }
            answer
        };
        match answer {
            Ok(answer) => Some(answer),
            Err(e) => {
                self.around
                    .warn("AI tags cannot be saved now", e.to_string());
                self.trouble(generation);
                None
            }
        }
    }

    fn report(&self, generation: u64, mut work: Work) {
        {
            let mut control = self.shared.control.lock();
            if control.generation != generation {
                return;
            }
            work.waiting = control.paused.then_some(Wait::Paused);
            control.work = Some(work);
        }
        self.shared.changed();
    }

    /// Goes through the Library once.
    fn round(&mut self, generation: u64, model: &Path) {
        // While files are moved, a listing would see half of them.
        if !self.clear(generation, |wait| wait == Wait::Busy) {
            return;
        }
        // The store first: without it there is nothing to list for.
        let kept = self.with_store(generation, |store| Ok((store.known()?, store.looked()?)));
        let Some((mut known, mut looked)) = kept else {
            return;
        };
        let Some(Listed { pictures, posts }) = self.list(generation) else {
            // (Nothing when the round is over.)
            self.trouble(generation);
            return;
        };
        let listed = pictures.iter().map(Picture::place).collect();
        let pruned = self.with_store(generation, |store| store.prune(&listed, &posts));
        if pruned.is_none() {
            return;
        }
        let mut work = Work {
            total: pictures.len() as u64,
            ..Default::default()
        };
        let (mut before, mut left) = (Vec::new(), Vec::new());
        for p in &pictures {
            let content = content_of(&known, p);
            match content.and_then(|c| Some((c, *looked.get(c)?))) {
                Some((content, failed)) => {
                    before.push((p.place(), content.as_str()));
                    work.done += 1;
                    work.failed += u64::from(failed);
                }
                None => left.push(p),
            }
        }
        if self
            .with_store(generation, |store| store.note(&before))
            .is_none()
        {
            return;
        }
        self.report(generation, work);
        for p in left {
            if !self.clear(generation, |_| true) {
                return;
            }
            let place = p.place();
            let (content, failed) = match self.look(generation, model, p, &known, &looked) {
                Looked::Known(content) => {
                    let file = [(place, content.as_str())];
                    if self
                        .with_store(generation, |store| store.note(&file))
                        .is_none()
                    {
                        return;
                    }
                    let failed = looked[&content];
                    (content, failed)
                }
                Looked::New(content, tags, failed) => {
                    let record =
                        |store: &mut store::Store| store.record(place, &content, &tags, failed);
                    if self.with_store(generation, record).is_none() {
                        return;
                    }
                    (content, failed)
                }
                Looked::Gone => {
                    work.total -= 1;
                    self.report(generation, work);
                    continue;
                }
                Looked::Stopped => return,
            };
            // (Another picture of this round may have the same file.)
            known.insert(p.id.clone(), (p.mark.clone(), content.clone()));
            looked.insert(content, failed);
            work.done += 1;
            work.failed += u64::from(failed);
            self.report(generation, work);
        }
        self.fails = 0;
        self.fine(generation);
        self.report(generation, work);
    }

    fn look(
        &mut self,
        generation: u64,
        model: &Path,
        p: &Picture,
        known: &Known,
        looked: &HashMap<String, bool>,
    ) -> Looked {
        if let Some(content) = content_of(known, p).filter(|c| looked.contains_key(*c)) {
            return Looked::Known(content.clone());
        }
        let Some(bytes) = read(&p.media) else {
            return Looked::Gone;
        };
        let content = hex::encode(Sha256::digest(&bytes));
        if looked.contains_key(&content) {
            return Looked::Known(content);
        }
        let none = |content| Looked::New(content, Tags::default(), false);
        let failed = |content| Looked::New(content, Tags::default(), true);
        let rgb = match guarded(|| picture::prepare(&bytes)) {
            Some(Ok(Some(rgb))) => rgb,
            Some(Ok(None)) => return none(content),
            _ => return failed(content),
        };
        drop(bytes);
        if !self.load(generation, model) {
            return Looked::Stopped;
        }
        {
            // Under the lock, so a stop that comes now is not undone.
            let control = self.shared.control.lock();
            if control.quit || control.generation != generation {
                return Looked::Stopped;
            }
            self.shared.stop.store(false, Ordering::Relaxed);
        }
        let stop = &self.shared.stop;
        let scored = self.loaded.as_mut().and_then(|loaded| {
            loaded.used = Instant::now();
            let (scorer, threads) = (&loaded.scorer, loaded.pool.current_num_threads());
            let scored = guarded(|| loaded.pool.install(|| scorer.scores(&rgb, threads, stop)));
            loaded.used = Instant::now();
            scored
        });
        match scored {
            // (The scores are gone once they are filtered.)
            Some(Some(scores)) => Looked::New(content, filter::filter(&scores), false),
            Some(None) => Looked::Stopped,
            None => failed(content),
        }
    }

    /// Takes the model into memory, when it is not. False when that was
    /// stopped or cannot be done.
    fn load(&mut self, generation: u64, model: &Path) -> bool {
        if self.loaded.as_ref().is_some_and(|l| l.path == model) {
            self.fine(generation);
            return true;
        }
        {
            let control = self.shared.control.lock();
            if control.quit || control.generation != generation {
                return false;
            }
            self.shared.stop.store(false, Ordering::Relaxed);
        }
        let opened = guarded(|| {
            let scorer = (self.open)(model, &self.shared.stop)?;
            let pool = rayon::ThreadPoolBuilder::new()
                .num_threads(threads())
                .thread_name(|i| format!("ai-tags-{i}"))
                .start_handler(|_| low_priority())
                .build()
                .expect("threads can be started");
            Ok::<_, std::io::Error>((scorer, pool))
        });
        match opened {
            Some(Ok((scorer, pool))) => {
                self.loaded = Some(Loaded {
                    path: model.to_path_buf(),
                    scorer,
                    pool,
                    used: Instant::now(),
                });
                self.fine(generation);
                true
            }
            Some(Err(e)) => {
                if e.kind() != ErrorKind::Interrupted {
                    self.around
                        .warn("AI tags: the model cannot be read", e.to_string());
                    self.trouble(generation);
                }
                false
            }
            None => {
                self.trouble(generation);
                false
            }
        }
    }
}

/// The files noted before, by their ids: their marks and contents.
type Known = HashMap<String, (String, String)>;

/// The content of a picture that was noted and did not change since.
fn content_of<'a>(known: &'a Known, p: &Picture) -> Option<&'a String> {
    let (mark, content) = known.get(&p.id)?;
    (*mark == p.mark).then_some(content)
}

/// What a file holds, when it can be read now and is not too big.
fn read(media: &Media) -> Option<Vec<u8>> {
    let size = media.size().ok()?;
    if size > picture::MOST_BYTES {
        return None;
    }
    media.whole().ok()
}

/// Runs what may panic on a picture nobody foresaw: that must never harm the
/// app. None when it did.
fn guarded<T>(work: impl FnOnce() -> T) -> Option<T> {
    catch_unwind(AssertUnwindSafe(work)).ok()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use image::{ImageFormat, Rgb, RgbImage};
    use parking_lot::Mutex;

    use super::super::filter::OUTPUTS;
    use super::super::tables::TABLE;
    use super::super::Tagger;
    use super::*;
    use crate::jobs::model::{JobRequest, PostRef};
    use crate::testing::{core_in, wait_until};

    fn tag(n: usize) -> String {
        TABLE[n].1.to_string()
    }

    // What the made-up model sees in the middle of a picture.
    const RED: [u8; 3] = [200, 0, 0];
    const GREEN: [u8; 3] = [0, 200, 0];
    const BLUE: [u8; 3] = [0, 0, 200];
    /// It panics at this one, and waits to be stopped at that one.
    const PANICS: [u8; 3] = [200, 0, 200];
    const HANGS: [u8; 3] = [200, 200, 0];

    #[derive(Default)]
    struct Seen {
        opened: AtomicUsize,
        scored: AtomicUsize,
        hanging: AtomicBool,
        /// What opening the model says instead of working.
        refuse: Mutex<Option<ErrorKind>>,
        /// The first colour of every picture scored.
        order: Mutex<Vec<[u8; 3]>>,
        /// Paused while the next picture is worked out.
        pause: Mutex<Option<std::sync::Weak<Tagger>>>,
    }

    struct Fake(Arc<Seen>);

    impl Scorer for Fake {
        fn scores(&self, rgb: &[u8], threads: usize, stop: &AtomicBool) -> Option<Vec<f32>> {
            assert!((1..=3).contains(&threads));
            let middle = (224 * 448 + 224) * 3;
            let colour = [rgb[middle], rgb[middle + 1], rgb[middle + 2]];
            self.0.scored.fetch_add(1, Ordering::SeqCst);
            self.0.order.lock().push(colour);
            if let Some(tagger) = self.0.pause.lock().take().and_then(|t| t.upgrade()) {
                tagger.pause(true);
            }
            assert_ne!(colour, PANICS, "a picture nobody foresaw");
            if colour == HANGS {
                self.0.hanging.store(true, Ordering::SeqCst);
                wait_until("stopped", || stop.load(Ordering::SeqCst));
                return None;
            }
            let mut scores = vec![0.0; OUTPUTS];
            scores[0] = 1.0;
            let n = [RED, GREEN, BLUE].iter().position(|c| *c == colour);
            scores[usize::from(TABLE[n.unwrap_or(3)].0)] = 1.0;
            Some(scores)
        }
    }

    fn opener(seen: &Arc<Seen>) -> Open {
        let seen = Arc::clone(seen);
        Box::new(move |path, _| {
            seen.opened.fetch_add(1, Ordering::SeqCst);
            assert!(!path.ends_with("panic"), "a model nobody foresaw");
            if let Some(kind) = *seen.refuse.lock() {
                return Err(kind.into());
            }
            Ok(Box::new(Fake(Arc::clone(&seen))) as Box<dyn Scorer>)
        })
    }

    #[derive(Default)]
    struct World {
        pictures: Vec<(String, String, Media)>,
        /// Posts besides those of the pictures.
        posts: Vec<String>,
        /// Goes up when the files changed on the disk.
        changed: u32,
        waiting: Option<Wait>,
        finished: u64,
        gone: bool,
        listings: usize,
        warnings: Vec<String>,
        /// The listing does not come back while this is so.
        slow: bool,
        /// The listing panics.
        broken: bool,
    }

    struct Around(Arc<Mutex<World>>);

    impl Surroundings for Around {
        fn list(&self) -> Option<Listing> {
            if self.0.lock().gone {
                return None;
            }
            let world = Arc::clone(&self.0);
            Some(Box::new(move || {
                world.lock().listings += 1;
                wait_until("the drive", || !world.lock().slow);
                assert!(!world.lock().broken, "a drive nobody foresaw");
                let world = world.lock();
                let picture = |(id, post, media): &(String, String, Media)| Picture {
                    id: id.clone(),
                    post: post.clone(),
                    mark: world.changed.to_string(),
                    media: media.clone(),
                };
                let of_pictures = world.pictures.iter().map(|p| &p.1);
                Listed {
                    pictures: world.pictures.iter().map(picture).collect(),
                    posts: of_pictures.chain(&world.posts).cloned().collect(),
                }
            }))
        }

        fn waiting(&mut self) -> Option<Wait> {
            self.0.lock().waiting
        }

        fn finished(&self) -> u64 {
            self.0.lock().finished
        }

        fn warn(&self, message: &str, _: String) {
            self.0.lock().warnings.push(message.to_string());
        }
    }

    fn fast() -> Timing {
        Timing {
            first: Duration::ZERO,
            between: Duration::from_millis(30),
            idle: Duration::from_secs(60),
            poll: Duration::from_millis(5),
            retry: Duration::from_millis(20),
        }
    }

    struct Rig {
        dir: tempfile::TempDir,
        world: Arc<Mutex<World>>,
        seen: Arc<Seen>,
        changes: Arc<AtomicUsize>,
        tagger: Arc<Tagger>,
    }

    impl Rig {
        fn new() -> Rig {
            Rig::with(fast())
        }

        fn with(timing: Timing) -> Rig {
            let dir = tempfile::tempdir().unwrap();
            let world: Arc<Mutex<World>> = Default::default();
            let seen: Arc<Seen> = Default::default();
            let tagger = Tagger::with(
                dir.path(),
                Box::new(Around(Arc::clone(&world))),
                opener(&seen),
                timing,
            );
            let changes: Arc<AtomicUsize> = Default::default();
            let count = Arc::clone(&changes);
            tagger.set_on_change(Box::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }));
            Rig {
                dir,
                world,
                seen,
                changes,
                tagger,
            }
        }

        /// A picture of one colour, in the post.
        fn picture(&self, name: &str, post: &str, colour: [u8; 3]) {
            let mut bytes = std::io::Cursor::new(Vec::new());
            RgbImage::from_pixel(120, 120, Rgb(colour))
                .write_to(&mut bytes, ImageFormat::Png)
                .unwrap();
            self.file(name, post, &bytes.into_inner());
        }

        fn file(&self, name: &str, post: &str, bytes: &[u8]) {
            let path = self.dir.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            let file = (name.to_string(), post.to_string(), Media::file(path));
            self.world.lock().pictures.push(file);
        }

        fn model(&self) -> Option<PathBuf> {
            Some(self.dir.path().join("model.onnx"))
        }

        fn on(&self) {
            self.tagger.set_model(self.model());
        }

        fn work(&self) -> Work {
            self.tagger.work().unwrap_or_default()
        }

        fn done(&self, done: u64, total: u64) {
            let reached = |w: Work| (w.done, w.total, w.waiting) == (done, total, None);
            wait_until("done", || self.tagger.work().is_some_and(reached));
        }

        fn scored(&self) -> usize {
            self.seen.scored.load(Ordering::SeqCst)
        }

        fn tags(&self, id: &str) -> Vec<String> {
            let mut all = self.tagger.of_files(&[id.to_string()]);
            all.remove(id).unwrap_or_default()
        }

        fn posts(&self, n: usize) -> Vec<String> {
            let mut posts: Vec<String> = self.tagger.posts_with(&[tag(n)]).into_iter().collect();
            posts.sort();
            posts
        }
    }

    #[test]
    fn pictures_get_tags_in_the_order_of_the_library() {
        let rig = Rig::new();
        rig.picture("new.png", "p2", GREEN);
        rig.picture("old.png", "p1", RED);
        assert_eq!(rig.tagger.work(), None);
        assert!(!rig.tagger.has_tags());
        assert_eq!(rig.tagger.size_on_disk(), 0);
        rig.on();
        rig.on();
        rig.done(2, 2);
        assert_eq!(*rig.seen.order.lock(), [GREEN, RED]);
        assert_eq!(rig.tags("old.png"), [tag(0)]);
        assert_eq!(rig.tags("new.png"), [tag(1)]);
        assert_eq!(rig.posts(0), ["p1"]);
        assert_eq!(rig.posts(2), [""; 0]);
        assert!(rig
            .tagger
            .posts_with(&["loli".into(), "".into()])
            .is_empty());
        let posts = ["p1".to_string(), "p2".to_string()];
        let found = rig.tagger.of_posts(&posts, &[tag(1), "nothing".into()]);
        assert_eq!(found.len(), 1);
        assert_eq!(found["p2"], [tag(1)]);
        assert!(rig.tagger.has_tags() && rig.tagger.size_on_disk() > 0);
        assert!(rig.changes.load(Ordering::SeqCst) >= 3);
        assert_eq!(rig.work().failed, 0);
        // Switched off: no progress to show, what was found stays.
        rig.tagger.set_model(None);
        assert_eq!(rig.tagger.work(), None);
        assert_eq!(rig.tags("old.png"), [tag(0)]);
        rig.tagger.shutdown();
        rig.tagger.shutdown();
    }

    #[test]
    fn a_picture_is_looked_at_once_also_after_a_restart() {
        let rig = Rig::new();
        rig.picture("a.png", "p1", RED);
        // The same file twice in one round, the second under another name.
        rig.picture("copy.png", "p2", RED);
        rig.on();
        rig.done(2, 2);
        assert_eq!(rig.scored(), 1);
        assert_eq!(rig.posts(0), ["p1", "p2"]);
        rig.tagger.shutdown();

        // A new start on the same folder; a file was moved meanwhile.
        let seen: Arc<Seen> = Default::default();
        rig.world.lock().pictures[0].0 = "moved.png".into();
        rig.picture("b.png", "p3", BLUE);
        let again = Tagger::with(
            rig.dir.path(),
            Box::new(Around(Arc::clone(&rig.world))),
            opener(&seen),
            fast(),
        );
        again.set_model(rig.model());
        wait_until("done", || again.work().is_some_and(|w| w.done == 3));
        assert_eq!(seen.scored.load(Ordering::SeqCst), 1);
        assert_eq!(again.of_files(&["moved.png".into()]).len(), 1);
        assert!(again.of_files(&["a.png".into()]).is_empty());
    }

    #[test]
    fn downloads_and_new_files_bring_another_round() {
        let rig = Rig::new();
        rig.on();
        rig.done(0, 0);
        assert_eq!(
            rig.seen.opened.load(Ordering::SeqCst),
            0,
            "nothing to look at"
        );
        rig.picture("a.png", "p", RED);
        rig.tagger.kick();
        rig.done(1, 1);
        rig.picture("b.png", "p", GREEN);
        rig.world.lock().finished += 1;
        rig.done(2, 2);
        assert_eq!(rig.world.lock().listings, 3);
        // A gone app is not listed.
        rig.world.lock().gone = true;
        rig.tagger.kick();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(rig.world.lock().listings, 3);
    }

    #[test]
    fn it_waits_and_says_for_what() {
        let rig = Rig::new();
        rig.picture("a.png", "p", RED);
        // While files are moved, not even the list is made.
        rig.world.lock().waiting = Some(Wait::Busy);
        rig.on();
        wait_until("busy", || rig.work().waiting == Some(Wait::Busy));
        assert_eq!(rig.world.lock().listings, 0);
        // While it lists it does not say that there are none.
        rig.world.lock().slow = true;
        rig.world.lock().waiting = None;
        wait_until("listing", || rig.world.lock().listings == 1);
        assert_eq!(rig.tagger.work(), None);
        rig.world.lock().slow = false;
        for wait in [Wait::Downloads, Wait::Battery] {
            rig.world.lock().waiting = Some(wait);
            wait_until("waiting", || rig.work().waiting == Some(wait));
        }
        assert_eq!((rig.work().done, rig.work().total), (0, 1));
        // A pause comes first.
        rig.tagger.pause(true);
        rig.tagger.pause(true);
        assert_eq!(rig.work().waiting, Some(Wait::Paused));
        rig.world.lock().waiting = None;
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(rig.work().waiting, Some(Wait::Paused));
        assert_eq!(rig.scored(), 0);
        rig.tagger.pause(false);
        rig.done(1, 1);
        // Paused when nothing is left says so too, also after a new round.
        rig.tagger.pause(true);
        assert_eq!(rig.work().waiting, Some(Wait::Paused));
        rig.tagger.kick();
        wait_until("listed", || rig.world.lock().listings == 2);
        wait_until("paused", || rig.work().waiting == Some(Wait::Paused));
        rig.tagger.pause(false);
        rig.done(1, 1);
    }

    #[test]
    fn the_weights_are_freed_when_idle_or_while_it_waits() {
        let mut timing = fast();
        timing.idle = Duration::from_millis(40);
        let rig = Rig::with(timing);
        rig.picture("a.png", "p", RED);
        rig.picture("b.png", "p", GREEN);
        rig.on();
        rig.done(2, 2);
        assert_eq!(rig.seen.opened.load(Ordering::SeqCst), 1);
        std::thread::sleep(Duration::from_millis(150));
        rig.picture("c.png", "p", BLUE);
        rig.tagger.kick();
        rig.done(3, 3);
        assert_eq!(rig.seen.opened.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_pause_mid_round_frees_the_weights_and_switching_off_ends_it() {
        let mut timing = fast();
        timing.idle = Duration::from_millis(20);
        let rig = Rig::with(timing);
        rig.picture("a.png", "p", RED);
        rig.picture("b.png", "p", GREEN);
        rig.picture("c.png", "p", BLUE);
        *rig.seen.pause.lock() = Some(Arc::downgrade(&rig.tagger));
        rig.on();
        // The one being worked out is finished.
        wait_until("paused", || rig.work().done == 1);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!((rig.scored(), rig.work().waiting), (1, Some(Wait::Paused)));
        *rig.seen.pause.lock() = Some(Arc::downgrade(&rig.tagger));
        rig.tagger.pause(false);
        wait_until("paused", || rig.work().done == 2);
        assert_eq!(rig.seen.opened.load(Ordering::SeqCst), 2, "freed meanwhile");
        // Switched off while it waits with a picture left.
        rig.tagger.set_model(None);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(rig.scored(), 2);
    }

    #[test]
    fn a_file_of_two_posts_is_read_once_and_old_rules_are_redone() {
        let rig = Rig::new();
        rig.picture("a.png", "p1", RED);
        let same = rig.world.lock().pictures[0].clone();
        rig.world
            .lock()
            .pictures
            .push((same.0, "p2".into(), same.2));
        rig.on();
        rig.done(2, 2);
        assert_eq!(rig.scored(), 1);
        assert_eq!(rig.posts(0), ["p1", "p2"]);
        // The same file under another post: nothing is read or worked out.
        rig.world.lock().posts.push("p2".into());
        rig.world.lock().pictures[1].1 = "p3".into();
        rig.tagger.kick();
        wait_until("moved", || rig.posts(0) == ["p1", "p3"]);
        assert_eq!(rig.scored(), 1);

        // Tags made by other rules are not shown, and made again.
        let conn = rusqlite::Connection::open(rig.dir.path().join("aitags.db")).unwrap();
        conn.execute_batch("UPDATE tags SET model = 'older'; UPDATE looked SET model = 'older';")
            .unwrap();
        assert!(rig.tags("a.png").is_empty());
        rig.tagger.kick();
        wait_until("again", || rig.tags("a.png") == [tag(0)]);
        assert_eq!(rig.scored(), 2);
    }

    /// A store that does not answer as its tables were made.
    #[test]
    fn a_round_ends_at_whatever_read_fails() {
        for (broken, mended) in [
            ("ALTER TABLE pictures RENAME COLUMN id TO x", "ALTER TABLE pictures RENAME COLUMN x TO id"),
            (
                "CREATE TRIGGER refuse BEFORE DELETE ON pictures BEGIN SELECT RAISE(ABORT, 'refused'); END",
                "DROP TRIGGER refuse",
            ),
            ("ALTER TABLE looked RENAME COLUMN failed TO x", "ALTER TABLE looked RENAME COLUMN x TO failed"),
        ] {
            let rig = Rig::new();
            rig.picture("a.png", "p", RED);
            rig.picture("b.png", "p", GREEN);
            rig.on();
            rig.done(2, 2);
            let conn = rusqlite::Connection::open(rig.dir.path().join("aitags.db")).unwrap();
            conn.execute_batch(broken).unwrap();
            // One file less: its row is to be forgotten.
            rig.world.lock().pictures.pop();
            rig.tagger.kick();
            wait_until("warned", || !rig.world.lock().warnings.is_empty());
            conn.execute_batch(mended).unwrap();
            rig.done(1, 1);
        }
    }

    #[test]
    fn a_picture_that_cannot_be_looked_at_does_no_harm() {
        let rig = Rig::new();
        rig.picture("panics.png", "p", PANICS);
        rig.file("broken.png", "p", b"no picture");
        rig.picture("gone.png", "p", BLUE);
        std::fs::remove_file(rig.dir.path().join("gone.png")).unwrap();
        // Too long to judge: not asked about.
        let mut strip = std::io::Cursor::new(Vec::new());
        RgbImage::from_pixel(100, 900, Rgb(RED))
            .write_to(&mut strip, ImageFormat::Png)
            .unwrap();
        rig.file("strip.png", "p", &strip.into_inner());
        rig.picture("fine.png", "p", GREEN);
        rig.on();
        rig.done(4, 4);
        assert_eq!(rig.work().failed, 2);
        assert_eq!(rig.scored(), 2);
        assert!(rig.tags("panics.png").is_empty());
        assert!(rig.tags("strip.png").is_empty());
        assert_eq!(rig.tags("fine.png"), [tag(1)]);
        // Noted, so not tried again; the one that was gone is.
        rig.picture("gone.png", "q", BLUE);
        rig.world.lock().pictures.remove(2);
        rig.tagger.kick();
        rig.done(5, 5);
        assert_eq!(rig.work().failed, 2);
        assert_eq!(rig.scored(), 3);
    }

    #[test]
    fn a_big_file_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.png");
        std::fs::File::create(&path)
            .unwrap()
            .set_len(picture::MOST_BYTES + 1)
            .unwrap();
        assert_eq!(read(&Media::file(&path)), None);
        assert_eq!(read(&Media::file(dir.path().join("none"))), None);
    }

    #[test]
    fn a_model_that_cannot_be_opened_ends_the_round() {
        let rig = Rig::new();
        rig.picture("a.png", "p", RED);
        *rig.seen.refuse.lock() = Some(ErrorKind::InvalidData);
        rig.on();
        wait_until("warned", || !rig.world.lock().warnings.is_empty());
        assert_eq!((rig.work().done, rig.work().total), (0, 1));
        // It is said, unless the user paused it, and it tries again.
        let trouble = || rig.work().waiting == Some(Wait::Trouble);
        wait_until("said", trouble);
        wait_until("tried again", || rig.world.lock().warnings.len() >= 3);
        // Not while it is paused; to go on is to try again.
        rig.tagger.pause(true);
        assert_eq!(rig.work().waiting, Some(Wait::Paused));
        std::thread::sleep(Duration::from_millis(100));
        let warned = rig.world.lock().warnings.len();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(rig.world.lock().warnings.len(), warned);
        rig.tagger.pause(false);
        wait_until("tried at once", || rig.world.lock().warnings.len() > warned);
        *rig.seen.refuse.lock() = None;
        rig.done(1, 1);

        // Stopped while it was read: no word of it.
        rig.picture("b.png", "p", GREEN);
        rig.tagger.set_model(None);
        // (Long enough to let go of the model.)
        std::thread::sleep(Duration::from_millis(100));
        *rig.seen.refuse.lock() = Some(ErrorKind::Interrupted);
        let (warnings, opened) = (
            rig.world.lock().warnings.len(),
            rig.seen.opened.load(Ordering::SeqCst),
        );
        rig.on();
        wait_until("tried", || {
            rig.seen.opened.load(Ordering::SeqCst) == opened + 1
        });
        *rig.seen.refuse.lock() = None;
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(rig.world.lock().warnings.len(), warnings);
        assert!(!trouble());
        // One that panics does no harm either.
        rig.tagger.set_model(Some(rig.dir.path().join("panic")));
        wait_until("said", trouble);
        rig.on();
        rig.done(2, 2);
    }

    #[test]
    fn a_rest_ends_when_it_is_asked_to_try_again() {
        let mut timing = fast();
        timing.retry = Duration::from_secs(3600);
        let rig = Rig::with(timing);
        rig.picture("a.png", "p", RED);
        *rig.seen.refuse.lock() = Some(ErrorKind::OutOfMemory);
        rig.on();
        wait_until("said", || rig.work().waiting == Some(Wait::Trouble));
        *rig.seen.refuse.lock() = None;
        // Asked again: at once, and what is new later does not wait either.
        rig.tagger.set_model(None);
        rig.on();
        rig.done(1, 1);
        rig.picture("b.png", "p", GREEN);
        rig.tagger.kick();
        rig.done(2, 2);
    }

    #[test]
    fn a_store_that_went_bad_while_open_is_begun_anew() {
        let rig = Rig::new();
        rig.picture("a.png", "p", RED);
        rig.on();
        rig.done(1, 1);
        // As if its file were damaged under the open connection.
        let db = rig.dir.path().join("aitags.db");
        let shared = &rig.tagger.shared;
        {
            let mut store = shared.store.lock();
            store.conn().unwrap().execute_batch("BEGIN").unwrap();
        }
        rig.tagger.kick();
        wait_until("warned", || !rig.world.lock().warnings.is_empty());
        rig.picture("b.png", "p", GREEN);
        rig.tagger.kick();
        rig.done(2, 2);
        assert!(db.exists());
    }

    #[test]
    fn it_rests_longer_each_time_it_cannot_go_on() {
        let mut timing = fast();
        timing.retry = Duration::from_secs(100);
        let rig = Rig::new();
        let shared = Arc::clone(&rig.tagger.shared);
        let around = Box::new(Around(Arc::clone(&rig.world)));
        let mut worker = Worker::new(shared, around, opener(&rig.seen), timing);
        let mut rests = Vec::new();
        for _ in 0..9 {
            let now = Instant::now();
            worker.trouble(0);
            rests.push((worker.rest - now).as_secs() / 100);
        }
        assert_eq!(rests, [1, 2, 4, 8, 16, 32, 64, 64, 64]);
        // Of a round that is over nothing is said.
        worker.fine(0);
        worker.trouble(9);
        assert!(!rig.tagger.shared.control.lock().trouble);
    }

    #[test]
    fn a_file_that_changed_is_looked_at_again() {
        let rig = Rig::new();
        rig.picture("a.png", "p", RED);
        rig.file("b.png", "p", b"half of it");
        rig.on();
        rig.done(2, 2);
        assert_eq!((rig.tags("a.png"), rig.work().failed), (vec![tag(0)], 1));
        // Another picture was saved in its place, and the other was mended.
        rig.world.lock().pictures.clear();
        rig.picture("a.png", "p", GREEN);
        rig.picture("b.png", "p", BLUE);
        rig.world.lock().changed += 1;
        rig.tagger.kick();
        wait_until("looked at", || {
            rig.tags("a.png") == [tag(1)] && rig.tags("b.png") == [tag(2)]
        });
        rig.done(2, 2);
        assert_eq!(rig.work().failed, 0);
    }

    #[test]
    fn a_drive_that_is_away_costs_nothing() {
        let rig = Rig::new();
        rig.picture("a.png", "away", RED);
        rig.picture("b.png", "here", GREEN);
        rig.on();
        rig.done(2, 2);
        let away = rig.world.lock().pictures.remove(0);
        rig.tagger.kick();
        rig.done(1, 1);
        assert_eq!(rig.tags("a.png"), [tag(0)]);
        rig.world.lock().pictures.push(away);
        rig.tagger.kick();
        rig.done(2, 2);
        assert_eq!(rig.scored(), 2, "none is worked out again");
        // The last picture of a post that is still there is forgotten.
        let post = rig.world.lock().pictures.remove(0).1;
        rig.world.lock().posts.push(post);
        rig.tagger.kick();
        rig.done(1, 1);
        assert!(rig.tags("b.png").is_empty());
    }

    #[test]
    fn a_pause_is_said_before_anything_was_listed() {
        let mut timing = fast();
        timing.first = Duration::from_secs(3600);
        let rig = Rig::with(timing);
        rig.on();
        assert_eq!(rig.tagger.work(), None);
        rig.tagger.pause(true);
        assert_eq!(rig.work().waiting, Some(Wait::Paused));
        rig.tagger.pause(false);
        assert_eq!(rig.tagger.work(), None);
    }

    #[test]
    fn switching_off_and_closing_stop_a_picture_in_the_middle() {
        let rig = Rig::new();
        rig.picture("hangs.png", "p", HANGS);
        rig.on();
        wait_until("hanging", || rig.seen.hanging.load(Ordering::SeqCst));
        rig.tagger.set_model(None);
        rig.seen.hanging.store(false, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(50));
        // Nothing of it was kept, so it is asked again.
        assert!(!rig.tagger.has_tags());
        rig.on();
        wait_until("hanging again", || rig.seen.hanging.load(Ordering::SeqCst));
        assert_eq!(rig.scored(), 2);
        let start = Instant::now();
        rig.tagger.shutdown();
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn closing_does_not_wait_for_a_slow_drive() {
        let rig = Rig::new();
        rig.world.lock().slow = true;
        rig.on();
        wait_until("listing", || rig.world.lock().listings == 1);
        // Another model: the old listing is left.
        rig.tagger.set_model(Some(rig.dir.path().join("other")));
        wait_until("listing again", || rig.world.lock().listings == 2);
        let start = Instant::now();
        rig.tagger.shutdown();
        assert!(start.elapsed() < Duration::from_secs(5));
        rig.world.lock().slow = false;
    }

    #[test]
    fn a_listing_that_panics_ends_the_round_only() {
        let rig = Rig::new();
        rig.world.lock().broken = true;
        rig.on();
        wait_until("listed", || rig.world.lock().listings == 1);
        rig.world.lock().broken = false;
        rig.picture("a.png", "p", RED);
        rig.tagger.kick();
        rig.done(1, 1);
    }

    #[test]
    fn closing_while_it_waits_or_before_the_first_round() {
        let rig = Rig::new();
        rig.world.lock().waiting = Some(Wait::Busy);
        rig.on();
        wait_until("busy", || rig.work().waiting == Some(Wait::Busy));
        rig.tagger.shutdown();

        let mut timing = fast();
        timing.first = Duration::from_secs(3600);
        let rig = Rig::with(timing);
        rig.on();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(rig.world.lock().listings, 0);
        drop(rig);
    }

    #[test]
    fn removing_deletes_the_tags_also_in_the_middle_of_a_round() {
        let rig = Rig::new();
        rig.picture("a.png", "p", RED);
        rig.picture("hangs.png", "p", HANGS);
        rig.on();
        wait_until("hanging", || rig.seen.hanging.load(Ordering::SeqCst));
        assert!(rig.tagger.has_tags());
        rig.tagger.remove_data().unwrap();
        assert!(!rig.tagger.has_tags());
        assert_eq!(rig.tagger.size_on_disk(), 0);
        assert_eq!(rig.tagger.work(), None);
        std::thread::sleep(Duration::from_millis(50));
        assert!(!rig.dir.path().join("aitags.db").exists());
    }

    #[test]
    fn forgetting_the_places_starts_the_list_anew() {
        let rig = Rig::new();
        rig.picture("a.png", "p", RED);
        // Nothing to forget, and no model to start again.
        rig.tagger.forget_places();
        rig.on();
        rig.done(1, 1);
        rig.tagger.set_model(None);
        rig.tagger.forget_places();
        assert!(rig.tagger.of_files(&["a.png".into()]).is_empty());
        assert!(rig.tagger.has_tags());
        rig.on();
        rig.done(1, 1);
        rig.tagger.forget_places();
        rig.done(1, 1);
        wait_until("noted again", || rig.tags("a.png") == [tag(0)]);
        assert_eq!(rig.scored(), 1);
    }

    #[test]
    fn a_store_that_cannot_be_written_is_tried_again() {
        let rig = Rig::new();
        rig.picture("a.png", "p", RED);
        let db = rig.dir.path().join("aitags.db");
        std::fs::create_dir(&db).unwrap();
        rig.on();
        wait_until("warned", || rig.world.lock().warnings.len() >= 2);
        assert_eq!(rig.scored(), 0, "nothing is computed that cannot be kept");
        std::fs::remove_dir(&db).unwrap();
        rig.done(1, 1);
        assert_eq!(rig.tags("a.png"), [tag(0)]);
    }

    /// The store is taken away between two of the writes of a round.
    #[test]
    fn a_round_ends_at_whatever_write_fails() {
        for (table, copy) in [("pictures", false), ("looked", false), ("pictures", true)] {
            let rig = Rig::new();
            rig.picture("a.png", "p", RED);
            if copy {
                rig.picture("b.png", "q", RED);
            }
            rig.tagger.pause(true);
            rig.on();
            wait_until("planned", || rig.work().total > 0);
            let conn = rusqlite::Connection::open(rig.dir.path().join("aitags.db")).unwrap();
            let when = match copy {
                // The copy's note fails, not the record before it.
                true => "WHEN NEW.id = 'b.png'",
                false => "",
            };
            let refuse = format!(
                "CREATE TRIGGER refuse BEFORE INSERT ON {table} {when} \
                 BEGIN SELECT RAISE(ABORT, 'refused'); END"
            );
            conn.execute_batch(&refuse).unwrap();
            rig.tagger.pause(false);
            wait_until("warned", || !rig.world.lock().warnings.is_empty());
            conn.execute_batch("DROP TRIGGER refuse").unwrap();
            let total = if copy { 2 } else { 1 };
            rig.done(total, total);
        }
    }

    /// The note of what was looked at before fails at the start of a round.
    #[test]
    fn a_round_ends_when_old_pictures_cannot_be_noted() {
        let rig = Rig::new();
        rig.picture("a.png", "p", RED);
        rig.on();
        rig.done(1, 1);
        let conn = rusqlite::Connection::open(rig.dir.path().join("aitags.db")).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON pictures
             BEGIN SELECT RAISE(ABORT, 'refused'); END",
        )
        .unwrap();
        rig.tagger.kick();
        wait_until("warned", || !rig.world.lock().warnings.is_empty());
        conn.execute_batch("DROP TRIGGER refuse").unwrap();
        wait_until("again", || rig.world.lock().listings >= 3);
        rig.done(1, 1);
    }

    #[test]
    fn answers_about_a_round_that_is_over_are_not_kept() {
        let rig = Rig::new();
        let shared = Arc::clone(&rig.tagger.shared);
        let around = Box::new(Around(Arc::clone(&rig.world)));
        let mut worker = Worker::new(shared, around, opener(&rig.seen), fast());
        // No round of this number is wanted.
        assert_eq!(worker.with_store(9, |s| s.known()), None);
        worker.report(9, Work::default());
        assert_eq!(rig.tagger.shared.control.lock().work, None);
        assert!(!worker.clear(9, |_| true));
        assert!(!worker.load(9, Path::new("model")));
        worker.round(9, Path::new("model"));
        // A listing for it is not waited for; one still wanted is.
        rig.world.lock().slow = true;
        assert!(worker.list(9).is_none());
        rig.world.lock().slow = false;
        assert_eq!(worker.list(0).map(|l| l.pictures.len()), Some(0));
        // Gone between the listing and the writes.
        worker.round(0, Path::new("model"));
        rig.tagger.shared.control.lock().quit = true;
        assert!(!worker.load(0, Path::new("model")));
    }

    /// The model is switched off just as a picture is about to be worked out.
    #[test]
    fn a_stop_as_the_model_is_loaded_is_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        let world: Arc<Mutex<World>> = Default::default();
        let seen: Arc<Seen> = Default::default();
        let tagger: Arc<Mutex<Option<Arc<Tagger>>>> = Default::default();
        let (inner, stopper) = (opener(&seen), Arc::clone(&tagger));
        let open: Open = Box::new(move |path, stop| {
            let scorer = inner(path, stop);
            let tagger = stopper.lock().clone();
            tagger.expect("set before the model").set_model(None);
            scorer
        });
        let made = Tagger::with(
            dir.path(),
            Box::new(Around(Arc::clone(&world))),
            open,
            fast(),
        );
        *tagger.lock() = Some(Arc::clone(&made));
        let mut bytes = std::io::Cursor::new(Vec::new());
        RgbImage::from_pixel(120, 120, Rgb(RED))
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        std::fs::write(dir.path().join("a.png"), bytes.into_inner()).unwrap();
        let media = Media::file(dir.path().join("a.png"));
        world.lock().pictures.push(("a".into(), "p".into(), media));
        made.set_model(Some("model".into()));
        wait_until("opened", || seen.opened.load(Ordering::SeqCst) == 1);
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(seen.scored.load(Ordering::SeqCst), 0);
        assert!(!made.has_tags());
        tagger.lock().take();
    }

    #[test]
    fn a_file_that_is_no_model_is_not_opened() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.onnx");
        std::fs::write(&path, "no").unwrap();
        let stop = AtomicBool::new(false);
        assert!(open_model(&path, &stop).is_err());
        // One of the length, given up at once.
        std::fs::File::create(&path)
            .unwrap()
            .set_len(super::super::offsets::LENGTH)
            .unwrap();
        stop.store(true, Ordering::SeqCst);
        let kind = open_model(&path, &stop).map(|_| ()).unwrap_err().kind();
        assert_eq!(kind, ErrorKind::Interrupted);
    }

    /// The model itself is a scorer like the made-up one.
    #[test]
    fn the_real_model_scores_no_picture_of_another_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("model.onnx");
        // All zeros, of the length: read in full, never worked out.
        std::fs::File::create(&path)
            .unwrap()
            .set_len(super::super::offsets::LENGTH)
            .unwrap();
        let stop = AtomicBool::new(false);
        let model = open_model(&path, &stop).unwrap();
        assert_eq!(model.scores(&[0; 3], 1, &stop), Some(vec![]));
    }

    #[test]
    fn the_app_is_looked_at_for_its_pictures_and_what_to_wait_for() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), "http://127.0.0.1:9");
        let out = dir
            .path()
            .join("out/Patreon/Artist (patreon)/2026-01-02 Set [55]");
        std::fs::create_dir_all(&out).unwrap();
        let mut bytes = std::io::Cursor::new(Vec::new());
        RgbImage::from_pixel(120, 120, Rgb(RED))
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let png = bytes.into_inner();
        std::fs::write(out.join("found.png"), &png).unwrap();
        std::fs::write(out.join("film.mp4"), "video").unwrap();
        std::fs::write(out.join("art.avif"), "not read").unwrap();
        // One the library has a record of is listed by its hash.
        let recorded = out.join("recorded.png");
        std::fs::write(&recorded, &png).unwrap();
        let hash = "ab".repeat(32);
        core.store
            .record_file(&hash, "patreon:7:55", &recorded.to_string_lossy(), 1)
            .unwrap();
        let comic = out.with_file_name("2026-01-02 Set [55].cbz");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(comic).unwrap());
        zip.start_file("page.png", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, &png).unwrap();
        zip.finish().unwrap();

        let mut around = Library::new(&core);
        let Listed {
            pictures: mut listed,
            posts,
        } = around.list().unwrap()();
        assert_eq!(posts.len(), 1);
        listed.sort_by_key(|p| p.media.name().file_name().map(|n| n.to_os_string()));
        let names: Vec<_> = listed
            .iter()
            .map(|p| p.media.name().file_name().unwrap().to_string_lossy())
            .collect();
        assert_eq!(names, ["found.png", "page.png", "recorded.png"]);
        assert!(listed
            .iter()
            .any(|p| p.id == hash && p.post == "patreon:7:55"));
        assert!(listed
            .iter()
            .all(|p| p.post.ends_with("55") && p.id.len() == 64));
        assert_eq!(read(&listed[1].media), Some(png.clone()), "from the comic");
        // One the library has a record of tells when it was changed.
        let mark = |around: &Library| {
            let listed = around.list().unwrap()().pictures;
            listed.into_iter().find(|p| p.id == hash).unwrap().mark
        };
        let before = mark(&around);
        let file = std::fs::File::options().write(true).open(&recorded);
        let earlier = std::time::SystemTime::now() - Duration::from_secs(3600);
        file.unwrap().set_modified(earlier).unwrap();
        assert_ne!(mark(&around), before);

        // The whole of it, with a made-up model.
        let seen: Arc<Seen> = Default::default();
        let tagger = Tagger::with(
            &core.data_dir,
            Box::new(Library::new(&core)),
            opener(&seen),
            fast(),
        );
        tagger.set_model(Some("model".into()));
        wait_until("done", || tagger.work().is_some_and(|w| w.done == 3));
        assert_eq!(tagger.posts_with(&[tag(0)]).len(), 1);
        tagger.shutdown();

        // What it waits for.
        around.on_battery = || true;
        assert_eq!(around.waiting(), Some(Wait::Battery));
        around.on_battery = || false;
        assert_eq!(
            around.waiting(),
            Some(Wait::Battery),
            "asked only now and then"
        );
        around.asked = None;
        assert_eq!(around.waiting(), None);
        core.organizer.set_moving(true);
        assert_eq!(around.waiting(), Some(Wait::Busy));
        core.organizer.set_moving(false);
        core.engine.create(JobRequest::Refs {
            picks: Default::default(),
            title: None,
            creator: None,
            refs: vec![PostRef {
                service: "patreon".into(),
                creator_id: "7".into(),
                post_id: "1".into(),
            }],
            options: Default::default(),
        });
        assert_eq!(around.waiting(), Some(Wait::Downloads));
        assert_eq!(around.finished(), 0);
        around.warn("AI tags: a test", "detail".into());

        // With the app gone there is nothing to list or wait for.
        core.shutdown();
        drop((tagger, core));
        let mut gone = around;
        wait_until("gone", || gone.list().is_none());
        assert_eq!(gone.waiting(), None);
        assert_eq!(gone.finished(), 0);
        gone.warn("unheard", String::new());

        // The public start, with the real surroundings: nothing without a model.
        let core = core_in(dir.path(), "http://127.0.0.1:9");
        let tagger = Tagger::start(&core);
        assert_eq!(tagger.work(), None);
        tagger.shutdown();
    }
}
