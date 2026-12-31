//! Everything the app runs on, wired together without Tauri, so integration
//! tests can drive the real engine against a mock server.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::RwLock;
use tokio_util::sync::CancellationToken;

use crate::addons::{self, Addons};
use crate::inside::Media;
use crate::jobs::engine::{now_ms, Engine, Hold};
use crate::jobs::model::{ItemStatus, JobStatus};
use crate::logs::{Level, Logger};
use crate::net::http::{blocked_client, build_client};
use crate::net::limiter::{RateLimitPolicy, SiteLimiter};
use crate::net::throttle::Throttle;
use crate::pawchive::client::PawchiveClient;
use crate::pawchive::directory::Directory;
use crate::power::{self, KeepAwake, WhenDone};

/// Sleeps or shuts the computer down. The crate's own tests get a stand-in,
/// so that none of them can ever do either.
#[cfg(not(test))]
use crate::power::perform as power_off;
#[cfg(test)]
fn power_off(action: WhenDone) -> Result<(), String> {
    Err(format!("{action:?} is not run in tests"))
}
use crate::settings::{self, Settings, MAX_CONCURRENCY};
use crate::store::Store;
use crate::watch::Watcher;

/// What happens once the downloads are through. One lock for all of it, so
/// calling it off or choosing another can never cross with the action itself.
#[derive(Default)]
struct After {
    action: WhenDone,
    /// When the action happens (epoch ms), and how to stop counting.
    countdown: Option<(i64, CancellationToken)>,
    /// A countdown was stopped for something that comes first.
    postponed: bool,
}

pub struct Core {
    pub settings: Arc<RwLock<Settings>>,
    pub store: Arc<Store>,
    pub log: Arc<Logger>,
    pub client: Arc<PawchiveClient>,
    /// Pictures and videos of the sites, for the window.
    pub media: crate::net::remote::SiteMedia,
    pub throttle: Arc<Throttle>,
    pub engine: Arc<Engine>,
    pub watcher: Arc<Watcher>,
    /// Optional extras, and what they found.
    pub addons: Arc<Addons>,
    /// Creator lists for search, one per site.
    directories: Vec<Arc<Directory>>,
    /// The local server a browser extension can talk to.
    pub bridge: Arc<crate::bridge::Bridge>,
    pub data_dir: PathBuf,
    /// The settings are there but could not be read: those in use are not the
    /// user's, and are never saved over them.
    settings_unread: bool,
    /// Held from reading the settings to saving the changed ones, so two
    /// changes at once (two windows, a quick toggle) cannot undo each other.
    pub settings_edit: parking_lot::Mutex<()>,
    /// Where a library that could not be read was moved this run (see
    /// Store::open_or_set_aside); the window says so.
    pub damaged_library: Option<PathBuf>,
    /// Files the last Library scan found in the download folders, by the id
    /// the window asks for them with.
    pub media_index: parking_lot::RwLock<std::collections::HashMap<String, Media>>,
    /// The Library's listing, as it was read last.
    pub listing: crate::listing::Listing,
    /// Texts are being read for the search, and those to read after them.
    pub reading: parking_lot::Mutex<Reading>,
    /// The Tools page's file organizer and its current run.
    pub organizer: crate::organize::Organizer,
    /// The check of the saved files, and what it found.
    pub health: crate::health::Health,
    pub pdf: crate::pdf::Maker,
    pub unpack: crate::unpack::Unpack,
    pub cancel: CancellationToken,
    fast_timing: bool,
    pub awake: KeepAwake,
    /// When a newer version was last looked for.
    pub looked: crate::updates::Looked,
    after: parking_lot::Mutex<After>,
    /// Access to shared storage was missing when last asked (Android).
    storage_missing: AtomicBool,
    /// Told whenever the queue status changes (the app emits it).
    on_queue: RwLock<Option<OnQueue>>,
    /// Quits the app (for the when-done action).
    on_quit: RwLock<Option<OnQuit>>,
    /// Told when the browser extension changed the watchlist or favorites.
    on_lists: RwLock<Option<OnLists>>,
}

#[derive(Default)]
pub struct Reading {
    pub busy: bool,
    pub next: Option<Vec<(String, crate::gallery::Found)>>,
}

pub type OnQueue = Arc<dyn Fn(QueueStatus) + Send + Sync>;
pub type OnQuit = Arc<dyn Fn() + Send + Sync>;
pub type OnLists = Arc<dyn Fn() + Send + Sync>;

/// What the queue is waiting for, and what happens when it is done.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueStatus {
    pub hold: Option<Hold>,
    pub when_done: WhenDone,
    /// When the when-done action fires (epoch ms), during its countdown.
    pub action_at: Option<i64>,
    pub awake: bool,
    /// Sites whose media servers are not answering (only thumbnails work).
    pub down_sites: Vec<String>,
    /// Something waits for the network.
    pub offline: bool,
}

/// Seconds between the queue finishing and the when-done action.
pub const WHEN_DONE_DELAY_MS: i64 = 60_000;
/// Tries to read the settings at the start.
const SETTINGS_READS: u32 = 5;
/// The room the library needs to be saved again.
const LIBRARY_ROOM: u64 = 1024 * 1024;
/// Set once the old default for existing files (Uniquify) moved to Skip.
const SKIP_DEFAULT_KEY: &str = "migrated.conflictSkip";
/// Set once it is decided which layout this install starts with.
const LAYOUT_KEY: &str = "migrated.layout";
/// Set on a fresh install, until the first-run setup screen is finished.
const SETUP_KEY: &str = "setupPending";

/// The folders downloads go to whose drives have less room than is to be kept
/// free. `folders` are those of the queue: what goes to other drives than the
/// full ones goes on.
fn full_disk(s: &Settings, folders: &[String]) -> Option<Hold> {
    let free = |folder: &str| power::free_space(Path::new(folder));
    full_among(s, folders, &free)
}

/// `full_disk`, with the free space asked of `free`.
fn full_among(
    s: &Settings,
    folders: &[String],
    free: &dyn Fn(&str) -> Option<u64>,
) -> Option<Hold> {
    if s.min_free_space_mb == 0 {
        return None;
    }
    let need = u64::from(s.min_free_space_mb) * 1024 * 1024;
    let others = folders.iter().filter(|f| **f != s.download_dir);
    let mut full = std::iter::once(&s.download_dir)
        .chain(others)
        .filter_map(|folder| {
            let left = free(folder).filter(|left| *left < need)?;
            Some((folder.clone(), left))
        });
    let (folder, left) = full.next()?;
    let full: Vec<String> = std::iter::once(folder.clone())
        .chain(full.map(|(folder, _)| folder))
        .collect();
    Some(Hold::Disk {
        free: left,
        need,
        folder,
        others: folders.iter().any(|f| !full.contains(f)),
        full,
    })
}

/// When the download window opens next (epoch ms), or None while it is open.
/// The window may cross midnight; equal start and end mean always open.
pub fn closed_until<Tz: chrono::TimeZone>(
    now: chrono::DateTime<Tz>,
    start: &str,
    end: &str,
) -> Option<i64> {
    use chrono::{Duration as Time, Timelike};
    let clock = |text: &str| settings::parse_clock(text).map(|(h, m)| h * 60 + m);
    let (Some(start), Some(end)) = (clock(start), clock(end)) else {
        return None;
    };
    let open = |at: &chrono::DateTime<Tz>| {
        let minute = at.hour() * 60 + at.minute();
        if start <= end {
            start == end || (minute >= start && minute < end)
        } else {
            minute >= start || minute < end
        }
    };
    if open(&now) {
        return None;
    }
    let zone = now.timezone();
    let today = now.date_naive().and_time(chrono::NaiveTime::MIN) + Time::minutes(start.into());
    (0..=3).find_map(|day| {
        // Where the clocks go forward that time may not exist: the first one after
        // it does. Where they go back it comes twice.
        let times = (0..=180).find_map(|late| {
            let time = today + Time::days(day) + Time::minutes(late);
            let found = zone.from_local_datetime(&time);
            let found = [found.clone().earliest(), found.latest()];
            found[0].is_some().then_some(found)
        });
        // (Which of the two is the first is not always right.)
        let next = times
            .into_iter()
            .flatten()
            .flatten()
            .filter(|at| *at > now && open(at))
            .min();
        next.map(|at| at.timestamp_millis())
    })
}

pub struct CoreOptions {
    pub data_dir: PathBuf,
    pub log_file: Option<PathBuf>,
    /// Sends every pawchive.pw request to this origin instead (tests).
    pub origin_override: Option<String>,
    pub in_memory: bool,
    /// Millisecond pauses instead of seconds (tests only).
    pub fast_timing: bool,
}

impl Core {
    pub fn new(options: CoreOptions) -> Result<Arc<Self>, String> {
        let db = options.data_dir.join("library.db");
        // No library yet: a fresh install, which starts with the setup screen.
        // Updates from versions without that screen never show it.
        let mut fresh = !options.in_memory && !db.exists();
        let (store, damaged_library) = if options.in_memory {
            (Store::in_memory(), None)
        } else {
            Store::open_or_set_aside(&db)?
        };
        // Where its settings went with it, the setup screen asks again.
        fresh |= damaged_library.is_some() && store.get_raw("settings").is_none();
        let store = Arc::new(store);
        if fresh {
            let _ = store.set(SETUP_KEY, &true);
        }
        // What cannot be read is not the same as never set: nothing is written over
        // it, and nothing connects, as there may be a proxy.
        let mut stored = store.read_value::<serde_json::Value>("settings");
        for _ in 1..SETTINGS_READS {
            if stored.is_err() {
                std::thread::sleep(Duration::from_millis(50));
                stored = store.read_value("settings");
            }
        }
        let unread = stored.as_ref().err().cloned();
        let is_new = |key: &str| matches!(store.read_value::<bool>(key), Ok(None));
        let mut settings = settings::coerce(&stored.ok().flatten().unwrap_or_default());
        // 2.1 made Skip the default for files that already exist; settings
        // still on the old default (Uniquify) move over once.
        if unread.is_none() && is_new(SKIP_DEFAULT_KEY) {
            if settings.conflict_action == settings::ConflictAction::Uniquify {
                settings.conflict_action = settings::ConflictAction::Skip;
                let _ = store.set("settings", &settings);
            }
            let _ = store.set(SKIP_DEFAULT_KEY, &true);
        }
        // An app in use before there were layouts keeps the arrangement its
        // people know, decided once.
        if unread.is_none() && is_new(LAYOUT_KEY) {
            if !fresh && !options.in_memory {
                settings.use_familiar_layout();
                let _ = store.set("settings", &settings);
            }
            let _ = store.set(LAYOUT_KEY, &true);
        }
        let log = Logger::new();
        if let Some(file) = &options.log_file {
            log.set_file(file);
        }
        log.set_level(Level::parse(&settings.log_level));
        if let Some(aside) = &damaged_library {
            log.error(
                "The library was damaged, so a new one was started with what could be read",
                Some(format!("The damaged file was kept as {}", aside.display())),
            );
        }
        // Never around the proxy: with settings that cannot be used nothing
        // connects until they are fixed.
        let http = if let Some(e) = &unread {
            log.error(
                "The settings could not be read; nothing connects until the app is started again",
                Some(e.clone()),
            );
            blocked_client()
        } else {
            build_client(&settings.proxy).unwrap_or_else(|e| {
                log.error(
                    "The proxy settings are not usable; nothing connects until they are fixed",
                    Some(e),
                );
                blocked_client()
            })
        };
        let interval = if options.fast_timing {
            Duration::ZERO
        } else {
            Duration::from_millis(u64::from(settings.request_interval_ms))
        };
        let policy = if options.fast_timing {
            RateLimitPolicy {
                min_cooldown: Duration::from_millis(5),
                max_cooldown: Duration::from_millis(50),
                backoff_base: Duration::from_millis(5),
                backoff_cap: Duration::from_millis(20),
                resume_spread: Duration::ZERO,
            }
        } else {
            RateLimitPolicy::default()
        };
        let limiter = SiteLimiter::with_policy(MAX_CONCURRENCY as usize, interval, policy);
        let retry_log = Arc::clone(&log);
        let mut client = PawchiveClient::new(http, limiter).with_retry_hook(Arc::new(
            move |url, attempt, delay, reason| {
                if reason == "no connection" && attempt == 1 {
                    retry_log.warn(
                        "No connection to Pawchive, waiting for the network",
                        Some(url.to_string()),
                    );
                }
                retry_log.debug(format!(
                    "Retry {attempt} in {:.1}s ({reason}): {url}",
                    delay.as_secs_f64()
                ));
            },
        ));
        if let Some(origin) = &options.origin_override {
            client = client.with_origin_override(origin.clone());
        }
        client.configure(settings.max_retries.min(8), interval);
        let client = Arc::new(client);
        let throttle = Arc::new(Throttle::new(u64::from(settings.speed_limit_kbps) * 1024));
        let settings = Arc::new(RwLock::new(settings));
        let engine = Engine::new(
            Arc::clone(&client),
            Arc::clone(&throttle),
            Arc::clone(&store),
            Arc::clone(&settings),
            Arc::clone(&log),
        );
        let watcher = Watcher::new(
            Arc::clone(&store),
            Arc::clone(&client),
            Arc::clone(&engine),
            Arc::clone(&settings),
            Arc::clone(&log),
        );
        let cancel = CancellationToken::new();
        let addons = Addons::new(
            &options.data_dir,
            options.origin_override.clone(),
            options.fast_timing,
            addons::Shared {
                store: Arc::clone(&store),
                log: Arc::clone(&log),
                client: Arc::clone(&client),
                throttle: Arc::clone(&throttle),
                settings: Arc::clone(&settings),
                cancel: cancel.child_token(),
            },
        );
        let core = Arc::new(Self {
            settings,
            store,
            log,
            client,
            media: Default::default(),
            throttle,
            engine,
            watcher,
            addons,
            directories: crate::pawchive::urls::Site::ALL
                .iter()
                .map(|s| Arc::new(Directory::for_site(options.data_dir.clone(), *s)))
                .collect(),
            listing: crate::listing::Listing::new(&options.data_dir),
            data_dir: options.data_dir,
            settings_unread: unread.is_some(),
            settings_edit: parking_lot::Mutex::new(()),
            damaged_library,
            media_index: Default::default(),
            reading: Default::default(),
            organizer: Default::default(),
            health: Default::default(),
            pdf: Default::default(),
            unpack: Default::default(),
            cancel,
            fast_timing: options.fast_timing,
            awake: KeepAwake::default(),
            looked: Default::default(),
            bridge: Arc::new(crate::bridge::Bridge::default()),
            after: Default::default(),
            storage_missing: Default::default(),
            on_queue: RwLock::new(None),
            on_quit: RwLock::new(None),
            on_lists: RwLock::new(None),
        });
        // Not on phones: nothing of the add-ons runs there.
        if !cfg!(target_os = "android") {
            let tagger = addons::tags::Tagger::start(&core);
            core.addons.attach(tagger);
        }
        Ok(core)
    }

    /// Restores the queue and starts the scheduler and the watchlist timer.
    /// Must be called inside the async runtime.
    pub fn start(self: &Arc<Self>) {
        self.engine
            .attach_runtime(tokio::runtime::Handle::current());
        self.engine.restore();
        crate::organize::clear_half(&self.data_dir);
        crate::gallery::tidy_thumbs(&self.data_dir.join("thumbs"));
        // Before anything starts, not once the guard has had a first look.
        let s = self.settings();
        let hold = self
            .closed(&s)
            .or_else(|| full_disk(&s, &self.engine.pending_folders()));
        self.engine.set_hold(hold.clone());
        self.say_hold(None, hold.as_ref());
        // Counted before anything can finish: the guard may get its turn late.
        let finished = self.engine.finished_total();
        tokio::spawn(Arc::clone(&self.engine).run());
        tokio::spawn(Arc::clone(&self.watcher).run(self.cancel.clone()));
        tokio::spawn(Arc::clone(self).guard(finished));
        self.addons.start();
    }

    /// What Android answered about access to shared storage. The queue also
    /// runs without it, and every file it writes is refused: those go back in
    /// the queue as soon as the access is there again.
    pub fn storage_seen(&self, granted: bool) {
        if self.storage_missing.swap(!granted, Ordering::SeqCst) && granted {
            self.retry_refused();
        }
    }

    fn retry_refused(&self) {
        for job in self.engine.summaries() {
            // (What was cancelled stays so.)
            if job.status == JobStatus::Cancelled || job.stats.failed == 0 {
                continue;
            }
            for item in self.engine.items(&job.id) {
                if item.status == ItemStatus::Failed
                    && item.error.as_deref() == Some("permission denied")
                {
                    self.engine.retry_item(&job.id, &item.id);
                }
            }
        }
    }

    pub fn set_on_queue(&self, f: OnQueue) {
        *self.on_queue.write() = Some(f);
    }

    pub fn set_on_quit(&self, f: OnQuit) {
        *self.on_quit.write() = Some(f);
    }

    pub fn set_on_lists(&self, f: OnLists) {
        *self.on_lists.write() = Some(f);
    }

    /// The watchlist or the favorites were changed from outside the window,
    /// which may show them.
    pub fn lists_changed(&self) {
        if let Some(f) = self.on_lists.read().clone() {
            f();
        }
    }

    pub fn queue_status(&self) -> QueueStatus {
        let (when_done, action_at) = {
            let after = self.after.lock();
            (after.action, after.countdown.as_ref().map(|(at, _)| *at))
        };
        QueueStatus {
            hold: self.engine.hold(),
            when_done,
            action_at,
            awake: self.awake.is_held(),
            down_sites: self.client.down_sites(),
            offline: self.client.is_offline() || self.engine.waits_for_network(),
        }
    }

    /// Whether files are being moved, checked, unpacked or put in a PDF.
    pub(crate) fn at_work(&self) -> bool {
        self.organizer.moving() || self.pdf.at_work() || self.health.reading() || self.unpacking()
    }

    /// Whether archives are unpacked outside of a download.
    pub(crate) fn unpacking(&self) -> bool {
        self.engine.is_unpacking() || self.unpack.busy()
    }

    fn queue_changed(&self) {
        if let Some(f) = self.on_queue.read().clone() {
            f(self.queue_status());
        }
    }

    /// Chooses the action. A running countdown goes on, with the new one.
    pub fn set_when_done(&self, action: WhenDone) {
        if action == WhenDone::Nothing {
            return self.cancel_when_done();
        }
        self.after.lock().action = action;
        self.queue_changed();
    }

    /// Forgets the action, and calls off its countdown when it runs.
    pub fn cancel_when_done(&self) {
        // Let go of the lock first: whoever is told reads the status too.
        let before = std::mem::take(&mut *self.after.lock());
        if let Some((_, token)) = before.countdown {
            token.cancel();
            self.log
                .info("The action after the downloads was called off");
        }
        self.queue_changed();
    }

    /// Stops a running countdown but keeps the action: it starts again once
    /// the downloads, files being organized or a PDF are through.
    fn postpone_countdown(&self) {
        let running = {
            let mut after = self.after.lock();
            after.postponed |= after.countdown.is_some();
            after.countdown.take()
        };
        if let Some((_, token)) = running {
            token.cancel();
            self.log.info(if self.organizer.moving() {
                "Files are being organized; the action after the downloads waits for that"
            } else if self.pdf.at_work() {
                "A PDF is being made; the action after the downloads waits for that"
            } else if self.unpacking() {
                "Archives are being unpacked; the action after the downloads waits for that"
            } else {
                "New downloads started; the action after the downloads waits for them"
            });
            self.queue_changed();
        }
    }

    /// Starts counting down to the chosen action, if there is one and it is
    /// not counting already.
    fn start_countdown(self: &Arc<Self>) {
        let delay = if self.fast_timing {
            1_000
        } else {
            WHEN_DONE_DELAY_MS
        };
        let token = self.cancel.child_token();
        let action = {
            let mut after = self.after.lock();
            after.postponed = false;
            if after.action == WhenDone::Nothing || after.countdown.is_some() {
                return;
            }
            after.countdown = Some((now_ms() + delay, token.clone()));
            after.action
        };
        self.log.info(format!(
            "Downloads finished; {action:?} in {} s",
            delay / 1000
        ));
        self.queue_changed();
        let core = Arc::clone(self);
        tokio::spawn(async move {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_millis(delay as u64)) => {}
                _ = token.cancelled() => return,
            }
            // Downloads queued since the last look at the queue, and files
            // being moved, come first; the countdown starts again after them.
            if core.engine.has_unfinished() || core.at_work() {
                core.postpone_countdown();
                return;
            }
            seam!("countdown-over", core.data_dir.display());
            let action = {
                let mut after = core.after.lock();
                // Called off at the very last moment.
                if token.is_cancelled() {
                    return;
                }
                // The one chosen now: it may have changed while counting.
                std::mem::take(&mut *after).action
            };
            core.queue_changed();
            match action {
                WhenDone::Quit => {
                    if let Some(quit) = core.on_quit.read().clone() {
                        quit();
                    }
                }
                other => {
                    if let Err(e) = power_off(other) {
                        core.log.error("Could not sleep or shut down", Some(e));
                    }
                }
            }
        });
    }

    /// Whether nothing may be downloaded at this time.
    fn closed(&self, s: &Settings) -> Option<Hold> {
        // Files being moved come first: nothing may be saved among them.
        if self.organizer.moving() {
            return Some(Hold::Organizing);
        }
        let (from, to) = (&s.schedule_start, &s.schedule_end);
        let opens_at = || closed_until(chrono::Local::now(), from, to);
        let opens_at = s.schedule_enabled.then(opens_at).flatten()?;
        Some(Hold::Schedule { opens_at })
    }

    /// Downloads wait while the disk has no room for the queue: they would be
    /// forgotten when the app is closed.
    fn library_full(&self) -> Option<Hold> {
        self.engine.library_full().then(|| Hold::Disk {
            free: power::free_space(&self.data_dir).unwrap_or(0),
            need: LIBRARY_ROOM,
            folder: self.data_dir.to_string_lossy().into_owned(),
            full: Vec::new(),
            others: false,
        })
    }

    /// Writes in the log why downloads wait now, or that they go on.
    fn say_hold(&self, previous: Option<&Hold>, hold: Option<&Hold>) {
        match (previous, hold) {
            // Still full: the free space changes all the time, and each change
            // is no news for the log.
            (Some(Hold::Disk { folder: before, .. }), Some(Hold::Disk { folder, .. }))
                if before == folder => {}
            (_, Some(Hold::Disk { free, folder, .. })) => self.log.warn(
                format!(
                    "Downloads wait: only {} MB free in {folder}",
                    free / 1024 / 1024
                ),
                None,
            ),
            (_, Some(Hold::Schedule { .. })) => {
                self.log.info("Downloads wait for the download window")
            }
            (_, Some(Hold::Organizing)) => {
                self.log.info("Downloads wait while files are organized")
            }
            (Some(_), None) => self.log.info("Downloads continue"),
            _ => {}
        }
    }

    /// Every few seconds: holds downloads outside the download window or when
    /// the drive is nearly full, keeps the computer awake while they run, and
    /// starts the when-done countdown once the queue is empty. `finished_seen`
    /// is how many jobs had finished before it started.
    async fn guard(self: Arc<Self>, mut finished_seen: u64) {
        let period = if self.fast_timing {
            Duration::from_millis(20)
        } else {
            Duration::from_secs(3)
        };
        let mut tick = tokio::time::interval(period);
        let mut last_status = self.queue_status();
        let mut was_busy = false;
        let mut disk_checked: Option<(std::time::Instant, Option<Hold>)> = None;
        let mut disk_folders = Vec::new();
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                _ = self.cancel.cancelled() => break,
            }
            let s = self.settings();
            // The browser bridge follows its setting, on computers only: no
            // extension reaches Android, whose Settings do not show the switch
            // (a backup from a computer may still have it on).
            let bridge = Arc::clone(&self.bridge);
            let wanted = s.bridge_enabled && !cfg!(target_os = "android");
            bridge.apply(Arc::clone(&self), wanted).await;
            let folders = self.engine.pending_folders();
            let mut hold = self.closed(&s).or_else(|| self.library_full());
            if hold.is_none() && s.min_free_space_mb > 0 {
                // Checked even when idle, so a new job never starts on a full
                // drive before the next check.
                let stale = disk_checked
                    .as_ref()
                    .is_none_or(|(at, _)| at.elapsed() >= period * 5);
                // (A download into another folder: that one is looked at now.)
                if stale || disk_folders != folders {
                    disk_folders.clone_from(&folders);
                    disk_checked = Some((std::time::Instant::now(), full_disk(&s, &folders)));
                }
                hold = disk_checked.as_ref().and_then(|(_, h)| h.clone());
            } else {
                disk_checked = None;
            }
            let previous = self.engine.hold();
            if self.engine.set_hold(hold.clone()) {
                self.say_hold(previous.as_ref(), hold.as_ref());
            }
            if s.auto_retry_minutes > 0 {
                let after = if self.fast_timing {
                    i64::from(s.auto_retry_minutes)
                } else {
                    i64::from(s.auto_retry_minutes) * 60_000
                };
                self.engine
                    .auto_retry(after, crate::jobs::engine::AUTO_RETRIES);
            }
            let busy = !folders.is_empty();
            let transferring = self.engine.active_count() > 0 || (busy && hold.is_none());
            self.awake.set(
                s.keep_awake
                    && (transferring
                        || self.pdf.at_work()
                        || self.health.reading()
                        || self.unpacking()),
            );
            // A job finished since the last check (even one too quick to be
            // seen running) and nothing is left: the queue is done.
            let finished = self.engine.finished_total();
            let finished_any = finished != finished_seen;
            finished_seen = finished;
            // Paused jobs are not done: pausing everything never shuts down.
            let working = self.at_work();
            let through = was_busy || finished_any || self.after.lock().postponed;
            if busy || working {
                // New downloads during the countdown (queued by hand, by the
                // watchlist or from the browser), or files being organized:
                // the action waits for them instead of cutting them off, and
                // stays chosen.
                self.postpone_countdown();
                self.after.lock().postponed |= through && !busy;
            } else if through && !self.engine.has_unfinished() {
                self.start_countdown();
            }
            was_busy = busy;
            let status = self.queue_status();
            if status != last_status {
                last_status = status;
                self.queue_changed();
            }
        }
        self.awake.set(false);
    }

    /// Where a Library file is: recorded files by content hash, files found
    /// in the download folders by the id the last scan gave them.
    pub fn media_of(&self, id: &str) -> Option<Media> {
        self.store
            .path_of(id)
            .map(Media::file)
            .or_else(|| self.media_index.read().get(id).cloned())
    }

    pub fn directory(&self, site: crate::pawchive::urls::Site) -> &Arc<Directory> {
        let index = crate::pawchive::urls::Site::ALL
            .iter()
            .position(|s| *s == site)
            .unwrap_or(0);
        &self.directories[index]
    }

    pub fn settings(&self) -> Settings {
        self.settings.read().clone()
    }

    /// A fresh install whose setup screen was not finished yet.
    pub fn setup_pending(&self) -> bool {
        self.store.get::<bool>(SETUP_KEY).unwrap_or(false)
    }

    /// The setup screen was finished: it does not show again.
    pub fn finish_setup(&self) -> Result<(), String> {
        self.store.set(SETUP_KEY, &false).map_err(|e| e.to_string())
    }

    /// Saves new settings and applies the parts that affect running services.
    pub fn apply_settings(&self, next: Settings) -> Result<Settings, String> {
        if self.settings_unread {
            return Err("the settings could not be read: start the app again".into());
        }
        let previous = self.settings();
        self.store.set("settings", &next)?;
        *self.settings.write() = next.clone();
        // A pairing code does not outlive the switch it was shown under. Off
        // and on again at once, the server never stops and would still take it.
        if previous.bridge_enabled != next.bridge_enabled {
            self.bridge.cancel_pairing();
        }
        let interval = if self.fast_timing {
            Duration::ZERO
        } else {
            Duration::from_millis(u64::from(next.request_interval_ms))
        };
        self.client
            .limiter
            .configure(MAX_CONCURRENCY as usize, interval);
        self.client.configure(next.max_retries.min(8), interval);
        self.throttle
            .set_rate(u64::from(next.speed_limit_kbps) * 1024);
        self.log.set_level(Level::parse(&next.log_level));
        if previous.proxy != next.proxy {
            self.connect_with(&next.proxy);
            self.log.info("Network settings changed");
        }
        Ok(next)
    }

    fn connect_with(&self, proxy: &crate::net::http::ProxySettings) {
        self.client
            .set_http(build_client(proxy).unwrap_or_else(|e| {
                self.log.error(
                    "The proxy settings are not usable; nothing connects until they are fixed",
                    Some(e),
                );
                blocked_client()
            }));
        self.addons.reconnect();
    }

    /// Reads the system's proxy again, when that is what the app uses.
    pub fn refresh_connection(&self) {
        let proxy = self.settings().proxy;
        if proxy.mode == crate::net::http::ProxyMode::System && !self.settings_unread {
            self.connect_with(&proxy);
        }
    }

    pub fn shutdown(&self) {
        self.cancel.cancel();
        self.engine.shutdown();
        self.pdf.stop_and_wait();
        self.addons.shutdown();
    }
}

/// Folder of the default log file inside a data folder.
pub fn log_file_in(dir: &Path) -> PathBuf {
    dir.join("pawchive-downloader.log")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone};

    fn at(h: u32, m: u32) -> chrono::DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 11, 18, h, m, 0)
            .single()
            .unwrap()
    }

    #[test]
    fn the_download_window_can_cross_midnight() {
        // 01:00-07:00: open at 03:00, closed at 12:00 until 01:00 tomorrow.
        assert_eq!(closed_until(at(3, 0), "01:00", "07:00"), None);
        let opens = closed_until(at(12, 0), "01:00", "07:00").unwrap();
        assert_eq!(
            opens,
            Local
                .with_ymd_and_hms(2026, 11, 19, 1, 0, 0)
                .unwrap()
                .timestamp_millis()
        );
        // Closed before the start on the same day.
        let opens = closed_until(at(0, 30), "01:00", "07:00").unwrap();
        assert_eq!(opens, at(1, 0).timestamp_millis());
        // 22:00-06:00 crosses midnight.
        assert_eq!(closed_until(at(23, 0), "22:00", "06:00"), None);
        assert_eq!(closed_until(at(5, 59), "22:00", "06:00"), None);
        assert_eq!(
            closed_until(at(6, 0), "22:00", "06:00"),
            Some(at(22, 0).timestamp_millis())
        );
        // Same start and end, or a broken value: always open.
        assert_eq!(closed_until(at(9, 0), "08:00", "08:00"), None);
        assert_eq!(closed_until(at(9, 0), "25:00", "08:00"), None);
    }

    /// A place where the clocks go forward from 2 to 3 on 8 March 2026, and back
    /// from 2 to 1 on 1 November.
    #[derive(Clone, Copy, Debug)]
    struct Zone;

    impl TimeZone for Zone {
        type Offset = chrono::FixedOffset;
        fn from_offset(_: &Self::Offset) -> Self {
            Zone
        }
        fn offset_from_local_date(
            &self,
            _: &chrono::NaiveDate,
        ) -> chrono::LocalResult<Self::Offset> {
            unreachable!()
        }
        fn offset_from_local_datetime(
            &self,
            local: &chrono::NaiveDateTime,
        ) -> chrono::LocalResult<Self::Offset> {
            let fits = |hours: i32| {
                let offset = chrono::FixedOffset::west_opt(hours * 3600).unwrap();
                (self.offset_from_utc_datetime(&(*local - offset)) == offset).then_some(offset)
            };
            match (fits(4), fits(5)) {
                // (As the zone of a system can say it.)
                (Some(a), Some(b)) => chrono::LocalResult::Ambiguous(b, a),
                (Some(a), None) | (None, Some(a)) => chrono::LocalResult::Single(a),
                (None, None) => chrono::LocalResult::None,
            }
        }
        fn offset_from_utc_date(&self, _: &chrono::NaiveDate) -> Self::Offset {
            unreachable!()
        }
        fn offset_from_utc_datetime(&self, utc: &chrono::NaiveDateTime) -> Self::Offset {
            let day = |month, day, hour| {
                let day = chrono::NaiveDate::from_ymd_opt(2026, month, day).unwrap();
                day.and_hms_opt(hour, 0, 0).unwrap()
            };
            let summer = (day(3, 8, 7)..day(11, 1, 6)).contains(utc);
            chrono::FixedOffset::west_opt(if summer { 4 } else { 5 } * 3600).unwrap()
        }
    }

    /// In the nights the clocks change, too, the window opens when it says so.
    #[test]
    fn the_download_window_opens_on_time_when_the_clocks_change() {
        for (month, day) in [(3, 7), (10, 31)] {
            let from = chrono::Utc.with_ymd_and_hms(2026, month, day, 0, 0, 0);
            for minutes in (0..3 * 24 * 60).step_by(10) {
                let now = from.unwrap() + chrono::Duration::minutes(minutes);
                let now = now.with_timezone(&Zone);
                for (start, end) in [
                    ("01:30", "06:00"),
                    ("02:30", "06:00"),
                    ("22:00", "01:00"),
                    ("01:00", "01:30"),
                    ("02:10", "02:50"),
                ] {
                    let Some(opens) = closed_until(now, start, end) else {
                        continue;
                    };
                    let closed = |at: i64| {
                        let at = chrono::Utc.timestamp_millis_opt(at).unwrap();
                        closed_until(at.with_timezone(&Zone), start, end).is_some()
                    };
                    let what = format!("{now} {start}-{end}");
                    assert!(opens > now.timestamp_millis() && !closed(opens), "{what}");
                    let before = (now.timestamp_millis()..opens).step_by(600_000);
                    assert!(before.into_iter().all(closed), "{what}");
                }
            }
        }
    }

    use crate::jobs::model::{Job, JobOptions, JobRequest, PostRef};
    use crate::net::http::ProxyMode;
    use crate::testing::*;
    use serde_json::json;
    use wiremock::{Mock, ResponseTemplate};

    fn set(core: &Core, change: impl FnOnce(&mut Settings)) {
        let mut settings = core.settings();
        change(&mut settings);
        core.apply_settings(settings).unwrap();
    }

    fn logged(core: &Core, start: &str) -> bool {
        core.log
            .entries()
            .iter()
            .any(|e| e.message.starts_with(start))
    }

    fn start(core: &Arc<Core>) {
        let core = Arc::clone(core);
        block(async move { core.start() });
    }

    fn queue(core: &Core, post: &str) -> String {
        core.engine.create(JobRequest::Refs {
            picks: Default::default(),
            title: None,
            creator: None,
            refs: vec![PostRef {
                service: "patreon".into(),
                creator_id: "7".into(),
                post_id: post.into(),
            }],
            options: Default::default(),
        })
    }

    fn open(data: &Path, log: bool) -> Arc<Core> {
        Core::new(CoreOptions {
            data_dir: data.to_path_buf(),
            log_file: log.then(|| log_file_in(data)),
            origin_override: Some("http://127.0.0.1:9".into()),
            in_memory: false,
            fast_timing: true,
        })
        .unwrap()
    }

    #[test]
    fn files_refused_for_want_of_access_go_back_once_it_is_there() {
        let rig = rig();
        let core = &rig.core;
        let options = JobOptions::from_settings(&core.settings(), &Default::default());
        let item = |id: &str, error: &str| {
            json!({
                "id": id, "label": id, "path": id, "status": "failed", "error": error,
                "post": { "service": "patreon", "creatorId": "7", "postId": "1" },
                "attempts": 1, "bytes": 0, "totalBytes": 0, "kind": "text", "text": "",
            })
        };
        let job = |status: &str| -> Job {
            serde_json::from_value(json!({
                "id": status, "createdAt": 0, "finishedAt": 1, "title": status,
                "subtitle": "", "creator": null, "status": status, "options": options,
                "postCount": 1, "refs": [],
                "items": [item("refused", "permission denied"), item("other", "HTTP 404")],
            }))
            .unwrap()
        };
        core.store
            .save_jobs(&[job("failed"), job("paused"), job("cancelled")])
            .unwrap();
        core.engine.restore();
        let items = |job: &str| -> Vec<ItemStatus> {
            core.engine.items(job).iter().map(|i| i.status).collect()
        };
        let as_before = [ItemStatus::Failed, ItemStatus::Failed];
        // Access that was never missing changes nothing, nor does its loss.
        core.storage_seen(true);
        core.storage_seen(false);
        core.storage_seen(false);
        assert_eq!(items("failed"), as_before);
        core.storage_seen(true);
        let one_back = [ItemStatus::Pending, ItemStatus::Failed];
        assert_eq!(items("failed"), one_back);
        assert_eq!(core.engine.job("failed").unwrap().status, JobStatus::Queued);
        // A paused job stays paused, a cancelled one is left alone.
        assert_eq!(items("paused"), one_back);
        assert_eq!(core.engine.job("paused").unwrap().status, JobStatus::Paused);
        assert_eq!(items("cancelled"), as_before);
    }

    #[test]
    fn the_old_default_for_existing_files_moves_to_skip_once() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(&dir.path().join("library.db"))
            .unwrap()
            .set(
                "settings",
                &json!({ "conflictAction": "uniquify", "proxy": { "mode": "none" } }),
            )
            .unwrap();
        let core = open(dir.path(), false);
        assert_eq!(
            core.settings().conflict_action,
            settings::ConflictAction::Skip
        );
        // Chosen again afterwards, it stays.
        set(&core, |s| {
            s.conflict_action = settings::ConflictAction::Uniquify
        });
        drop(core);
        assert_eq!(
            open(dir.path(), false).settings().conflict_action,
            settings::ConflictAction::Uniquify
        );
    }

    /// The disk fails while the app starts: the settings in use are not the
    /// user's, who may have a proxy.
    #[test]
    fn settings_that_cannot_be_read_connect_nowhere_and_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        let store = Store::open(&db).unwrap();
        store
            .set("settings", &json!({ "theme": "forest" }))
            .unwrap();
        store.break_reads("kv", true);
        let fault = "abs(-9223372036854775807 - 1)";
        store.sql(&format!(
            "CREATE VIEW kv AS SELECT 'settings' AS key, {fault} AS value"
        ));
        drop(store);
        let core = open(dir.path(), true);
        assert!(logged(&core, "The settings could not be read"));
        assert!(core.damaged_library.is_none());
        assert!(core.apply_settings(Settings::default()).is_err());
        core.refresh_connection();
        let rig = rig();
        let reaches = |core: &Core| {
            let request = core.client.http().get(rig.server.uri());
            block(async move { request.send().await }).is_ok()
        };
        assert!(reaches(&rig.core) && !reaches(&core));
        core.store.sql("DROP VIEW kv");
        core.store.break_reads("kv", false);
        assert_eq!(open(dir.path(), true).settings().theme, "forest");
    }

    #[test]
    fn downloads_wait_while_the_library_has_no_room() {
        let rig = rig();
        let core = &rig.core;
        core.store.fill("jobs", true);
        start(core);
        core.engine.create(JobRequest::Refs {
            picks: Default::default(),
            title: None,
            creator: None,
            refs: vec![],
            options: Default::default(),
        });
        let full = || match core.engine.hold() {
            Some(Hold::Disk { need, .. }) => need == LIBRARY_ROOM,
            _ => false,
        };
        wait_until("the hold", full);
        core.store.fill("jobs", false);
        wait_until("the queue to be saved", || !full());
        assert_eq!(core.store.load_jobs().len(), 1);
    }

    #[test]
    fn proxy_settings_that_cannot_be_used_connect_nowhere() {
        let dir = tempfile::tempdir().unwrap();
        Store::open(&dir.path().join("library.db"))
            .unwrap()
            .set(
                "settings",
                &json!({ "proxy": { "mode": "custom", "url": "ftp://nowhere" } }),
            )
            .unwrap();
        let server = block(wiremock::MockServer::start());
        let core = open(dir.path(), true);
        let reached = || {
            let client = core.client.http();
            block(async { client.get(server.uri()).send().await.is_ok() })
        };
        let complaints = || {
            core.log
                .entries()
                .iter()
                .filter(|e| e.message.starts_with("The proxy settings are not usable"))
                .count()
        };
        assert!(!reached(), "not around the proxy");
        assert_eq!(complaints(), 1);
        set(&core, |s| s.proxy.url = "gopher://still-nowhere".into());
        assert!(!reached());
        assert_eq!(complaints(), 2);
        set(&core, |s| s.proxy.mode = ProxyMode::None);
        assert!(reached());
        assert!(logged(&core, "Network settings changed"));

        // Only the system's proxy is read again on request: a chosen one
        // leaves the connections as they are.
        core.client.set_http(blocked_client());
        core.refresh_connection();
        assert!(!reached());
        set(&core, |s| s.proxy.mode = ProxyMode::System);
        core.refresh_connection();
        assert_eq!(complaints(), 2);
    }

    #[test]
    fn a_damaged_library_is_logged() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("library.db"), "not a database ".repeat(400)).unwrap();
        let core = open(dir.path(), true);
        assert!(core.damaged_library.is_some());
        assert!(logged(&core, "The library was damaged"));
    }

    #[test]
    fn losing_the_network_is_said_once_and_retried() {
        let dir = tempfile::tempdir().unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let core = core_in(dir.path(), &format!("http://127.0.0.1:{port}"));
        core.log.set_level(Level::Debug);
        let cancel = CancellationToken::new();
        let (client, stop) = (Arc::clone(&core.client), cancel.clone());
        let request =
            tauri::async_runtime::spawn(
                async move { client.get_creator("patreon", "7", &stop).await },
            );
        wait_until("the retry", || logged(&core, "Retry 1 in"));
        cancel.cancel();
        assert!(block(request).unwrap().is_err());
        assert!(logged(&core, "No connection to Pawchive"));
    }

    #[test]
    fn downloads_wait_outside_the_window_and_on_a_full_drive() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), "http://127.0.0.1:9");
        let seen = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let statuses = Arc::clone(&seen);
        core.set_on_queue(Arc::new(move |status| statuses.lock().push(status.hold)));
        let hour = |in_hours: i64| {
            (chrono::Local::now() + chrono::Duration::hours(in_hours))
                .format("%H:%M")
                .to_string()
        };
        set(&core, |s| {
            s.schedule_enabled = true;
            s.schedule_start = hour(2);
            s.schedule_end = hour(3);
        });
        start(&core);
        // At once: not only when something was fetched already.
        assert!(matches!(core.engine.hold(), Some(Hold::Schedule { .. })));
        wait_until("the log", || {
            logged(&core, "Downloads wait for the download window")
        });
        set(&core, |s| s.schedule_enabled = false);
        wait_until("the downloads", || logged(&core, "Downloads continue"));
        assert_eq!(core.queue_status().hold, None);

        // More free space asked for than any drive has.
        set(&core, |s| s.min_free_space_mb = u32::MAX);
        wait_until("the full drive", || {
            matches!(core.engine.hold(), Some(Hold::Disk { .. }))
        });
        let Some(Hold::Disk { need, folder, .. }) = core.queue_status().hold else {
            panic!("held for the drive");
        };
        assert_eq!(need, u64::from(u32::MAX) * 1024 * 1024);
        assert_eq!(folder, core.settings().download_dir);
        wait_until("the log", || logged(&core, "Downloads wait: only "));
        // Other numbers for the same full drive are shown, but logged once.
        let need = u64::from(u32::MAX - 1) * 1024 * 1024;
        set(&core, |s| s.min_free_space_mb = u32::MAX - 1);
        wait_until(
            "the other number",
            || matches!(core.engine.hold(), Some(Hold::Disk { need: n, .. }) if n == need),
        );
        // A folder whose drive cannot be told does not hold anything up.
        let out = core.settings().download_dir;
        set(&core, |s| s.download_dir = "no-such-folder".into());
        wait_until("no hold", || core.engine.hold().is_none());
        set(&core, |s| s.download_dir = out.clone());
        set(&core, |s| s.min_free_space_mb = 0);
        wait_until("room again", || core.engine.hold().is_none());
        let full = |e: &&crate::logs::LogEntry| e.message.starts_with("Downloads wait: only ");
        assert_eq!(core.log.entries().iter().filter(full).count(), 1);
        wait_until("the window told", || seen.lock().last() == Some(&None));
        assert!(seen
            .lock()
            .iter()
            .any(|h| matches!(h, Some(Hold::Disk { .. }))));
        core.shutdown();
    }

    #[test]
    fn only_what_goes_to_a_full_drive_waits() {
        let mut s = Settings {
            download_dir: "a".into(),
            min_free_space_mb: 1,
            ..Settings::default()
        };
        let free =
            |f: &str| (f != "nowhere").then_some(if f.starts_with('b') { 1 << 30 } else { 1 });
        let folders = |f: &[&str]| f.iter().map(|f| f.to_string()).collect::<Vec<_>>();
        let told = |dirs: &[&str]| match full_among(&s, &folders(dirs), &free) {
            Some(Hold::Disk {
                full,
                others,
                folder,
                ..
            }) => (full, others, folder),
            other => panic!("{other:?}"),
        };
        let none: &[&str] = &[];
        assert_eq!(told(none), (folders(&["a"]), false, "a".into()));
        assert_eq!(told(&["a", "c"]), (folders(&["a", "c"]), false, "a".into()));
        assert_eq!(told(&["a", "b"]), (folders(&["a"]), true, "a".into()));
        assert_eq!(told(&["nowhere"]), (folders(&["a"]), true, "a".into()));
        s.download_dir = "b".into();
        assert_eq!(full_among(&s, &folders(&["b2"]), &free), None);
    }

    #[test]
    fn nothing_downloads_while_files_are_being_moved() {
        let rig = rig();
        rig.creator();
        let (post, _) = rig.post("1");
        rig.serve("/api/v1/patreon/user/7/posts", json!([post]));
        let source = rig.dir.path().join("old");
        std::fs::create_dir_all(&source).unwrap();
        std::fs::write(source.join("loose.bin"), "file of post 1").unwrap();
        block(async {
            let creators = vec![crate::organize::CreatorRef {
                service: "patreon".into(),
                id: "7".into(),
                name: "Aster Vale".into(),
            }];
            let source = Some(source.to_string_lossy().into_owned());
            crate::organize::Organizer::start_scan(&rig.core, source, creators)
                .unwrap()
                .await;
        });
        // Claimed and not yet run: the files count as being moved.
        let work = crate::organize::Organizer::start_apply(&rig.core).unwrap();
        rig.core.engine.set_hold(None);
        rig.start();
        wait_until("the hold", || {
            logged(&rig.core, "Downloads wait while files are organized")
        });
        assert_eq!(rig.core.engine.hold(), Some(Hold::Organizing));
        block(work);
        wait_until("the downloads", || rig.core.engine.hold().is_none());
    }

    /// The action chosen for when the queue is done, on a core with one job
    /// that ends at once (one for the post "slow" takes long). Tests have no way
    /// to sleep or shut down.
    fn when_done(
        action: WhenDone,
        counting: impl Fn(&Arc<Core>) + Send + Sync + 'static,
    ) -> (Arc<Core>, tempfile::TempDir, wiremock::MockServer) {
        let server = block(wiremock::MockServer::start());
        block(
            Mock::given(wiremock::matchers::path("/api/v1/patreon/user/7/post/slow"))
                .respond_with(ResponseTemplate::new(404).set_delay(Duration::from_secs(20)))
                .mount(&server),
        );
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), &server.uri());
        let watched = Arc::downgrade(&core);
        let once = std::sync::atomic::AtomicBool::new(false);
        core.set_on_queue(Arc::new(move |status| {
            if status.action_at.is_some() && !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
                if let Some(core) = watched.upgrade() {
                    counting(&core);
                }
            }
        }));
        start(&core);
        core.set_when_done(action);
        queue(&core, "404");
        (core, dir, server)
    }

    #[test]
    fn a_sleep_or_shutdown_that_fails_is_reported() {
        for action in [WhenDone::Sleep, WhenDone::Shutdown] {
            let (core, _dir, _server) = when_done(action, |_| {});
            wait_until("the report", || {
                logged(&core, "Could not sleep or shut down")
            });
            assert_eq!(core.queue_status().when_done, WhenDone::Nothing);
            assert_eq!(core.queue_status().action_at, None);
            core.shutdown();
        }
    }

    #[test]
    fn the_action_after_the_downloads_waits_for_unpacking() {
        let (core, _dir, _server) = when_done(WhenDone::Sleep, |core| {
            core.settings.write().keep_awake = true;
            assert!(core.unpack.begin_look());
        });
        wait_until("the wait", || {
            logged(&core, "Archives are being unpacked; the action")
        });
        core.shutdown();
    }

    #[test]
    fn a_countdown_can_be_called_off() {
        // By the button.
        let (core, _dir, _server) = when_done(WhenDone::Sleep, |core| core.cancel_when_done());
        wait_until("called off", || {
            logged(&core, "The action after the downloads was called off")
        });
        assert_eq!(core.queue_status().when_done, WhenDone::Nothing);
        assert_eq!(core.queue_status().action_at, None);
        core.shutdown();
        // And by choosing to do nothing.
        let (core, _dir, _server) = when_done(WhenDone::Sleep, |core| {
            core.set_when_done(WhenDone::Nothing)
        });
        wait_until("called off", || {
            logged(&core, "The action after the downloads was called off")
        });
        assert_eq!(core.queue_status().action_at, None);
        assert!(!logged(&core, "Could not sleep or shut down"));
        core.shutdown();
    }

    /// The action is chosen and counting down on a core nobody listens to;
    /// more downloads are queued meanwhile.
    #[test]
    fn new_downloads_during_the_countdown_come_first() {
        let server = block(wiremock::MockServer::start());
        block(
            Mock::given(wiremock::matchers::path("/api/v1/patreon/user/7/post/slow"))
                .respond_with(ResponseTemplate::new(404).set_delay(Duration::from_secs(20)))
                .mount(&server),
        );
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), &server.uri());
        start(&core);
        core.set_when_done(WhenDone::Sleep);
        queue(&core, "404");
        wait_until("the countdown", || core.queue_status().action_at.is_some());
        queue(&core, "slow");
        wait_until("postponed", || logged(&core, "New downloads started"));
        assert_eq!(core.queue_status().when_done, WhenDone::Sleep);
        assert_eq!(core.queue_status().action_at, None);
        assert!(!logged(&core, "Could not sleep or shut down"));
        // Called off while it waits: nothing happens after them either.
        core.cancel_when_done();
        assert_eq!(core.queue_status().when_done, WhenDone::Nothing);
        core.shutdown();
    }

    /// Someone changes their mind while it counts down.
    #[test]
    fn the_action_chosen_last_is_the_one_that_happens() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (core, _dir, _server) = when_done(WhenDone::Shutdown, move |core| {
            let tx = tx.clone();
            core.set_on_quit(Arc::new(move || {
                let _ = tx.send(());
            }));
            core.set_when_done(WhenDone::Quit)
        });
        rx.recv_timeout(Duration::from_secs(20)).expect("it quits");
        assert!(!logged(&core, "Could not sleep or shut down"));
        assert_eq!(core.queue_status().when_done, WhenDone::Nothing);
        core.shutdown();
    }

    #[test]
    fn the_action_waits_for_a_pdf_being_made() {
        let (core, _dir, _server) = when_done(WhenDone::Sleep, |core| {
            assert!(core.pdf.begin(&Default::default(), &std::env::temp_dir()));
        });
        std::thread::sleep(Duration::from_millis(1500));
        let off = "Could not sleep or shut down";
        assert!(core.pdf.at_work() && !logged(&core, off));
        core.pdf.run(&Default::default(), |_| None);
        wait_until("the action", || logged(&core, off));
        core.shutdown();
    }

    #[test]
    fn the_action_waits_for_files_being_organized() {
        let (core, _dir, _server) = when_done(WhenDone::Sleep, |core| {
            core.organizer.set_moving(true);
        });
        wait_until("postponed", || logged(&core, "Files are being organized"));
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(core.queue_status().when_done, WhenDone::Sleep);
        assert_eq!(core.queue_status().action_at, None);
        assert!(!logged(&core, "Could not sleep or shut down"));
        // It starts again by itself after that.
        core.organizer.set_moving(false);
        wait_until("the action", || {
            logged(&core, "Could not sleep or shut down")
        });
        core.shutdown();
    }

    /// Files that begin to move after the last look at the queue, right
    /// before the action.
    #[test]
    fn the_countdown_looks_once_more_before_it_acts() {
        let dir = tempfile::tempdir().unwrap();
        // (Not started: nothing else looks at the queue.)
        let core = open(dir.path(), true);
        core.set_when_done(WhenDone::Sleep);
        block(async { core.start_countdown() });
        core.organizer.set_moving(true);
        wait_until("postponed", || logged(&core, "Files are being organized"));
        assert_eq!(core.queue_status().when_done, WhenDone::Sleep);
        assert!(!logged(&core, "Could not sleep or shut down"));
    }

    /// The same as the app runs it, with a listener for the queue's status,
    /// which reads the countdown while it is told about the change.
    #[test]
    fn calling_off_as_the_countdown_ends_still_counts() {
        let dir = tempfile::tempdir().unwrap();
        let core = open(dir.path(), true);
        core.set_when_done(WhenDone::Sleep);
        let asked = Arc::downgrade(&core);
        let _step =
            crate::seam::testing::at("countdown-over", core.data_dir.display(), move |_| {
                asked.upgrade().unwrap().cancel_when_done();
            });
        block(async { core.start_countdown() });
        wait_until("called off", || {
            logged(&core, "The action after the downloads was called off")
        });
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(core.queue_status().when_done, WhenDone::Nothing);
        assert!(!logged(&core, "Could not sleep or shut down"));
    }

    #[test]
    fn new_downloads_during_the_countdown_do_not_lock_up_the_queue() {
        let (core, _dir, _server) = when_done(WhenDone::Sleep, |core| {
            queue(core, "slow");
        });
        wait_until("postponed", || logged(&core, "New downloads started"));
        let (tx, rx) = std::sync::mpsc::channel();
        let reader = Arc::clone(&core);
        std::thread::spawn(move || tx.send(reader.queue_status()));
        let status = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the queue's status can still be read");
        assert_eq!(status.when_done, WhenDone::Sleep);
        assert_eq!(status.action_at, None);
        core.shutdown();
    }

    #[test]
    fn outside_tests_the_countdown_lasts_a_minute() {
        let server = block(wiremock::MockServer::start());
        let dir = tempfile::tempdir().unwrap();
        drop(core_in(dir.path(), &server.uri()));
        let core = Core::new(CoreOptions {
            data_dir: dir.path().join("data"),
            log_file: None,
            origin_override: Some(server.uri()),
            in_memory: false,
            fast_timing: false,
        })
        .unwrap();
        // What waits is measured in minutes, too.
        set(&core, |s| s.auto_retry_minutes = 5);
        start(&core);
        core.set_when_done(WhenDone::Quit);
        let before = now_ms();
        queue(&core, "404");
        wait_until("the countdown", || core.queue_status().action_at.is_some());
        let at = core.queue_status().action_at.unwrap();
        assert!(at >= before + WHEN_DONE_DELAY_MS, "{}", at - before);
        core.cancel_when_done();
        core.shutdown();
    }

    #[test]
    fn the_action_waits_for_files_being_checked() {
        let (core, _dir, _server) = when_done(WhenDone::Shutdown, |core| {
            assert!(core.health.begin());
        });
        std::thread::sleep(Duration::from_millis(1500));
        let acted = logged(&core, "Could not sleep or shut down");
        core.shutdown();
        assert!(!acted, "it shut down while the files were being checked");
    }
}
