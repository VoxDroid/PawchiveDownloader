//! The download engine: owns the job queue, schedules items within the
//! concurrency limit, retries with backoff, resumes after pauses and restarts,
//! records finished files and writes the history.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::{Mutex, RwLock};
use sha2::{Digest, Sha256};
use tokio::sync::Notify;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::logs::Logger;
use crate::naming::template::parse_date;
use crate::net::limiter::{is_transient_status, Cancelled};
use crate::net::throttle::Throttle;
use crate::pawchive::client::{ApiError, PawchiveClient, Repeats};
use crate::pawchive::discord::is_discord;
use crate::pawchive::normalize::category_of;
use crate::pawchive::relay::{find_relay, is_live_relay, RelayIndex};
use crate::pawchive::types::{FileCategory, Post, RelayLink};
use crate::pawchive::urls::{canonical_path, split_service};
use crate::settings::{ConflictAction, ContentFormat, DownloadMode, Settings};
use crate::store::records::{CreatorShare, FileCounts, HistoryEntry};
use crate::store::Store;

use super::archive::{self, ArchiveEntry, EntryData};
use super::model::*;
use super::plan::{hashes_of, plan_known, texts_of, COMIC_INFO};
use super::transfer::{
    choose_target, finish, part_path, verify, write_text, FetchError, Fetcher, Progress,
};

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Notified when a job ends (for notifications and the watchlist).
/// Why no new transfer starts right now, although downloads are queued.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Hold {
    /// Outside the download window; it opens at this time (epoch ms).
    #[serde(rename_all = "camelCase")]
    Schedule { opens_at: i64 },
    /// A drive downloads go to is nearly full.
    #[serde(rename_all = "camelCase")]
    Disk {
        free: u64,
        need: u64,
        folder: String,
        /// The download folders on full drives.
        #[serde(skip)]
        full: Vec<String>,
        /// Downloads to other drives go on.
        others: bool,
    },
    /// Downloaded files are being organized (or put back).
    Organizing,
}

pub trait Hooks: Send + Sync {
    /// `still_running` counts the jobs that have not finished yet, so the
    /// app can wait for the whole batch before it notifies.
    fn job_finished(&self, job: &Job, entry: &HistoryEntry, still_running: usize);

    /// A file, or a folder with files, is complete.
    fn saved(&self, _path: &Path) {}
}

pub struct NoHooks;
impl Hooks for NoHooks {
    fn job_finished(&self, _: &Job, _: &HistoryEntry, _: usize) {}
}

/// Waits for the network when there is none: 15 s apart, for up to an hour
/// (an archive a minute apart, for up to four).
const OFFLINE_RETRY_MS: i64 = 15_000;
const OFFLINE_WAITS: u32 = 240;
/// A Mega file over the free quota is asked for again after this long: the
/// quota comes back within a few hours.
const QUOTA_WAIT: Duration = Duration::from_secs(60 * 60);
/// What an item says while it waits for that (the window knows these words).
const MEGA_QUOTA: &str = "Mega's free transfer quota is used up for now; the download goes on \
    when it resets, within a few hours";
/// Nothing waits longer than that (a site asks for five minutes at most).
/// Whatever would has a clock that was set back since.
const LONGEST_WAIT_MS: i64 = QUOTA_WAIT.as_millis() as i64;

/// Whether something waits until `at`.
fn still_waits(at: Option<i64>, now: i64) -> bool {
    at.is_some_and(|at| at > now && at - now <= LONGEST_WAIT_MS)
}

/// Whether this long went by since then. (A time to come is from before the
/// clock was set back.)
pub fn went_by(since: i64, now: i64, long: i64) -> bool {
    since > now || now - since >= long
}

/// So much an hour is written at most for the queue while files come in: a
/// large creator is megabytes of text, and each save goes to the disk twice.
const QUEUE_BYTES_AN_HOUR: u64 = 1_000_000_000;

/// How long the running downloads (so many bytes as text) are not saved again.
/// What their items came to is noted one by one meanwhile.
fn save_pause(bytes: usize) -> Duration {
    Duration::from_millis(bytes as u64 * 2 * 3_600_000 / QUEUE_BYTES_AN_HOUR)
}

/// How often a file or a lookup that failed is tried again by itself.
pub const AUTO_RETRIES: u32 = 3;
/// So many posts one after another that cannot be read end a lookup.
const UNREAD_IN_A_ROW: u32 = 5;

/// Tries to read the queue at the start.
const QUEUE_READS: u32 = 5;

/// Targets compare like the file system does: case-insensitively on Windows,
/// macOS and Android's shared storage, where `A.png` and `a.png` are the same
/// file.
fn fold(path: &Path) -> String {
    let key = fold_as(Names::HERE, &path.to_string_lossy());
    #[cfg(target_os = "macos")]
    {
        use unicode_normalization::UnicodeNormalization;
        if !key.is_ascii() {
            return key.nfc().collect();
        }
    }
    key
}

/// How this system tells two file names apart.
#[derive(Clone, Copy)]
enum Names {
    Windows,
    AnyCase,
    Exact,
}

impl Names {
    const HERE: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(any(target_os = "macos", target_os = "android")) {
        Self::AnyCase
    } else {
        Self::Exact
    };
}

fn fold_as(names: Names, path: &str) -> String {
    match names {
        Names::Windows => path.replace('/', "\\").to_lowercase(),
        Names::AnyCase => path.to_lowercase(),
        Names::Exact => path.to_string(),
    }
}

/// What a request downloads, to notice the same download queued twice.
fn signature(request: &JobRequest) -> String {
    let value = match request {
        JobRequest::Posts { posts, options, .. } => serde_json::json!({
            "posts": posts.iter().map(|p| (&p.post.service, &p.post.creator_id, &p.post.id, &p.file_indexes, &p.post.links)).collect::<Vec<_>>(),
            "options": options,
        }),
        other => serde_json::to_value(other).unwrap_or_default(),
    };
    value.to_string()
}

/// An item of a job, to change it.
fn find_item_mut<'a>(state: &'a mut State, job_id: &str, item_id: &str) -> Option<&'a mut Item> {
    state
        .jobs
        .iter_mut()
        .find(|j| j.id == job_id)
        .and_then(|j| j.items.iter_mut().find(|i| i.id == item_id))
}

/// A post by site, creator and id.
fn post_key(service: &str, creator_id: &str, post_id: &str) -> String {
    format!("{service}:{creator_id}:{post_id}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Pause,
    Cancel,
    Remove,
}

struct Active {
    cancel: CancellationToken,
    stop: Option<Stop>,
    progress: Arc<Progress>,
    label: String,
    work: Work,
}

/// Only a usable relay URL is in danger of expiring. A missing or stale
/// one needs a post lookup, which may not turn up a download at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lane {
    Regular,
    Live,
    Lookup,
}

impl Lane {
    fn of(item: &mut Item, now: i64) -> Self {
        if !item.is_temporary() {
            return Self::Regular;
        }
        item.keep_relays(|url| is_live_relay(url, now));
        if item.has_relay(|s| s.url.is_some()) {
            Self::Live
        } else {
            Self::Lookup
        }
    }
}

/// What a transfer is at. No other download is at the same meanwhile: it finds
/// it saved, once it is its turn.
struct Work {
    lane: Lane,
    job_id: String,
    post: PostRef,
    hashes: Vec<String>,
}

impl Work {
    fn of(job_id: &str, item: &Item, lane: Lane) -> Self {
        Self {
            lane,
            job_id: job_id.to_string(),
            post: item.post.clone(),
            hashes: item
                .hashes()
                .into_iter()
                .map(str::to_string)
                .chain(link_mark_of(item))
                .collect(),
        }
    }

    /// Whether an item of this job has to wait for it.
    fn is_before(&self, job_id: &str, item: &Item) -> bool {
        self.job_id != job_id
            && (self.post == item.post
                || item
                    .hashes()
                    .iter()
                    .any(|h| self.hashes.iter().any(|w| w == h)))
    }
}

/// A job as it was saved last.
struct Saved {
    hash: u64,
    bytes: usize,
    at: Instant,
    status: JobStatus,
}

#[derive(Default)]
struct State {
    /// Alternate between relay and regular work when there is only one slot.
    prefer_regular: bool,
    jobs: Vec<Job>,
    /// Keyed by `job_id/item_id`.
    active: HashMap<String, Active>,
    resolving: HashMap<String, CancellationToken>,
    /// Names taken (folded, see `fold`), and the item (`job/item`) that took
    /// each. An item waiting to try again keeps its name, and the part file
    /// beside it.
    reserved: HashMap<String, String>,
    /// The files (folded) an item with an outside link has saved so far, so
    /// trying it again does not fetch them again.
    hosted: HashMap<String, HashSet<String>>,
    /// Of the outside links at work (`job/item`): the file being fetched, and
    /// what stops that one alone.
    fetching: HashMap<String, (String, CancellationToken)>,
    /// Each job as last saved, so unchanged jobs are not rewritten, and large
    /// ones not all the time.
    saved: HashMap<String, Saved>,
    /// Jobs somebody changed: saved at once.
    dirty: HashSet<String>,
    /// The last item noted (see `Store::note_item`).
    noted: i64,
    /// When the first site that asked for a pause can be asked again.
    rested_at: Option<Instant>,
    /// Texts and archives saved since the app started (see `same_work`), and
    /// when and where.
    done: HashMap<String, (i64, PathBuf)>,
    speed: HashMap<String, VecDeque<(Instant, u64)>>,
}

/// The part file of a file behind an outside link: named after the link too,
/// so what one link left is never continued with the file of another.
fn hosted_part_path(target: &Path, link: &str) -> PathBuf {
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(mark_of(link));
    part_path(&target.with_file_name(name))
}

/// What the part files of a link have in their names.
fn mark_of(link: &str) -> String {
    format!(".{}", hex::encode(&Sha256::digest(link.as_bytes())[..4]))
}

impl State {
    /// Whether another item than `me` writes to this file now, or will.
    fn held_by_another(&self, path: &Path, me: &str) -> bool {
        self.reserved.get(&fold(path)).is_some_and(|o| o != me)
    }

    /// Deletes what an unfinished item left on disk, unless another download
    /// goes on with it.
    fn drop_partial(&self, options: &JobOptions, job_id: &str, item: &Item) {
        let me = key(job_id, &item.id);
        let mut item = item.clone();
        let theirs = |t: &String| self.held_by_another(Path::new(t), &me);
        item.target = item.target.filter(|t| !theirs(t));
        // An archive's go with those of its job (`clear_staging`).
        let zip = matches!(item.kind, ItemKind::Zip { .. });
        if zip && self.jobs.iter().any(|j| j.id == job_id) {
            return;
        }
        // The same link in the same folder: its parts have the same mark.
        let shared = match &item.kind {
            ItemKind::External { url, .. } => self.jobs.iter().any(|j| {
                j.options.download_dir == options.download_dir
                    && j.items.iter().any(|i| {
                        i.is_open()
                            && i.path == item.path
                            && key(&j.id, &i.id) != me
                            && matches!(&i.kind, ItemKind::External { url: u, .. } if u == url)
                    })
            }),
            _ => false,
        };
        if !shared {
            remove_partial(options, job_id, &item);
        }
    }

    /// Deletes the folder a job that is over put its archives together in,
    /// once nothing writes there any more.
    fn clear_staging(&mut self, job_id: &str) {
        let mine = format!("{job_id}/");
        if self.active.keys().any(|k| k.starts_with(&mine)) {
            return;
        }
        let over = |j: &&mut Job| j.id == job_id && j.status.finished();
        let Some(job) = self.jobs.iter_mut().find(over) else {
            return;
        };
        // What is still there did not get into its archive: tried again, it is
        // fetched again.
        for item in &mut job.items {
            let folder = Engine::staging_dir(&job.options, job_id, &item.id);
            if let ItemKind::Zip { entries, .. } = &mut item.kind {
                for e in entries.iter_mut() {
                    e.fetched &= !staged(&folder, e, "bin").exists();
                }
            }
        }
        let all = Path::new(&job.options.download_dir).join(STAGING);
        let _ = std::fs::remove_dir_all(all.join(job_id));
        // (Only when no other download has something in it.)
        let _ = std::fs::remove_dir(all);
    }

    /// Deletes what the failed files of a job that leaves the list had so
    /// far, unless another download goes on with it.
    fn clean_up(&self, job: &Job) {
        for item in job.items.iter().filter(|i| i.status == ItemStatus::Failed) {
            let at = Path::new(&job.options.download_dir).join(&item.path);
            let at = fold(item.target.as_deref().map_or(&at, |t| Path::new(t)));
            if !self.reserved.keys().any(|held| held.starts_with(&at)) {
                remove_partial(&job.options, &job.id, item);
            }
        }
    }

    /// Lets go of the names these items took.
    fn release(&mut self, whose: impl Fn(&str) -> bool) {
        self.reserved.retain(|_, owner| !whose(owner));
        self.hosted.retain(|owner, _| !whose(owner));
    }
}

enum Outcome {
    Done { target: PathBuf, bytes: u64 },
    Skipped(SkipReason),
    Failed(FetchError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobAction {
    Pause,
    Resume,
    Cancel,
    Retry,
    /// Downloads again the files skipped as already downloaded.
    Redownload,
    Remove,
    Top,
    Up,
    Down,
}

type RelaySlot = Arc<tokio::sync::Mutex<Option<(Instant, RelayIndex)>>>;

const RELAY_TTL: Duration = Duration::from_secs(10 * 60);

/// How long a file the site does not have any more is not asked for again.
const GONE_FOR_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// So many downloaded posts in a row end the scan of a creator that is known
/// to be complete up to there. A few more than the first are looked at for
/// posts the site got late.
const KNOWN_IN_A_ROW: usize = 20;

/// The most results of a search over a whole site in one download.
const MOST_RESULTS: u32 = 1000;

/// What a creator was scanned with, as far as it decides which files come.
fn how_of(options: &JobOptions) -> String {
    let options = JobOptions {
        stop_at_known: false,
        skip_downloaded: true,
        ..options.clone()
    };
    let text = serde_json::to_string(&options).unwrap_or_default();
    hex::encode(Sha256::digest(text.as_bytes()))
}
const STAGING: &str = ".pawchive-staging";
/// Words the window knows (src/lib/failures.ts).
const ONLY_BROWSER: &str = "the host gives this file only to a browser";
const DRIVE_REFUSED: &str =
    "Google Drive does not give this file: it is not shared with everyone, \
    or was downloaded too often today";
const DROPBOX_PAGE: &str =
    "Dropbox sent a page instead of the file: the link is gone or asks for a password";
const NEEDS_PASSWORD: &str = "the link needs a password";
const CUT: &str = "the shared folder has more than could be listed: not all of it was downloaded";
/// A link that could not be had in a way that does not pass at once (a closed
/// or cut folder, a file only a browser gets) is asked about again after this.
const LOOK_AGAIN_MS: i64 = 7 * DAY_MS;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// After so many files in a row that failed, the rest of a link waits for
/// another try.
const GIVE_UP_AFTER: u32 = 5;
/// The same for files the host would not give: some of a folder can be closed
/// by themselves, so it takes more of them.
const REFUSED_AFTER: u32 = 20;

/// What tells two items of the same outside link: they are not run at once,
/// so the second finds what the first saved.
fn link_mark_of(item: &Item) -> Option<String> {
    match &item.kind {
        ItemKind::External { url, .. } => Some(format!("link:{url}")),
        _ => None,
    }
}

fn key(job_id: &str, item_id: &str) -> String {
    format!("{job_id}/{item_id}")
}

/// Whether a path has this in it as a word.
fn names(path: &str, id: &str) -> bool {
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    !id.is_empty()
        && path.match_indices(id).any(|(at, _)| {
            !word(path[..at].chars().next_back()) && !word(path[at + id.len()..].chars().next())
        })
}

/// Whether a path tells that it is for this item's post (its creator, for
/// announcements), so a file nobody remembers there is one of it.
fn names_post(path: &str, item: &Item) -> bool {
    match &item.kind {
        ItemKind::Announcements { name } => names(path, name) || names(path, &item.post.creator_id),
        _ => names(path, &item.post.post_id),
    }
}

/// Who a file name of this item belongs to: its post, or the outside link a
/// file is from, so a link that several posts have is downloaded once.
fn owner(item: &Item) -> String {
    match &item.kind {
        ItemKind::External { url, .. } => {
            format!("link:{}", hex::encode(Sha256::digest(url.as_bytes())))
        }
        _ => item.post.key(),
    }
}

/// Where a file of an archive is put until all are there (`bin`), and while it
/// is fetched (`part`). Named for what it is: planned anew after the app was
/// closed, the archive can have others of the files.
fn staged(folder: &Path, entry: &ZipEntry, ending: &str) -> PathBuf {
    let source = entry.source.as_ref();
    let source = source.map(|s| match &entry.hash {
        Some(hash) => (hash, &s.name, None),
        None => (&s.path, &s.name, s.url.as_ref()),
    });
    let what = format!("{source:?} {}", entry.preview);
    let mark = hex::encode(&Sha256::digest(what.as_bytes())[..8]);
    folder.join(format!("{mark}.{ending}"))
}

/// What another download saves, too, when it has the same: a text or an archive
/// of a post, in one folder. (An archive with other files in it is another.)
/// None for what is known by its content, a thumbnail in place of a file, and
/// what depends on the rest of the download.
fn same_work(options: &JobOptions, item: &Item) -> Option<String> {
    let (dir, mode) = (&options.download_dir, options.mode);
    let inside: Vec<_> = match &item.kind {
        ItemKind::Zip { entries, .. } => entries.iter().map(|e| (&e.name, &e.hash)).collect(),
        // (What is behind a link is told file by file, see `outside`.)
        ItemKind::Links { .. } | ItemKind::Older { .. } | ItemKind::External { .. } => return None,
        _ if item.fallback || item.hash().is_some() => return None,
        _ => Vec::new(),
    };
    let post = item.post.key();
    Some(format!("{dir}|{mode:?}|{post}|{}|{inside:?}", item.id))
}

/// Whether an item is over, and what it saves is there.
fn is_saved(item: &Item) -> bool {
    use SkipReason::{Duplicate, Empty, Exists};
    match item.status {
        ItemStatus::Done => true,
        ItemStatus::Skipped => matches!(item.skip_reason, Some(Exists | Empty | Duplicate)),
        _ => false,
    }
}

/// The kinds of text (see `Store::texts_of`) that this item, being over, says are
/// saved with its post. The outside links are when no other has something left
/// to bring.
fn texts_with(job: &Job, item: &Item) -> Vec<&'static str> {
    // (A link with all left out, or for a browser, is noted with why in the
    // table `outside`, which says when to look again.)
    let noted = |i: &Item| {
        use SkipReason::{Browser, LeftOut, Size};
        i.status == ItemStatus::Skipped && matches!(i.skip_reason, Some(LeftOut | Size | Browser))
    };
    let through = |i: &Item| is_saved(i) || noted(i) || i.hopeless;
    let links = |i: &&Item| i.post == item.post && matches!(i.kind, ItemKind::External { .. });
    let over = match item.kind {
        ItemKind::External { .. } => job.items.iter().filter(links).all(through),
        _ => is_saved(item),
    };
    if over {
        texts_of(item)
    } else {
        Vec::new()
    }
}

/// Whether an item asks the site of its post, so the site's pauses are its own.
fn asks_its_site(item: &Item) -> bool {
    !matches!(
        item.kind,
        ItemKind::Text { .. } | ItemKind::Links { .. } | ItemKind::External { .. }
    )
}

/// Whose a file name is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whose {
    /// The item's own (see `owner`), or nobody's.
    Ours,
    /// Another's, whose file is there or on its way.
    Theirs,
    /// What is there has to be looked at: nobody remembers it, or it seems to
    /// be the very same file.
    Unknown,
}

/// What the Library remembers of a post besides its files.
fn words_of(post: &Post) -> crate::words::Words {
    let posted = parse_date(post.published.as_deref());
    crate::words::Words {
        post: post_key(&post.service, &post.creator_id, &post.id),
        title: post.title.clone(),
        posted: posted.map(|at| at.timestamp_millis()),
        tags: post.tags.clone(),
        ..Default::default()
    }
}

/// Whether a file nobody remembers is the one this item would save. One that
/// cannot be read counts as it: the setting for files that exist decides.
async fn holds(there: &Path, item: &Item) -> bool {
    match &item.kind {
        ItemKind::File { hash: Some(h), .. } => super::transfer::sha256_file(there.to_path_buf())
            .await
            .map_or(true, |found| found.eq_ignore_ascii_case(h)),
        ItemKind::Text { text } => tokio::fs::read(there)
            .await
            .map_or(true, |found| found == text.as_bytes()),
        // A preview or an archive: what it holds is only known once it is
        // here.
        _ => !there.is_file(),
    }
}

async fn same_content(a: &Path, b: &Path) -> bool {
    use super::transfer::sha256_file;
    let (a, b) = tokio::join!(sha256_file(a.into()), sha256_file(b.into()));
    a.is_ok_and(|a| b.is_ok_and(|b| a == b))
}

fn api_to_fetch(e: ApiError) -> FetchError {
    match e {
        ApiError::Cancelled => FetchError::Cancelled,
        ApiError::Status { status, .. } => FetchError::Status(status),
        ApiError::Network { message, .. } => FetchError::Network(message),
        ApiError::Format { .. } => FetchError::Network("unexpected answer".into()),
    }
}

impl From<Cancelled> for FetchError {
    fn from(_: Cancelled) -> Self {
        FetchError::Cancelled
    }
}

/// `dir/a.png` -> `dir/a_preview.png`, the thumbnail's file name.
fn preview_path(path: &str) -> String {
    let (dir, name) = match path.rfind('/') {
        Some(i) => (&path[..=i], &path[i + 1..]),
        None => ("", path),
    };
    let preview = match name.rfind('.') {
        Some(dot) if dot > 0 => format!("{}_preview{}", &name[..dot], &name[dot..]),
        _ => format!("{name}_preview.jpg"),
    };
    format!("{dir}{preview}")
}

/// The deepest folder that holds every path.
fn common_folder(paths: &[PathBuf]) -> Option<PathBuf> {
    let first = paths.first()?.parent()?.to_path_buf();
    let mut common: Vec<_> = first.components().collect();
    for p in &paths[1..] {
        let parent: Vec<_> = p
            .parent()
            .map(|d| d.components().collect())
            .unwrap_or_default();
        let n = common
            .iter()
            .zip(&parent)
            .take_while(|(a, b)| a == b)
            .count();
        common.truncate(n);
    }
    Some(common.iter().collect())
}

pub struct Engine {
    state: Mutex<State>,
    pub client: Arc<PawchiveClient>,
    fetcher: Fetcher,
    store: Arc<Store>,
    settings: Arc<RwLock<Settings>>,
    log: Arc<Logger>,
    hooks: RwLock<Arc<dyn Hooks>>,
    wake: Notify,
    /// Bumped on every change, so the UI knows when to refresh.
    version: AtomicU64,
    relays: Mutex<HashMap<String, RelaySlot>>,
    /// One save at a time: two saves running together could write an older
    /// copy of the queue after a newer one.
    saving: Mutex<()>,
    /// Why the queue cannot be saved now.
    unsaved: Mutex<Option<String>>,
    shutdown: CancellationToken,
    /// The runtime tasks run on. Commands and menu events arrive on threads
    /// without one (Tauri runs synchronous commands on the main thread), so
    /// the engine keeps its own handle instead of relying on the caller's.
    runtime: std::sync::OnceLock<tokio::runtime::Handle>,
    hold: RwLock<Option<Hold>>,
    /// Jobs finished since the app started, so watchers notice even a job
    /// that came and went between two of their checks.
    finished_total: AtomicU64,
    /// What the file picker listed last.
    pub listings: crate::hosts::Listings,
    unpacking: unpacking::Unpacking,
}

/// The message of a caught panic, for the log and the item's error.
fn panic_message(error: &tokio::task::JoinError) -> String {
    if !error.is_panic() {
        return "stopped".into();
    }
    format!("internal error ({error})")
}

impl Engine {
    pub fn new(
        client: Arc<PawchiveClient>,
        throttle: Arc<Throttle>,
        store: Arc<Store>,
        settings: Arc<RwLock<Settings>>,
        log: Arc<Logger>,
    ) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State::default()),
            fetcher: Fetcher {
                client: Arc::clone(&client),
                throttle,
            },
            client,
            store,
            settings,
            log,
            hooks: RwLock::new(Arc::new(NoHooks)),
            wake: Notify::new(),
            version: AtomicU64::new(1),
            relays: Mutex::new(HashMap::new()),
            saving: Mutex::new(()),
            unsaved: Mutex::new(None),
            shutdown: CancellationToken::new(),
            runtime: tokio::runtime::Handle::try_current()
                .map(std::sync::OnceLock::from)
                .unwrap_or_default(),
            hold: RwLock::new(None),
            finished_total: AtomicU64::new(0),
            listings: Default::default(),
            unpacking: Default::default(),
        })
    }

    pub fn hold(&self) -> Option<Hold> {
        self.hold.read().clone()
    }

    /// Stops (Some) or allows (None) new transfers. Running ones go on.
    /// Returns whether it changed.
    pub fn set_hold(&self, hold: Option<Hold>) -> bool {
        let changed = {
            let mut current = self.hold.write();
            let changed = *current != hold;
            *current = hold;
            changed
        };
        if changed {
            self.changed();
            self.wake.notify_one();
        }
        changed
    }

    /// Download folders of the jobs that still have something to fetch.
    pub fn pending_folders(&self) -> Vec<String> {
        let state = self.state.lock();
        let mut out: Vec<String> = Vec::new();
        for job in state.jobs.iter().filter(|j| runnable(j)) {
            let waiting = job.status == JobStatus::Resolving
                || job
                    .items
                    .iter()
                    .any(|i| matches!(i.status, ItemStatus::Pending | ItemStatus::Active));
            if waiting && !out.contains(&job.options.download_dir) {
                out.push(job.options.download_dir.clone());
            }
        }
        out
    }

    /// Puts failed files back in the queue once they have waited `after_ms`;
    /// each file gets `max` such second chances. Returns how many.
    pub fn auto_retry(self: &Arc<Self>, after_ms: i64, max: u32) -> usize {
        let now = now_ms();
        let mut count = 0;
        let (mut lookups, mut dirty) = (Vec::new(), Vec::new());
        {
            let mut state = self.state.lock();
            for job in state
                .jobs
                .iter_mut()
                .filter(|j| !matches!(j.status, JobStatus::Paused | JobStatus::Cancelled))
            {
                let mut any = false;
                for item in job.items.iter_mut().filter(|i| {
                    i.status == ItemStatus::Failed
                        && i.auto_retries < max
                        // (Asking again for what is gone is left to the user.)
                        && !self.only_gone(i)
                        && i.failed_at.is_some_and(|t| went_by(t, now, after_ms))
                }) {
                    try_again(item);
                    item.failed_at = None;
                    item.auto_retries += 1;
                    any = true;
                    count += 1;
                }
                // A lookup that failed as a whole, by the same rule.
                let at = job.finished_at.unwrap_or(now);
                if !any
                    && job.status == JobStatus::Failed
                    && job.request.is_some()
                    && !job.gone
                    && job.lookups < max
                    && went_by(at, now, after_ms)
                {
                    job.lookups += 1;
                    any = true;
                    count += 1;
                }
                if any {
                    dirty.push(job.id.clone());
                    if job.status.finished() && reopen(job) {
                        lookups.push(job.id.clone());
                    }
                }
            }
            state.dirty.extend(dirty);
        }
        for id in lookups {
            self.spawn_resolve(id);
        }
        if count > 0 {
            self.log.info(format!(
                "Trying {count} failed downloads again automatically"
            ));
            self.changed();
            self.wake.notify_one();
        }
        count
    }

    /// Any job not finished yet, paused ones included.
    pub fn has_unfinished(&self) -> bool {
        self.state.lock().jobs.iter().any(|j| !j.status.finished())
    }

    pub fn finished_total(&self) -> u64 {
        self.finished_total.load(Ordering::Relaxed)
    }

    /// Transfers running right now.
    pub fn active_count(&self) -> usize {
        self.state.lock().active.len()
    }

    /// Gives the engine the runtime to spawn its tasks on.
    pub fn attach_runtime(&self, handle: tokio::runtime::Handle) {
        let _ = self.runtime.set(handle);
    }

    /// Spawns a task from any thread. Returns None, and logs it, only if no
    /// runtime is known at all, which would be a wiring mistake.
    fn spawn<F>(&self, task: F) -> Option<tokio::task::JoinHandle<F::Output>>
    where
        F: std::future::Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let handle = tokio::runtime::Handle::try_current()
            .ok()
            .or_else(|| self.runtime.get().cloned());
        match handle {
            Some(h) => Some(h.spawn(task)),
            None => {
                self.log
                    .error("Could not start a background task: no runtime", None);
                None
            }
        }
    }

    pub fn set_hooks(&self, hooks: Arc<dyn Hooks>) {
        *self.hooks.write() = hooks;
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    fn changed(&self) {
        self.version.fetch_add(1, Ordering::Relaxed);
        self.wake.notify_one();
    }

    // ------------------------------------------------------------- lifecycle

    /// Loads saved jobs. Whatever was transferring when the app stopped goes
    /// back to the queue and resumes from its part file.
    pub fn restore(self: &Arc<Self>) {
        let mut read = self.store.read_jobs();
        for _ in 1..QUEUE_READS {
            if read.is_err() {
                std::thread::sleep(Duration::from_millis(50));
                read = self.store.read_jobs();
            }
        }
        // (What was not read stays where it is.)
        let (mut jobs, mut noted) = read.unwrap_or_else(|e| {
            self.log.error("Could not read the download queue", Some(e));
            Default::default()
        });
        let mut resolve = Vec::new();
        for job in &mut jobs {
            let left = noted.remove(&job.id).unwrap_or_default();
            job.noted
                .extend(left.into_iter().map(|i| (i.id.clone(), i)));
            for item in &mut job.items {
                if item.status != ItemStatus::Active {
                    continue;
                }
                item.status = ItemStatus::Pending;
                // The app closed before the transfer heard of the cancelling.
                if job.status == JobStatus::Cancelled {
                    item.status = ItemStatus::Cancelled;
                    remove_partial(&job.options, &job.id, item);
                }
            }
            if job.request.is_some() && !job.status.finished() {
                job.error = None;
                resolve.push(job.id.clone());
            }
        }
        if let Err(e) = self.store.learn_names(&jobs) {
            self.log.warn("Could not read whose the files are", Some(e));
        }
        let count = jobs.len();
        let ids: Vec<String> = jobs.iter().map(|j| j.id.clone()).collect();
        {
            let mut state = self.state.lock();
            state.jobs = jobs;
            state.noted = self.store.last_note();
            // Its last item was noted, but not any more that this was the last.
            for id in &ids {
                self.check_finished(&mut state, id);
            }
        }
        for id in resolve {
            self.spawn_resolve(id);
        }
        if count > 0 {
            self.log
                .info(format!("Restored {count} jobs from the last session"));
        }
        self.changed();
    }

    /// Runs the scheduler and the autosave until shutdown.
    pub async fn run(self: Arc<Self>) {
        let _ = tokio::runtime::Handle::try_current().map(|h| self.attach_runtime(h));
        let saver = Arc::clone(&self);
        self.spawn(async move {
            let (mut saved, mut left) = (0, false);
            let mut tick = tokio::time::interval(Duration::from_secs(2));
            loop {
                tokio::select! {
                    _ = tick.tick() => {},
                    _ = saver.shutdown.cancelled() => break,
                }
                let v = saver.version();
                if v != saved || left {
                    saved = v;
                    left = saver.write_queue(false);
                }
            }
        });
        loop {
            self.pump();
            let wait = self
                .next_wake()
                .unwrap_or(Duration::from_secs(5))
                .min(Duration::from_secs(5));
            tokio::select! {
                _ = self.wake.notified() => {},
                _ = tokio::time::sleep(wait) => {},
                _ = self.shutdown.cancelled() => break,
            }
        }
    }

    /// Saves the queue with the live byte counts of running items.
    pub fn save(&self) {
        self.write_queue(true);
    }

    /// Writes the jobs that changed since they were saved: `all` of them, or
    /// those somebody changed and those that are over at once, and a running one
    /// the less often the larger it is. Says whether something is left to write.
    fn write_queue(&self, all: bool) -> bool {
        use std::hash::{Hash, Hasher};
        let _saving = self.saving.lock();
        let now = Instant::now();
        let mut left = false;
        let (order, due, noted) = {
            let mut state = self.state.lock();
            let state = &mut *state;
            let dirty = std::mem::take(&mut state.dirty);
            // (Paused, a job can still be looked up.)
            let changing = |j: &Job| runnable(j) || j.request.is_some();
            let running = state.jobs.iter().filter(|j| changing(j));
            let bytes = running
                .filter_map(|j| state.saved.get(&j.id))
                .map(|s| s.bytes);
            let pause = save_pause(bytes.sum());
            let mut due = Vec::new();
            for job in &state.jobs {
                let before = state.saved.get(&job.id);
                let same = before.filter(|s| s.status == job.status);
                if let Some(before) = same.filter(|_| !all && !dirty.contains(&job.id)) {
                    if !changing(job) || now.duration_since(before.at) < pause {
                        left |= changing(job);
                        continue;
                    }
                }
                let mut job = job.clone();
                for item in &mut job.items {
                    if let Some(a) = state.active.get(&key(&job.id, &item.id)) {
                        let (bytes, total) = a.progress.get();
                        item.bytes = bytes;
                        item.total_bytes = total;
                    }
                }
                // (One somebody changed can be as it was saved, but not as an item
                // was noted since.)
                let before = before.filter(|_| !dirty.contains(&job.id));
                due.push((job, before.map(|s| s.hash)));
            }
            let order: Vec<String> = state.jobs.iter().map(|j| j.id.clone()).collect();
            (order, due, state.noted)
        };
        // Without the lock: a large creator takes a moment.
        let (mut changed, mut written) = (Vec::new(), HashMap::new());
        for (job, before) in due {
            // (Turning a job into text cannot fail.)
            let json = serde_json::to_string(&job).unwrap_or_default();
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            json.hash(&mut hasher);
            let saved = Saved {
                hash: hasher.finish(),
                bytes: json.len(),
                at: now,
                status: job.status,
            };
            if before != Some(saved.hash) {
                changed.push((job.id.clone(), json));
            }
            written.insert(job.id, saved);
        }
        let result = self.store.sync_jobs(&order, &changed, noted);
        let mut state = self.state.lock();
        let mut unsaved = self.unsaved.lock();
        if let Err(e) = &result {
            state.saved.clear();
            // (Tried again every two seconds: said once.)
            if unsaved.is_none() {
                self.log
                    .error("Could not save the download queue", Some(e.clone()));
            }
        } else {
            let there: HashSet<String> = order.into_iter().collect();
            state.saved.extend(written);
            state.saved.retain(|id, _| there.contains(id));
        }
        *unsaved = result.err();
        left || unsaved.is_some()
    }

    /// Whether the queue cannot be saved because the disk is full.
    pub fn library_full(&self) -> bool {
        let unsaved = self.unsaved.lock();
        unsaved.as_ref().is_some_and(|e| e.contains("disk is full"))
    }

    /// Stops every transfer (keeping part files) and saves the queue.
    pub fn shutdown(&self) {
        self.shutdown.cancel();
        {
            let state = self.state.lock();
            for a in state.active.values() {
                a.cancel.cancel();
            }
            for c in state.resolving.values() {
                c.cancel();
            }
        }
        self.save();
    }

    fn next_wake(&self) -> Option<Duration> {
        let state = self.state.lock();
        let now = now_ms();
        // (One that is over is no reason to look again and again, when downloads
        // are held or all places taken.)
        let rest = state.rested_at.map(|at| at.duration_since(Instant::now()));
        let rest = rest.filter(|left| !left.is_zero());
        state
            .jobs
            .iter()
            .filter(|j| runnable(j))
            .flat_map(|j| j.items.iter())
            .filter(|i| i.status == ItemStatus::Pending)
            .filter(|i| still_waits(i.not_before, now))
            .filter_map(|i| i.not_before)
            .map(|t| Duration::from_millis((t - now) as u64))
            .chain(rest)
            .min()
    }

    // ------------------------------------------------------------ queries

    /// Whether files wait for the network while none comes in. One that is
    /// tried again waits on until something arrives.
    pub fn waits_for_network(&self) -> bool {
        let state = self.state.lock();
        let mut waits = false;
        for job in state
            .jobs
            .iter()
            .filter(|j| matches!(j.status, JobStatus::Queued | JobStatus::Running))
        {
            for item in &job.items {
                if item.status == ItemStatus::Active {
                    let active = state.active.get(&key(&job.id, &item.id));
                    let bytes = active.map_or(0, |a| a.progress.get().0);
                    if item.waits == 0 || bytes > item.bytes {
                        return false;
                    }
                }
                waits |= item.waits > 0
                    && matches!(item.status, ItemStatus::Active | ItemStatus::Pending);
            }
        }
        waits
    }

    pub fn summaries(&self) -> Vec<JobSummary> {
        let mut state = self.state.lock();
        let state = &mut *state;
        let now = Instant::now();
        let mut out = Vec::with_capacity(state.jobs.len());
        for job in &state.jobs {
            let mut items_live = Vec::new();
            let mut current = Vec::new();
            for item in &job.items {
                if item.status == ItemStatus::Active {
                    if let Some(a) = state.active.get(&key(&job.id, &item.id)) {
                        let (bytes, total) = a.progress.get();
                        items_live.push((bytes, total));
                        if current.len() < 4 {
                            current.push(a.label.clone());
                        }
                        continue;
                    }
                }
            }
            let mut stats = compute_stats(&job.items);
            // Replace saved counts of running items with live ones.
            stats.partial = 0.0;
            for item in job.items.iter().filter(|i| i.status == ItemStatus::Active) {
                stats.bytes -= item.bytes;
                stats.total_bytes -= item.total_bytes.max(item.bytes);
            }
            for (bytes, total) in items_live {
                stats.bytes += bytes;
                stats.total_bytes += total.max(bytes);
                if total > 0 {
                    stats.partial += (bytes as f64 / total as f64).min(1.0);
                }
            }
            // Those that go on later keep what they have, on the bar as well.
            for item in job.items.iter().filter(|i| i.status == ItemStatus::Pending) {
                if item.total_bytes > 0 {
                    stats.partial += (item.bytes as f64 / item.total_bytes as f64).min(1.0);
                }
            }
            let samples = state.speed.entry(job.id.clone()).or_default();
            samples.push_back((now, stats.bytes));
            while samples.len() > 2 && now.duration_since(samples[0].0) > Duration::from_secs(4) {
                samples.pop_front();
            }
            let speed = match (samples.front(), samples.back()) {
                (Some(a), Some(b)) if b.0 > a.0 && stats.active > 0 => {
                    b.1.saturating_sub(a.1) as f64 / b.0.duration_since(a.0).as_secs_f64()
                }
                _ => 0.0,
            };
            out.push(JobSummary {
                id: job.id.clone(),
                title: job.title.clone(),
                subtitle: job.subtitle.clone(),
                creator: job.creator.clone(),
                status: job.status,
                mode: job.options.mode,
                created_at: job.created_at,
                started_at: job.started_at,
                finished_at: job.finished_at,
                post_count: job.post_count,
                stats,
                scan: job.scan,
                lookup_left: job.request.is_some() && job.status.finished(),
                error: job.error.clone(),
                speed,
                current,
                folder: job_folder(job).to_string_lossy().into_owned(),
                // A shared link downloaded by itself leads back to the link.
                browse_url: browse_url(job.creator.as_ref(), &job.refs).or_else(|| {
                    let link = job.asked.only_links.as_ref().and_then(|l| l.first());
                    link.filter(|_| job.refs.is_empty()).cloned()
                }),
            });
        }
        let ids: HashSet<&String> = state.jobs.iter().map(|j| &j.id).collect();
        state.speed.retain(|id, _| ids.contains(id));
        out
    }

    pub fn items(&self, job_id: &str) -> Vec<ItemView> {
        let state = self.state.lock();
        let Some(job) = state.jobs.iter().find(|j| j.id == job_id) else {
            return vec![];
        };
        job.items
            .iter()
            .map(|item| {
                let me = key(job_id, &item.id);
                let active = state.active.get(&me).map(|a| Arc::clone(&a.progress));
                let (mut bytes, mut total_bytes) = active
                    .as_ref()
                    .map_or((item.bytes, item.total_bytes), |p| p.get());
                // While it is unpacked, its bar is about that.
                let unpack = active.or_else(|| self.unpacking.progress_of(&me));
                let unpack = unpack.filter(|p| p.unpacking.load(Ordering::Relaxed));
                if let Some(p) = &unpack {
                    bytes = p.unpacked.load(Ordering::Relaxed);
                    total_bytes = p.unpack_total.load(Ordering::Relaxed);
                }
                ItemView {
                    id: item.id.clone(),
                    kind: item.kind_name(),
                    label: item.label.clone(),
                    path: item.path.clone(),
                    target: item.target.clone(),
                    status: item.status,
                    bytes,
                    total_bytes,
                    attempts: item.attempts,
                    error: item.error.clone(),
                    skip_reason: item.skip_reason,
                    fallback: item.fallback,
                    service: item.post.service.clone(),
                    creator_id: item.post.creator_id.clone(),
                    post_id: item.post.post_id.clone(),
                    building: state
                        .active
                        .get(&key(job_id, &item.id))
                        .is_some_and(|a| a.progress.building.load(Ordering::Relaxed)),
                    link: match &item.kind {
                        ItemKind::External { url, .. } | ItemKind::Browser { url } => {
                            Some(url.clone())
                        }
                        _ => None,
                    },
                    files: item.shared.tally(),
                    unpacking: unpack.is_some(),
                    left: item.unpack.first().cloned(),
                }
            })
            .collect()
    }

    pub fn job(&self, job_id: &str) -> Option<Job> {
        self.state
            .lock()
            .jobs
            .iter()
            .find(|j| j.id == job_id)
            .cloned()
    }

    /// Jobs not finished and not paused.
    pub fn busy_count(&self) -> usize {
        self.state
            .lock()
            .jobs
            .iter()
            .filter(|j| !j.status.finished() && j.status != JobStatus::Paused)
            .count()
    }

    // ------------------------------------------------------------- create

    pub fn create(self: &Arc<Self>, request: JobRequest) -> String {
        self.create_checked(request).0
    }

    /// Queues a request, or returns the job already doing exactly the same
    /// (true) so a double click does not download everything twice.
    pub fn create_checked(self: &Arc<Self>, request: JobRequest) -> (String, bool) {
        let made = self.add(request);
        self.changed();
        self.write_queue(false);
        made
    }

    /// Queues many requests; the list is saved once, after the last.
    pub fn create_all(self: &Arc<Self>, requests: Vec<JobRequest>) -> Vec<(String, bool)> {
        let made = requests.into_iter().map(|r| self.add(r)).collect();
        self.changed();
        self.write_queue(false);
        made
    }

    fn add(self: &Arc<Self>, request: JobRequest) -> (String, bool) {
        let sig = signature(&request);
        if let Some(existing) = self
            .state
            .lock()
            .jobs
            .iter()
            .find(|j| !j.status.finished() && j.signature.as_deref() == Some(sig.as_str()))
        {
            return (existing.id.clone(), true);
        }
        let settings = self.settings.read().clone();
        let options = JobOptions::from_settings(&settings, request.options());
        let mut job = Job {
            id: uuid::Uuid::new_v4().to_string(),
            created_at: now_ms(),
            started_at: None,
            finished_at: None,
            title: String::new(),
            subtitle: String::new(),
            creator: None,
            status: JobStatus::Resolving,
            options,
            request: None,
            scan: None,
            post_count: 0,
            items: vec![],
            error: None,
            refs: vec![],
            signature: Some(sig),
            whole: None,
            others: vec![],
            asked: Default::default(),
            picks: Default::default(),
            lookups: 0,
            gone: false,
            noted: Default::default(),
        };
        job.asked = request.options().clone();
        job.picks = picks_of(&request);
        // (The comments of posts that came with it are looked up first.)
        let resolve = match request {
            JobRequest::Posts { .. } => job.options.comment_links,
            JobRequest::Link { .. } => false,
            _ => true,
        };
        if resolve {
            job.request = Some(request.clone());
        }
        match &request {
            JobRequest::Posts {
                title,
                creator,
                posts,
                ..
            } => {
                job.creator = creator.clone();
                job.title = title
                    .clone()
                    .or_else(|| {
                        posts.first().map(|p| {
                            if p.post.title.is_empty() {
                                p.post.id.clone()
                            } else {
                                p.post.title.clone()
                            }
                        })
                    })
                    .unwrap_or_else(|| "Posts".into());
                job.subtitle = job
                    .creator
                    .as_ref()
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                if !resolve {
                    let selected: Vec<(Post, Option<Vec<u32>>)> = posts
                        .iter()
                        .map(|p| (p.post.clone(), p.file_indexes.clone()))
                        .collect();
                    let mut known = self.known_for(&job.options, selected.iter().map(|(p, _)| p));
                    self.plan_into(&mut job, &selected, &mut known);
                    job.status = JobStatus::Queued;
                }
            }
            JobRequest::Refs {
                title,
                creator,
                refs,
                ..
            } => {
                job.creator = creator.clone();
                job.title = title
                    .clone()
                    .unwrap_or_else(|| format!("Posts: {}", refs.len()));
                job.subtitle = job
                    .creator
                    .as_ref()
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
            }
            JobRequest::Creator {
                service,
                creator_id,
                ..
            } => {
                job.title = creator_id.clone();
                job.creator = Some(CreatorInfo {
                    service: service.clone(),
                    id: creator_id.clone(),
                    name: creator_id.clone(),
                });
            }
            JobRequest::Search { site, query, .. } => {
                job.title = format!("\"{query}\"");
                job.subtitle = site.name().to_string();
            }
            JobRequest::Link { url, title, .. } => {
                // (The files themselves, whatever the format of posts.)
                job.options.mode = DownloadMode::Individual;
                // By this the history can ask for it again.
                job.asked.only_links = Some(vec![url.clone()]);
                job.options.only_links = job.asked.only_links.clone();
                let item = super::plan::link_item(url, title.as_deref(), &job.options);
                let named = title.clone().filter(|t| !t.trim().is_empty());
                job.title = named.unwrap_or_else(|| {
                    item.as_ref()
                        .map_or_else(|| super::plan::short_link(url), |i| i.label.clone())
                });
                match item {
                    Some(item) => {
                        job.subtitle = item.post.creator_id.clone();
                        job.items.push(item);
                        job.status = JobStatus::Queued;
                    }
                    None => {
                        job.error = Some("unsupported".into());
                        job.status = JobStatus::Queued;
                    }
                }
            }
        }
        let id = job.id.clone();
        let queued = if resolve {
            format!("Queued \"{}\", looking up posts", job.title)
        } else {
            format!("Queued \"{}\" ({} items)", job.title, job.items.len())
        };
        seam!("job-planned", job.options.download_dir);
        {
            let mut state = self.state.lock();
            // Planning ran without the lock: the same request sent at the
            // same moment (a double click, two windows) may be in by now.
            if let Some(existing) = state
                .jobs
                .iter()
                .find(|j| !j.status.finished() && j.signature == job.signature)
            {
                return (existing.id.clone(), true);
            }
            self.log.info(queued);
            state.jobs.push(job);
            if !resolve {
                self.check_finished(&mut state, &id);
            }
        }
        if resolve {
            self.spawn_resolve(id.clone());
        }
        (id, false)
    }

    /// Plans posts into the job. `known` collects hashes so the same file in
    /// several posts is fetched once per job.
    fn plan_into(
        &self,
        job: &mut Job,
        posts: &[(Post, Option<Vec<u32>>)],
        known: &mut HashSet<String>,
    ) {
        let now = now_ms();
        // A post asked for twice is saved once, and posts of two creators
        // that share an id keep their items apart: items are found by id.
        let mut planned: HashSet<(String, String, String)> = job
            .refs
            .iter()
            .map(|r| (r.service.clone(), r.creator_id.clone(), r.post_id.clone()))
            .collect();
        let mut ids: HashSet<String> = job.items.iter().map(|i| i.id.clone()).collect();
        if self.settings.read().record_history {
            // (Only the search and the titles of the Library go by it.)
            let words = posts.iter().map(|(post, _)| words_of(post)).collect();
            let _ = self.store.index.note_posts(words);
        }
        for (post, indexes) in posts {
            if !planned.insert((
                post.service.clone(),
                post.creator_id.clone(),
                post.id.clone(),
            )) {
                continue;
            }
            if job.options.complete_folders {
                *known = self.known_for(&job.options, [post]);
            }
            let of = post_key(&post.service, &post.creator_id, &post.id);
            let mut texts = self.store.texts_of(&of);
            // What was behind a link and is not there any more is fetched
            // again, however the post's own files are. And a link that is
            // through is not asked about, whatever those are (a post can be
            // nothing but its links), unless files or a link were asked for
            // by hand.
            let mut through: HashSet<&str> = HashSet::new();
            if job.options.download_links {
                let options = &job.options;
                let mark = options.link_mark(options.link_files.as_deref(), &[]);
                let by_hand = indexes.is_some() || options.only_links.is_some();
                for link in post.links.iter() {
                    if crate::hosts::detect(link).is_none() {
                        continue;
                    }
                    if !self.store.outside_complete(&of, &[link], &mark, now) {
                        texts.remove("outside");
                    } else if options.skip_downloaded && !by_hand {
                        through.insert(link);
                    }
                }
            }
            let mut items = plan_known(
                post,
                job.creator.as_ref(),
                &job.options,
                indexes.as_deref(),
                known,
                &texts,
                now,
            );
            for item in &mut items {
                if ids.contains(&item.id) {
                    item.id = format!("{}:{}:{}", post.service, post.creator_id, item.id);
                }
                ids.insert(item.id.clone());
                // Over before the app was closed.
                if let Some(over) = job.noted.remove(&item.id) {
                    *item = over;
                }
            }
            // Where nothing else of the post would stand in the list, what
            // was had of its links does, so that it can be asked for again.
            let of_files =
                |i: &Item| matches!(i.kind, ItemKind::File { .. } | ItemKind::Zip { .. });
            let alone = !items.iter().any(of_files);
            items.retain_mut(|item| match &item.kind {
                // (One that is over was so before the app was closed.)
                ItemKind::External { url, .. }
                    if item.status == ItemStatus::Pending && through.contains(url.as_str()) =>
                {
                    item.status = ItemStatus::Skipped;
                    item.skip_reason = Some(SkipReason::Duplicate);
                    alone && self.store.has_link_files(&of, url)
                }
                _ => true,
            });
            if job.options.skip_downloaded {
                for item in &items {
                    if let (Some(h), ItemStatus::Pending) = (item.hash(), item.status) {
                        known.insert(h.to_string());
                    }
                }
            }
            if job.options.mode == DownloadMode::Links {
                items = super::plan::list_links(job, post, items, now);
            }
            job.items.extend(items);
            job.refs.push(PostRef {
                service: post.service.clone(),
                creator_id: post.creator_id.clone(),
                post_id: post.id.clone(),
            });
            job.post_count += 1;
        }
    }

    // ------------------------------------------------------------ resolve

    fn spawn_resolve(self: &Arc<Self>, job_id: String) {
        let spawned_id = job_id.clone();
        let cancel = self.shutdown.child_token();
        self.state
            .lock()
            .resolving
            .insert(job_id.clone(), cancel.clone());
        let engine = Arc::clone(self);
        let spawned = self.spawn(async move {
            // The lookup runs in its own task so a panic in it is caught here
            // and fails the job instead of leaving it looking up forever.
            let worker = Arc::clone(&engine);
            let (id, token) = (job_id.clone(), cancel.clone());
            let result = match tokio::spawn(async move { worker.resolve(&id, &token).await }).await
            {
                Ok(result) => result,
                Err(error) => {
                    engine.log.error(
                        "Looking up posts stopped unexpectedly",
                        Some(panic_message(&error)),
                    );
                    Err(ApiError::Network {
                        message: panic_message(&error),
                        url: String::new(),
                    })
                }
            };
            let mut state = engine.state.lock();
            // Called off: nothing of its end counts, and by now the job may
            // be gone or have another lookup.
            let ended = (!cancel.is_cancelled()).then(|| state.resolving.remove(&job_id));
            let job = state.jobs.iter_mut().find(|j| j.id == job_id);
            let (Some(_), Some(job)) = (ended, job) else {
                return;
            };
            match result {
                Ok(()) => {
                    job.request = None;
                    job.lookups = 0;
                    job.noted.clear();
                    if job.post_count == 0 {
                        job.error = Some("nothing-found".into());
                    }
                    if job.status == JobStatus::Resolving {
                        // Its files start downloading while posts are still
                        // looked up.
                        let active = job.items.iter().any(|i| i.status == ItemStatus::Active);
                        job.status = if active {
                            JobStatus::Running
                        } else {
                            JobStatus::Queued
                        };
                    }
                    engine.log.info(format!(
                        "Resolved \"{}\": {} posts, {} items",
                        job.title,
                        job.post_count,
                        job.items.len()
                    ));
                    engine.check_finished(&mut state, &job_id);
                }
                Err(error) => {
                    job.error = Some(error.to_string());
                    job.gone = error.not_found();
                    engine.log.error(
                        format!("Could not look up \"{}\"", job.title),
                        Some(error.to_string()),
                    );
                    // What it had found by then is still downloaded, and then
                    // the job has failed (see check_finished). A paused one
                    // looks again when it goes on.
                    if job.status == JobStatus::Resolving {
                        job.status = JobStatus::Queued;
                    }
                    engine.check_finished(&mut state, &job_id);
                }
            }
            // (A paused one would not be saved otherwise.)
            state.dirty.insert(job_id);
            drop(state);
            engine.changed();
        });
        if spawned.is_none() {
            self.state.lock().resolving.remove(&spawned_id);
        }
    }

    fn with_job<R>(&self, job_id: &str, f: impl FnOnce(&mut Job) -> R) -> Option<R> {
        let mut state = self.state.lock();
        state.jobs.iter_mut().find(|j| j.id == job_id).map(f)
    }

    /// Writes what a lookup found into its job, unless it was called off.
    fn found(&self, job_id: &str, lookup: &CancellationToken, f: impl FnOnce(&mut Job)) {
        let mut state = self.state.lock();
        if lookup.is_cancelled() {
            return;
        }
        if let Some(job) = state.jobs.iter_mut().find(|j| j.id == job_id) {
            f(job);
        }
    }

    /// Fetches the full post when the listing left files or text out, or when
    /// it is `needed` anyway. Tells whether it was fetched. One that cannot be
    /// read now is an error, unless this is the `last` try: then what the
    /// listing has of it is better than nothing.
    async fn hydrate(
        &self,
        post: Post,
        options: &JobOptions,
        (needed, last): (bool, bool),
        cancel: &CancellationToken,
    ) -> Result<(Post, bool), ApiError> {
        // A message is all there is of it.
        if is_discord(&post.service) {
            return Ok((post, true));
        }
        let filters_text = options.filter.scope == super::filter::FilterScope::All
            && !(options.filter.keywords.is_empty() && options.filter.skip_words.is_empty());
        let wants_text = options.save_content != ContentFormat::None
            || options.save_metadata
            || options.save_links
            || options.download_links
            || filters_text;
        if !needed && !post.incomplete && !wants_text && !post.content_html.contains("<img") {
            return Ok((post, false));
        }
        match self
            .client
            .get_post(&post.service, &post.creator_id, &post.id, cancel)
            .await
        {
            Ok(full) => Ok((full, true)),
            Err(ApiError::Cancelled) => Err(ApiError::Cancelled),
            // (One that is gone is not what was asked for either.)
            Err(e) if (needed || !last) && !e.not_found() => Err(e),
            Err(e) => {
                self.log.warn(
                    format!("Using the listing for post {}", post.id),
                    Some(e.to_string()),
                );
                Ok((post, false))
            }
        }
    }

    /// Looks up the posts a job asked for and plans them as they arrive, so
    /// downloads start while a large creator is still being scanned.
    async fn resolve(
        self: &Arc<Self>,
        job_id: &str,
        cancel: &CancellationToken,
    ) -> Result<(), ApiError> {
        let Some((request, options, mut planned, last)) = self.with_job(job_id, |j| {
            j.scan.get_or_insert_with(Scan::default);
            // By site, creator and id: two creators may have a post of the same id.
            let planned: HashSet<String> = j
                .refs
                .iter()
                .map(|r| post_key(&r.service, &r.creator_id, &r.post_id))
                .collect();
            let last = j.lookups >= AUTO_RETRIES;
            (j.request.clone(), j.options.clone(), planned, last)
        }) else {
            return Ok(());
        };
        let Some(request) = request else {
            return Ok(());
        };
        seam!("resolve", options.download_dir);
        let mut known: HashSet<String> = HashSet::new();
        let mut unread = Unread::default();
        match request {
            JobRequest::Posts { mut posts, .. } => {
                posts.retain(|SelectedPost { post, .. }| {
                    planned.insert(post_key(&post.service, &post.creator_id, &post.id))
                });
                for SelectedPost { post, file_indexes } in posts {
                    let post = self.with_comment_links(post, &options, cancel).await?;
                    known.extend(self.known_for(&options, [&post]));
                    self.found(job_id, cancel, |job| {
                        self.plan_into(job, &[(post, file_indexes)], &mut known);
                    });
                    self.changed();
                }
            }
            JobRequest::Refs {
                refs,
                creator,
                title,
                picks,
                ..
            } => {
                let one_post = refs.len() == 1;
                let untitled = title.is_none();
                let matcher = options.filter.matcher();
                let mut creators: HashMap<String, CreatorInfo> = HashMap::new();
                if let Some(c) = creator {
                    creators.insert(format!("{}:{}", c.service, c.id), c);
                }
                let single = refs
                    .iter()
                    .map(|r| (&r.service, &r.creator_id))
                    .collect::<HashSet<_>>()
                    .len()
                    == 1;
                for r in refs {
                    if !planned.insert(post_key(&r.service, &r.creator_id, &r.post_id)) {
                        continue;
                    }
                    let creator = self
                        .creator_of(&mut creators, &r.service, &r.creator_id, cancel)
                        .await?;
                    let post = match self
                        .client
                        .get_post(&r.service, &r.creator_id, &r.post_id, cancel)
                        .await
                    {
                        Ok(p) => {
                            unread.in_a_row = 0;
                            Some(self.with_comment_links(p, &options, cancel).await?)
                        }
                        Err(ApiError::Cancelled) => return Err(ApiError::Cancelled),
                        Err(e) => {
                            self.log.warn(
                                format!("Could not load post {}", r.post_id),
                                Some(e.to_string()),
                            );
                            // One that is gone is passed over, any other is
                            // asked for again when the job is tried again.
                            if !e.not_found() {
                                unread.note(e)?;
                                continue;
                            }
                            None
                        }
                    };
                    let mut job_known = std::mem::take(&mut known);
                    let mut fresh = post
                        .as_ref()
                        .map(|p| self.known_for(&options, [p]))
                        .unwrap_or_default();
                    job_known.extend(fresh.drain());
                    self.found(job_id, cancel, |job| {
                        if single && job.creator.is_none() {
                            job.creator = Some(creator.clone());
                            job.subtitle = creator.name.clone();
                        }
                        let scan = job.scan.get_or_insert_with(Scan::default);
                        scan.posts += 1;
                        let post =
                            post.filter(|p| !options.apply_post_filter || matcher.accepts_post(p));
                        if let Some(post) = post {
                            scan.matched += 1;
                            let title = if post.title.is_empty() {
                                post.id.clone()
                            } else {
                                post.title.clone()
                            };
                            let picked = picks.get(&r.key()).cloned();
                            self.plan_of(job, creator, post, picked, &mut job_known);
                            if one_post && untitled {
                                job.title = title;
                            }
                        }
                    });
                    known = job_known;
                    self.changed();
                }
            }
            JobRequest::Creator {
                service,
                creator_id,
                query,
                tag,
                post_ids,
                since,
                until,
                ..
            } => {
                let creator = match self.client.get_creator(&service, &creator_id, cancel).await {
                    Ok(c) => Some(c),
                    Err(ApiError::Cancelled) => return Err(ApiError::Cancelled),
                    Err(e) if e.not_found() => return Err(e),
                    Err(_) => None,
                };
                let name = creator
                    .as_ref()
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| creator_id.clone());
                self.found(job_id, cancel, |job| {
                    let info = CreatorInfo {
                        service: service.clone(),
                        id: creator_id.clone(),
                        name: name.clone(),
                    };
                    if job.options.save_announcements
                        && !job.items.iter().any(|i| i.id == "creator:announcements")
                    {
                        let item = super::plan::announcements_item(&job.options, &info, now_ms());
                        // (Over before the app was closed.)
                        let over = job.noted.remove(&item.id);
                        job.items.push(over.unwrap_or(item));
                    }
                    job.creator = Some(info);
                    job.title = name.clone();
                    let asked = [
                        query.as_ref().map(|q| format!("\"{q}\"")),
                        tag.as_ref().map(|t| format!("#{t}")),
                    ];
                    let asked: Vec<String> = asked.into_iter().flatten().collect();
                    if !asked.is_empty() {
                        job.subtitle = asked.join(" ");
                    }
                });
                self.changed();
                let mut wanted: Option<HashSet<String>> =
                    post_ids.clone().map(|v| v.into_iter().collect());
                // A hand-picked list of posts is never filtered further.
                let filtering = post_ids.is_none();
                let matcher = options.filter.matcher();
                let full_text = options.filter.scope == super::filter::FilterScope::All;
                let limit = if filtering {
                    options.filter.max_posts
                } else {
                    0
                };
                // Up to when all of this was downloaded before, without a gap.
                // The channels of a Discord server come one after the other:
                // only in one of them the newest are first.
                let in_order = tag.is_some() || !is_discord(&service);
                let whole =
                    in_order && filtering && limit == 0 && since.is_none() && until.is_none();
                let mut whole = whole.then(|| Whole {
                    of: serde_json::json!([service, creator_id, query, tag]).to_string(),
                    how: how_of(&options),
                    newest: String::new(),
                    again: None,
                });
                let complete = whole
                    .as_ref()
                    .filter(|_| options.stop_at_known && options.skip_downloaded)
                    .and_then(|w| {
                        let before: Whole = self.store.get(&format!("whole:{}", w.of))?;
                        let holds = before.again.is_none_or(|at| now_ms() < at);
                        (before.how == w.how && holds).then_some(before)
                    });
                if let (Some(whole), Some(before)) = (whole.as_mut(), &complete) {
                    whole.again = before.again;
                }
                let mut in_a_row = 0;
                let mut taken = planned.len() as u32;
                let mut offset = 0u32;
                let mut pages = 0u32;
                let mut seen = 0u32;
                let mut repeats = Repeats::default();
                loop {
                    let (q, t) = (query.as_deref(), tag.as_deref());
                    let page = self
                        .client
                        .get_creator_page(&service, &creator_id, offset, q, t, cancel)
                        .await?;
                    pages += 1;
                    seen += page.sent as u32;
                    let mut stop = !page.full() || repeats.ends(&page);
                    let page = page.posts;
                    if let Some(whole) = whole.as_mut() {
                        let dates = page.iter().filter_map(|p| p.published.clone());
                        whole.newest = dates.fold(std::mem::take(&mut whole.newest), String::max);
                    }
                    // Posts come newest first.
                    // (A page can be empty here, and not the last, when none of
                    // it has the tag.)
                    if let Some(since) = since.as_ref().filter(|_| in_order && !page.is_empty()) {
                        if page
                            .iter()
                            .all(|p| p.published.as_deref().unwrap_or("") <= since.as_str())
                        {
                            stop = true;
                        }
                    }
                    let matched: Vec<Post> = page
                        .into_iter()
                        // Paging shifts when the creator posts during the scan:
                        // a post seen on the last page comes again.
                        .filter(|p| planned.insert(post_key(&p.service, &p.creator_id, &p.id)))
                        .filter(|p| post_ids.as_ref().is_none_or(|ids| ids.contains(&p.id)))
                        .filter(|p| {
                            since
                                .as_ref()
                                .is_none_or(|s| p.published.as_deref().unwrap_or("") > s.as_str())
                        })
                        .filter(|p| {
                            until
                                .as_ref()
                                .is_none_or(|u| p.published.as_deref().unwrap_or("") <= u.as_str())
                        })
                        .collect();
                    if let Some(w) = wanted.as_mut() {
                        for p in &matched {
                            w.remove(&p.id);
                        }
                        if w.is_empty() {
                            stop = true;
                        }
                    }
                    self.found(job_id, cancel, |job| {
                        job.scan = Some(Scan {
                            pages,
                            posts: seen,
                            matched: job.scan.map(|s| s.matched).unwrap_or(0),
                        });
                    });
                    self.changed();
                    for post in matched {
                        if limit > 0 && taken >= limit {
                            stop = true;
                            break;
                        }
                        if filtering && !full_text && !matcher.accepts_post(&post) {
                            continue;
                        }
                        // Where the listing has no tags, only the post itself
                        // tells whether the site looked at the tag at all.
                        let unsure = tag.is_some() && post.tags.is_empty();
                        let id = post.id.clone();
                        let (post, full) =
                            match self.hydrate(post, &options, (unsure, last), cancel).await {
                                Ok(read) => read,
                                Err(e) => {
                                    self.unread(&mut unread, &id, e)?;
                                    in_a_row = 0;
                                    continue;
                                }
                            };
                        unread.in_a_row = 0;
                        if unsure && !(full && tag.as_ref().is_some_and(|t| post.has_tag(t))) {
                            continue;
                        }
                        if filtering && full_text && !matcher.accepts_post(&post) {
                            continue;
                        }
                        let post = self.with_comment_links(post, &options, cancel).await?;
                        taken += 1;
                        let fresh = self.known_for(&options, [&post]);
                        known.extend(fresh);
                        let there = complete.as_ref().is_some_and(|to| {
                            let key = post_key(&post.service, &post.creator_id, &post.id);
                            post.published.as_ref().is_some_and(|p| *p <= to.newest)
                                && !self.store.known_posts(&[key]).is_empty()
                        });
                        self.found(job_id, cancel, |job| {
                            job.scan.get_or_insert_with(Scan::default).matched += 1;
                            let before = job.items.len();
                            self.plan_into(job, &[(post, None)], &mut known);
                            let new = &job.items[before..];
                            let needs = |i: &Item| {
                                let file =
                                    matches!(i.kind, ItemKind::File { .. } | ItemKind::Zip { .. });
                                file && i.is_open()
                            };
                            // (A post with nothing to download says nothing.)
                            if !new.is_empty() {
                                let there = there && !new.iter().any(needs);
                                in_a_row = if there { in_a_row + 1 } else { 0 };
                            }
                        });
                        self.changed();
                        if in_a_row >= KNOWN_IN_A_ROW {
                            self.log
                                .info(format!("The older posts of {name} are downloaded already"));
                            stop = true;
                            break;
                        }
                    }
                    if stop {
                        break;
                    }
                    offset += crate::pawchive::urls::PAGE_SIZE;
                }
                // (With a post missing it is not complete up to here.)
                self.found(job_id, cancel, |job| {
                    job.whole = whole.filter(|w| !w.newest.is_empty() && unread.first.is_none());
                });
            }
            // (Planned when it was asked for.)
            JobRequest::Link { .. } => {}
            JobRequest::Search {
                site, query, limit, ..
            } => {
                let limit = limit.min(MOST_RESULTS);
                let most = match options.filter.max_posts {
                    0 => limit,
                    n => n,
                };
                let matcher = options.filter.matcher();
                let full_text = options.filter.scope == super::filter::FilterScope::All;
                let mut creators = HashMap::new();
                let mut scan = Scan::default();
                let mut taken = planned.len() as u32;
                let mut offset = 0;
                let mut more = true;
                while more && scan.posts < limit && taken < most {
                    let page = self
                        .client
                        .get_recent_posts(site, offset, Some(&query), cancel)
                        .await?;
                    offset += crate::pawchive::urls::PAGE_SIZE;
                    scan.pages += 1;
                    more = page.full();
                    for post in page.posts {
                        if scan.posts >= limit || taken >= most {
                            break;
                        }
                        scan.posts += 1;
                        if !planned.insert(post_key(&post.service, &post.creator_id, &post.id))
                            || !full_text && !matcher.accepts_post(&post)
                        {
                            continue;
                        }
                        let id = post.id.clone();
                        let post = match self.hydrate(post, &options, (false, last), cancel).await {
                            Ok((post, _)) => post,
                            Err(e) => {
                                self.unread(&mut unread, &id, e)?;
                                continue;
                            }
                        };
                        unread.in_a_row = 0;
                        if full_text && !matcher.accepts_post(&post) {
                            continue;
                        }
                        let post = self.with_comment_links(post, &options, cancel).await?;
                        let creator = self
                            .creator_of(&mut creators, &post.service, &post.creator_id, cancel)
                            .await?;
                        taken += 1;
                        scan.matched += 1;
                        known.extend(self.known_for(&options, [&post]));
                        self.found(job_id, cancel, |job| {
                            job.scan = Some(scan);
                            self.plan_of(job, creator, post, None, &mut known);
                        });
                        self.changed();
                    }
                    self.found(job_id, cancel, |job| job.scan = Some(scan));
                    self.changed();
                }
            }
        }
        unread.first.map_or(Ok(()), Err)
    }

    /// Notes a post that could not be read: the others go on, and it is asked
    /// for again when the job is tried again.
    fn unread(&self, unread: &mut Unread, post_id: &str, e: ApiError) -> Result<(), ApiError> {
        if !matches!(e, ApiError::Cancelled) {
            self.log.warn(
                format!("Could not load post {post_id}"),
                Some(e.to_string()),
            );
        }
        unread.note(e)
    }

    /// Plans a post by this creator into a job that has posts of several.
    fn plan_of(
        &self,
        job: &mut Job,
        creator: CreatorInfo,
        post: Post,
        picked: Option<Vec<u32>>,
        known: &mut HashSet<String>,
    ) {
        if job.creator.is_none() && !job.others.contains(&creator) {
            job.others.push(creator.clone());
        }
        let own = job.creator.replace(creator);
        self.plan_into(job, &[(post, picked)], known);
        job.creator = own;
    }

    /// Who a post is by, each looked up once. Who cannot be is named by the id.
    async fn creator_of(
        &self,
        found: &mut HashMap<String, CreatorInfo>,
        service: &str,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<CreatorInfo, ApiError> {
        let key = format!("{service}:{id}");
        if let Some(creator) = found.get(&key) {
            return Ok(creator.clone());
        }
        let creator = match self.client.get_creator(service, id, cancel).await {
            Ok(c) => CreatorInfo {
                service: c.service,
                id: c.id,
                name: c.name,
            },
            Err(ApiError::Cancelled) => return Err(ApiError::Cancelled),
            Err(_) => CreatorInfo {
                service: service.to_string(),
                id: id.to_string(),
                name: id.to_string(),
            },
        };
        found.insert(key, creator.clone());
        Ok(creator)
    }

    /// Adds the links to file hosts and the passwords in a post's comments to
    /// those of the post, when asked for. A post that was downloaded before is
    /// not looked at again, unless a file of its links is gone: the link, or
    /// its password, may be in the comments.
    async fn with_comment_links(
        &self,
        mut post: Post,
        options: &JobOptions,
        cancel: &CancellationToken,
    ) -> Result<Post, ApiError> {
        let key = post_key(&post.service, &post.creator_id, &post.id);
        let again = options.mode == DownloadMode::Links || !options.skip_downloaded;
        let had = |key: &String| {
            let keys = std::slice::from_ref(key);
            !self.store.known_posts(keys).is_empty() && !self.store.lost_outside(key)
        };
        if !options.comment_links || !again && had(&key) {
            return Ok(post);
        }
        let comments = self
            .client
            .get_comments(&post.service, &post.creator_id, &post.id, cancel);
        match comments.await {
            Ok(comments) => {
                use crate::pawchive::links::{comment_links, passwords};
                for text in comments.iter().filter_map(|c| c.content.as_deref()) {
                    for link in comment_links(text) {
                        if !post.links.contains(&link) {
                            post.links.push(link);
                        }
                    }
                    for password in passwords(text) {
                        if !post.passwords.contains(&password) {
                            post.passwords.push(password);
                        }
                    }
                }
            }
            Err(ApiError::Cancelled) => return Err(ApiError::Cancelled),
            Err(e) => self.log.warn(
                format!(
                    "Could not look for links in the comments of post {}",
                    post.id
                ),
                Some(e.to_string()),
            ),
        }
        Ok(post)
    }

    /// The files of these posts that are not to be fetched again. With
    /// complete folders that is told post by post.
    fn known_for<'a>(
        &self,
        options: &JobOptions,
        posts: impl IntoIterator<Item = &'a Post>,
    ) -> HashSet<String> {
        if options.complete_folders {
            let own = |p: &Post| {
                let key = post_key(&p.service, &p.creator_id, &p.id);
                self.store.known_in(&key, &hashes_of([p]))
            };
            posts.into_iter().flat_map(own).collect()
        } else if options.skip_downloaded {
            self.store.known_hashes(&hashes_of(posts))
        } else {
            HashSet::new()
        }
    }

    // ---------------------------------------------------------- scheduling

    /// Starts as many pending items as the concurrency setting allows.
    pub fn pump(self: &Arc<Self>) {
        if self.shutdown.is_cancelled() {
            return;
        }
        // Where only some drives are full, only what goes there waits.
        let full = match &*self.hold.read() {
            None => Vec::new(),
            Some(Hold::Disk {
                full, others: true, ..
            }) => full.clone(),
            Some(_) => return,
        };
        let concurrency = self.settings.read().concurrency.max(1) as usize;
        let mut guard = self.state.lock();
        let state = &mut *guard;
        // (What only waits for its turn to unpack leaves its place to others.)
        let working = |a: &&Active| !a.progress.queued.load(Ordering::Relaxed);
        let mut running = state.active.values().filter(working).count();
        if running >= concurrency {
            return;
        }
        let now = now_ms();
        let mut starts = Vec::new();
        let mut at_work: Vec<Work> = Vec::new();
        // The sites that asked for a pause: their files are left, so that those
        // of the others have the places. (Asked once each: thousands may wait.)
        let mut resting: HashMap<String, Duration> = HashMap::new();
        let mut rests = |service: &str| {
            let left = resting.entry(service.to_string()).or_insert_with(|| {
                let site = format!("https://{}/", split_service(service).0.host());
                self.client.limiter.remaining(&site)
            });
            !left.is_zero()
        };
        // What is being fetched: another post that has it, too, copies it then.
        let mut fetching: Vec<String> =
            (state.active.values().flat_map(|a| a.work.hashes.clone())).collect();
        // Count transfers already in flight, including those from earlier
        // calls. Reserve one place for regular work, give live links the
        // remaining places, and let one lookup run beside regular work.
        // When no regular work is eligible, fill even the last slot.
        let busy = |lane| {
            let mut all = state.active.values().filter(working);
            all.any(|a| a.work.lane == lane)
        };
        let reserve = if concurrency == 1 {
            state.prefer_regular
        } else {
            !busy(Lane::Regular)
        };
        let mut saw_lookup = false;
        for (lane, limit) in [
            (Lane::Regular, usize::from(reserve)),
            (Lane::Live, concurrency),
            (Lane::Lookup, usize::from(!busy(Lane::Lookup))),
            (Lane::Regular, concurrency),
            (Lane::Lookup, concurrency),
        ] {
            if running >= concurrency {
                break;
            }
            if limit == 0 || (lane == Lane::Lookup && !saw_lookup) {
                continue;
            }
            let stop_at = (running + limit).min(concurrency);
            let room = |j: &&mut Job| runnable(j) && !full.contains(&j.options.download_dir);
            'jobs: for job in state.jobs.iter_mut().filter(room) {
                let looking = job.request.is_some() && !broke_off(job);
                // run_older needs the results of this post's relay downloads
                // to avoid fetching the same file again from a revision.
                let mut unresolved = HashSet::new();
                let older = |i: &Item| {
                    i.status == ItemStatus::Pending && matches!(i.kind, ItemKind::Older { .. })
                };
                if lane == Lane::Regular && job.items.iter().any(older) {
                    unresolved.extend(
                        job.items
                            .iter()
                            .filter(|i| i.is_open() && i.is_temporary())
                            .map(|i| i.post.clone()),
                    );
                }
                for item in job.items.iter_mut() {
                    if running >= stop_at {
                        break 'jobs;
                    }
                    if item.status != ItemStatus::Pending || still_waits(item.not_before, now) {
                        continue;
                    }
                    // No need to parse signed URLs on the regular pass.
                    if lane == Lane::Regular {
                        if item.is_temporary() {
                            continue;
                        }
                    } else {
                        let candidate = Lane::of(item, now);
                        saw_lookup |= candidate == Lane::Lookup;
                        if candidate != lane {
                            continue;
                        }
                    }
                    // The list is written when it is complete.
                    if (looking && matches!(item.kind, ItemKind::Links { .. }))
                        || (matches!(item.kind, ItemKind::Older { .. })
                            && unresolved.contains(&item.post))
                        || (job.options.complete_folders
                            && item.hash().is_some_and(|h| fetching.iter().any(|f| f == h)))
                        || (asks_its_site(item) && rests(&item.post.service))
                        || link_mark_of(item).is_some_and(|m| fetching.contains(&m))
                    {
                        continue;
                    }
                    let mut others = state.active.values().map(|a| &a.work).chain(&at_work);
                    if job.options.skip_downloaded
                        && !item.force
                        && others.any(|w| w.is_before(&job.id, item))
                    {
                        continue;
                    }
                    state.prefer_regular = lane != Lane::Regular;
                    at_work.push(Work::of(&job.id, item, lane));
                    fetching.extend(item.hash().map(str::to_string));
                    fetching.extend(link_mark_of(item));
                    item.status = ItemStatus::Active;
                    if job.status == JobStatus::Queued {
                        job.status = JobStatus::Running;
                    }
                    job.started_at.get_or_insert(now);
                    starts.push((job.id.clone(), item.clone(), job.options.clone()));
                    running += 1;
                }
            }
        }
        let rest = resting.into_values().filter(|left| !left.is_zero()).min();
        state.rested_at = rest.map(|left| Instant::now() + left);
        let mut unstarted = Vec::new();
        for ((job_id, item, options), work) in starts.into_iter().zip(at_work) {
            let progress = Progress::new();
            progress.bytes.store(item.bytes, Ordering::Relaxed);
            progress.total.store(item.total_bytes, Ordering::Relaxed);
            let cancel = self.shutdown.child_token();
            state.active.insert(
                key(&job_id, &item.id),
                Active {
                    cancel: cancel.clone(),
                    stop: None,
                    progress: Arc::clone(&progress),
                    label: item.label.clone(),
                    work,
                },
            );
            let engine = Arc::clone(self);
            let (failed_job, failed_item) = (job_id.clone(), item.id.clone());
            let spawned = self.spawn(async move {
                // Run the transfer in its own task: if it panics, the item
                // fails with a message instead of staying active forever.
                let worker = Arc::clone(&engine);
                let item_id = item.id.clone();
                let task_job = job_id.clone();
                let outcome = match tokio::spawn(async move {
                    worker
                        .run_item(&task_job, &item, &options, &cancel, &progress)
                        .await
                })
                .await
                {
                    Ok(outcome) => outcome,
                    Err(error) => Outcome::Failed(FetchError::Internal(panic_message(&error))),
                };
                engine.settle(&job_id, &item_id, outcome);
            });
            if spawned.is_none() {
                unstarted.push((failed_job, failed_item));
            }
        }
        drop(guard);
        for (job_id, item_id) in unstarted {
            self.settle(
                &job_id,
                &item_id,
                Outcome::Failed(FetchError::Internal("could not start".into())),
            );
        }
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    async fn run_item(
        self: &Arc<Self>,
        job_id: &str,
        item: &Item,
        options: &JobOptions,
        cancel: &CancellationToken,
        progress: &Arc<Progress>,
    ) -> Outcome {
        seam!("run-item", options.download_dir);
        // Check both the plan and any previously reserved absolute name.
        // Do SMB lookups outside the queue lock, before conflict/skip checks.
        #[cfg(target_os = "macos")]
        let adjusted =
            if !item.path.is_ascii() || item.target.as_ref().is_some_and(|t| !t.is_ascii()) {
                let root = PathBuf::from(&options.download_dir);
                let path = item.path.clone();
                let target = item.target.clone();
                let lookup = tokio::task::spawn_blocking(move || {
                    super::unicode_path::paths(&root, &path, target.as_deref())
                })
                .await;
                match lookup {
                    Ok(Ok((path, target))) if path != item.path || target != item.target => {
                        let mut local = item.clone();
                        local.path = path;
                        local.target = target;
                        self.with_item(job_id, &item.id, |stored| {
                            stored.path.clone_from(&local.path);
                            stored.target.clone_from(&local.target);
                        });
                        Some(local)
                    }
                    Ok(Ok(_)) => None,
                    Ok(Err(e)) => return Outcome::Failed(FetchError::Disk(e.to_string())),
                    Err(e) => return Outcome::Failed(FetchError::Disk(e.to_string())),
                }
            } else {
                None
            };
        #[cfg(target_os = "macos")]
        let item = adjusted.as_ref().unwrap_or(item);
        if self.is_there_by_now(job_id, item, options) {
            return Outcome::Skipped(SkipReason::Duplicate);
        }
        let result = match &item.kind {
            ItemKind::File { source, hash, .. } => {
                self.run_file(
                    job_id,
                    item,
                    source,
                    hash.as_deref(),
                    options,
                    cancel,
                    progress,
                )
                .await
            }
            ItemKind::Text { text } => self.run_text(job_id, item, text, options).await,
            ItemKind::Zip { entries, .. } => {
                self.run_zip(job_id, item, entries, options, cancel, progress)
                    .await
            }
            ItemKind::Comments { title, url } => {
                let p = &item.post;
                match self
                    .client
                    .get_comments(&p.service, &p.creator_id, &p.post_id, cancel)
                    .await
                {
                    Ok(list) if list.is_empty() => Ok(Outcome::Skipped(SkipReason::Empty)),
                    Ok(list) => {
                        let text = super::plan::comments_text(title, url, &list);
                        self.run_text(job_id, item, &text, options).await
                    }
                    Err(e) => Err(api_to_fetch(e)),
                }
            }
            ItemKind::Older { .. } => self.run_older(job_id, item, options, cancel).await,
            ItemKind::Links { urls } => {
                let text: String = urls.iter().map(|u| format!("{u}\n")).collect();
                self.run_text(job_id, item, &text, options).await
            }
            ItemKind::External { url, .. } => {
                self.run_external(job_id, item, url, options, cancel, progress)
                    .await
            }
            // (Tried again, it is still one for the browser.)
            ItemKind::Browser { .. } => Ok(Outcome::Skipped(SkipReason::Browser)),
            ItemKind::Announcements { name } => {
                let p = &item.post;
                match self
                    .client
                    .get_announcements(&p.service, &p.creator_id, cancel)
                    .await
                {
                    Ok(list) if list.is_empty() => Ok(Outcome::Skipped(SkipReason::Empty)),
                    Ok(list) => {
                        let text = super::plan::announcements_text(name, &list);
                        self.run_text(job_id, item, &text, options).await
                    }
                    Err(e) => Err(api_to_fetch(e)),
                }
            }
        };
        match result {
            Ok(outcome) => {
                if let Outcome::Done { target, .. } = &outcome {
                    self.date(target, item);
                }
                outcome
            }
            Err(FetchError::Size) => Outcome::Skipped(SkipReason::Size),
            Err(e) => Outcome::Failed(e),
        }
    }

    /// Whether another download saved the same text or archive since this one
    /// was queued. (A file is found in the library.)
    fn is_there_by_now(&self, job_id: &str, item: &Item, options: &JobOptions) -> bool {
        if !options.skip_downloaded || item.force {
            return false;
        }
        let state = self.state.lock();
        let job = state.jobs.iter().find(|j| j.id == job_id);
        let saved = same_work(options, item).and_then(|work| state.done.get(&work));
        // (In the same millisecond is since, too.)
        let since = job
            .zip(saved)
            .filter(|(job, (at, _))| *at >= job.created_at);
        since.is_some_and(|(_, (_, place))| super::extract::is_there(place))
    }

    /// Gives a saved file the date of its post, when that is asked for.
    fn date(&self, file: &Path, item: &Item) {
        let Some(at) = item.date.filter(|_| file.is_file()) else {
            return;
        };
        if let Err(e) = super::transfer::set_date(file, at) {
            self.log
                .debug(format!("No date for {}: {e}", file.display()));
        }
    }

    /// Looks up the older versions of a post, adds what they had to the job,
    /// and writes the list of them.
    async fn run_older(
        &self,
        job_id: &str,
        item: &Item,
        options: &JobOptions,
        cancel: &CancellationToken,
    ) -> Result<Outcome, FetchError> {
        let p = &item.post;
        let older = self
            .client
            .get_older(&p.service, &p.creator_id, &p.post_id, cancel)
            .await
            .map_err(api_to_fetch)?;
        if older.is_empty() {
            return Ok(Outcome::Skipped(SkipReason::Empty));
        }
        let creator = self.with_job(job_id, |j| j.creator.clone()).flatten();
        let known = self.known_for(options, older.iter().map(|o| &o.post));
        let mut item = item.clone();
        if let ItemKind::Older { now, .. } = &mut item.kind {
            // Files that were there for a limited time, and were fetched in
            // time or before, are not needed from an older version.
            let there = self.with_job(job_id, |job| {
                let there = job.items.iter().filter(|i| {
                    let done = i.status == ItemStatus::Done && !i.fallback;
                    i.post == item.post && (done || i.skip_reason == Some(SkipReason::Exists))
                });
                there.filter_map(|i| i.hash().map(str::to_string)).collect()
            });
            let there: Vec<String> = there.unwrap_or_default();
            now.extend(self.store.known_hashes(&there));
        }
        let (list, items) =
            super::plan::plan_older(&item, &older, creator.as_ref(), options, &known, now_ms());
        self.with_job(job_id, |job| {
            let at = job.items.iter().position(|i| i.id == item.id);
            // (Called off meanwhile, it gets nothing more to do.)
            let Some(at) = at.filter(|_| !job.status.finished()) else {
                return;
            };
            // (Tried again, they are there already.)
            let there: HashSet<String> = job.items.iter().map(|i| i.id.clone()).collect();
            // (Two versions can have one number.)
            let mut ids = HashSet::new();
            let mut new = items;
            for item in &mut new {
                while !ids.insert(item.id.clone()) {
                    item.id.push('+');
                }
            }
            new.retain(|i| !there.contains(&i.id));
            for item in &mut new {
                // Over before the app was closed.
                if let Some(over) = job.noted.remove(&item.id) {
                    *item = over;
                }
            }
            // The list is written anew when there is something new in it.
            item.force |= new.iter().any(|i| i.status == ItemStatus::Pending);
            job.items.splice(at + 1..at + 1, new);
        });
        self.run_text(job_id, &item, &list, options).await
    }

    /// The file this item writes, decided once and remembered; None when it is
    /// not to be saved because a file is there.
    async fn ensure_target(
        &self,
        job_id: &str,
        item: &Item,
        options: &JobOptions,
    ) -> Option<PathBuf> {
        match self.claim(job_id, item, options, None) {
            Ok(target) => target,
            Err(there) => {
                let other = !holds(&there, item).await;
                self.claim(job_id, item, options, Some(other))
                    .unwrap_or_default()
            }
        }
    }

    /// Whether the file of this item was saved at `path` before, by any post.
    fn recorded_at(&self, path: &Path, item: &Item) -> bool {
        let at = item.hash().and_then(|h| self.store.path_of(h));
        at.is_some_and(|at| fold(Path::new(&at)) == fold(path))
    }

    /// Whose the name at `path` is, for an item of the download folder `root`.
    fn whose(&self, state: &State, path: &Path, me: &str, item: &Item, root: &Path) -> Whose {
        // (A ZIP that was unpacked and deleted keeps its name: another one would go
        // into its folder.)
        let there = super::extract::is_there(path);
        let mine = owner(item);
        let second = archive::part_name(path, 2);
        match self.store.owner_of(path) {
            Some(who) if who == mine => Whose::Ours,
            // The very same file can be in two posts: a look at it tells.
            Some(_) if there && self.recorded_at(path, item) => Whose::Unknown,
            Some(_) if there || part_path(path).exists() || state.held_by_another(path, me) => {
                Whose::Theirs
            }
            None if there => {
                let below = path.strip_prefix(root).unwrap_or(path);
                if names_post(&below.to_string_lossy(), item) {
                    Whose::Ours
                } else {
                    Whose::Unknown
                }
            }
            // The first part of a split archive is gone, but not the others.
            _ if matches!(item.kind, ItemKind::Zip { .. })
                && second.exists()
                && self.store.owner_of(&second).is_some_and(|o| o != mine) =>
            {
                Whose::Theirs
            }
            _ => Whose::Ours,
        }
    }

    /// Takes a name for an item (`me`), and remembers whose it is.
    fn take(&self, state: &mut State, path: &Path, me: &str, item: &Item) {
        state.reserved.insert(fold(path), me.to_string());
        if let Err(e) = self.store.own(path, &owner(item)) {
            self.log.warn("Could not remember whose a file is", Some(e));
        }
    }

    /// Takes a name for this item. A name that a file of another post has is
    /// left to it, whatever the setting for files that exist: this item gets
    /// the id of its post in the name. `other` says whether a file nobody
    /// remembers is another one than this; the answer is that file when this
    /// has to be found out first.
    fn claim(
        &self,
        job_id: &str,
        item: &Item,
        options: &JobOptions,
        other: Option<bool>,
    ) -> Result<Option<PathBuf>, PathBuf> {
        let mut state = self.state.lock();
        let me = key(job_id, &item.id);
        let root = Path::new(&options.download_dir);
        let free = |state: &State, path: &Path| match self.whose(state, path, &me, item, root) {
            Whose::Ours => Ok(true),
            Whose::Theirs => Ok(false),
            Whose::Unknown => other.map(|o| !o).ok_or_else(|| path.to_path_buf()),
        };
        let current = find_item_mut(&mut state, job_id, &item.id).and_then(|i| i.target.clone());
        if let Some(t) = current.map(PathBuf::from) {
            // Another download holds the name, or saved its file there while
            // this one waited: this item takes a new one instead of writing
            // the same file.
            if !state.held_by_another(&t, &me) && free(&state, &t)? {
                self.take(&mut state, &t, &me, item);
                return Ok(Some(t));
            }
        }
        let mut conflict = if item.force {
            ConflictAction::Overwrite
        } else {
            options.conflict_action
        };
        // Each list of addresses is one of its own.
        if matches!(item.kind, ItemKind::Links { .. }) {
            conflict = ConflictAction::Uniquify;
        }
        // An archive that is there gets what it lacks, and loses nothing.
        if matches!(item.kind, ItemKind::Zip { .. }) && conflict == ConflictAction::Skip {
            conflict = ConflictAction::Overwrite;
        }
        let mut path = item.path.clone();
        // (With numbering, both files are kept anyway.)
        if conflict != ConflictAction::Uniquify {
            let p = &item.post;
            let id = if p.post_id.is_empty() {
                &p.creator_id
            } else {
                &p.post_id
            };
            let [second, third] = super::plan::other_names(&path, &p.service, id);
            let names = [path.clone(), second, third];
            // Where it was saved before, else the first name that is free.
            let mut chosen = names.iter().find(|n| {
                let full = root.join(n);
                full.exists() && self.store.owner_of(&full) == Some(p.key())
            });
            for name in &names {
                if chosen.is_none() && free(&state, &root.join(name))? {
                    chosen = Some(name);
                }
            }
            match chosen {
                Some(name) => path = name.clone(),
                None => conflict = ConflictAction::Uniquify,
            }
        }
        let target = choose_target(&root.join(&path), conflict, |p| {
            state.reserved.contains_key(&fold(p))
                || self.whose(&state, p, &me, item, root) == Whose::Theirs
        });
        if let Some(target) = &target {
            self.take(&mut state, target, &me, item);
        }
        if let Some(i) = find_item_mut(&mut state, job_id, &item.id) {
            i.path = path;
            i.target = target.as_ref().map(|t| t.to_string_lossy().into_owned());
        }
        Ok(target)
    }

    /// Where an item is saved, below the download folder: a name another
    /// post's file has is changed when the item gets its turn.
    fn path_of(&self, job_id: &str, item: &Item) -> String {
        let mut state = self.state.lock();
        find_item_mut(&mut state, job_id, &item.id).map_or(item.path.clone(), |i| i.path.clone())
    }

    /// Lets go of a name this item took, and forgets it.
    fn drop_target(&self, job_id: &str, item_id: &str, target: &Path) {
        let mut state = self.state.lock();
        if state.reserved.get(&fold(target)) == Some(&key(job_id, item_id)) {
            state.reserved.remove(&fold(target));
        }
        if let Some(i) = find_item_mut(&mut state, job_id, item_id) {
            i.target = None;
        }
    }

    /// The link of a file that had to be looked up is found: now it is one
    /// that is soon gone, like those whose link came with the post, and the
    /// next lookup can start.
    fn link_found(&self, job_id: &str, item_id: &str) {
        let mut state = self.state.lock();
        let active = state.active.get_mut(&format!("{job_id}/{item_id}"));
        let Some(active) = active.filter(|a| a.work.lane == Lane::Lookup) else {
            return;
        };
        active.work.lane = Lane::Live;
        drop(state);
        self.changed();
    }

    async fn source_url(
        &self,
        post: &PostRef,
        source: &FileSource,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, FetchError> {
        let sent = |u: &&String| !source.relay || is_live_relay(u, now_ms());
        if let Some(url) = source.url.as_ref().filter(sent) {
            return Ok(Some(url.clone()));
        }
        if !source.relay {
            return Ok(None);
        }
        for fresh in [false, true] {
            let index = self
                .relay_index(post, fresh, cancel)
                .await
                .map_err(api_to_fetch)?;
            if let Some(link) = find_relay(&index, &source.path, &source.name, now_ms()) {
                return Ok(Some(link.url));
            }
        }
        // (An older version tells a file by its place, and one that is there for
        // some weeks only has none.)
        let Some(place) = canonical_path(&source.path) else {
            return Ok(None);
        };
        let index = self.with_older(post, cancel).await.map_err(api_to_fetch)?;
        let kept = index.by_path.get(&place).cloned();
        Ok(kept.filter(|l| l.expires_at.is_none()).map(|link| {
            self.log.info(format!(
                "{} is taken from an older version of the post",
                source.name
            ));
            link.url
        }))
    }

    /// The links of a post page, and the files older versions of the post
    /// have for good: a file there only for a while may be among them.
    async fn with_older(
        &self,
        post: &PostRef,
        cancel: &CancellationToken,
    ) -> Result<RelayIndex, ApiError> {
        let slot = Arc::clone(self.relays.lock().entry(post.key()).or_default());
        let mut cached = slot.lock().await;
        let (at, mut index) = cached
            .take()
            .unwrap_or((Instant::now(), RelayIndex::default()));
        if !index.older {
            let older = self
                .client
                .get_older(&post.service, &post.creator_id, &post.post_id, cancel)
                .await?;
            for file in older.into_iter().flat_map(|o| o.post.files) {
                if let (Some(path), Some(url)) = (canonical_path(&file.path), file.url) {
                    let link = RelayLink {
                        url,
                        expires_at: None,
                        name: None,
                    };
                    index.by_path.insert(path, link);
                }
            }
            index.older = true;
        }
        *cached = Some((at, index.clone()));
        Ok(index)
    }

    /// Relay links of a post page, shared by every file of the post.
    async fn relay_index(
        &self,
        post: &PostRef,
        fresh: bool,
        cancel: &CancellationToken,
    ) -> Result<RelayIndex, ApiError> {
        let slot = Arc::clone(self.relays.lock().entry(post.key()).or_default());
        let mut cached = slot.lock().await;
        if let Some((at, index)) = cached.as_ref() {
            // (Older versions are looked at after the page was read anew.)
            if (!fresh || index.older) && at.elapsed() < RELAY_TTL {
                return Ok(index.clone());
            }
        }
        let index = self
            .client
            .get_relay_index(&post.service, &post.creator_id, &post.post_id, cancel)
            .await?;
        *cached = Some((Instant::now(), index.clone()));
        Ok(index)
    }

    #[allow(clippy::too_many_arguments)]
    async fn run_file(
        &self,
        job_id: &str,
        item: &Item,
        source: &FileSource,
        hash: Option<&str>,
        options: &JobOptions,
        cancel: &CancellationToken,
        progress: &Arc<Progress>,
    ) -> Result<Outcome, FetchError> {
        // Saved already and only to be unpacked, as before a pause.
        if let Some(target) = item.to_unpack.as_ref().map(PathBuf::from) {
            if target.is_file() {
                let bytes = std::fs::metadata(&target).map_or(0, |m| m.len());
                return self
                    .saved_file(job_id, target, bytes, item, options, cancel, progress)
                    .await;
            }
        }
        // Another job may have saved the same file since this one was planned.
        let mut elsewhere = None;
        let known = options.skip_downloaded && !item.fallback && !item.force;
        if let Some(h) = hash.filter(|_| known) {
            let this = [h.to_string()];
            let saved = !self.store.known_hashes(&this).is_empty();
            let done = if options.complete_folders {
                !self.store.known_in(&item.post.key(), &this).is_empty()
            } else {
                saved
            };
            if done {
                self.drop_part(job_id, item, options);
                return Ok(Outcome::Skipped(SkipReason::Duplicate));
            }
            elsewhere = hash.filter(|_| saved);
        }
        if hash.is_some_and(|h| !item.force && elsewhere.is_none() && self.gone(&item.post, h)) {
            // Its thumbnail will do, where one is wanted.
            return if options.thumbnail_fallback && source.thumbnail.is_some() {
                Err(FetchError::Status(404))
            } else {
                Ok(Outcome::Skipped(SkipReason::Gone))
            };
        }
        // Finished in an earlier session, but the app was closed before that was
        // written down.
        if let Some(target) = self.saved_before(item, options).await {
            self.drop_part(job_id, item, options);
            let bytes = std::fs::metadata(&target).map_or(0, |m| m.len());
            return self
                .saved_file(job_id, target, bytes, item, options, cancel, progress)
                .await;
        }
        let Some(target) = self.ensure_target(job_id, item, options).await else {
            // A file of that name is there already. When it is this very
            // file (same content), the library knows it again, so it counts
            // as downloaded and shows in the Library; a different file that
            // only shares the name is left alone and not recorded.
            if let Some(h) = hash.filter(|_| !item.fallback) {
                let there = Path::new(&options.download_dir).join(self.path_of(job_id, item));
                if let Ok(found) = super::transfer::sha256_file(there.clone()).await {
                    if found.eq_ignore_ascii_case(h) {
                        self.remember(options, h, &item.post.key(), &there.to_string_lossy());
                    }
                }
            }
            return Ok(Outcome::Skipped(SkipReason::Exists));
        };
        let mut target = target;
        // Finished in an earlier session but not recorded before it ended.
        // Not when the file there is the one being replaced (a re-download,
        // or Overwrite): after a failed try that removed its part, the old
        // file would count as the new one.
        let replacing = item.force || options.conflict_action == ConflictAction::Overwrite;
        if item.target.is_some() && !replacing && target.exists() && !part_path(&target).exists() {
            // When the content is known, the file must be this one: another
            // download may have taken the name while this one waited.
            let same = match hash.filter(|_| !item.fallback) {
                Some(h) => super::transfer::sha256_file(target.clone())
                    .await
                    .is_ok_and(|found| found.eq_ignore_ascii_case(h)),
                None => true,
            };
            if same {
                let bytes = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
                return self
                    .saved_file(job_id, target, bytes, item, options, cancel, progress)
                    .await;
            }
            self.drop_target(job_id, &item.id, &target);
            let mut fresh = item.clone();
            fresh.target = None;
            let Some(next) = self.ensure_target(job_id, &fresh, options).await else {
                return Ok(Outcome::Skipped(SkipReason::Exists));
            };
            target = next;
        }
        let part = part_path(&target);
        // Another post has it: a copy will do, without asking the site.
        if let Some(h) = elsewhere {
            let archive = matches!(
                item.kind,
                ItemKind::File {
                    category: FileCategory::Archive,
                    ..
                }
            );
            if let Some(bytes) = self.copy_saved(h, &part, archive).await {
                if item.sizes.is_some_and(|sizes| !sizes.allow(bytes)) {
                    let _ = tokio::fs::remove_file(&part).await;
                    return Err(FetchError::Size);
                }
                finish(&part, &target).await?;
                return self
                    .saved_file(job_id, target, bytes, item, options, cancel, progress)
                    .await;
            }
        }
        let mut source = source.clone();
        let (bytes, permit) = loop {
            let Some(url) = self.source_url(&item.post, &source, cancel).await? else {
                return Ok(Outcome::Skipped(SkipReason::NoRelay));
            };
            self.link_found(job_id, &item.id);
            let permit = self.client.limiter.acquire(&url, cancel).await?;
            let sizes = item.sizes.filter(|_| !item.fallback && !item.force);
            let fetched = self
                .fetcher
                .fetch_sized(&url, &part, &source.name, sizes, progress, cancel)
                .await;
            match fetched {
                Ok(bytes) => break (bytes, permit),
                Err(e) if self.other_link(&mut source, &e) => {}
                Err(e) => {
                    self.note_gone(&item.post, &source, hash, &e);
                    return Err(e);
                }
            }
        };
        if options.verify_hashes && !item.fallback {
            verify(&part, hash).await?;
        }
        // What a preview holds is only known now: when the file whose name it
        // left alone is this very preview, one is enough.
        let first = Path::new(&options.download_dir).join(&item.path);
        if hash.is_none()
            && self.path_of(job_id, item) != item.path
            && same_content(&first, &part).await
        {
            if self.store.owner_of(&first).is_none() {
                let _ = self.store.own(&first, &item.post.key());
            }
            let _ = tokio::fs::remove_file(&part).await;
            return Ok(Outcome::Skipped(SkipReason::Exists));
        }
        finish(&part, &target).await?;
        // (Unpacking needs no connection.)
        drop(permit);
        self.saved_file(job_id, target, bytes, item, options, cancel, progress)
            .await
    }

    /// A file that is saved: unpacked when that is asked for, and done.
    #[allow(clippy::too_many_arguments)]
    async fn saved_file(
        &self,
        job_id: &str,
        target: PathBuf,
        bytes: u64,
        item: &Item,
        options: &JobOptions,
        cancel: &CancellationToken,
        progress: &Arc<Progress>,
    ) -> Result<Outcome, FetchError> {
        let unpacked = self
            .maybe_extract(job_id, &target, item, options, cancel, progress)
            .await;
        let waits = unpacked
            .is_err()
            .then(|| target.to_string_lossy().into_owned());
        self.with_item(job_id, &item.id, |i| i.to_unpack = waits);
        unpacked?;
        Ok(Outcome::Done { target, bytes })
    }

    /// Deletes what a file has so far, as it is there by now. The app can have
    /// been closed before it was written down which name that has.
    fn drop_part(&self, job_id: &str, item: &Item, options: &JobOptions) {
        let planned = Path::new(&options.download_dir).join(&item.path);
        let target = item.target.as_ref().map_or(planned, PathBuf::from);
        // (Nobody's is one from before names were remembered.)
        let owner = self.store.owner_of(&target);
        let ours = owner.map_or(item.target.is_some(), |o| o == item.post.key());
        let me = key(job_id, &item.id);
        if ours && !self.state.lock().held_by_another(&target, &me) {
            let _ = std::fs::remove_file(part_path(&target));
        }
    }

    /// The file of this item, where it has a name of its post but nobody knows
    /// it: the app was closed right after it got the name.
    async fn saved_before(&self, item: &Item, options: &JobOptions) -> Option<PathBuf> {
        item.hash().filter(|_| !item.fallback && !item.force)?;
        let p = &item.post;
        let others = super::plan::other_names(&item.path, &p.service, &p.post_id);
        let root = Path::new(&options.download_dir);
        for name in std::iter::once(&item.path).chain(&others) {
            for n in 0.. {
                let path = super::transfer::numbered(&root.join(name), n);
                if !path.is_file() {
                    break;
                }
                let ours = self.store.owner_of(&path) == Some(p.key());
                if ours && !self.store.has_saved(&path) && holds(&path, item).await {
                    return Some(path);
                }
            }
        }
        None
    }

    /// Remembers a saved file. With complete folders, one another post has too
    /// stays that post's in the library.
    fn remember(&self, options: &JobOptions, hash: &str, post: &str, path: &str) {
        let first = self.store.file_record(hash).filter(|(_, at, _)| {
            fold(Path::new(at)) != fold(Path::new(path)) && Path::new(at).exists()
        });
        let _ = match first {
            Some((owner, ..)) if options.complete_folders && owner != post => {
                self.store.record_copy(hash, post, path, now_ms())
            }
            // The library goes by the newest; the one before is checked too.
            Some((owner, at, when)) => (self.store.record_copy(hash, &owner, &at, when))
                .and_then(|_| self.store.record_file(hash, post, path, now_ms())),
            None => self.store.record_file(hash, post, path, now_ms()),
        };
    }

    /// Copies a file the library knows, when it is still what it was. Gives
    /// its size.
    async fn copy_saved(&self, hash: &str, to: &Path, archive: bool) -> Option<u64> {
        let from = PathBuf::from(self.store.path_of(hash)?);
        // (Of what is in an archive the library knows only the archive.)
        let ext = from.extension()?.to_string_lossy();
        if !archive && category_of(&ext) == FileCategory::Archive {
            return None;
        }
        // (Without its folder the copy fails.)
        let folder = to.parent().unwrap_or(to);
        let _ = tokio::fs::create_dir_all(folder).await;
        let size = tokio::fs::copy(&from, to).await.ok()?;
        let found = super::transfer::sha256_file(to.to_path_buf()).await.ok()?;
        if found.eq_ignore_ascii_case(hash) {
            return Some(size);
        }
        let _ = tokio::fs::remove_file(to).await;
        None
    }

    /// Whether an item failed for nothing but files that are gone.
    fn only_gone(&self, item: &Item) -> bool {
        let gone = |hash: Option<&str>| hash.is_some_and(|h| self.gone(&item.post, h));
        let ItemKind::Zip { entries, .. } = &item.kind else {
            return gone(item.hash());
        };
        let mut failed = entries.iter().filter(|e| e.failed).peekable();
        failed.peek().is_some() && failed.all(|e| gone(e.hash.as_deref()))
    }

    /// Whether something of it could not be had, but may be there later.
    fn lacks(&self, item: &Item) -> bool {
        let reason = item.skip_reason;
        match &item.kind {
            _ if matches!(reason, Some(SkipReason::Gone | SkipReason::NoRelay)) => true,
            ItemKind::Zip { entries, .. } => {
                let mut hashes = entries.iter().filter_map(|e| e.hash.as_ref());
                hashes.any(|h| self.gone(&item.post, h))
            }
            _ => false,
        }
    }

    /// Whether the site said lately that it does not have this file.
    fn gone(&self, post: &PostRef, hash: &str) -> bool {
        let since = now_ms() - GONE_FOR_MS;
        self.store.is_gone(&on_site(post, hash), since)
    }

    /// Remembers a file the site does not have any more. (A temporary link
    /// that does not work says nothing about the file.)
    fn note_gone(
        &self,
        post: &PostRef,
        source: &FileSource,
        hash: Option<&str>,
        error: &FetchError,
    ) {
        let gone = !source.relay && matches!(error, FetchError::Status(404 | 410));
        if let Some(hash) = hash.filter(|_| gone) {
            let now = now_ms();
            let _ = (self.store).mark_gone(&on_site(post, hash), now, now - GONE_FOR_MS);
        }
    }

    /// Whether to look for another link: the one the site sent with the post
    /// did not work, and its page may have a newer one.
    fn other_link(&self, source: &mut FileSource, error: &FetchError) -> bool {
        source.relay && error.missing() && source.url.take().is_some()
    }

    /// Finds the files behind an outside link (Mega, Drive...) and downloads
    /// them into the item's folder. Files already there are kept.
    async fn run_external(
        &self,
        job_id: &str,
        item: &Item,
        link: &str,
        options: &JobOptions,
        cancel: &CancellationToken,
        progress: &Arc<Progress>,
    ) -> Result<Outcome, FetchError> {
        let post = item.post.key();
        // What was noted of the link as a whole is found out anew.
        if let Err(e) = self.store.forget_link(&post, link) {
            self.log.warn("Could not forget an outside link", Some(e));
        }
        let open = self.open_link(job_id, item, link).await;
        let open = open.inspect_err(|e| self.note_failed_link(&post, link, "", e))?;
        // (The file picker may just have listed it.)
        let listing = match self.listings.take(&open) {
            Some(listing) => listing,
            None => {
                let http = self.client.http();
                match crate::hosts::list(&http, &open, cancel).await {
                    Ok(listing) => listing,
                    Err(e) => {
                        let ended = unresolved(e);
                        match &ended {
                            Ok(_) => self.note_link(&post, link, "", 0),
                            Err(e) => self.note_failed_link(&post, link, "", e),
                        }
                        return ended;
                    }
                }
            }
        };
        let me = key(job_id, &item.id);
        self.save_hosted(&me, link, listing, item, options, cancel, progress)
            .await
    }

    /// The link to ask the host about. A locked Mega link is opened with the
    /// password the user typed (kept as the link it gave), or with one the
    /// post has.
    async fn open_link(&self, job_id: &str, item: &Item, link: &str) -> Result<String, FetchError> {
        if let Some(open) = &item.shared.unlocked {
            return Ok(open.clone());
        }
        if !crate::hosts::mega::is_locked(link) {
            return Ok(link.to_string());
        }
        let (locked, passwords) = (link.to_string(), item.passwords.clone());
        let open = tokio::task::spawn_blocking(move || {
            let mut tries = passwords.iter();
            tries.find_map(|password| crate::hosts::mega::unlock(&locked, password))
        });
        let open = open.await.ok().flatten();
        let open = open.ok_or_else(|| FetchError::Unusable(NEEDS_PASSWORD.into()))?;
        self.with_item(job_id, &item.id, |i| i.shared.unlocked = Some(open.clone()));
        Ok(open)
    }

    /// Downloads the files found behind an outside link for the item `me`
    /// (`job/item`). It keeps the names it took until it is through, or its
    /// job is over: a try later goes on with the part files beside them.
    #[allow(clippy::too_many_arguments)]
    async fn save_hosted(
        &self,
        me: &str,
        link: &str,
        listing: crate::hosts::Listing,
        item: &Item,
        options: &JobOptions,
        cancel: &CancellationToken,
        progress: &Arc<Progress>,
    ) -> Result<Outcome, FetchError> {
        let saved = self
            .fetch_hosted(me, link, listing, item, options, cancel, progress)
            .await;
        let mut state = self.state.lock();
        state.fetching.remove(me);
        if saved.is_ok() {
            state.release(|owner| owner == me);
        }
        saved
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_hosted(
        &self,
        me: &str,
        link: &str,
        listing: crate::hosts::Listing,
        item: &Item,
        options: &JobOptions,
        cancel: &CancellationToken,
        progress: &Arc<Progress>,
    ) -> Result<Outcome, FetchError> {
        use crate::hosts::{Host, HostError};
        use crate::naming::sanitize::{sanitize_path, sanitize_segment};
        let crate::hosts::Listing { files, cut, .. } = listing;
        if files.is_empty() && !cut {
            self.note_link(&item.post.key(), link, "", 0);
            return Ok(Outcome::Skipped(SkipReason::Empty));
        }
        let host = crate::hosts::detect(link);
        let host_name = host.map_or("an outside host", |h| h.name());
        self.log.info(format!(
            "{} with {} files from {host_name}: {}",
            item.label,
            files.len(),
            files
                .iter()
                .take(5)
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
        self.list_shared(me, &files);
        let root = Path::new(&options.download_dir);
        let folder = root.join(&item.path);
        let dropbox = host == Some(Host::Dropbox);
        // What these hosts call a file always means that very file. Of Dropbox
        // and plain links only the address is known, which can be filled anew:
        // what one of them gave counts only while its download lasts.
        let lasting = matches!(
            host,
            Some(Host::Mega | Host::Drive | Host::Pixeldrain | Host::Mediafire)
        );
        let since = me.split_once('/');
        let since = since.and_then(|(job, _)| self.with_job(job, |j| j.created_at));
        let since = since.unwrap_or(i64::MAX);
        let post = item.post.key();
        // Files picked by hand come as they are; the others pass the filters.
        let pick = item.shared.pick.as_ref();
        let matcher = options.filter.matcher();
        let passes = |name: &str| pick.is_some() || matcher.accepts_name(name, &options.categories);
        let sizes = item.sizes.filter(|_| pick.is_none());
        let fits = |size: Option<u64>| sizes.zip(size).is_none_or(|(s, bytes)| s.allow(bytes));
        let picked = |id: &str| pick.is_none_or(|p| p.iter().any(|one| one == id));
        let known = files.iter().filter(|f| picked(&f.id) && fits(f.size));
        let total: u64 = known.filter_map(|f| f.size).sum();
        let mut done = 0u64;
        // Two files of a shared folder can have the same name: the second is
        // numbered instead of replacing the first. The same order every
        // time, so a retry finds each file under the same name.
        let mut used = std::collections::HashSet::new();
        let replace = item.force || options.conflict_action == ConflictAction::Overwrite;
        let skip = !replace && options.conflict_action == ConflictAction::Skip;
        // How many were not fetched, and why.
        let (mut exist, mut elsewhere, mut left_out, mut wrong_size) = (0, 0, 0, 0);
        // What failed, by the place of the file in the list.
        let mut failed: Vec<(usize, FetchError)> = Vec::new();
        let mut not_given = Vec::new();
        let mut asker = crate::hosts::mega::Asker::default();
        let http = self.client.http();
        // What the record calls the files of this share.
        let listed: HashSet<String> = files
            .iter()
            .map(|f| format!("{host_name}:{}", f.id))
            .collect();
        // Files that failed one after another, by trouble that may pass and by
        // a host that says no; and whether that left some untried.
        let (mut failing, mut refusals, mut untried) = (0, 0, false);
        for (i, f) in files.iter().enumerate() {
            if cancel.is_cancelled() {
                return Err(FetchError::Cancelled);
            }
            let name = if f.name.is_empty() {
                format!("file-{}", i + 1)
            } else {
                f.name.clone()
            };
            // A Dropbox folder comes as one ZIP: what is in it is not told.
            let zipped = dropbox && f.guessed_name;
            let named = !f.name.is_empty() && !zipped;
            let relative = if f.folder.is_empty() {
                sanitize_segment(&name, "file")
            } else {
                sanitize_path(&format!("{}/{name}", f.folder))
            };
            // This one file can be left out while it is at work.
            let one = cancel.child_token();
            let skipped = !self.start_file(me, &f.id, &one);
            let unwanted = skipped || !picked(&f.id) || (named && !passes(&name));
            if unwanted || !fits(f.size) {
                if unwanted {
                    left_out += 1;
                } else {
                    wrong_size += 1;
                }
                // Its name stays its own, so that the numbers of the others
                // do not depend on what is left out.
                reserve(&mut used, &relative);
                self.tell_file(me, i, FileState::LeftOut, None);
                continue;
            }
            // Of Dropbox and plain links no size is told either, so nothing says
            // that what was saved before is what the link holds now: asked for
            // again, or to be replaced, it is fetched.
            let anew = !lasting && f.size.is_none() && (replace || !options.skip_downloaded);
            // Saved before, under this post or another, and still there: one
            // that was deleted is downloaded again.
            let ident = (!f.id.is_empty()).then(|| format!("{host_name}:{}", f.id));
            let mut places = ident
                .as_deref()
                .filter(|_| !item.force)
                .map(|id| self.store.outside_places(id))
                .unwrap_or_default();
            places.retain(|p| still_holds(p, f.size));
            // (What this download saved itself counts all the same.)
            let mut before = Vec::new();
            if anew {
                (before, places) = places.into_iter().partition(|p| p.at < since);
            }
            let here = places
                .iter()
                .find(|p| Path::new(&p.path).starts_with(&folder));
            if let Some(p) = here {
                let path = Path::new(&p.path);
                used.insert(fold(path.strip_prefix(&folder).unwrap_or(path)));
                done += p.size;
                self.note_outside(&post, link, ident.as_deref(), path, p.size, p.at);
                self.tell_file(me, i, FileState::Saved, None);
                self.extract_left(me, path, item, options, cancel, progress)
                    .await?;
                continue;
            }
            let other = places
                .iter()
                .find(|p| options.skip_downloaded && (lasting || p.at >= since));
            // (With complete folders it is copied into this one below.)
            if let (Some(p), false) = (other, options.complete_folders) {
                elsewhere += 1;
                self.note_outside(
                    &post,
                    link,
                    ident.as_deref(),
                    Path::new(&p.path),
                    p.size,
                    p.at,
                );
                self.tell_file(me, i, FileState::Saved, None);
                continue;
            }
            // A file already there with the same size is this one from an
            // earlier try. So is any when the host does not say the size,
            // unless files are to be replaced. Any other is not: what happens
            // to it is the setting for files that exist.
            let mut there = None;
            let mut theirs_stays = false;
            let listed_as = folder.join(&relative);
            let relative = (0..10_000)
                .map(|n| super::transfer::numbered(Path::new(&relative), n))
                .find(|p| {
                    let full = folder.join(p);
                    // (Found free and taken under one lock.)
                    let mut state = self.state.lock();
                    if used.contains(&fold(p)) || state.held_by_another(&full, me) {
                        return false;
                    }
                    let whose = self.whose(&state, &full, me, item, root);
                    if whose == Whose::Theirs {
                        return false;
                    }
                    // Noted for another file of this share (Drive allows two
                    // of one name): that one's, also when only the folder of
                    // an archive is left. Noted for one the share does not
                    // have any more: there, but not this one.
                    let others = self.others_at(&full, &ident);
                    if super::extract::is_there(&full) && others.iter().any(|o| listed.contains(o))
                    {
                        return false;
                    }
                    let Ok(meta) = std::fs::symlink_metadata(&full) else {
                        // An archive this item saved, unpacked and deleted is
                        // here: fetched again after each wait, it would use up
                        // the quota every time and never get further.
                        let mine = state.hosted.get(me);
                        let mine = mine.is_some_and(|m| m.contains(&fold(&full)));
                        // Or an earlier version saved it, which noted no
                        // files but that the post's links were had. (A name
                        // alone may only have been taken, by a try that
                        // failed, and the share may have a folder of its own
                        // that is named like the archive.)
                        let earlier = || {
                            !item.force
                                && !anew
                                && others.is_empty()
                                && self.store.owner_of(&full) == Some(owner(item))
                                && self.store.texts_of(&post).contains("outside")
                                && !has_folder(&files, &folder, &super::extract::folder_for(&full))
                        };
                        if super::extract::is_unpacked(&full) && (mine || earlier()) {
                            there = Some(f.size.unwrap_or(0));
                        }
                        self.take(&mut state, &full, me, item);
                        return true;
                    };
                    let saved = || {
                        let mine = state.hosted.get(me);
                        !(replace || anew) || mine.is_some_and(|m| m.contains(&fold(&full)))
                    };
                    let same = meta.is_file()
                        && others.is_empty()
                        && f.size
                            .map_or_else(|| whose == Whose::Ours && saved(), |s| s == meta.len());
                    if same {
                        there = Some(meta.len());
                    } else if whose == Whose::Unknown {
                        return false;
                    } else if skip && !anew && meta.is_file() {
                        theirs_stays = true;
                    }
                    let take = theirs_stays || there.is_some() || (replace && meta.is_file());
                    if take {
                        self.take(&mut state, &full, me, item);
                    }
                    take
                })
                .ok_or_else(|| FetchError::Disk(format!("no free name for {name}")))?;
            used.insert(fold(&relative));
            if theirs_stays {
                // Noted, so that the link is looked at again once it is gone.
                let at = folder.join(&relative);
                let size = f.size.unwrap_or(0);
                let noted = ident.as_deref().map(|file| {
                    self.store
                        .record_kept(&post, link, file, &at, size, now_ms())
                });
                if let Some(Err(e)) = noted {
                    self.log.warn("Could not remember an outside file", Some(e));
                }
                exist += 1;
                self.tell_file(me, i, FileState::Exists, None);
                continue;
            }
            let mut target = folder.join(&relative);
            if let Some(bytes) = there {
                done += bytes;
                self.note_outside(&post, link, ident.as_deref(), &target, bytes, now_ms());
                self.tell_file(me, i, FileState::Saved, None);
                self.extract_left(me, &target, item, options, cancel, progress)
                    .await?;
                continue;
            }
            // Too many failed in a row: the rest waits for another try. (What
            // is here already is still said to be.)
            if failing >= GIVE_UP_AFTER || refusals >= REFUSED_AFTER {
                untried = true;
                continue;
            }
            let part = hosted_part_path(&target, link);
            if let Some(p) = other {
                let _ = tokio::fs::create_dir_all(part.parent().unwrap_or(&folder)).await;
                let copied = tokio::fs::copy(&p.path, &part).await;
                // (Where it cannot be, it is downloaded.)
                if copied.is_ok_and(|bytes| bytes == p.size) && finish(&part, &target).await.is_ok()
                {
                    self.date(&target, item);
                    self.note_outside(&post, link, ident.as_deref(), &target, p.size, now_ms());
                    self.tell_file(me, i, FileState::Saved, None);
                    done += p.size;
                    continue;
                }
                let _ = tokio::fs::remove_file(&part).await;
            }
            // The host would not say where this one is: the others are saved,
            // then the item says why it is not complete (see `keep_reason`).
            let mut no_address = |why: &HostError, failed: &mut Vec<(usize, FetchError)>| {
                not_given.push(name.clone());
                if let Err(e) = unresolved(why.clone()) {
                    self.tell_file(me, i, FileState::Failed, Some(e.to_string()));
                    failed.push((i, e));
                }
            };
            if let Some(why) = &f.refused {
                no_address(why, &mut failed);
                continue;
            }
            self.tell_file(me, i, FileState::Active, None);
            progress.base.store(done, Ordering::Relaxed);
            if total > 0 {
                progress
                    .total
                    .store(total.saturating_sub(done), Ordering::Relaxed);
            }
            let url = match &f.ask {
                Some(node) => match asker.address(&http, node, &one).await {
                    Ok(url) => Ok(url),
                    Err(HostError::Cancelled) => Err(FetchError::Cancelled),
                    Err(why) => {
                        no_address(&why, &mut failed);
                        continue;
                    }
                },
                None => Ok(f.url.clone()),
            };
            // Where only the server says the name, the filters hear of it then.
            let wanted = |name: &str| passes(name);
            let unsure = !zipped && (f.name.is_empty() || f.guessed_name);
            let wanted = unsure.then_some(&wanted as &(dyn Fn(&str) -> bool + Sync));
            let fetched = match url {
                Ok(url) => {
                    let headers = &f.headers;
                    self.fetcher
                        .fetch_with(&url, &part, &name, headers, sizes, wanted, progress, &one)
                        .await
                }
                Err(e) => Err(e),
            };
            let by_hand = matches!(fetched, Err(FetchError::Cancelled)) && !cancel.is_cancelled();
            if by_hand || matches!(fetched, Err(FetchError::Size | FetchError::Unwanted)) {
                match fetched {
                    Err(FetchError::Size) => wrong_size += 1,
                    _ => left_out += 1,
                }
                let _ = tokio::fs::remove_file(&part).await;
                self.tell_file(me, i, FileState::LeftOut, None);
                continue;
            }
            // A page came in place of the file: a link for a web browser.
            if host == Some(Host::Direct) && matches!(fetched, Err(FetchError::NotAFile)) {
                let _ = tokio::fs::remove_file(&part).await;
                let why = Some(ONLY_BROWSER.to_string());
                self.tell_file(me, i, FileState::Failed, why);
                self.note_link(&post, link, "", now_ms() + LOOK_AGAIN_MS);
                return Ok(Outcome::Skipped(SkipReason::Browser));
            }
            let fetched = fetched.map_err(|e| match e {
                // Dropbox has a page for what is not there any more, and for
                // what asks for a password.
                FetchError::NotAFile if dropbox => FetchError::Host(DROPBOX_PAGE.into()),
                // Google's for a file that is not shared, or over its quota.
                FetchError::NotAFile if host == Some(Host::Drive) => {
                    FetchError::Host(DRIVE_REFUSED.into())
                }
                // Mega's free transfer quota is used up (per connection,
                // reset within hours): the item waits, without using up its
                // attempts, and the part is kept and resumed.
                FetchError::Status(509) if f.mega.is_some() => {
                    if let Some((job, id)) = me.split_once('/') {
                        self.with_item(job, id, |i| i.error = Some(MEGA_QUOTA.into()));
                    }
                    FetchError::RateLimited(QUOTA_WAIT)
                }
                // A captcha, or a file its owner has not shared.
                FetchError::Status(401 | 403) => FetchError::Unusable(ONLY_BROWSER.into()),
                other => other,
            });
            let (bytes, offered) = match fetched {
                Ok(got) => got,
                // What stops the whole link.
                Err(
                    e @ (FetchError::Cancelled | FetchError::RateLimited(_) | FetchError::Offline),
                ) => {
                    self.tell_file(me, i, FileState::Waiting, None);
                    return Err(e);
                }
                Err(e @ (FetchError::Disk(_) | FetchError::Internal(_))) => {
                    self.tell_file(me, i, FileState::Failed, Some(e.to_string()));
                    return Err(e);
                }
                // This one file: the others can be had.
                Err(e) => {
                    self.tell_file(me, i, FileState::Failed, Some(e.to_string()));
                    failing += u32::from(e.retryable());
                    refusals += u32::from(says_no(&e));
                    failed.push((i, e));
                    continue;
                }
            };
            // Google Drive only says the name when the download starts, and
            // some hosts' links only let the name be guessed.
            if f.name.is_empty() || f.guessed_name {
                if let Some(real) = offered.filter(|r| !r.trim().is_empty()) {
                    let wanted = target.with_file_name(sanitize_segment(&real, "file"));
                    // Another file already under that name is kept: this one
                    // is numbered. Only the same file from an earlier try
                    // (same size) is replaced, and one nobody knows only by
                    // the very same bytes.
                    for n in 0..10_000 {
                        let p = super::transfer::numbered(&wanted, n);
                        let meta = std::fs::symlink_metadata(&p).ok();
                        let sized = meta.map(|m| m.is_file() && m.len() == bytes);
                        // (Read outside the lock: it can be large.)
                        let same = sized == Some(true) && same_content(&p, &part).await;
                        let mut state = self.state.lock();
                        let whose = self.whose(&state, &p, me, item, root);
                        let ours = p == target
                            || !(used.contains(&fold(p.strip_prefix(&folder).unwrap_or(&p)))
                                || state.held_by_another(&p, me)
                                || whose == Whose::Theirs);
                        if ours && sized != Some(false) && (same || whose != Whose::Unknown) {
                            self.take(&mut state, &p, me, item);
                            used.insert(fold(p.strip_prefix(&folder).unwrap_or(&p)));
                            target = p;
                            break;
                        }
                    }
                }
            }
            // Fetched again only to find the same: the one there stays, and no
            // copy is made beside it.
            if anew && !replace {
                let mut kept = None;
                let before = before.iter().map(|p| PathBuf::from(&p.path));
                for path in before.chain([listed_as]) {
                    if path.starts_with(&folder) && same_content(&path, &part).await {
                        kept = Some(path);
                        break;
                    }
                }
                if let Some(path) = kept {
                    let _ = tokio::fs::remove_file(&part).await;
                    self.note_outside(&post, link, ident.as_deref(), &path, bytes, now_ms());
                    self.tell_file(me, i, FileState::Saved, None);
                    done += bytes;
                    (failing, refusals) = (0, 0);
                    continue;
                }
            }
            if let Some(key) = f.mega.clone() {
                // Decrypted into a file of its own, never in place: the
                // encrypted download stays as it was until the decrypted file
                // is complete and checked, so a decryption cut short (the app
                // closed) is simply done again instead of scrambling the file.
                use crate::hosts::mega::{decrypt_file, DecryptError};
                let plain = mega_plain_path(&target, link);
                let (src, dest) = (part.clone(), plain.clone());
                let decrypted = tokio::task::spawn_blocking(move || {
                    seam!("decrypt", src.display());
                    decrypt_file(&src, &dest, &key)
                })
                .await
                .map_err(|e| FetchError::Internal(e.to_string()))?;
                match decrypted {
                    Ok(()) => {
                        finish(&plain, &target).await?;
                        self.date(&target, item);
                        let _ = tokio::fs::remove_file(&part).await;
                        self.log
                            .debug(format!("Decrypted and checked {}", target.display()));
                    }
                    // Damaged on the way: fetched again from the start.
                    Err(DecryptError::Mismatch) => {
                        let _ = tokio::fs::remove_file(&part).await;
                        let why = FetchError::Checksum.to_string();
                        self.tell_file(me, i, FileState::Failed, Some(why));
                        failed.push((i, FetchError::Checksum));
                        failing += 1;
                        continue;
                    }
                    Err(e) => return Err(FetchError::Disk(e.to_string())),
                }
            } else {
                finish(&part, &target).await?;
                self.date(&target, item);
            }
            self.state
                .lock()
                .hosted
                .entry(me.to_string())
                .or_default()
                .insert(fold(&target));
            self.note_outside(&post, link, ident.as_deref(), &target, bytes, now_ms());
            self.tell_file(me, i, FileState::Done, None);
            self.extract_shared(me, &target, item, options, cancel, progress)
                .await?;
            done += bytes;
            (failing, refusals) = (0, 0);
        }
        if !not_given.is_empty() {
            let few: Vec<_> = not_given.iter().take(5).map(String::as_str).collect();
            self.log.warn(
                format!("{host_name} did not give {} files", not_given.len()),
                Some(format!("{}: {}", item.label, few.join(", "))),
            );
        }
        // One that failed and was left out while the others came stands in
        // nobody's way any more. (With files not tried after it, the item
        // still ends as failed, so that it can be tried again for those.)
        let skipped = self.with_shared(me, |s| s.skip.clone()).unwrap_or_default();
        let mut refused = None;
        for (i, why) in failed {
            if !untried && skipped.contains(&files[i].id) {
                left_out += 1;
            } else {
                keep_reason(&mut refused, why);
            }
        }
        // Files picked by hand are all that was asked for: what else a share
        // has, listed or not, is not missed.
        let missing = pick.is_some_and(|p| p.iter().any(|id| files.iter().all(|f| f.id != *id)));
        if cut && (pick.is_none() || missing) {
            self.log.warn(CUT, Some(item.label.clone()));
            keep_reason(&mut refused, FetchError::Unusable(CUT.into()));
        } else if missing {
            let gone = "Files picked by hand are not in the share any more";
            self.log.warn(gone, Some(item.label.clone()));
            keep_reason(&mut refused, FetchError::Status(404));
        }
        // What left files out, so that the link is looked at again when that
        // changes. (Skipped ones: also while it was at work.)
        let mark = if left_out + wrong_size == 0 && !missing && !(cut && pick.is_some()) {
            String::new()
        } else {
            options.link_mark(item.shared.pick.as_deref(), &skipped)
        };
        if let Some(e) = refused {
            self.note_failed_link(&post, link, &mark, &e);
            return Err(e);
        }
        progress.base.store(0, Ordering::Relaxed);
        progress.bytes.store(done, Ordering::Relaxed);
        progress.total.store(done, Ordering::Relaxed);
        // All that was asked for was had: not looked at again while it is there.
        self.note_link(&post, link, &mark, 0);
        if exist + elsewhere + left_out + wrong_size == files.len() {
            return Ok(Outcome::Skipped(if left_out > 0 {
                SkipReason::LeftOut
            } else if wrong_size > 0 {
                SkipReason::Size
            } else if elsewhere > 0 {
                SkipReason::Duplicate
            } else {
                SkipReason::Exists
            }));
        }
        Ok(Outcome::Done {
            target: folder,
            bytes: done,
        })
    }

    /// Notes a file of an outside link as saved. (One its host gives no name
    /// of its own for cannot be told again.)
    fn note_outside(
        &self,
        post: &str,
        link: &str,
        file: Option<&str>,
        path: &Path,
        size: u64,
        at: i64,
    ) {
        let Some(file) = file else { return };
        if let Err(e) = self.store.record_outside(post, link, file, path, size, at) {
            self.log.warn("Could not remember an outside file", Some(e));
        }
    }

    /// Notes that a link is not to be asked about again (see `record_link`).
    fn note_link(&self, post: &str, link: &str, mark: &str, until: i64) {
        if let Err(e) = self.store.record_link(post, link, mark, until, now_ms()) {
            self.log.warn("Could not remember an outside link", Some(e));
        }
    }

    /// The same for one that ended in a way asking again at once would not
    /// change.
    fn note_failed_link(&self, post: &str, link: &str, mark: &str, why: &FetchError) {
        if let Some(until) = settled_until(why, now_ms()) {
            self.note_link(post, link, mark, until);
        }
    }

    /// The other files of a host that are noted as saved at `path`.
    fn others_at(&self, path: &Path, file: &Option<String>) -> Vec<String> {
        let file = file.as_deref();
        file.map_or_else(Vec::new, |file| self.store.others_at(path, file))
    }

    /// Changes what is known of the link of the item `me` (`job/item`).
    fn with_shared<R>(&self, me: &str, f: impl FnOnce(&mut Shared) -> R) -> Option<R> {
        let (job, item) = me.split_once('/')?;
        let mut state = self.state.lock();
        find_item_mut(&mut state, job, item).map(|i| f(&mut i.shared))
    }

    /// Shows what a link has, before the first of it is fetched.
    fn list_shared(&self, me: &str, files: &[crate::hosts::HostFile]) {
        let listed = files.iter().enumerate().map(|(i, f)| SharedFile {
            id: f.id.clone(),
            name: shown_name(f, i),
            size: f.size,
            state: FileState::Waiting,
            error: None,
        });
        let listed: Vec<SharedFile> = listed.collect();
        self.with_shared(me, |shared| {
            shared.files = listed;
            shared.again = false;
        });
    }

    fn tell_file(&self, me: &str, index: usize, state: FileState, error: Option<String>) {
        self.with_shared(me, |shared| {
            if let Some(file) = shared.files.get_mut(index) {
                (file.state, file.error) = (state, error);
            }
        });
    }

    /// Notes which file of its link the item `me` is at, and what stops that
    /// one alone. False when the user left it out.
    fn start_file(&self, me: &str, id: &str, stop: &CancellationToken) -> bool {
        // (Under one lock with `skip_file`, so that none slips through.)
        let mut state = self.state.lock();
        let item = me.split_once('/');
        let item = item.and_then(|(job, item)| find_item_mut(&mut state, job, item));
        if item.is_some_and(|i| i.shared.skip.iter().any(|s| s == id)) {
            return false;
        }
        let at_work = (id.to_string(), stop.clone());
        state.fetching.insert(me.to_string(), at_work);
        true
    }

    /// The files behind the link of an item, as the window lists them.
    pub fn item_files(&self, job_id: &str, item_id: &str) -> Vec<SharedFileView> {
        let mut state = self.state.lock();
        let Some(item) = find_item_mut(&mut state, job_id, item_id) else {
            return vec![];
        };
        // Of an item that is over, nothing waits any more.
        let over = !item.is_open();
        let Shared { files, skip, .. } = &item.shared;
        let shown = files.iter().map(|f| {
            let mut file = f.clone();
            if over && matches!(file.state, FileState::Waiting | FileState::Active) {
                file.state = FileState::NotTried;
            }
            let skipped = skip.contains(&f.id);
            SharedFileView { file, skipped }
        });
        shown.collect()
    }

    /// Leaves out one file of a link, also while it is being fetched. The
    /// last one an item failed for sets it going again for the rest.
    pub fn skip_file(self: &Arc<Self>, job_id: &str, item_id: &str, file_id: &str) {
        let me = key(job_id, item_id);
        let mut state = self.state.lock();
        let Some(item) = find_item_mut(&mut state, job_id, item_id) else {
            return;
        };
        let failed = item.status == ItemStatus::Failed;
        let shared = &mut item.shared;
        let in_the_way = failed
            && shared
                .files
                .iter()
                .any(|f| f.id == file_id && f.state == FileState::Failed);
        if !shared.skip.iter().any(|s| s == file_id) {
            shared.skip.push(file_id.to_string());
        }
        for file in shared.files.iter_mut().filter(|f| f.id == file_id) {
            if !matches!(file.state, FileState::Done | FileState::Saved) {
                (file.state, file.error) = (FileState::LeftOut, None);
            }
        }
        if in_the_way && shared.files.iter().all(|f| f.state != FileState::Failed) {
            self.run_again(state, job_id, item_id);
            return;
        }
        if let Some((id, stop)) = state.fetching.get(&me) {
            if id == file_id {
                stop.cancel();
            }
        }
        state.dirty.insert(job_id.to_string());
        drop(state);
        self.changed();
    }

    /// Asks for one file of a link again: one that failed, or one left out by
    /// hand.
    pub fn retry_file(self: &Arc<Self>, job_id: &str, item_id: &str, file_id: &str) {
        self.client.forget_media_down();
        let mut state = self.state.lock();
        let Some(item) = find_item_mut(&mut state, job_id, item_id) else {
            return;
        };
        let shared = &mut item.shared;
        shared.skip.retain(|s| s != file_id);
        for file in shared.files.iter_mut().filter(|f| f.id == file_id) {
            if !matches!(file.state, FileState::Done | FileState::Saved) {
                (file.state, file.error) = (FileState::Waiting, None);
            }
        }
        // At work, it is run once more when it is through.
        let at_work = item.status == ItemStatus::Active;
        item.shared.again |= at_work;
        self.run_again(state, job_id, item_id);
    }

    /// Opens a locked link with a password the user typed. The password is
    /// used here and not kept.
    pub fn unlock_item(
        self: &Arc<Self>,
        job_id: &str,
        item_id: &str,
        password: &str,
    ) -> Result<(), String> {
        let link = {
            let mut state = self.state.lock();
            let item = find_item_mut(&mut state, job_id, item_id);
            match item.map(|i| &i.kind) {
                Some(ItemKind::External { url, .. }) => url.clone(),
                _ => return Err("not-found".into()),
            }
        };
        let open = crate::hosts::mega::unlock(&link, password).ok_or("password-wrong")?;
        self.remember_link_password(&open, password);
        let mut state = self.state.lock();
        if let Some(item) = find_item_mut(&mut state, job_id, item_id) {
            item.shared.unlocked = Some(open);
        }
        self.run_again(state, job_id, item_id);
        Ok(())
    }

    /// Puts an item that is over back in the line. (One that waits or runs
    /// stays as it is.)
    fn run_again(
        self: &Arc<Self>,
        mut state: parking_lot::MutexGuard<'_, State>,
        job_id: &str,
        item_id: &str,
    ) {
        let job = state.jobs.iter_mut().find(|j| j.id == job_id);
        let lookup = job.is_some_and(|job| {
            let over = job.items.iter_mut().find(|i| i.id == item_id);
            let Some(item) = over.filter(|i| !i.is_open()) else {
                return false;
            };
            try_again(item);
            item.skip_reason = None;
            job.status.finished() && reopen(job)
        });
        state.dirty.insert(job_id.to_string());
        drop(state);
        if lookup {
            self.spawn_resolve(job_id.to_string());
        }
        self.changed();
    }

    async fn run_text(
        &self,
        job_id: &str,
        item: &Item,
        text: &str,
        options: &JobOptions,
    ) -> Result<Outcome, FetchError> {
        // (Comments and announcements are texts, too, once they are here.)
        let mut item = item.clone();
        if !matches!(
            item.kind,
            ItemKind::Announcements { .. } | ItemKind::Links { .. }
        ) {
            item.kind = ItemKind::Text { text: text.into() };
        }
        let Some(target) = self.ensure_target(job_id, &item, options).await else {
            return Ok(Outcome::Skipped(SkipReason::Exists));
        };
        let bytes = write_text(&target, text).await?;
        Ok(Outcome::Done { target, bytes })
    }

    fn staging_dir(options: &JobOptions, job_id: &str, item_id: &str) -> PathBuf {
        let safe: String = item_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        Path::new(&options.download_dir)
            .join(STAGING)
            .join(job_id)
            .join(safe)
    }

    async fn run_zip(
        &self,
        job_id: &str,
        item: &Item,
        entries: &[ZipEntry],
        options: &JobOptions,
        cancel: &CancellationToken,
        progress: &Arc<Progress>,
    ) -> Result<Outcome, FetchError> {
        // (With "keep both" a name that is there would get a number.)
        if options.conflict_action == ConflictAction::Uniquify && !item.force {
            if let Some(there) = self.archive_before(item, options).await {
                let there = there.to_string_lossy().into_owned();
                self.with_item(job_id, &item.id, |i| i.target = Some(there));
            }
        }
        let Some(target) = self.ensure_target(job_id, item, options).await else {
            return Ok(Outcome::Skipped(SkipReason::Exists));
        };
        let (parts, kept, damaged) = self.archived(&target, item).await?;
        // What of this is in the archive already, and where.
        let replace = item.force || options.conflict_action == ConflictAction::Overwrite;
        let has = |hash: &String| {
            let same = |k: &archive::Kept| k.hash.as_ref().is_some_and(|h| h == hash);
            kept.iter().any(same)
        };
        let more_pages = entries
            .iter()
            .any(|e| e.hash.as_ref().is_some_and(|h| !has(h)));
        let staging = Self::staging_dir(options, job_id, &item.id);
        let there: Vec<Option<&archive::Kept>> = entries
            .iter()
            .map(|e| {
                // (The details of a comic say how many pages it has.)
                let replace = replace || e.name == COMIC_INFO && more_pages;
                let is = |k: &&archive::Kept, hash: &str| {
                    k.hash
                        .as_deref()
                        .is_some_and(|h| h.eq_ignore_ascii_case(hash))
                };
                let named = |k: &&archive::Kept| !k.broken && k.name.eq_ignore_ascii_case(&e.name);
                // (A text of the app may be replaced later, so it never stands
                // for a file, not even with the same words.)
                if let Some(hash) = &e.hash {
                    return kept.iter().find(|k| k.text.is_none() && is(k, hash));
                }
                if let Some(text) = &e.text {
                    let hash = hex::encode(Sha256::digest(text.as_bytes()));
                    let same = kept.iter().find(|k| is(k, &hash));
                    // An older one will do when nothing is to be replaced.
                    // (Without its mark, from an earlier version, it is the
                    // one of that name that is no file of the post.)
                    let of_post = |k: &&archive::Kept| {
                        let mut files = entries.iter().filter_map(|e| e.hash.as_ref());
                        files.any(|h| is(k, h))
                    };
                    let old = |k: &&archive::Kept| match &k.text {
                        Some(name) => !k.broken && *name == e.name,
                        None => named(k) && !of_post(k),
                    };
                    return same.or_else(|| kept.iter().find(|k| !replace && old(k)));
                }
                // Without a known content only the name tells, when it is the
                // only one of that name.
                let alone = entries.iter().filter(|o| o.name == e.name).count() == 1;
                // (One fetched to replace it is not in there yet.)
                let waits = || staged(&staging, e, "bin").exists();
                kept.iter()
                    .find(|k| k.text.is_none() && named(k))
                    .filter(|_| alone && (!replace || e.fetched && !waits()))
            })
            .collect();
        tokio::fs::create_dir_all(&staging)
            .await
            .map_err(|e| FetchError::Disk(e.to_string()))?;
        let max_retries = self.settings.read().max_retries;
        let mut permit = None;
        // What is in the staging folder is whole, also when the app was closed
        // before that was written down.
        let mut fetched_bytes: u64 = entries
            .iter()
            .filter_map(|e| std::fs::metadata(staged(&staging, e, "bin")).ok())
            .map(|m| m.len())
            .sum();
        let mut status: Vec<(bool, bool)> = entries.iter().map(|e| (e.fetched, e.failed)).collect();
        // Files of a size that is not wanted stay out, and those the site
        // does not have any more.
        let mut unwanted = HashSet::new();
        let mut why = SkipReason::Size;
        let comic = options.mode == DownloadMode::Cbz;
        // Why files are missing: a reason that may pass goes first.
        let mut reason: Option<FetchError> = None;
        let mut because = |e: FetchError| {
            if reason.as_ref().is_none_or(FetchError::missing) {
                reason = Some(e);
            }
        };
        // (Where a thumbnail takes the place of a file, its entry is that.)
        let mut entries = entries.to_vec();
        for i in 0..entries.len() {
            let entry = &entries[i].clone();
            let Some(source) = &entry.source else {
                continue;
            };
            let done_file = staged(&staging, entry, "bin");
            if there[i].is_some() {
                status[i] = (true, false);
                continue;
            }
            if done_file.is_file() {
                status[i] = (true, false);
                continue;
            }
            if status[i].1 {
                continue;
            }
            let saved = comic || (options.complete_folders && !item.force);
            if let Some(hash) = entry.hash.as_ref().filter(|_| saved) {
                let archive = entry.category == FileCategory::Archive;
                let part = staged(&staging, entry, "part");
                let copied = self.copy_saved(hash, &part, archive).await;
                let sizes = item.sizes.filter(|_| !entry.preview && !item.force);
                let refused = |size| sizes.is_some_and(|sizes| !sizes.allow(size));
                // (Under its name it would be taken for one that is wanted.)
                let settled = |size: &u64| match refused(*size) {
                    true => std::fs::remove_file(&part).is_ok(),
                    false => std::fs::rename(&part, &done_file).is_ok(),
                };
                if let Some(size) = copied.filter(settled) {
                    if refused(size) {
                        unwanted.insert(i);
                    } else {
                        fetched_bytes += size;
                    }
                    status[i] = (true, false);
                    continue;
                }
            }
            // Its thumbnail can stand in, where one is wanted.
            let smaller = source
                .thumbnail
                .as_ref()
                .filter(|_| options.thumbnail_fallback && !entry.preview);
            let gone =
                (entry.hash.as_ref()).is_some_and(|h| !item.force && self.gone(&item.post, h));
            if gone && smaller.is_none() {
                // Found out by this very download, it is one that failed.
                if item.auto_retries > 0 {
                    because(FetchError::Status(404));
                    status[i] = (false, true);
                    continue;
                }
                self.log.info(format!(
                    "{} is not on the site any more: {} is saved without it",
                    entry.name, item.label
                ));
                unwanted.insert(i);
                why = SkipReason::Gone;
                status[i] = (true, false);
                continue;
            }
            let mut source = source.clone();
            progress.base.store(fetched_bytes, Ordering::Relaxed);
            let mut attempt = 0;
            let got = loop {
                if gone {
                    break Err(FetchError::Status(404));
                }
                let url = match self.source_url(&item.post, &source, cancel).await {
                    Ok(Some(u)) => {
                        self.link_found(job_id, &item.id);
                        u
                    }
                    Ok(None) => break Err(FetchError::Status(404)),
                    Err(FetchError::Cancelled) => return Err(FetchError::Cancelled),
                    Err(e) if e.retryable() && attempt < max_retries => {
                        attempt += 1;
                        sleep_cancel(self.client.limiter.backoff(attempt), cancel).await?;
                        continue;
                    }
                    Err(e) => break Err(e),
                };
                if permit.is_none() {
                    permit = Some(self.client.limiter.acquire(&url, cancel).await?);
                } else {
                    self.client.limiter.pace(&url, cancel).await?;
                }
                let part = staged(&staging, entry, "part");
                let sizes = item.sizes.filter(|_| !entry.preview && !item.force);
                let result = async {
                    let size = self
                        .fetcher
                        .fetch_sized(&url, &part, &source.name, sizes, progress, cancel)
                        .await?;
                    if options.verify_hashes {
                        verify(&part, entry.hash.as_deref()).await?;
                    }
                    finish(&part, &done_file).await?;
                    Ok::<u64, FetchError>(size)
                }
                .await;
                match result {
                    Ok(size) => {
                        fetched_bytes += size;
                        break Ok(());
                    }
                    Err(FetchError::Cancelled) => return Err(FetchError::Cancelled),
                    Err(FetchError::Size) => {
                        unwanted.insert(i);
                        break Ok(());
                    }
                    // It waits in the queue like any other, where it is in
                    // nobody's way. What is here already stays.
                    Err(e @ FetchError::RateLimited(_)) => return Err(e),
                    Err(FetchError::Offline) if item.waits < OFFLINE_WAITS => {
                        return Err(FetchError::Offline)
                    }
                    Err(e @ FetchError::Disk(_)) => return Err(e),
                    Err(e) if self.other_link(&mut source, &e) => {}
                    Err(e) if e.retryable() && attempt < max_retries => {
                        attempt += 1;
                        sleep_cancel(self.client.limiter.backoff(attempt), cancel).await?;
                    }
                    Err(e) => {
                        self.note_gone(&item.post, &source, entry.hash.as_deref(), &e);
                        break Err(e);
                    }
                }
            };
            let mut ok = got.is_ok();
            if let Err(e) = got {
                let thumbnail = smaller.filter(|_| e.missing() || e.retryable());
                let instead = match thumbnail {
                    Some(url) => {
                        self.thumbnail_entry(entry, url, &staging, progress, cancel)
                            .await?
                    }
                    None => None,
                };
                if let Some((instead, size)) = instead {
                    self.log.warn(
                        format!("Saving the thumbnail of {} instead", entry.name),
                        Some(e.to_string()),
                    );
                    entries[i] = instead;
                    fetched_bytes += size;
                    ok = true;
                } else if gone && item.auto_retries == 0 {
                    // (As one without a thumbnail: saved without it.)
                    self.log.info(format!(
                        "{} is not on the site any more: {} is saved without it",
                        entry.name, item.label
                    ));
                    unwanted.insert(i);
                    why = SkipReason::Gone;
                    ok = true;
                } else {
                    self.log.warn(
                        format!("Left {} out of {}", entry.name, item.label),
                        Some(e.to_string()),
                    );
                    because(e);
                }
            }
            status[i] = (ok, !ok);
            let now = &entries[i];
            self.with_item(job_id, &item.id, |it| {
                if let ItemKind::Zip { entries, .. } = &mut it.kind {
                    if let Some(e) = entries.get_mut(i) {
                        e.clone_from(now);
                        e.fetched = ok;
                        e.failed = !ok;
                    }
                    it.fallback |= now.preview && !entry.preview;
                }
            });
            self.version.fetch_add(1, Ordering::Relaxed);
        }
        progress.base.store(0, Ordering::Relaxed);
        progress.bytes.store(fetched_bytes, Ordering::Relaxed);
        progress.total.store(fetched_bytes, Ordering::Relaxed);
        drop(permit);

        let failed: Vec<&str> = entries
            .iter()
            .zip(&status)
            .filter(|(_, s)| s.1)
            .map(|(e, _)| e.name.as_str())
            .collect();
        // What goes in, by its number.
        let mut new = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            let data = match (&e.source, &e.text) {
                _ if there[i].is_some() || unwanted.contains(&i) => continue,
                (Some(_), _) if status[i].0 => {
                    let file = staged(&staging, e, "bin");
                    // A preview has no known content, and with the check off a
                    // file can be another than the site says: it may be there
                    // after all.
                    if !kept.is_empty() {
                        let hash = super::transfer::sha256_file(file.clone()).await.ok();
                        let same = |k: &archive::Kept| k.text.is_none() && k.hash == hash;
                        if hash.is_some() && kept.iter().any(same) {
                            continue;
                        }
                    }
                    EntryData::File(file)
                }
                (None, Some(t)) => EntryData::Text(t.clone()),
                _ => continue,
            };
            let entry = ArchiveEntry {
                name: e.name.clone(),
                data,
                category: e.category,
            };
            new.push((i, entry));
        }
        let files = |(_, e): &(usize, ArchiveEntry)| matches!(e.data, EntryData::File(_));
        // Files left out on purpose are no failure: the texts are saved.
        let left_out = failed.is_empty() && !unwanted.is_empty();
        if kept.is_empty() && !new.iter().any(files) && !(left_out && !new.is_empty()) {
            let _ = tokio::fs::remove_dir_all(&staging).await;
            if left_out {
                return Ok(Outcome::Skipped(why));
            }
            return Err(FetchError::Network(
                "no file of this post could be fetched".into(),
            ));
        }
        let mut places: Vec<(usize, PathBuf)> = there
            .iter()
            .enumerate()
            .filter_map(|(i, k)| Some((i, k.as_ref()?.archive.clone())))
            .collect();
        let mut bytes = None;
        let mut count = parts.len();
        if !new.is_empty() {
            progress.building.store(true, Ordering::Relaxed);
            if damaged {
                let aside =
                    archive::set_aside(&target).map_err(|e| FetchError::Disk(e.to_string()))?;
                let _ = self.store.forget_files_at(&target);
                self.log.warn(
                    format!("{} cannot be read", target.display()),
                    Some(format!("kept as {}", aside.display())),
                );
            }
            // (A comic is one file.)
            let max_part = match options.zip_max_size_mb {
                _ if comic => 0,
                mb => u64::from(mb) * 1024 * 1024,
            };
            let (at, new): (Vec<usize>, Vec<ArchiveEntry>) = new.into_iter().unzip();
            // A single archive is written anew with what it has; a split one
            // gets more parts.
            let whole = max_part == 0 && parts.first() == Some(&target) && parts.len() == 1;
            let mut stay: Vec<archive::Kept> = kept
                .iter()
                // Only an older text of the app makes room for the new one.
                .filter(|k| {
                    let newer = |e: &ArchiveEntry| {
                        matches!(e.data, EntryData::Text(_)) && k.text.as_ref() == Some(&e.name)
                    };
                    !new.iter().any(newer)
                })
                .cloned()
                .collect();
            if comic {
                let pages = entries.iter().zip(&there);
                let pages = pages.filter(|(e, _)| e.source.is_some());
                let pages: Vec<_> = pages.map(|(e, has)| (e.name.as_str(), *has)).collect();
                archive::renumber(&mut stay, &pages);
            }
            let to = target.clone();
            let built = tokio::task::spawn_blocking(move || {
                seam!("zip-build", to.display());
                let kept = whole.then_some(stay.as_slice());
                archive::build(&to, kept, &new, max_part, |_| {})
            })
            .await
            .map_err(|e| FetchError::Disk(e.to_string()))?
            .map_err(|e| FetchError::Disk(e.to_string()))?;
            for file in &built.files {
                let _ = self.store.own(file, &item.post.key());
                self.date(file, item);
            }
            count = built.files.len() + if whole { 0 } else { count };
            bytes = Some(built.bytes);
            let into = built.places.iter().map(|n| built.files[*n].clone());
            places.extend(at.into_iter().zip(into));
        }
        let _ = tokio::fs::remove_dir_all(&staging).await;
        // Its texts first: with the files alone known they would come again.
        let _ = self.store.record_texts(&item.post.key(), &texts_of(item));
        // The library knows each file by the part it is in.
        for (i, place) in places {
            if let Some(h) = &entries[i].hash {
                // A picture that is saved by itself, too, is known by that.
                let known = self.store.path_of(h).map(PathBuf::from);
                let (post, at) = (item.post.key(), place.to_string_lossy());
                if comic && known.is_some_and(|p| p != place && p.exists()) {
                    let _ = self.store.record_copy(h, &post, &at, now_ms());
                } else {
                    self.remember(options, h, &post, &at);
                }
            }
        }
        self.with_item(job_id, &item.id, |it| {
            if let ItemKind::Zip { parts, .. } = &mut it.kind {
                *parts = count as u32;
            }
        });
        if !failed.is_empty() {
            return Err(FetchError::Incomplete {
                names: failed.join(", "),
                reason: reason.map_or("failed before".into(), |e| e.to_string()),
            });
        }
        Ok(match bytes {
            Some(bytes) => Outcome::Done { target, bytes },
            // (Not "is there": what is missing was not wanted.)
            None if left_out => Outcome::Skipped(why),
            None => Outcome::Skipped(SkipReason::Exists),
        })
    }

    /// The thumbnail of a file of an archive, fetched to stand in for it: its
    /// entry and size, or None when that fails too.
    async fn thumbnail_entry(
        &self,
        entry: &ZipEntry,
        url: &str,
        staging: &Path,
        progress: &Arc<Progress>,
        cancel: &CancellationToken,
    ) -> Result<Option<(ZipEntry, u64)>, FetchError> {
        let mut instead = entry.clone();
        instead.name = preview_path(&entry.name);
        instead.hash = None;
        instead.preview = true;
        if let Some(source) = &mut instead.source {
            source.url = source.thumbnail.take();
            source.relay = false;
        }
        let part = staged(staging, &instead, "part");
        self.client.limiter.pace(url, cancel).await?;
        let name = preview_path(&entry.name);
        let fetched = self
            .fetcher
            .fetch_sized(url, &part, &name, None, progress, cancel)
            .await;
        match fetched {
            Ok(size) => {
                finish(&part, &staged(staging, &instead, "bin")).await?;
                Ok(Some((instead, size)))
            }
            Err(FetchError::Cancelled) => Err(FetchError::Cancelled),
            Err(_) => Ok(None),
        }
    }

    /// The archive of this item, where it was made right before the app was
    /// closed: it has all its files.
    async fn archive_before(&self, item: &Item, options: &JobOptions) -> Option<PathBuf> {
        let path = Path::new(&options.download_dir).join(&item.path);
        let ours = path.is_file() && self.store.owner_of(&path) == Some(item.post.key());
        if !ours || !options.skip_downloaded && self.store.has_saved(&path) {
            return None;
        }
        let there = self.archived(&path, item).await;
        let kept = there.map(|(_, kept, _)| kept).unwrap_or_default();
        let has = |hash: &&str| kept.iter().any(|k| k.hash.as_deref() == Some(*hash));
        let hashes = item.hashes();
        (!hashes.is_empty() && hashes.iter().all(has)).then_some(path)
    }

    /// The parts of the archive `target` that are there, what is in them,
    /// and whether the file of that name is no archive (any more): it makes
    /// room for a new one, but stays.
    async fn archived(
        &self,
        target: &Path,
        item: &Item,
    ) -> Result<(Vec<PathBuf>, Vec<archive::Kept>, bool), FetchError> {
        let mine = owner(item);
        let (mut parts, mut kept, mut damaged) = (Vec::new(), Vec::new(), false);
        for part in archive::parts(target) {
            // `Name (part 2).zip` can be the archive of a post called so.
            // (Earlier versions did not remember whose the parts are.)
            if part != target && self.store.owner_of(&part).is_some_and(|o| o != mine) {
                continue;
            }
            let file = part.clone();
            let found = tokio::task::spawn_blocking(move || {
                seam!("zip-contents", file.display());
                archive::contents(&file)
            })
            .await
            .map_err(|e| FetchError::Internal(e.to_string()))?
            .map_err(|e| FetchError::Disk(e.to_string()))?;
            match found {
                Some(found) => {
                    kept.extend(found);
                    parts.push(part);
                }
                None => damaged |= part == target,
            }
        }
        Ok((parts, kept, damaged))
    }

    fn with_item(&self, job_id: &str, item_id: &str, f: impl FnOnce(&mut Item)) {
        let mut state = self.state.lock();
        if let Some(item) = state
            .jobs
            .iter_mut()
            .find(|j| j.id == job_id)
            .and_then(|j| j.items.iter_mut().find(|i| i.id == item_id))
        {
            f(item);
        }
    }

    /// Applies the result of a transfer.
    fn settle(&self, job_id: &str, item_id: &str, outcome: Outcome) {
        let max_retries = self.settings.read().max_retries;
        let mut state = self.state.lock();
        let me = key(job_id, item_id);
        let active = state.active.remove(&me);
        let stop = active.as_ref().and_then(|a| a.stop);
        let (live_bytes, live_total) = active.as_ref().map(|a| a.progress.get()).unwrap_or((0, 0));
        let found = state
            .jobs
            .iter()
            .position(|j| j.id == job_id)
            .and_then(|n| {
                let items = &state.jobs[n].items;
                Some((n, items.iter().position(|i| i.id == item_id)?))
            });
        let Some((job_index, item_index)) = found else {
            // Cleared from the list meanwhile: its names are free.
            state.release(|owner| owner == me);
            return;
        };
        let options = state.jobs[job_index].options.clone();
        // (A name it had once can be another download's by now.)
        if let Some(t) = state.jobs[job_index].items[item_index].target.clone() {
            let at = fold(Path::new(&t));
            if state.reserved.get(&at) == Some(&me) {
                state.reserved.remove(&at);
            }
        }
        // Stopped: what broke off on the way is no failure of the file.
        let outcome = match outcome {
            Outcome::Failed(_) if stop.is_some() => Outcome::Failed(FetchError::Cancelled),
            other => other,
        };
        let limiter = Arc::clone(&self.client.limiter);
        let mut record: Option<(String, String, String)> = None;
        let mut saved: Option<PathBuf> = None;
        let mut cleanup: Option<Item> = None;
        {
            let job = &mut state.jobs[job_index];
            let item = &mut job.items[item_index];
            item.bytes = live_bytes.max(item.bytes);
            item.total_bytes = live_total.max(item.total_bytes);
            match outcome {
                Outcome::Done { target, bytes } => {
                    saved = Some(target.clone());
                    item.status = ItemStatus::Done;
                    item.waits = 0;
                    item.bytes = bytes;
                    item.total_bytes = bytes;
                    item.not_before = None;
                    item.target = Some(target.to_string_lossy().into_owned());
                    item.error = None;
                    if let Some(hash) = item.hash() {
                        record = Some((
                            hash.to_string(),
                            item.post.key(),
                            target.to_string_lossy().into_owned(),
                        ));
                    }
                }
                Outcome::Skipped(reason) => {
                    item.status = ItemStatus::Skipped;
                    item.skip_reason = Some(reason);
                }
                Outcome::Failed(FetchError::Cancelled) => match stop {
                    // (A job tried again meanwhile still wants the file.)
                    Some(Stop::Cancel) if job.status == JobStatus::Cancelled => {
                        item.status = ItemStatus::Cancelled;
                        cleanup = Some(item.clone());
                    }
                    Some(Stop::Remove) => cleanup = Some(item.clone()),
                    // Paused, or the app is closing: resume later.
                    _ => item.status = ItemStatus::Pending,
                },
                Outcome::Failed(FetchError::RateLimited(wait)) => {
                    item.status = ItemStatus::Pending;
                    item.not_before = Some(now_ms() + wait.as_millis() as i64);
                }
                Outcome::Failed(FetchError::Offline) if item.waits < OFFLINE_WAITS => {
                    // No network: wait for it without using up the attempts.
                    if item.waits == 0 {
                        self.log.warn(
                            format!("No connection for {}, waiting for the network", item.label),
                            None,
                        );
                    }
                    item.waits += 1;
                    item.status = ItemStatus::Pending;
                    item.error = Some(FetchError::Offline.to_string());
                    // (An archive is read anew each time: less often.)
                    let slow = matches!(item.kind, ItemKind::Zip { .. });
                    let wait = OFFLINE_RETRY_MS * if slow { 4 } else { 1 };
                    item.not_before = Some(now_ms() + wait);
                }
                Outcome::Failed(error) => {
                    let can_fallback = options.thumbnail_fallback
                        && !item.fallback
                        && matches!(&item.kind, ItemKind::File { source, .. } if source.thumbnail.is_some());
                    if error.retryable() && item.attempts < max_retries {
                        item.attempts += 1;
                        item.status = ItemStatus::Pending;
                        item.error = Some(error.to_string());
                        item.not_before =
                            Some(now_ms() + limiter.backoff(item.attempts).as_millis() as i64);
                        self.log.debug(format!(
                            "Retrying {} ({}/{}): {error}",
                            item.label, item.attempts, max_retries
                        ));
                    } else if let (true, ItemKind::File { source, hash, .. }) = (
                        can_fallback && (error.missing() || error.retryable()),
                        &mut item.kind,
                    ) {
                        source.url = source.thumbnail.take();
                        source.relay = false;
                        *hash = None;
                        cleanup = Some(item.clone());
                        item.fallback = true;
                        item.attempts = 0;
                        item.status = ItemStatus::Pending;
                        item.target = None;
                        item.bytes = 0;
                        item.total_bytes = 0;
                        item.not_before = None;
                        item.path = preview_path(&item.path);
                        item.label = preview_path(&item.label);
                        self.log.warn(
                            format!("Saving the thumbnail of {} instead", item.label),
                            Some(error.to_string()),
                        );
                    } else {
                        // (Or a link noted as not to ask about for a while.)
                        item.hopeless = matches!(
                            error,
                            FetchError::Unusable(_) | FetchError::Status(404 | 410)
                        ) || matches!(&item.kind, ItemKind::External { url, .. }
                            if self.store.has_link(&item.post.key(), url));
                        item.status = ItemStatus::Failed;
                        item.failed_at = Some(now_ms());
                        item.error = Some(error.to_string());
                        self.log
                            .error(format!("Failed: {}", item.label), Some(error.to_string()));
                    }
                }
            }
        }
        // A file of the link was asked for again while the others came.
        if let Some(item) = state
            .jobs
            .get_mut(job_index)
            .and_then(|j| j.items.get_mut(item_index))
            .filter(|i| i.shared.again)
        {
            item.shared.again = false;
            if matches!(
                item.status,
                ItemStatus::Done | ItemStatus::Failed | ItemStatus::Skipped
            ) {
                try_again(item);
                item.skip_reason = None;
            }
        }
        // An item that will try again (or was paused) keeps its name, so no
        // other download takes it and writes into its part file meanwhile.
        if let Some(t) = state
            .jobs
            .get(job_index)
            .and_then(|j| j.items.get(item_index))
            .filter(|i| i.status == ItemStatus::Pending)
            .and_then(|i| i.target.clone())
        {
            let at = fold(Path::new(&t));
            state.reserved.entry(at).or_insert_with(|| me.clone());
        }
        if let Some(path) = saved {
            self.hooks.read().saved(&path);
        }
        if let Some((hash, post, path)) = record {
            // What had the name before is not there any more.
            let _ = self.store.forget_files_at(Path::new(&path));
            self.remember(&state.jobs[job_index].options, &hash, &post, &path);
        }
        self.note(&mut state, job_index, item_index);
        if state.jobs[job_index].items[item_index].status == ItemStatus::Cancelled {
            state.release(|owner| owner == me);
        }
        if let Some(item) = cleanup {
            state.drop_partial(&options, job_id, &item);
        }
        self.check_finished(&mut state, job_id);
        state.clear_staging(job_id);
        drop(state);
        self.changed();
    }

    /// Writes down what an item came to, so that a job need not be saved whole
    /// after each: what its post has now, and how the item is.
    fn note(&self, state: &mut State, job_index: usize, item_index: usize) {
        let job = &state.jobs[job_index];
        let item = &job.items[item_index];
        if item.is_open() {
            return;
        }
        let texts = texts_with(job, item);
        // (A shared link downloaded by itself is of no post.)
        if !texts.is_empty() && item.post.service != LINK_SERVICE {
            let _ = self.store.record_texts(&item.post.key(), &texts);
        }
        let done = item
            .target
            .as_ref()
            .filter(|_| item.status == ItemStatus::Done);
        if let Some((target, work)) = done.zip(same_work(&job.options, item)) {
            let place = (now_ms(), PathBuf::from(target));
            state.done.insert(work, place);
        }
        // (What is not noted is saved with the job. A list of older versions
        // brought more items into it, which would be missing without it.)
        let alone = !matches!(item.kind, ItemKind::Older { .. });
        let noted = alone.then(|| self.store.note_item(&job.id, item).ok());
        match noted.flatten() {
            Some(n) => state.noted = n,
            None => drop(state.dirty.insert(job.id.clone())),
        }
        // (Nothing else would save a job that is over or paused.)
        if !runnable(job) {
            state.dirty.insert(job.id.clone());
        }
    }

    /// Marks a job done once nothing is left to do, and writes its history.
    fn check_finished(&self, state: &mut State, job_id: &str) {
        let looking = state.resolving.contains_key(job_id);
        let Some(job) = state.jobs.iter_mut().find(|j| j.id == job_id) else {
            return;
        };
        let broke = broke_off(job) && !looking;
        let more = job.request.is_some() && !broke;
        if more || job.status.finished() || job.status == JobStatus::Paused {
            return;
        }
        if job.items.iter().any(Item::is_open) {
            return;
        }
        let stats = compute_stats(&job.items);
        let nothing = job.post_count == 0 && job.error.is_some();
        job.status = if stats.failed > 0 || nothing || broke {
            JobStatus::Failed
        } else {
            JobStatus::Done
        };
        self.finalize(state, job_id);
    }

    fn finalize(&self, state: &mut State, job_id: &str) {
        // Names its waiting items kept are free once the job is over. What a
        // transfer still writes to until it notices the end is not: the job
        // may be tried again before that, and another file take the name.
        let mine = format!("{job_id}/");
        let writing: HashSet<String> = state.active.keys().cloned().collect();
        state.release(|owner| owner.starts_with(&mine) && !writing.contains(owner));
        let Some(job) = state.jobs.iter_mut().find(|j| j.id == job_id) else {
            return;
        };
        job.finished_at = Some(now_ms());
        self.finished_total.fetch_add(1, Ordering::Relaxed);
        let stats = compute_stats(&job.items);
        let targets: Vec<PathBuf> = job
            .items
            .iter()
            .filter(|i| i.status == ItemStatus::Done)
            .filter_map(|i| i.target.as_ref().map(PathBuf::from))
            .collect();
        let folder = common_folder(&targets).unwrap_or_else(|| job_folder(job));
        // A post is downloaded once every one of its items is done or skipped.
        let mut posts_done: HashMap<String, bool> = HashMap::new();
        for item in &job.items {
            let ok = matches!(item.status, ItemStatus::Done | ItemStatus::Skipped);
            posts_done
                .entry(item.post.key())
                .and_modify(|v| *v &= ok)
                .or_insert(ok);
        }
        let listed = job.options.mode == DownloadMode::Links;
        let of_a_link = job.items.iter().any(|i| i.post.service == LINK_SERVICE);
        for (k, ok) in posts_done {
            if ok && !listed && !of_a_link {
                // (First: without a word of its texts it would count as one
                // downloaded before they were noted.)
                let _ = self.store.record_texts(&k, &[]);
                let _ = self.store.record_post(&k, &job.title, now_ms());
            }
        }
        // (One tried again by itself leaves what was cancelled with it.)
        let cancelled = |i: &Item| i.status == ItemStatus::Cancelled;
        let complete = job.status == JobStatus::Done && !job.items.iter().any(cancelled);
        if let Some(whole) = job.whole.as_ref().filter(|_| complete && !listed) {
            let mut whole = whole.clone();
            if job.items.iter().any(|i| self.lacks(i)) {
                let later = now_ms() + GONE_FOR_MS;
                whole.again = Some(whole.again.map_or(later, |at| at.min(later)));
            }
            let _ = self.store.set(&format!("whole:{}", whole.of), &whole);
        }
        let errors: Vec<String> = job
            .items
            .iter()
            .filter(|i| i.status == ItemStatus::Failed)
            .map(|i| format!("{}: {}", i.label, i.error.clone().unwrap_or_default()))
            .chain(job.error.clone())
            .take(50)
            .collect();
        let entry = HistoryEntry {
            id: job.id.clone(),
            title: job.title.clone(),
            subtitle: job.subtitle.clone(),
            creator: job.creator.clone(),
            mode: job.options.mode,
            status: job.status,
            created_at: job.created_at,
            started_at: job.started_at,
            finished_at: job.finished_at.unwrap_or_else(now_ms),
            post_count: job.post_count,
            files: FileCounts {
                done: stats.done,
                failed: stats.failed,
                skipped: stats.skipped,
            },
            bytes: stats.bytes,
            folder: folder.to_string_lossy().into_owned(),
            first_file: targets.first().map(|p| p.to_string_lossy().into_owned()),
            refs: job.refs.clone(),
            errors,
            creators: shares_of(job),
            // (What a locked link gave stays out of the history and its
            // backups: asked for again, it wants the password again.)
            asked: JobOverrides {
                opened_link: None,
                ..job.asked.clone()
            },
            picks: job.picks.clone(),
        };
        let msg = format!(
            "Finished \"{}\": {} done, {} skipped, {} failed",
            job.title, stats.done, stats.skipped, stats.failed
        );
        if stats.failed > 0 {
            self.log.warn(msg, None)
        } else {
            self.log.info(msg)
        }
        if self.settings.read().record_history {
            if let Err(e) = self.store.add_history(&entry) {
                self.log.error("Could not write the history", Some(e));
            }
        }
        let hooks = self.hooks.read().clone();
        let job = job.clone();
        state.clear_staging(job_id);
        let still_running = state
            .jobs
            .iter()
            .filter(|j| !j.status.finished() && j.status != JobStatus::Paused)
            .count();
        hooks.job_finished(&job, &entry, still_running);
    }

    // ------------------------------------------------------------- actions

    pub fn act(self: &Arc<Self>, job_id: &str, action: JobAction) {
        self.act_on(&[job_id.to_string()], action);
    }

    /// Does this with several jobs; the list is saved once, after the last.
    pub fn act_on(self: &Arc<Self>, job_ids: &[String], action: JobAction) {
        if action == JobAction::Retry {
            // Asked for by hand: servers that were down are tried again, too.
            self.client.forget_media_down();
        }
        let mut any = false;
        for id in job_ids {
            any |= self.act_one(id, action);
        }
        if !any {
            return;
        }
        self.state.lock().dirty.extend(job_ids.iter().cloned());
        self.changed();
        // Saved right away, so even a hard kill does not bring a removed or
        // cancelled job back.
        self.write_queue(false);
    }

    /// Whether there was something to do.
    fn act_one(self: &Arc<Self>, job_id: &str, action: JobAction) -> bool {
        let mut state = self.state.lock();
        let Some(index) = state.jobs.iter().position(|j| j.id == job_id) else {
            return false;
        };
        match action {
            JobAction::Pause => {
                let job = &mut state.jobs[index];
                if job.status.finished() || job.status == JobStatus::Paused {
                    return false;
                }
                job.status = JobStatus::Paused;
                stop_active(&mut state, job_id, Stop::Pause);
                self.log
                    .info(format!("Paused \"{}\"", state.jobs[index].title));
            }
            JobAction::Resume => {
                let resolving = state.resolving.contains_key(job_id);
                let job = &mut state.jobs[index];
                if job.status != JobStatus::Paused {
                    return false;
                }
                for item in &mut job.items {
                    lift_quota_wait(item);
                }
                job.status = if job.request.is_some() {
                    job.error = None;
                    JobStatus::Resolving
                } else {
                    JobStatus::Queued
                };
                let restart = job.request.is_some() && !resolving;
                self.log.info(format!("Resumed \"{}\"", job.title));
                self.check_finished(&mut state, job_id);
                if restart {
                    drop(state);
                    self.spawn_resolve(job_id.to_string());
                    return true;
                }
            }
            JobAction::Cancel => {
                if state.jobs[index].status.finished() {
                    return false;
                }
                if let Some(c) = state.resolving.remove(job_id) {
                    c.cancel();
                }
                stop_active(&mut state, job_id, Stop::Cancel);
                // A lookup it was in the middle of stays known, so trying the
                // job again goes on with it.
                let job = &mut state.jobs[index];
                let options = job.options.clone();
                let mut leftovers = Vec::new();
                for item in job
                    .items
                    .iter_mut()
                    .filter(|i| i.status == ItemStatus::Pending)
                {
                    item.status = ItemStatus::Cancelled;
                    leftovers.push(item.clone());
                }
                job.status = JobStatus::Cancelled;
                self.log.info(format!("Cancelled \"{}\"", job.title));
                for item in &leftovers {
                    state.drop_partial(&options, job_id, item);
                }
                self.finalize(&mut state, job_id);
            }
            JobAction::Retry => {
                let job = &mut state.jobs[index];
                // What waits for Mega's quota goes on at once, too. (That
                // alone does not unpause a job.)
                let mut lifted = false;
                for item in &mut job.items {
                    lifted |= lift_quota_wait(item);
                }
                let mut any = false;
                for item in job
                    .items
                    .iter_mut()
                    .filter(|i| matches!(i.status, ItemStatus::Failed | ItemStatus::Cancelled))
                {
                    self.ask_again(item);
                    any = true;
                }
                let rescan = job.request.is_some();
                if !any && !rescan {
                    return lifted;
                }
                job.status = match job.status {
                    _ if rescan => JobStatus::Resolving,
                    JobStatus::Running => JobStatus::Running,
                    _ => JobStatus::Queued,
                };
                job.finished_at = None;
                job.error = None;
                job.lookups = 0;
                self.log.info(format!("Retrying \"{}\"", job.title));
                if rescan && !state.resolving.contains_key(job_id) {
                    drop(state);
                    self.spawn_resolve(job_id.to_string());
                    return true;
                }
            }
            JobAction::Redownload => {
                let job = &mut state.jobs[index];
                let mut count = 0;
                for item in job.items.iter_mut().filter(|i| {
                    i.status == ItemStatus::Skipped
                        && matches!(
                            i.skip_reason,
                            Some(SkipReason::Duplicate | SkipReason::Exists | SkipReason::Gone)
                        )
                }) {
                    item.status = ItemStatus::Pending;
                    item.skip_reason = None;
                    item.force = true;
                    item.attempts = 0;
                    item.error = None;
                    item.not_before = None;
                    item.target = None;
                    count += 1;
                }
                if count == 0 {
                    return false;
                }
                // A paused job stays paused and a job still scanning keeps
                // scanning; only a finished one is queued again.
                let lookup = job.status.finished() && reopen(job);
                job.error = None;
                self.log.info(format!(
                    "Downloading {count} files of \"{}\" again",
                    job.title
                ));
                if lookup {
                    drop(state);
                    self.spawn_resolve(job_id.to_string());
                    return true;
                }
            }
            JobAction::Remove => {
                if let Some(c) = state.resolving.remove(job_id) {
                    c.cancel();
                }
                stop_active(&mut state, job_id, Stop::Remove);
                let job = state.jobs.remove(index);
                // Its running transfers will not be settled (the job is gone),
                // so release the names they claimed here.
                let mine = format!("{job_id}/");
                state.release(|owner| owner.starts_with(&mine));
                state.saved.remove(job_id);
                // (A job just cancelled may still have a transfer ending.)
                let finished = job.status.finished();
                for item in &job.items {
                    if item.status == ItemStatus::Active || (item.is_open() && !finished) {
                        state.drop_partial(&job.options, job_id, item);
                    }
                }
                state.clean_up(&job);
                if !finished {
                    let staging = Path::new(&job.options.download_dir)
                        .join(STAGING)
                        .join(&job.id);
                    let _ = std::fs::remove_dir_all(staging);
                }
            }
            JobAction::Top => {
                let job = state.jobs.remove(index);
                state.jobs.insert(0, job);
            }
            JobAction::Up if index > 0 => state.jobs.swap(index, index - 1),
            JobAction::Down if index + 1 < state.jobs.len() => state.jobs.swap(index, index + 1),
            _ => return false,
        }
        true
    }

    /// Does this with every job. "Retry" is meant for what failed: what was
    /// cancelled on purpose stays so.
    pub fn act_all(self: &Arc<Self>, action: JobAction) {
        let mut jobs = Vec::new();
        let mut files = Vec::new();
        for job in &self.state.lock().jobs {
            // (Trying again what failed starts nothing that was stopped.)
            let stopped = matches!(job.status, JobStatus::Cancelled | JobStatus::Paused);
            if action != JobAction::Retry || !stopped {
                jobs.push(job.id.clone());
                continue;
            }
            for item in job.items.iter().filter(|i| i.status == ItemStatus::Failed) {
                files.push((job.id.clone(), item.id.clone()));
            }
        }
        self.act_on(&jobs, action);
        for (job, item) in files {
            self.retry_item(&job, &item);
        }
    }

    pub fn clear_finished(&self) {
        {
            let mut state = self.state.lock();
            let jobs = std::mem::take(&mut state.jobs);
            let (over, left): (Vec<_>, _) = jobs.into_iter().partition(|j| j.status.finished());
            state.jobs = left;
            for job in &over {
                state.clean_up(job);
            }
        }
        self.changed();
        self.write_queue(false);
    }

    /// Retries one item (from the job details).
    pub fn retry_item(self: &Arc<Self>, job_id: &str, item_id: &str) {
        self.client.forget_media_down();
        let mut state = self.state.lock();
        let Some(job) = state.jobs.iter_mut().find(|j| j.id == job_id) else {
            return;
        };
        let Some(item) = job.items.iter_mut().find(|i| i.id == item_id) else {
            return;
        };
        if !lift_quota_wait(item) {
            if !matches!(
                item.status,
                ItemStatus::Failed | ItemStatus::Cancelled | ItemStatus::Skipped
            ) {
                return;
            }
            self.ask_again(item);
            item.skip_reason = None;
        }
        let lookup = job.status.finished() && reopen(job);
        state.dirty.insert(job_id.to_string());
        drop(state);
        if lookup {
            self.spawn_resolve(job_id.to_string());
        }
        self.changed();
    }

    /// Tries an item again by hand: the site is asked for it even when it
    /// said that it does not have the file any more.
    fn ask_again(&self, item: &mut Item) {
        for hash in item.hashes() {
            let _ = self.store.forget_gone(&on_site(&item.post, hash));
        }
        try_again(item);
    }
}

/// Which files of its posts a request is for, when it says so.
fn picks_of(request: &JobRequest) -> Picks {
    match request {
        JobRequest::Posts { posts, .. } => {
            let picked = posts.iter().filter_map(|p| {
                let key = post_key(&p.post.service, &p.post.creator_id, &p.post.id);
                Some((key, p.file_indexes.clone()?))
            });
            picked.collect()
        }
        JobRequest::Refs { picks, .. } => picks.clone(),
        _ => Picks::new(),
    }
}

/// What each creator has in a job with posts of several.
fn shares_of(job: &Job) -> Vec<CreatorShare> {
    let share = |creator: &CreatorInfo| {
        let mut share = CreatorShare {
            creator: creator.clone(),
            files: 0,
            bytes: 0,
        };
        for item in job.items.iter().filter(|i| i.status == ItemStatus::Done) {
            if item.post.service == creator.service && item.post.creator_id == creator.id {
                share.files += 1;
                share.bytes += item.bytes;
            }
        }
        share
    };
    job.others.iter().map(share).collect()
}

/// A file as one site has it: another may have what this one lost.
fn on_site(post: &PostRef, hash: &str) -> String {
    format!("{}:{hash}", split_service(&post.service).0.id())
}

/// Ends the long wait for Mega's quota when the user asks to go on: the
/// connection may be another one by now. A wait a site asked for stays.
fn lift_quota_wait(item: &mut Item) -> bool {
    let waits = item.status == ItemStatus::Pending && item.error.as_deref() == Some(MEGA_QUOTA);
    if waits {
        item.error = None;
        item.not_before = None;
    }
    waits
}

/// Whether a file of an outside link is still where it was saved, and as
/// large as it was and as the host says it is. (An archive that was unpacked
/// and deleted counts with its folder.)
fn still_holds(place: &crate::store::outside::Place, size: Option<u64>) -> bool {
    let path = Path::new(&place.path);
    size.is_none_or(|size| size == place.size)
        && match std::fs::symlink_metadata(path) {
            Ok(meta) => meta.is_file() && meta.len() == place.size,
            Err(_) => super::extract::is_unpacked(path),
        }
}

/// Whether a share, saved into `into`, has a folder of its own at `at`.
fn has_folder(files: &[crate::hosts::HostFile], into: &Path, at: &Path) -> bool {
    let at = fold(at);
    files.iter().filter(|f| !f.folder.is_empty()).any(|f| {
        let folder = into.join(crate::naming::sanitize::sanitize_path(&f.folder));
        Path::new(&fold(&folder)).starts_with(&at)
    })
}

/// Keeps a name of a shared folder for a file that is left out.
fn reserve(used: &mut HashSet<String>, relative: &str) {
    let mut names = (0..10_000).map(|n| super::transfer::numbered(Path::new(relative), n));
    if let Some(free) = names.find(|p| !used.contains(&fold(p))) {
        used.insert(fold(&free));
    }
}

/// Keeps what says most of why a link is not complete: what may pass by
/// itself, then what the host may give another time, then what stays, and last
/// that a file is gone: only when nothing else failed is the link.
fn keep_reason(kept: &mut Option<FetchError>, why: FetchError) {
    let weight = |e: &FetchError| match e {
        e if e.retryable() => 3,
        FetchError::Host(_) => 2,
        FetchError::Status(404 | 410) => 0,
        _ => 1,
    };
    if kept.as_ref().is_none_or(|k| weight(&why) > weight(k)) {
        *kept = Some(why);
    }
}

/// Whether the host was there and would not give the file.
fn says_no(why: &FetchError) -> bool {
    match why {
        FetchError::Unusable(w) => w == ONLY_BROWSER,
        FetchError::Host(w) => w == DRIVE_REFUSED,
        _ => false,
    }
}

/// Whether an answer with this status would be the same at once: a refusal
/// that neither says to wait nor that the server is in trouble.
fn stays(status: u16) -> bool {
    (400..500).contains(&status) && !is_transient_status(status)
}

/// Until when a link that ended like this is not asked about again (0: until
/// it is tried again by hand). None for what may pass by itself.
fn settled_until(why: &FetchError, now: i64) -> Option<i64> {
    use crate::hosts::{mega, HostError};
    let says = |e: HostError, words: &str| e.to_string() == words;
    match why {
        FetchError::Status(404 | 410) => Some(0),
        FetchError::Status(s) if stays(*s) => Some(now + DAY_MS),
        FetchError::Unusable(w) if w == NEEDS_PASSWORD || says(HostError::WrongKey, w) => Some(0),
        FetchError::Unusable(_) => Some(now + LOOK_AGAIN_MS),
        // (Google's limit on downloads of a file passes within a day.)
        FetchError::Host(w) if w == DRIVE_REFUSED => Some(now + DAY_MS),
        FetchError::Host(w)
            if w == DROPBOX_PAGE || w == mega::DENIED || says(HostError::Private, w) =>
        {
            Some(now + LOOK_AGAIN_MS)
        }
        _ => None,
    }
}

/// A file of an outside link as it is listed: with its folders, and numbered
/// when the host does not say its name yet.
fn shown_name(file: &crate::hosts::HostFile, index: usize) -> String {
    let name = if file.name.is_empty() {
        format!("file-{}", index + 1)
    } else {
        file.name.clone()
    };
    if file.folder.is_empty() {
        name
    } else {
        format!("{}/{name}", file.folder)
    }
}

/// Puts an item back in the line, an archive with the files it lacks.
fn try_again(item: &mut Item) {
    item.status = ItemStatus::Pending;
    item.attempts = 0;
    item.waits = 0;
    item.error = None;
    item.not_before = None;
    item.hopeless = false;
    if let ItemKind::Zip { entries, .. } = &mut item.kind {
        for e in entries.iter_mut() {
            e.failed = false;
        }
    }
}

/// Takes up a finished job for some of its files. A lookup that failed is
/// tried again with them (true), one that was cancelled is given up: only
/// these files were asked for.
fn reopen(job: &mut Job) -> bool {
    if job.status == JobStatus::Cancelled {
        job.request = None;
    }
    let lookup = job.request.is_some();
    job.status = if lookup {
        JobStatus::Resolving
    } else {
        JobStatus::Queued
    };
    job.finished_at = None;
    job.error = None;
    lookup
}

/// The posts a lookup could not read.
#[derive(Default)]
struct Unread {
    /// Why the first of them could not be.
    first: Option<ApiError>,
    in_a_row: u32,
}

impl Unread {
    /// An error when it makes no sense to go on: so many one after another are
    /// not the posts' fault.
    fn note(&mut self, e: ApiError) -> Result<(), ApiError> {
        self.in_a_row += 1;
        if matches!(e, ApiError::Cancelled) || self.in_a_row >= UNREAD_IN_A_ROW {
            return Err(e);
        }
        self.first.get_or_insert(e);
        Ok(())
    }
}

/// Whether the lookup of this job ended before its time. It is kept, so that
/// trying again goes on with it.
fn broke_off(job: &Job) -> bool {
    job.request.is_some() && job.error.is_some()
}

fn runnable(job: &Job) -> bool {
    matches!(
        job.status,
        JobStatus::Queued | JobStatus::Running | JobStatus::Resolving
    )
}

fn job_folder(job: &Job) -> PathBuf {
    let targets: Vec<PathBuf> = job
        .items
        .iter()
        .filter_map(|i| i.target.as_ref().map(PathBuf::from))
        .collect();
    common_folder(&targets).unwrap_or_else(|| {
        let paths: Vec<PathBuf> = job
            .items
            .iter()
            .map(|i| Path::new(&job.options.download_dir).join(&i.path))
            .collect();
        common_folder(&paths).unwrap_or_else(|| PathBuf::from(&job.options.download_dir))
    })
}

fn stop_active(state: &mut State, job_id: &str, how: Stop) {
    for a in state
        .active
        .values_mut()
        .filter(|a| a.work.job_id == job_id)
    {
        a.stop = Some(how);
        a.cancel.cancel();
    }
}

/// How an outside link that gave no files ends.
fn unresolved(error: crate::hosts::HostError) -> Result<Outcome, FetchError> {
    use crate::hosts::HostError;
    match error {
        HostError::Cancelled => Err(FetchError::Cancelled),
        HostError::NotFound => Err(FetchError::Status(404)),
        HostError::Unsupported => Ok(Outcome::Skipped(SkipReason::Empty)),
        e @ (HostError::WrongKey | HostError::Password) => Err(FetchError::Unusable(e.to_string())),
        e @ HostError::Private => Err(FetchError::Host(e.to_string())),
        // A link Mega has closed or taken down: not trouble that passes.
        HostError::Refused(m) if m == crate::hosts::mega::DENIED => Err(FetchError::Host(m)),
        HostError::Refused(m) => {
            let status = m.strip_prefix("HTTP ").and_then(|s| s.parse().ok());
            let status = status.filter(|s| stays(*s));
            Err(status.map_or(FetchError::Network(m), FetchError::Status))
        }
        HostError::Network(m) => Err(FetchError::Network(m)),
    }
}

/// Where a Mega file is decrypted to before it takes its real name.
fn mega_plain_path(target: &Path, link: &str) -> PathBuf {
    hosted_part_path(target, link).with_extension("decrypting.part")
}

/// Deletes what an unfinished item left on disk.
fn remove_partial(options: &JobOptions, job_id: &str, item: &Item) {
    if let Some(t) = &item.target {
        let _ = std::fs::remove_file(part_path(Path::new(t)));
    }
    match &item.kind {
        ItemKind::Zip { .. } => {
            let _ = std::fs::remove_dir_all(Engine::staging_dir(options, job_id, &item.id));
        }
        ItemKind::External { url, .. } => {
            let folder = Path::new(&options.download_dir).join(&item.path);
            remove_hosted_parts(&folder, &mark_of(url));
            // What it made for them goes, too, when nothing else is in it:
            // "Links", the host and the number of the link.
            for made in folder.ancestors().take(3) {
                if std::fs::remove_dir(made).is_err() {
                    break;
                }
            }
        }
        _ => {}
    }
}

/// Deletes the part files that have this mark, also in folders of the link.
fn remove_hosted_parts(folder: &Path, mark: &str) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            remove_hosted_parts(&entry.path(), mark);
            let _ = std::fs::remove_dir(entry.path());
        } else if name.contains(mark) && name.ends_with(".part") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

async fn sleep_cancel(d: Duration, cancel: &CancellationToken) -> Result<(), FetchError> {
    tokio::select! {
        _ = tokio::time::sleep(d) => Ok(()),
        _ = cancel.cancelled() => Err(FetchError::Cancelled),
    }
}

mod unpacking;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_previews_and_folders() {
        assert_eq!(preview_path("a/b/c.png"), "a/b/c_preview.png");
        assert_eq!(preview_path("c"), "c_preview.jpg");
        let paths = vec![
            PathBuf::from("/d/x/a/1.png"),
            PathBuf::from("/d/x/b/2.png"),
            PathBuf::from("/d/x/a/3.png"),
        ];
        assert_eq!(common_folder(&paths), Some(PathBuf::from("/d/x")));
        assert_eq!(common_folder(&[]), None);
    }

    #[test]
    fn names_are_told_apart_as_each_system_does() {
        let path = "Art/A.png";
        assert_eq!(fold_as(Names::Windows, path), "art\\a.png");
        assert_eq!(fold_as(Names::AnyCase, path), "art/a.png");
        assert_eq!(fold_as(Names::Exact, path), path);
    }

    use crate::core::{Core, CoreOptions};
    use crate::pawchive::types::FileCategory;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn core_at(dir: &Path, origin: &str) -> Arc<Core> {
        let core = Core::new(CoreOptions {
            data_dir: dir.join("data"),
            log_file: None,
            origin_override: Some(origin.into()),
            in_memory: true,
            fast_timing: true,
        })
        .unwrap();
        {
            let mut s = core.settings.write();
            s.download_dir = dir.join("out").to_string_lossy().into_owned();
            s.max_retries = 1;
            s.save_content = ContentFormat::None;
            s.auto_retry_minutes = 0;
        }
        core
    }

    /// An engine whose scheduler does not run: a test takes each step.
    struct Rig {
        server: MockServer,
        core: Arc<Core>,
        dir: tempfile::TempDir,
    }

    async fn rig() -> Rig {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), &server.uri());
        Rig { server, core, dir }
    }

    fn options_of(core: &Core) -> JobOptions {
        JobOptions::from_settings(&core.settings.read(), &JobOverrides::default())
    }

    fn item(id: &str, kind: ItemKind) -> Item {
        Item {
            id: id.into(),
            post: PostRef {
                service: "patreon".into(),
                creator_id: "7".into(),
                post_id: "1".into(),
            },
            label: id.into(),
            path: format!("A/{id}"),
            target: None,
            status: ItemStatus::Pending,
            attempts: 0,
            bytes: 0,
            total_bytes: 0,
            error: None,
            skip_reason: None,
            not_before: None,
            fallback: false,
            waits: 0,
            failed_at: None,
            auto_retries: 0,
            hopeless: false,
            passwords: Vec::new(),
            force: false,
            date: None,
            sizes: None,
            shared: Shared::default(),
            unpack: Vec::new(),
            to_unpack: None,
            kind,
        }
    }

    fn source(url: &str, name: &str) -> FileSource {
        FileSource {
            url: Some(url.into()),
            relay: false,
            path: format!("/aa/bb/{name}"),
            name: name.into(),
            thumbnail: None,
        }
    }

    fn file(id: &str, hash: Option<&str>) -> Item {
        item(
            id,
            ItemKind::File {
                source: source(&format!("https://n1.pawchive.pw/data/{id}"), id),
                hash: hash.map(str::to_string),
                category: FileCategory::Image,
            },
        )
    }

    /// The same item in a folder of its post's own.
    fn own(mut item: Item) -> Item {
        item.path = format!("A [1]/{}", item.id);
        item
    }

    fn entry(name: &str, url: Option<&str>) -> ZipEntry {
        ZipEntry {
            name: name.into(),
            source: url.map(|u| source(u, name)),
            text: url.is_none().then(|| "words".to_string()),
            hash: None,
            category: FileCategory::Image,
            fetched: url.is_none(),
            failed: false,
            preview: false,
        }
    }

    fn zip(id: &str, entries: Vec<ZipEntry>) -> Item {
        item(id, ItemKind::Zip { entries, parts: 0 })
    }

    /// Puts a job with these items in the queue without starting it.
    fn queue(core: &Core, id: &str, items: Vec<Item>) {
        let job = Job {
            id: id.into(),
            created_at: 1,
            started_at: None,
            finished_at: None,
            title: id.into(),
            subtitle: String::new(),
            creator: None,
            status: JobStatus::Queued,
            options: options_of(core),
            request: None,
            scan: None,
            post_count: 1,
            items,
            error: None,
            refs: vec![],
            signature: None,
            whole: None,
            others: vec![],
            asked: Default::default(),
            picks: Default::default(),
            lookups: 0,
            gone: false,
            noted: Default::default(),
        };
        core.engine.state.lock().jobs.push(job);
    }

    fn item_of(core: &Core, job: &str, item: &str) -> Item {
        core.engine
            .job(job)
            .unwrap()
            .items
            .into_iter()
            .find(|i| i.id == item)
            .unwrap()
    }

    fn told(outcome: Outcome) -> String {
        match outcome {
            Outcome::Done { bytes, .. } => format!("done {bytes}"),
            Outcome::Skipped(reason) => format!("skipped {reason:?}"),
            Outcome::Failed(error) => format!("failed {error:?}"),
        }
    }

    async fn run_with(core: &Arc<Core>, job: &str, id: &str, cancel: &CancellationToken) -> String {
        let item = item_of(core, job, id);
        let options = core.engine.job(job).unwrap().options;
        told(
            core.engine
                .run_item(job, &item, &options, cancel, &Progress::new())
                .await,
        )
    }

    async fn run(core: &Arc<Core>, job: &str, id: &str) -> String {
        run_with(core, job, id, &CancellationToken::new()).await
    }

    impl Rig {
        fn out(&self) -> PathBuf {
            self.dir.path().join("out")
        }

        async fn on(&self, at: &str, response: ResponseTemplate) {
            Mock::given(method("GET"))
                .and(path(at))
                .respond_with(response)
                .mount(&self.server)
                .await;
        }

        async fn serve(&self, at: &str, body: &[u8]) {
            self.on(at, ResponseTemplate::new(200).set_body_bytes(body.to_vec()))
                .await;
        }
    }

    fn put(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn sha(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(bytes))
    }

    /// Waits until a job is no longer looking up its posts.
    async fn resolved(core: &Core, id: &str) -> Job {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                if !core.engine.state.lock().resolving.contains_key(id) {
                    return core.engine.job(id).unwrap();
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the lookup ends")
    }

    fn relay_item(name: &str, url: Option<&str>) -> Item {
        let mut f = file(name, None);
        let ItemKind::File { source, .. } = &mut f.kind else {
            unreachable!()
        };
        source.relay = true;
        source.url = url.map(str::to_owned);
        f
    }

    // A very large preview-only queue must not displace all direct files.
    #[tokio::test]
    async fn fair_queue_keeps_a_slot_for_direct_files() {
        let rig = rig().await;
        let core = &rig.core;
        core.settings.write().concurrency = 2;
        core.settings.write().skip_downloaded = false;
        let items = (0..30_000)
            .map(|i| relay_item(&format!("{i}.png"), None))
            .collect();
        queue(core, "previews", items);
        queue(
            core,
            "direct",
            vec![file("one.png", None), file("two.png", None)],
        );
        let engine = &core.engine;
        engine.pump();
        assert_eq!(active(core), ["direct/one.png", "previews/0.png"]);
        engine.settle("previews", "0.png", Outcome::Skipped(SkipReason::NoRelay));
        engine.pump();
        assert_eq!(active(core), ["direct/one.png", "previews/1.png"]);
        engine.settle("direct", "one.png", Outcome::Skipped(SkipReason::Duplicate));
        engine.pump();
        assert_eq!(active(core), ["direct/two.png", "previews/1.png"]);
        engine.settle("direct", "two.png", Outcome::Skipped(SkipReason::Duplicate));
        engine.pump();
        assert_eq!(active(core), ["previews/1.png", "previews/2.png"]);
    }

    #[tokio::test]
    async fn fair_queue_alternates_at_concurrency_one() {
        let rig = rig().await;
        let core = &rig.core;
        core.settings.write().concurrency = 1;
        let engine = &core.engine;
        queue(
            core,
            "all",
            vec![
                relay_item("missing", None),
                relay_item("expired", Some("https://t1.pawchive.pw/f/2/a?e=1")),
                file("first", None),
                file("second", None),
                relay_item("live", Some("https://t1.pawchive.pw/f/2/a?e=9999999999")),
            ],
        );
        for expected in ["live", "first", "missing", "second", "expired"] {
            engine.pump();
            assert_eq!(active(core), [format!("all/{expected}")]);
            engine.settle("all", expected, Outcome::Skipped(SkipReason::Duplicate));
        }
    }

    #[tokio::test]
    async fn fair_queue_limits_lookup_work_while_direct_files_are_ready() {
        let rig = rig().await;
        let core = &rig.core;
        core.settings.write().concurrency = 4;
        queue(
            core,
            "both",
            vec![
                relay_item("missing", None),
                relay_item("missing2", None),
                file("direct1", None),
                file("direct2", None),
                file("direct3", None),
                file("direct4", None),
            ],
        );
        core.engine.pump();
        assert_eq!(
            active(core),
            [
                "both/direct1",
                "both/direct2",
                "both/direct3",
                "both/missing"
            ]
        );
    }

    #[tokio::test]
    async fn fair_queue_uses_idle_slots_and_rechecks_regular_work() {
        let rig = slow_rig().await;
        let core = &rig.core;
        core.settings.write().concurrency = 2;
        core.settings.write().skip_downloaded = false;
        let engine = &core.engine;
        queue(core, "paused", vec![file("stay", None)]);
        engine.state.lock().jobs[0].status = JobStatus::Paused;
        let mut delayed = file("later", None);
        delayed.not_before = Some(now_ms() + 60_000);
        let mut blocked = relay_item("blocked", Some("https://t1.pawchive.pw/f/2/a?e=9999999999"));
        blocked.post.service = "patreon@kemono".into();
        let host = split_service(&blocked.post.service).0.host();
        engine
            .client
            .limiter
            .note(&format!("https://{host}/"), 429, Some("60"));
        queue(
            core,
            "rest",
            vec![
                delayed,
                blocked,
                relay_item("a", None),
                relay_item("b", None),
                relay_item("c", None),
            ],
        );
        engine.pump();
        assert_eq!(active(core), ["rest/a", "rest/b"]);
        engine.state.lock().jobs[1].items[0].not_before = None;
        engine.settle("rest", "a", Outcome::Skipped(SkipReason::Duplicate));
        engine.pump();
        assert_eq!(active(core), ["rest/b", "rest/later"]);
        assert_eq!(engine.state.lock().jobs[0].status, JobStatus::Paused);
    }

    #[tokio::test]
    async fn live_links_get_the_remaining_slots_including_archives() {
        let rig = rig().await;
        rig.core.settings.write().concurrency = 3;
        // (They are all of one post, which would be done by one at a time.)
        rig.core.settings.write().skip_downloaded = false;
        let mut soon_gone = file("c.png", None);
        let mut packed = entry("d.png", Some("https://n1.pawchive.pw/data/d"));
        for source in [
            match &mut soon_gone.kind {
                ItemKind::File { source, .. } => source,
                other => panic!("{other:?}"),
            },
            packed.source.as_mut().unwrap(),
        ] {
            source.relay = true;
            source.url = Some("https://t1.pawchive.pw/f/1/a?e=9999999999".into());
        }
        let mut done = packed.clone();
        done.fetched = true;
        let mut lost = packed.clone();
        lost.failed = true;
        let had = zip("had.zip", vec![done, lost, entry("t.txt", None)]);
        let archive = zip("d.zip", vec![packed]);
        assert!(archive.is_temporary() && !had.is_temporary());
        assert!(!file("a.png", None).is_temporary());
        queue(&rig.core, "first", vec![file("a.png", None), had]);
        queue(&rig.core, "second", vec![file("b.png", None), soon_gone]);
        queue(&rig.core, "third", vec![archive]);
        rig.core.engine.pump();
        let started: Vec<String> = {
            let state = rig.core.engine.state.lock();
            let mut started: Vec<String> = state.active.keys().cloned().collect();
            started.sort();
            started
        };
        assert_eq!(started, ["first/a.png", "second/c.png", "third/d.zip"]);
    }

    #[test]
    fn a_file_that_cannot_be_dated_is_kept_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        core.log.set_level(crate::logs::Level::Debug);
        let at = dir.path().join("a.png");
        put(&at, b"x");
        let date = || {
            let changed = std::fs::metadata(&at).unwrap().modified().unwrap();
            changed.duration_since(std::time::UNIX_EPOCH).unwrap()
        };
        let mut item = file("a.png", None);
        let before = date();
        core.engine.date(&at, &item);
        assert_eq!(date(), before);
        item.date = Some(5_000);
        core.engine.date(&at, &item);
        assert_eq!(date(), Duration::from_secs(5));
        // Gone, or not to be changed.
        core.engine.date(&dir.path().join("gone.png"), &item);
        let mut locked = std::fs::metadata(&at).unwrap().permissions();
        locked.set_readonly(true);
        std::fs::set_permissions(&at, locked.clone()).unwrap();
        item.date = Some(9_000);
        core.engine.date(&at, &item);
        assert_eq!(date(), Duration::from_secs(5));
        let notes = core.log.entries();
        let notes = notes
            .iter()
            .filter(|e| e.message.starts_with("No date for"));
        assert_eq!(notes.count(), 1);
        #[allow(clippy::permissions_set_readonly_false)]
        locked.set_readonly(false);
        std::fs::set_permissions(&at, locked).unwrap();
    }

    #[tokio::test]
    async fn older_versions_are_added_to_a_job_once() {
        let rig = rig().await;
        let mut version = creator_posts(&["1"])[0].clone();
        version["revision_id"] = json!(4);
        rig.on(
            "/api/v1/patreon/user/7/post/1/revisions",
            ResponseTemplate::new(200).set_body_json(json!([version])),
        )
        .await;
        let older = |id: &str| {
            let kind = ItemKind::Older {
                title: "T".into(),
                url: "u".into(),
                now: vec![],
            };
            let mut item = item(id, kind);
            item.path = format!("A [1]/{id}/versions.txt");
            item
        };
        let engine = &rig.core.engine;
        let cancel = CancellationToken::new();
        let options = JobOptions {
            save_content: crate::settings::ContentFormat::Txt,
            ..options_of(&rig.core)
        };
        queue(&rig.core, "j", vec![older("x"), file("z.png", None)]);
        let item = item_of(&rig.core, "j", "x");
        for _ in 0..2 {
            let outcome = engine.run_older("j", &item, &options, &cancel).await;
            assert!(matches!(outcome, Ok(Outcome::Done { .. })));
            let ids: Vec<String> = engine
                .job("j")
                .unwrap()
                .items
                .into_iter()
                .map(|i| i.id)
                .collect();
            assert_eq!(ids, ["x", "1:older:4:1", "1:older:4:content.txt", "z.png"]);
        }
        // A job called off meanwhile gets nothing more to do, and one that
        // is gone does no harm.
        queue(&rig.core, "off", vec![older("y")]);
        engine.with_job("off", |j| j.status = JobStatus::Cancelled);
        let item = item_of(&rig.core, "off", "y");
        for job in ["off", "nobody"] {
            engine
                .run_older(job, &item, &options, &cancel)
                .await
                .unwrap();
        }
        assert_eq!(engine.job("off").unwrap().items.len(), 1);
        // Closed before the job was saved with them: those that were over are.
        queue(&rig.core, "again", vec![older("x")]);
        let mut over = file("1:older:4:1", None);
        over.status = ItemStatus::Failed;
        engine.with_job("again", |j| j.noted.insert(over.id.clone(), over));
        let item = item_of(&rig.core, "again", "x");
        let brought = engine.run_older("again", &item, &options, &cancel).await;
        assert_eq!(
            item_of(&rig.core, "again", "1:older:4:1").status,
            ItemStatus::Failed
        );
        // The list is no sign that they came: it is not noted by itself.
        engine.settle("again", "x", brought.unwrap());
        assert!(engine.state.lock().dirty.contains("again"));
        assert_eq!(engine.state.lock().noted, 0);
        // Only the item for older versions plans them.
        let (text, items) = super::super::plan::plan_older(
            &file("a.png", None),
            &[],
            None,
            &options,
            &HashSet::new(),
            0,
        );
        assert!(text.is_empty() && items.is_empty());
    }

    #[test]
    fn names_the_reason_of_each_api_error() {
        let network = |message: &str| FetchError::Network(message.into());
        assert_eq!(api_to_fetch(ApiError::Cancelled), FetchError::Cancelled);
        assert_eq!(
            api_to_fetch(ApiError::Status {
                status: 503,
                url: "u".into()
            }),
            FetchError::Status(503)
        );
        assert_eq!(
            api_to_fetch(ApiError::Network {
                message: "reset".into(),
                url: "u".into()
            }),
            network("reset")
        );
        assert_eq!(
            api_to_fetch(ApiError::Format { url: "u".into() }),
            network("unexpected answer")
        );
        assert_eq!(FetchError::from(Cancelled), FetchError::Cancelled);
        assert_eq!(
            mega_plain_path(Path::new("/a/b.zip"), "x"),
            PathBuf::from(format!("/a/b.zip{}.decrypting.part", mark_of("x")))
        );
    }

    #[tokio::test]
    async fn a_crashed_task_says_what_happened() {
        let crashed = tokio::spawn(async { panic!("boom") }).await.unwrap_err();
        assert!(panic_message(&crashed).starts_with("internal error"));
        let task = tokio::spawn(std::future::pending::<()>());
        task.abort();
        assert_eq!(panic_message(&task.await.unwrap_err()), "stopped");
    }

    #[test]
    fn without_a_runtime_downloads_fail_instead_of_hanging() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        queue(&core, "j", vec![file("a.png", None)]);
        core.engine.pump();
        let item = item_of(&core, "j", "a.png");
        assert_eq!(item.status, ItemStatus::Failed);
        assert_eq!(item.error.as_deref(), Some("could not start"));
        assert_eq!(core.engine.job("j").unwrap().status, JobStatus::Failed);
        // Nor does a lookup stay open for good.
        let id = core.engine.create(JobRequest::Creator {
            service: "patreon".into(),
            creator_id: "7".into(),
            query: None,
            tag: None,
            post_ids: None,
            since: None,
            until: None,
            options: JobOverrides::default(),
        });
        assert!(core.engine.state.lock().resolving.is_empty());
        assert_eq!(core.engine.job(&id).unwrap().status, JobStatus::Resolving);
        let messages: Vec<String> = core.log.entries().into_iter().map(|e| e.message).collect();
        assert!(
            messages.iter().any(|m| m.contains("no runtime")),
            "{messages:?}"
        );
    }

    #[test]
    fn actions_change_only_the_jobs_they_apply_to() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let engine = &core.engine;
        let done = |id: &str| {
            let mut i = file(id, None);
            i.status = ItemStatus::Done;
            i
        };
        queue(&core, "a", vec![done("1.png")]);
        queue(&core, "b", vec![file("2.png", None)]);
        queue(&core, "c", vec![done("3.png")]);
        engine.state.lock().jobs[0].status = JobStatus::Done;
        let order = |engine: &Engine| {
            engine
                .state
                .lock()
                .jobs
                .iter()
                .map(|j| (j.id.clone(), j.status))
                .collect::<Vec<_>>()
        };
        let before = order(engine);
        let version = engine.version();
        // Nothing these apply to: nothing changes.
        engine.act("nobody", JobAction::Remove);
        engine.act("a", JobAction::Pause);
        engine.act("b", JobAction::Resume);
        engine.act("a", JobAction::Cancel);
        engine.act("b", JobAction::Retry);
        engine.act("b", JobAction::Redownload);
        engine.retry_item("nobody", "1.png");
        engine.retry_item("a", "nothing");
        engine.retry_item("a", "1.png");
        assert_eq!(order(engine), before);
        assert_eq!(engine.version(), version);

        let ids = |engine: &Engine| {
            order(engine)
                .into_iter()
                .map(|(id, _)| id)
                .collect::<String>()
        };
        engine.act("a", JobAction::Up);
        engine.act("c", JobAction::Down);
        assert_eq!(ids(engine), "abc");
        engine.act("c", JobAction::Up);
        assert_eq!(ids(engine), "acb");
        engine.act("a", JobAction::Down);
        assert_eq!(ids(engine), "cab");
        engine.act("b", JobAction::Top);
        assert_eq!(ids(engine), "bca");

        engine.act_all(JobAction::Pause);
        let status = |id: &str| engine.job(id).unwrap().status;
        assert_eq!(
            (status("a"), status("b"), status("c")),
            (JobStatus::Done, JobStatus::Paused, JobStatus::Paused)
        );
        engine.clear_finished();
        assert_eq!(ids(engine), "bc");
    }

    /// The whole list is written after each change, so a change of many jobs
    /// must be one.
    #[tokio::test]
    async fn many_jobs_are_added_and_changed_in_one_go() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let requests: Vec<JobRequest> = (0..1500)
            .map(|n| JobRequest::Creator {
                service: "patreon".into(),
                creator_id: (n % 1499).to_string(),
                query: None,
                tag: None,
                post_ids: None,
                since: None,
                until: None,
                options: JobOverrides::default(),
            })
            .collect();
        let started = Instant::now();
        let made = core.engine.create_all(requests);
        assert_eq!(made.iter().filter(|m| m.1).count(), 1);
        assert_eq!(made[0].0, made[1499].0);
        let ids: Vec<String> = made.into_iter().take(1499).map(|m| m.0).collect();
        core.engine.act_on(&ids, JobAction::Cancel);
        core.engine.act_on(&ids, JobAction::Remove);
        assert!(core.engine.state.lock().jobs.is_empty());
        assert!(core.store.load_jobs().is_empty());
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[tokio::test]
    async fn the_same_request_sent_while_one_is_planned_is_queued_once() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let request = || JobRequest::Creator {
            service: "patreon".into(),
            creator_id: "7".into(),
            query: None,
            tag: None,
            post_ids: None,
            since: None,
            until: None,
            options: JobOverrides::default(),
        };
        let first = Arc::new(Mutex::new(None));
        let (sent, engine) = (Arc::clone(&first), Arc::clone(&core.engine));
        let out = core.settings.read().download_dir.clone();
        let entered = std::sync::atomic::AtomicBool::new(false);
        let step = crate::seam::testing::at("job-planned", out, move |_| {
            // (The one sent from here comes by, too.)
            if !entered.swap(true, Ordering::SeqCst) {
                *sent.lock() = Some(engine.create_checked(request()));
            }
        });
        let (id, duplicate) = core.engine.create_checked(request());
        drop(step);
        assert!(duplicate);
        assert_eq!(*first.lock(), Some((id, false)));
        assert_eq!(core.engine.state.lock().jobs.len(), 1);
    }

    #[test]
    fn retrying_puts_failed_files_back_in_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let failed = || {
            let mut e = entry("x.png", Some("https://n1.pawchive.pw/x"));
            e.failed = true;
            let mut i = zip("z.zip", vec![e]);
            i.status = ItemStatus::Failed;
            i.attempts = 3;
            i.error = Some("HTTP 503".into());
            i.failed_at = Some(0);
            i
        };
        let clean = |id: &str| {
            let item = item_of(&core, id, "z.zip");
            let ItemKind::Zip { entries, .. } = &item.kind else {
                panic!();
            };
            assert!(!entries[0].failed);
            assert_eq!(
                (item.status, item.attempts, item.error),
                (ItemStatus::Pending, 0, None)
            );
        };
        for id in ["whole", "one", "later", "paused"] {
            queue(&core, id, vec![failed()]);
            let mut state = core.engine.state.lock();
            let job = state.jobs.last_mut().unwrap();
            job.status = JobStatus::Failed;
            job.finished_at = Some(1);
        }
        core.engine.state.lock().jobs[3].status = JobStatus::Paused;

        core.engine.act("whole", JobAction::Retry);
        clean("whole");
        assert_eq!(core.engine.job("whole").unwrap().status, JobStatus::Queued);
        assert_eq!(core.engine.job("whole").unwrap().finished_at, None);

        core.engine.retry_item("one", "z.zip");
        let one = core.engine.job("one").unwrap();
        assert_eq!((one.status, one.finished_at), (JobStatus::Queued, None));
        assert_eq!(item_of(&core, "one", "z.zip").status, ItemStatus::Pending);

        // By itself: the two still failed, but not the paused job.
        assert_eq!(core.engine.auto_retry(0, 2), 1);
        clean("later");
        assert_eq!(item_of(&core, "later", "z.zip").auto_retries, 1);
        assert_eq!(core.engine.job("later").unwrap().status, JobStatus::Queued);
        assert_eq!(item_of(&core, "paused", "z.zip").status, ItemStatus::Failed);
        assert_eq!(core.engine.auto_retry(0, 2), 0);
    }

    #[test]
    fn downloading_again_takes_only_what_was_already_there() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let skipped = |id: &str, reason| {
            let mut i = file(id, None);
            i.status = ItemStatus::Skipped;
            i.skip_reason = Some(reason);
            i
        };
        for id in ["paused", "done"] {
            queue(
                &core,
                id,
                vec![
                    skipped("a.png", SkipReason::Exists),
                    skipped("b.png", SkipReason::Empty),
                ],
            );
        }
        core.engine.state.lock().jobs[0].status = JobStatus::Paused;
        core.engine.state.lock().jobs[1].status = JobStatus::Done;
        core.engine.act("paused", JobAction::Redownload);
        core.engine.act("done", JobAction::Redownload);
        for (id, status) in [("paused", JobStatus::Paused), ("done", JobStatus::Queued)] {
            assert_eq!(core.engine.job(id).unwrap().status, status);
            let again = item_of(&core, id, "a.png");
            assert_eq!(
                (again.status, again.force, again.skip_reason),
                (ItemStatus::Pending, true, None)
            );
            assert_eq!(item_of(&core, id, "b.png").status, ItemStatus::Skipped);
        }
    }

    #[test]
    fn cancelling_and_removing_clear_what_was_half_done_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let out = dir.path().join("out");
        for id in ["cancelled", "removed", "finished"] {
            let target = out.join(id).join("a.png");
            let mut half = file("a.png", None);
            half.target = Some(target.to_string_lossy().into_owned());
            let archive = zip("z.zip", vec![]);
            queue(&core, id, vec![half, archive]);
            put(&part_path(&target), b"half");
            put(&target.with_file_name("mine.png"), b"mine");
            let options = core.engine.job(id).unwrap().options;
            put(
                &Engine::staging_dir(&options, id, "z.zip").join("0.bin"),
                b"x",
            );
        }
        core.engine.state.lock().jobs[2].status = JobStatus::Done;
        let lookup = CancellationToken::new();
        core.engine
            .state
            .lock()
            .resolving
            .insert("removed".into(), lookup.clone());
        // Names its transfers had claimed are free again, those of others not.
        for owner in ["removed/1", "removed-too/1"] {
            let mut state = core.engine.state.lock();
            state.reserved.insert(owner.into(), owner.into());
        }
        core.engine.act("cancelled", JobAction::Cancel);
        core.engine.act("removed", JobAction::Remove);
        core.engine.act("finished", JobAction::Remove);
        let claimed: Vec<String> = core.engine.state.lock().reserved.keys().cloned().collect();
        assert_eq!(claimed, ["removed-too/1"]);
        assert!(lookup.is_cancelled());
        let cancelled = core.engine.job("cancelled").unwrap();
        assert_eq!(cancelled.status, JobStatus::Cancelled);
        assert!(cancelled
            .items
            .iter()
            .all(|i| i.status == ItemStatus::Cancelled));
        assert!(core.engine.job("removed").is_none());
        for id in ["cancelled", "removed"] {
            assert!(!out.join(id).join("a.png.part").exists(), "{id}");
            assert!(!out.join(STAGING).join(id).exists(), "{id}");
            assert!(out.join(id).join("mine.png").exists(), "{id}");
        }
        assert!(out.join("finished/a.png.part").exists());
    }

    #[test]
    fn files_wait_for_the_network_until_something_arrives() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let engine = &core.engine;
        assert!(!engine.waits_for_network());
        let mut done = file("done.png", None);
        done.status = ItemStatus::Done;
        queue(
            &core,
            "job",
            vec![done, file("a.png", None), file("b.png", None)],
        );
        let run = |id: &str, bytes: u64| {
            engine.with_item("job", id, |i| i.status = ItemStatus::Active);
            let progress = Progress::new();
            progress.base.store(bytes, Ordering::Relaxed);
            engine.state.lock().active.insert(
                key("job", id),
                Active {
                    cancel: CancellationToken::new(),
                    stop: None,
                    progress,
                    label: id.into(),
                    work: at_nothing("job"),
                },
            );
        };
        run("a.png", 0);
        assert!(!engine.waits_for_network());
        engine.settle("job", "a.png", Outcome::Failed(FetchError::Offline));
        assert!(engine.waits_for_network());
        assert!(core.queue_status().offline);
        // Tried again, it still waits: nothing came yet.
        run("a.png", 0);
        assert!(engine.waits_for_network());
        run("a.png", 10);
        assert!(!engine.waits_for_network());
        // One host may be out of reach while others are not.
        engine.settle("job", "a.png", Outcome::Failed(FetchError::Offline));
        run("b.png", 0);
        assert!(!engine.waits_for_network());
        engine.settle("job", "b.png", Outcome::Failed(FetchError::Offline));
        assert!(engine.waits_for_network());
        engine.act("job", JobAction::Pause);
        assert!(!engine.waits_for_network());
    }

    #[test]
    fn each_way_a_transfer_ends_leaves_the_item_in_the_right_state() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let engine = &core.engine;
        let out = dir.path().join("out");
        // Settles a fresh item, running under `stop`, that had a part file.
        let settle = |id: &str, stop: Option<Stop>, outcome: Outcome| {
            let target = out.join(id).join("a.png");
            let mut i = file("a.png", None);
            i.status = ItemStatus::Active;
            i.target = Some(target.to_string_lossy().into_owned());
            queue(&core, id, vec![i]);
            if id.starts_with("cancelled") {
                engine.state.lock().jobs.last_mut().unwrap().status = JobStatus::Cancelled;
            }
            put(&part_path(&target), b"half");
            engine.state.lock().active.insert(
                key(id, "a.png"),
                Active {
                    cancel: CancellationToken::new(),
                    stop,
                    progress: Progress::new(),
                    label: "a.png".into(),
                    work: at_nothing(id),
                },
            );
            engine.settle(id, "a.png", outcome);
            (item_of(&core, id, "a.png"), part_path(&target).exists())
        };
        let cancelled = || Outcome::Failed(FetchError::Cancelled);
        let (i, part) = settle("closing", None, cancelled());
        assert_eq!((i.status, part), (ItemStatus::Pending, true));
        let (i, part) = settle("paused", Some(Stop::Pause), cancelled());
        assert_eq!((i.status, part), (ItemStatus::Pending, true));
        let (i, part) = settle("cancelled", Some(Stop::Cancel), cancelled());
        assert_eq!((i.status, part), (ItemStatus::Cancelled, false));
        // Tried again before the transfer came to its end: still wanted.
        let (i, part) = settle("again", Some(Stop::Cancel), cancelled());
        assert_eq!((i.status, part), (ItemStatus::Pending, true));
        // An error on the way to a stop is no failure of the file.
        let broke = || Outcome::Failed(FetchError::Status(404));
        let (i, _) = settle("cancelled as it broke", Some(Stop::Cancel), broke());
        assert_eq!((i.status, i.error), (ItemStatus::Cancelled, None));
        let (i, _) = settle("paused as it broke", Some(Stop::Pause), broke());
        assert_eq!((i.status, i.error), (ItemStatus::Pending, None));
        let (_, part) = settle("removed", Some(Stop::Remove), cancelled());
        assert!(!part);

        let limited = Outcome::Failed(FetchError::RateLimited(Duration::from_secs(60)));
        let (i, part) = settle("limited", None, limited);
        assert_eq!((i.status, i.attempts, part), (ItemStatus::Pending, 0, true));
        assert!(i.not_before.unwrap() > now_ms() + 50_000);

        let (i, _) = settle("offline", None, Outcome::Failed(FetchError::Offline));
        assert_eq!(
            (i.status, i.attempts, i.waits, i.error.as_deref()),
            (ItemStatus::Pending, 0, 1, Some("no connection"))
        );
        // Waiting once more is not said again; after the last wait the
        // attempts are used up.
        engine.settle("offline", "a.png", Outcome::Failed(FetchError::Offline));
        assert_eq!(item_of(&core, "offline", "a.png").waits, 2);
        engine.with_item("offline", "a.png", |i| i.waits = OFFLINE_WAITS);
        engine.settle("offline", "a.png", Outcome::Failed(FetchError::Offline));
        assert_eq!(item_of(&core, "offline", "a.png").attempts, 1);
        let warnings = core
            .log
            .entries()
            .iter()
            .filter(|e| e.message.starts_with("No connection"))
            .count();
        assert_eq!(warnings, 1);

        // Gone while the job or item was: nothing happens.
        let version = engine.version();
        engine.settle("nobody", "a.png", cancelled());
        engine.settle("offline", "nothing", cancelled());
        engine.with_item("nobody", "a.png", |_| panic!("no such item"));
        assert_eq!(engine.version(), version);
    }

    #[test]
    fn shows_running_transfers_with_their_live_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let mut running = file("a.png", None);
        running.status = ItemStatus::Active;
        running.bytes = 1;
        running.total_bytes = 2;
        queue(&core, "j", vec![running, file("b.png", None)]);
        let progress = Progress::new();
        progress.bytes.store(25, Ordering::Relaxed);
        progress.total.store(100, Ordering::Relaxed);
        progress.building.store(true, Ordering::Relaxed);
        core.engine.state.lock().active.insert(
            key("j", "a.png"),
            Active {
                cancel: CancellationToken::new(),
                stop: None,
                progress: Arc::clone(&progress),
                label: "a.png".into(),
                work: at_nothing("j"),
            },
        );
        let job = core.engine.summaries().remove(0);
        assert_eq!((job.stats.bytes, job.stats.total_bytes), (25, 100));
        assert_eq!(job.stats.partial, 0.25);
        assert_eq!(job.current, ["a.png"]);
        let items = core.engine.items("j");
        assert_eq!((items[0].bytes, items[0].total_bytes), (25, 100));
        assert!(items[0].building && !items[1].building);
        assert!(core.engine.items("nobody").is_empty());
        assert_eq!(core.engine.active_count(), 1);
        // The queue is saved with the live numbers.
        core.engine.save();
        let saved = core.store.load_jobs();
        assert_eq!(saved[0].items[0].bytes, 25);
        core.engine.shutdown();
        assert!(core.engine.state.lock().active[&key("j", "a.png")]
            .cancel
            .is_cancelled());
    }

    #[tokio::test]
    async fn a_restored_queue_picks_up_where_it_stopped() {
        let rig = rig().await;
        rig.on("/api/v1/patreon/user/7/profile", ResponseTemplate::new(404))
            .await;
        let mut running = file("a.png", None);
        running.status = ItemStatus::Active;
        queue(&rig.core, "files", vec![running]);
        queue(&rig.core, "lookup", vec![]);
        {
            let mut state = rig.core.engine.state.lock();
            state.jobs[1].status = JobStatus::Resolving;
            state.jobs[1].request = Some(JobRequest::Creator {
                service: "patreon".into(),
                creator_id: "7".into(),
                query: None,
                tag: None,
                post_ids: None,
                since: None,
                until: None,
                options: JobOverrides::default(),
            });
        }
        rig.core.engine.save();
        rig.core.engine.state.lock().jobs.clear();
        rig.core.engine.restore();
        assert_eq!(
            item_of(&rig.core, "files", "a.png").status,
            ItemStatus::Pending
        );
        // The lookup ran again: this creator is gone.
        let job = resolved(&rig.core, "lookup").await;
        assert_eq!(job.status, JobStatus::Failed);
        assert!(job.error.unwrap().contains("404"));
    }

    fn creator_posts(ids: &[&str]) -> serde_json::Value {
        ids.iter()
            .map(|id| {
                json!({
                    "id": id, "user": "7", "service": "patreon", "title": format!("Post {id}"),
                    "published": format!("2026-05-0{id}T10:00:00"), "content": "<p>Body</p>",
                    "file": {"name": format!("{id}.png"), "path": format!("/aa/bb/{id}.png")},
                    "attachments": [],
                })
            })
            .collect()
    }

    fn creator_request(change: impl FnOnce(&mut JobRequest)) -> JobRequest {
        let mut request = JobRequest::Creator {
            service: "patreon".into(),
            creator_id: "7".into(),
            query: None,
            tag: None,
            post_ids: None,
            since: None,
            until: None,
            options: JobOverrides::default(),
        };
        change(&mut request);
        request
    }

    fn post_ids(job: &Job) -> Vec<&str> {
        job.refs.iter().map(|r| r.post_id.as_str()).collect()
    }

    #[tokio::test]
    async fn a_creator_scan_takes_only_the_posts_asked_for() {
        let rig = rig().await;
        // The profile cannot be read: the id stands in for the name.
        rig.on("/api/v1/patreon/user/7/profile", ResponseTemplate::new(500))
            .await;
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200).set_body_json(creator_posts(&["5", "4", "3", "2", "1"])),
        )
        .await;
        let engine = &rig.core.engine;
        let scan = |change: fn(&mut JobRequest)| {
            let id = engine.create(creator_request(change));
            let core = &rig.core;
            async move { resolved(core, &id).await }
        };
        let picked = scan(|r| {
            if let JobRequest::Creator {
                post_ids,
                query,
                tag,
                ..
            } = r
            {
                *post_ids = Some(vec!["4".into(), "2".into()]);
                *query = Some("x".into());
                *tag = None;
            }
        })
        .await;
        assert_eq!(post_ids(&picked), ["4", "2"]);
        assert_eq!(picked.title, "7");
        assert_eq!(picked.subtitle, "\"x\"");

        let dated = scan(|r| {
            if let JobRequest::Creator { since, until, .. } = r {
                *since = Some("2026-05-02T10:00:00".into());
                *until = Some("2026-05-04T10:00:00".into());
            }
        })
        .await;
        assert_eq!(post_ids(&dated), ["4", "3"]);

        // Nothing newer than this.
        let old = scan(|r| {
            if let JobRequest::Creator { since, .. } = r {
                *since = Some("2027".into());
            }
        })
        .await;
        assert_eq!(
            (old.status, old.error.as_deref()),
            (JobStatus::Failed, Some("nothing-found"))
        );

        let limited = scan(|r| {
            r.options_mut().filter = Some(crate::jobs::filter::PostFilter {
                max_posts: 2,
                ..Default::default()
            });
        })
        .await;
        assert_eq!(post_ids(&limited), ["5", "4"]);

        // Words looked for in the text too.
        let worded = scan(|r| {
            r.options_mut().filter = Some(crate::jobs::filter::PostFilter {
                skip_words: vec!["body".into()],
                scope: crate::jobs::filter::FilterScope::All,
                ..Default::default()
            });
        })
        .await;
        assert_eq!(worded.post_count, 0);
        assert_eq!(worded.scan.unwrap().posts, 5);
    }

    #[tokio::test]
    async fn a_list_of_links_survives_posts_it_cannot_load() {
        let rig = rig().await;
        rig.on("/api/v1/patreon/user/7/profile", ResponseTemplate::new(500))
            .await;
        rig.on(
            "/api/v1/patreon/user/7/post/1",
            ResponseTemplate::new(200).set_body_json(creator_posts(&["1"])[0].clone()),
        )
        .await;
        rig.on("/api/v1/patreon/user/7/post/2", ResponseTemplate::new(404))
            .await;
        let one = |post: &str| PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: post.into(),
        };
        let id = rig.core.engine.create(JobRequest::Refs {
            picks: Default::default(),
            title: None,
            creator: None,
            refs: vec![one("1"), one("2"), one("1")],
            options: JobOverrides::default(),
        });
        let job = resolved(&rig.core, &id).await;
        assert_eq!(post_ids(&job), ["1"]);
        assert_eq!(job.creator.unwrap().name, "7");
        let scan = job.scan.unwrap();
        assert_eq!((scan.posts, scan.matched), (2, 1));
    }

    #[tokio::test]
    async fn a_lookup_stops_where_it_is_when_cancelled() {
        let rig = rig().await;
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200).set_body_json(creator_posts(&["1"])),
        )
        .await;
        let engine = &rig.core.engine;
        let cancel = CancellationToken::new();
        cancel.cancel();
        let creator = CreatorInfo {
            service: "patreon".into(),
            id: "7".into(),
            name: "Cat".into(),
        };
        let refs = |creator: Option<CreatorInfo>| JobRequest::Refs {
            picks: Default::default(),
            title: None,
            creator,
            refs: vec![PostRef {
                service: "patreon".into(),
                creator_id: "7".into(),
                post_id: "1".into(),
            }],
            options: JobOverrides::default(),
        };
        for (n, request) in [creator_request(|_| {}), refs(None), refs(Some(creator))]
            .into_iter()
            .enumerate()
        {
            let id = format!("j{n}");
            queue(&rig.core, &id, vec![]);
            engine.state.lock().jobs[n].request = Some(request);
            let result = engine.resolve(&id, &cancel).await;
            assert!(matches!(result, Err(ApiError::Cancelled)), "{n}");
            assert!(engine.job(&id).unwrap().items.is_empty());
        }
        // A job gone, or with nothing to look up, is left alone.
        assert!(engine.resolve("nobody", &cancel).await.is_ok());
        queue(&rig.core, "plain", vec![]);
        assert!(engine.resolve("plain", &cancel).await.is_ok());
        // Hydrating a post is cancelled too.
        let post: Post = serde_json::from_value(json!({
            "id": "1", "service": "patreon", "creatorId": "7", "title": "T",
            "contentHtml": "", "published": null, "added": null, "edited": null,
            "tags": [], "files": [], "url": "", "nextId": null, "prevId": null,
            "incomplete": true,
        }))
        .unwrap();
        let options = options_of(&rig.core);
        assert!(matches!(
            engine
                .hydrate(post.clone(), &options, (false, false), &cancel)
                .await,
            Err(ApiError::Cancelled)
        ));
        // And a post that cannot be read in full stays as listed.
        let kept = engine
            .hydrate(
                post.clone(),
                &options,
                (false, true),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(kept, (post, false));
    }

    #[tokio::test]
    async fn comments_and_announcements_become_text_files() {
        let rig = rig().await;
        let comments = |post: &str| format!("/api/v1/patreon/user/7/post/{post}/comments");
        rig.on(
            &comments("1"),
            ResponseTemplate::new(200)
                .set_body_json(json!([{"id": "c", "commenter_name": "Ann", "content": "Nice"}])),
        )
        .await;
        rig.on(
            &comments("2"),
            ResponseTemplate::new(200).set_body_json(json!([])),
        )
        .await;
        rig.on(&comments("3"), ResponseTemplate::new(400)).await;
        let asked = |post: &str, id: &str| {
            let mut i = item(
                id,
                ItemKind::Comments {
                    title: "T".into(),
                    url: "u".into(),
                },
            );
            i.post.post_id = post.into();
            i
        };
        let news = item("news.txt", ItemKind::Announcements { name: "Cat".into() });
        queue(
            &rig.core,
            "j",
            vec![
                asked("1", "a.txt"),
                asked("2", "b.txt"),
                asked("3", "c.txt"),
                news,
            ],
        );
        assert!(run(&rig.core, "j", "a.txt").await.starts_with("done"));
        let text = std::fs::read_to_string(rig.out().join("A/a.txt")).unwrap();
        assert!(text.contains("Ann") && text.contains("Nice"), "{text}");
        assert_eq!(run(&rig.core, "j", "b.txt").await, "skipped Empty");
        assert_eq!(run(&rig.core, "j", "c.txt").await, "failed Status(400)");
        let announcements = "/api/v1/patreon/user/7/announcements";
        rig.on(announcements, ResponseTemplate::new(400)).await;
        assert_eq!(run(&rig.core, "j", "news.txt").await, "failed Status(400)");
        rig.server.reset().await;
        rig.on(
            announcements,
            ResponseTemplate::new(200).set_body_json(json!([])),
        )
        .await;
        assert_eq!(run(&rig.core, "j", "news.txt").await, "skipped Empty");
        rig.server.reset().await;
        rig.on(
            announcements,
            ResponseTemplate::new(200).set_body_json(json!([{"content": "Hello"}])),
        )
        .await;
        assert!(run(&rig.core, "j", "news.txt").await.starts_with("done"));
        let text = std::fs::read_to_string(rig.out().join("A/news.txt")).unwrap();
        assert!(text.contains("Hello"), "{text}");
        assert!(!rig.out().join("A/b.txt").exists());
    }

    #[tokio::test]
    async fn a_file_that_is_there_already_is_never_written_over() {
        let rig = rig().await;
        rig.serve("/data/a.png", b"new bytes").await;
        let text = item("t.txt", ItemKind::Text { text: "new".into() });
        let archive = zip("z.zip", vec![]);
        queue(
            &rig.core,
            "j",
            vec![own(file("a.png", None)), own(text), own(archive)],
        );
        rig.core.engine.state.lock().jobs[0].options.conflict_action = ConflictAction::Skip;
        for name in ["a.png", "t.txt", "z.zip"] {
            put(&rig.out().join("A [1]").join(name), b"mine");
            // (An archive looks whether it lacks something: nothing is had.)
            let told = match name {
                "z.zip" => "failed Network(\"no file of this post could be fetched\")",
                _ => "skipped Exists",
            };
            assert_eq!(run(&rig.core, "j", name).await, told, "{name}");
            assert_eq!(
                std::fs::read(rig.out().join("A [1]").join(name)).unwrap(),
                b"mine"
            );
        }
        // It had taken the name in an earlier session, but another file is
        // under it now.
        let target = rig.out().join("A [1]/a.png");
        let expected = sha(b"new bytes");
        rig.core.engine.with_item("j", "a.png", |i| {
            i.target = Some(target.to_string_lossy().into_owned());
            if let ItemKind::File { hash, .. } = &mut i.kind {
                *hash = Some(expected.clone());
            }
        });
        assert_eq!(run(&rig.core, "j", "a.png").await, "skipped Exists");
        assert_eq!(std::fs::read(&target).unwrap(), b"mine");
        // With numbering allowed it goes beside it.
        rig.core.engine.state.lock().jobs[0].options.conflict_action = ConflictAction::Uniquify;
        rig.core.engine.with_item("j", "a.png", |i| {
            i.target = Some(target.to_string_lossy().into_owned());
        });
        assert_eq!(run(&rig.core, "j", "a.png").await, "done 9");
        assert_eq!(std::fs::read(&target).unwrap(), b"mine");
        assert_eq!(
            std::fs::read(rig.out().join("A [1]/a (1).png")).unwrap(),
            b"new bytes"
        );
    }

    #[tokio::test]
    async fn a_file_finished_earlier_or_elsewhere_is_not_fetched_again() {
        // No file is served: a fetch would fail.
        let rig = rig().await;
        let hash = sha(b"mine");
        let target = rig.out().join("A/a.png");
        put(&target, b"mine");
        rig.core.store.own(&target, "patreon:7:1").unwrap();
        let mut finished = file("a.png", None);
        finished.target = Some(target.to_string_lossy().into_owned());
        let mut known = file("k.png", Some(&sha(b"known")));
        let waiting = rig.out().join("A/k.png");
        known.target = Some(waiting.to_string_lossy().into_owned());
        put(&part_path(&waiting), b"kn");
        queue(&rig.core, "j", vec![finished, known]);
        assert_eq!(run(&rig.core, "j", "a.png").await, "done 4");
        // The same when its content is known.
        rig.core.engine.with_item("j", "a.png", |i| {
            if let ItemKind::File { hash: h, .. } = &mut i.kind {
                *h = Some(hash.to_uppercase());
            }
        });
        assert_eq!(run(&rig.core, "j", "a.png").await, "done 4");
        // Saved by another job meanwhile: the half file goes.
        let elsewhere = rig.out().join("B/k.png");
        put(&elsewhere, b"known");
        rig.core
            .store
            .record_file(
                &sha(b"known"),
                "patreon:7:9",
                &elsewhere.to_string_lossy(),
                1,
            )
            .unwrap();
        rig.core.engine.state.lock().jobs[0].options.skip_downloaded = true;
        assert_eq!(run(&rig.core, "j", "k.png").await, "skipped Duplicate");
        assert!(!part_path(&waiting).exists());

        // A file of that name whose content is this one is known again,
        // another one is not.
        for (name, content, recorded) in [("same.png", "mine", true), ("other.png", "x", false)] {
            let there = rig.out().join("A [1]").join(name);
            put(&there, content.as_bytes());
            let wanted = sha(format!("{name}{content}").as_bytes());
            let wanted = if recorded {
                sha(content.as_bytes())
            } else {
                wanted
            };
            queue(&rig.core, name, vec![own(file(name, Some(&wanted)))]);
            rig.core
                .engine
                .state
                .lock()
                .jobs
                .last_mut()
                .unwrap()
                .options
                .conflict_action = ConflictAction::Skip;
            assert_eq!(run(&rig.core, name, name).await, "skipped Exists");
            assert_eq!(
                rig.core.store.path_of(&wanted).is_some(),
                recorded,
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn a_copy_for_another_post_leaves_the_library_as_it_is() {
        // No file is served: only what is saved can be had.
        let rig = rig().await;
        rig.core.settings.write().complete_folders = true;
        rig.core.settings.write().conflict_action = ConflictAction::Skip;
        let hash = sha(b"both");
        let first = rig.out().join("B/first.png");
        put(&first, b"both");
        let first = first.to_string_lossy().into_owned();
        let store = &rig.core.store;
        store.record_file(&hash, "patreon:7:9", &first, 1).unwrap();
        let has = |post: &str| !store.known_in(post, std::slice::from_ref(&hash)).is_empty();

        // One of a size that is not wanted stays out.
        let mut big = own(file("big.png", Some(&hash)));
        big.sizes = Some(crate::jobs::filter::Sizes { min: 5, max: 9 });
        queue(&rig.core, "big", vec![big]);
        assert_eq!(run(&rig.core, "big", "big.png").await, "skipped Size");
        assert!(!rig.out().join("A [1]").exists() || saved(&rig.out().join("A [1]")).is_empty());

        // It is there already, which nobody remembered.
        put(&rig.out().join("A [1]/a.png"), b"both");
        queue(&rig.core, "j", vec![own(file("a.png", Some(&hash)))]);
        assert!(!has("patreon:7:1"));
        assert_eq!(run(&rig.core, "j", "a.png").await, "skipped Exists");
        assert!(has("patreon:7:1") && has("patreon:7:9"));
        assert_eq!(store.path_of(&hash), Some(first.clone()));
        assert_eq!(run(&rig.core, "j", "a.png").await, "skipped Duplicate");

        // Its name is taken while it is copied: that is said.
        std::fs::remove_file(rig.out().join("A [1]/a.png")).unwrap();
        let target = rig.out().join("A [1]/late.png");
        let taken = target.clone();
        let part = part_path(&target);
        let _step = crate::seam::testing::at("hash", part.display(), move |_| {
            put(&taken.join("in the way"), b"x");
        });
        queue(&rig.core, "late", vec![own(file("late.png", Some(&hash)))]);
        let end = run(&rig.core, "late", "late.png").await;
        assert!(end.starts_with("failed Disk"), "{end}");

        // Changed since, it is no copy to make: the site is asked.
        put(Path::new(&first), b"edited");
        assert_eq!(run(&rig.core, "j", "a.png").await, "failed Status(404)");
    }

    #[test]
    fn creators_scanned_before_there_were_complete_folders_stay_known() {
        let options = JobOptions::from_settings(&Default::default(), &Default::default());
        let text = serde_json::to_string(&options).unwrap();
        assert!(!text.contains("completeFolders"));
        let settings = crate::settings::Settings {
            complete_folders: true,
            ..Default::default()
        };
        let with = JobOptions::from_settings(&settings, &Default::default());
        assert_ne!(how_of(&options), how_of(&with));
        // Everything is fetched anew: each post gets its own anyway.
        let anew = JobOverrides {
            skip_downloaded: Some(false),
            ..Default::default()
        };
        assert!(!JobOptions::from_settings(&settings, &anew).complete_folders);
    }

    /// The names in a folder, and what each file holds.
    fn saved(folder: &Path) -> Vec<(String, String)> {
        let mut files: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|e| {
                let path = e.unwrap().path();
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                (name, std::fs::read_to_string(path).unwrap())
            })
            .collect();
        files.sort();
        files
    }

    fn files_in(folder: &Path) -> usize {
        std::fs::read_dir(folder).unwrap().count()
    }

    fn pairs(of: &[(&str, &str)]) -> Vec<(String, String)> {
        of.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    /// An item of post `post` that wants the name `A/a.png`.
    fn of_post(post: &str, hash: Option<&str>) -> Item {
        let mut i = file("a.png", hash);
        i.post.post_id = post.into();
        i.kind = ItemKind::File {
            source: source(&format!("https://n1.pawchive.pw/data/{post}"), "a.png"),
            hash: hash.map(str::to_string),
            category: FileCategory::Image,
        };
        i
    }

    /// Posts sharing a folder can have files of the same name: whatever the
    /// setting for files that exist, none is left out or written over.
    #[tokio::test]
    async fn files_of_other_posts_are_kept_beside_each_other() {
        for action in [ConflictAction::Skip, ConflictAction::Overwrite] {
            let rig = rig().await;
            for post in ["11", "22"] {
                rig.serve(&format!("/data/{post}"), post.as_bytes()).await;
            }
            rig.core.settings.write().conflict_action = action;
            rig.core.settings.write().skip_downloaded = false;
            let both = pairs(&[("a [22].png", "22"), ("a.png", "11")]);
            for (job, post) in [("j1", "11"), ("j2", "22")] {
                queue(
                    &rig.core,
                    job,
                    vec![of_post(post, Some(&sha(post.as_bytes())))],
                );
                assert_eq!(run(&rig.core, job, "a.png").await, "done 2");
            }
            assert_eq!(saved(&rig.out().join("A")), both);
            // Again, with the list cleared: each finds its own file.
            *rig.core.engine.state.lock() = State::default();
            for (job, post) in [("j3", "22"), ("j4", "11")] {
                queue(
                    &rig.core,
                    job,
                    vec![of_post(post, Some(&sha(post.as_bytes())))],
                );
                let told = run(&rig.core, job, "a.png").await;
                // (Not written down as saved, as `run` leaves that out: it is
                // taken for one saved right before the app was closed.)
                assert_eq!(told, "done 2");
            }
            assert_eq!(saved(&rig.out().join("A")), both);
        }
    }

    /// A file nobody remembers (saved by another program, or forgotten) is
    /// looked at first.
    #[tokio::test]
    async fn a_file_nobody_remembers_is_told_from_this_one_by_what_it_holds() {
        let rig = rig().await;
        rig.serve("/data/1", b"new").await;
        rig.core.settings.write().conflict_action = ConflictAction::Overwrite;
        let folder = rig.out().join("A");
        for name in ["a.png", "t.txt"] {
            put(&folder.join(name), b"old");
        }
        let text = |id: &str, text: &str| {
            let mut i = item(id, ItemKind::Text { text: text.into() });
            i.path = "A/t.txt".into();
            i
        };
        let items = vec![
            of_post("1", Some(&sha(b"new"))),
            text("t1", "old"),
            text("t2", "new"),
        ];
        queue(&rig.core, "j", items);
        assert_eq!(run(&rig.core, "j", "a.png").await, "done 3");
        assert_eq!(run(&rig.core, "j", "t1").await, "done 3");
        // (Another post's: the first text is this post's by now.)
        rig.core
            .engine
            .with_item("j", "t2", |i| i.post.post_id = "2".into());
        assert_eq!(run(&rig.core, "j", "t2").await, "done 3");
        let expected = [
            ("a [1].png", "new"),
            ("a.png", "old"),
            ("t [2].txt", "new"),
            ("t.txt", "old"),
        ];
        assert_eq!(saved(&folder), pairs(&expected));
    }

    /// A picture that is in both posts is one file. When the record of it is
    /// out of date, what is there is left alone.
    #[tokio::test]
    async fn the_same_file_of_two_posts_is_not_doubled() {
        for action in [ConflictAction::Skip, ConflictAction::Overwrite] {
            let rig = rig().await;
            let hash = sha(b"same");
            for post in ["11", "22"] {
                rig.serve(&format!("/data/{post}"), b"same").await;
            }
            rig.core.settings.write().conflict_action = action;
            rig.core.settings.write().skip_downloaded = false;
            let folder = rig.out().join("A");
            for post in ["11", "22", "11"] {
                queue(&rig.core, post, vec![of_post(post, Some(&hash))]);
                go(&rig.core, post, "a.png").await;
                assert_eq!(saved(&folder), pairs(&[("a.png", "same")]), "{action:?}");
                rig.core.engine.state.lock().jobs.clear();
            }
            std::fs::write(folder.join("a.png"), b"changed").unwrap();
            queue(&rig.core, "22", vec![of_post("22", Some(&hash))]);
            assert_eq!(go(&rig.core, "22", "a.png").await, "Done");
            let both = [("a [22].png", "same"), ("a.png", "changed")];
            assert_eq!(saved(&folder), pairs(&both), "{action:?}");
        }
    }

    /// Previews come without a checksum, so only the download list and what
    /// they turn out to hold tell them apart.
    #[tokio::test]
    async fn previews_of_other_posts_are_kept_and_the_same_one_is_not_doubled() {
        let rig = rig().await;
        for post in ["11", "22"] {
            rig.serve(&format!("/data/{post}"), post.as_bytes()).await;
        }
        rig.core.settings.write().conflict_action = ConflictAction::Skip;
        for (job, post) in [("j1", "11"), ("j2", "22")] {
            queue(&rig.core, job, vec![of_post(post, None)]);
            assert_eq!(run(&rig.core, job, "a.png").await, "done 2");
        }
        let both = pairs(&[("a [22].png", "22"), ("a.png", "11")]);
        assert_eq!(saved(&rig.out().join("A")), both);
        // Nobody remembers them now.
        rig.core.engine.state.lock().jobs.clear();
        for (job, post) in [("j3", "11"), ("j4", "22")] {
            queue(&rig.core, job, vec![of_post(post, None)]);
            assert_eq!(run(&rig.core, job, "a.png").await, "skipped Exists");
        }
        assert_eq!(saved(&rig.out().join("A")), both);
    }

    #[tokio::test]
    async fn a_name_another_post_is_writing_to_is_left_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        core.settings.write().conflict_action = ConflictAction::Skip;
        for (job, post) in [("j1", "11"), ("j2", "22")] {
            queue(&core, job, vec![of_post(post, None)]);
        }
        for (job, name) in [("j1", "a.png"), ("j2", "a [22].png")] {
            let j = core.engine.job(job).unwrap();
            let target = core
                .engine
                .ensure_target(job, &j.items[0], &j.options)
                .await;
            assert_eq!(target.unwrap().file_name().unwrap(), name);
        }
    }

    /// An archive named without the post's id.
    #[tokio::test]
    async fn an_archive_of_another_post_is_not_written_over() {
        let rig = rig().await;
        rig.serve("/one", b"one").await;
        rig.core.settings.write().conflict_action = ConflictAction::Overwrite;
        let folder = rig.out().join("A");
        let there = folder.join("z.zip");
        let packed = || {
            let url = Some("https://n1.pawchive.pw/one");
            zip("z.zip", vec![entry("1.png", url)])
        };
        // Of another post, or nobody knows of which: it stays.
        for (job, name) in [("j", "z [1].zip"), ("k", "z [1].zip")] {
            put(&there, b"theirs");
            if job == "j" {
                rig.core.store.own(&there, "patreon:7:9").unwrap();
            } else {
                rig.core.store.forget_known().unwrap();
            }
            *rig.core.engine.state.lock() = State::default();
            let _ = std::fs::remove_file(folder.join(name));
            queue(&rig.core, job, vec![packed()]);
            assert!(run(&rig.core, job, "z.zip").await.starts_with("done"));
            assert_eq!(std::fs::read(&there).unwrap(), b"theirs");
            assert!(folder.join(name).is_file());
        }
    }

    /// Runs an item as the app does, with its result written down.
    async fn go(core: &Arc<Core>, job: &str, id: &str) -> String {
        let j = core.engine.job(job).unwrap();
        let item = j.items.iter().find(|i| i.id == id).unwrap();
        let (cancel, progress) = (CancellationToken::new(), Progress::new());
        let engine = &core.engine;
        let done = engine.run_item(job, item, &j.options, &cancel, &progress);
        engine.settle(job, id, done.await);
        let state = engine.state.lock();
        let j = state.jobs.iter().find(|j| j.id == job).unwrap();
        let item = j.items.iter().find(|i| i.id == id).unwrap();
        format!("{:?}", item.status)
    }

    /// A download that failed remembers its name, but no longer holds it:
    /// another post may have saved its file there when it is tried again.
    #[tokio::test]
    async fn trying_again_leaves_the_file_another_post_saved_meanwhile() {
        for action in [
            ConflictAction::Overwrite,
            ConflictAction::Skip,
            ConflictAction::Uniquify,
        ] {
            for hashed in [true, false] {
                let rig = rig().await;
                {
                    let mut s = rig.core.settings.write();
                    s.conflict_action = action;
                    s.max_retries = 0;
                    s.auto_retry_minutes = 0;
                }
                rig.serve("/data/22", b"22").await;
                let hash = sha(b"11");
                queue(
                    &rig.core,
                    "j1",
                    vec![of_post("11", hashed.then_some(&*hash))],
                );
                assert_eq!(go(&rig.core, "j1", "a.png").await, "Failed");
                queue(&rig.core, "j2", vec![of_post("22", None)]);
                assert_eq!(go(&rig.core, "j2", "a.png").await, "Done");
                rig.serve("/data/11", b"11").await;
                rig.core.engine.act("j1", JobAction::Retry);
                assert_eq!(go(&rig.core, "j1", "a.png").await, "Done");
                let second = if action == ConflictAction::Uniquify {
                    "a (1).png"
                } else {
                    "a [11].png"
                };
                assert_eq!(
                    saved(&rig.out().join("A")),
                    pairs(&[(second, "11"), ("a.png", "22")]),
                    "{action:?} {hashed}"
                );
            }
        }
    }

    /// What a download that broke off left is not continued with the file of
    /// another post.
    #[tokio::test]
    async fn a_half_file_of_another_post_is_left_to_it() {
        for action in [ConflictAction::Skip, ConflictAction::Uniquify] {
            let rig = rig().await;
            rig.core.settings.write().conflict_action = action;
            rig.serve("/data/22", b"22").await;
            let there = rig.out().join("A/a.png");
            put(&part_path(&there), b"1");
            rig.core.store.own(&there, "patreon:7:11").unwrap();
            queue(&rig.core, "j", vec![of_post("22", None)]);
            assert_eq!(run(&rig.core, "j", "a.png").await, "done 2");
            assert_eq!(std::fs::read(part_path(&there)).unwrap(), b"1");
            assert!(!there.exists());
        }
    }

    /// Two sites can have a post of the same id, and announcements have none.
    #[tokio::test]
    async fn names_with_the_id_are_not_written_over_either() {
        let rig = rig().await;
        for post in ["11", "22", "33", "44"] {
            rig.serve(&format!("/data/{post}"), post.as_bytes()).await;
        }
        rig.core.settings.write().conflict_action = ConflictAction::Overwrite;
        for (site, post, serves) in [
            ("patreon", "11", "11"),
            ("patreon", "22", "22"),
            ("fanbox", "22", "33"),
            ("fanbox", "22", "44"),
        ] {
            let mut i = of_post(serves, Some(&sha(serves.as_bytes())));
            i.post.post_id = post.into();
            i.post.service = site.into();
            // (Ids are not told apart by creator, so far as is known.)
            if serves == "44" {
                i.post.creator_id = "8".into();
            }
            queue(&rig.core, serves, vec![i]);
            assert_eq!(go(&rig.core, serves, "a.png").await, "Done");
        }
        let expected = [
            ("a (1).png", "44"),
            ("a [22].png", "22"),
            ("a [fanbox 22].png", "33"),
            ("a.png", "11"),
        ];
        assert_eq!(saved(&rig.out().join("A")), pairs(&expected));
    }

    #[tokio::test]
    async fn announcements_of_creators_in_one_folder_are_all_kept() {
        let rig = rig().await;
        rig.core.settings.write().conflict_action = ConflictAction::Overwrite;
        rig.core.settings.write().folder_template = "All".into();
        let text_of = |id: &str| format!("news of {id}");
        for id in ["7", "8", "9", "7", "8", "9"] {
            let creator = CreatorInfo {
                service: "patreon".into(),
                id: id.into(),
                name: "Aster".into(),
            };
            let options = options_of(&rig.core);
            let mut item = crate::jobs::plan::announcements_item(&options, &creator, 0);
            item.id = format!("news {id}");
            queue(&rig.core, id, vec![item.clone()]);
            let text = text_of(id);
            let saved = rig.core.engine.run_text(id, &item, &text, &options);
            assert!(matches!(saved.await, Ok(Outcome::Done { .. })));
            *rig.core.engine.state.lock() = State::default();
        }
        let expected = [
            ("announcements [8].txt", "news of 8"),
            ("announcements [9].txt", "news of 9"),
            ("announcements.txt", "news of 7"),
        ];
        assert_eq!(saved(&rig.out().join("All")), pairs(&expected));
    }

    /// Announcements nobody remembers are the creator's when the folder says
    /// so, and are brought up to date.
    #[tokio::test]
    async fn older_announcements_are_replaced_in_the_folder_of_their_creator() {
        let rig = rig().await;
        rig.core.settings.write().conflict_action = ConflictAction::Overwrite;
        let options = options_of(&rig.core);
        for (folder, name) in [
            ("Aster (patreon)", "announcements.txt"),
            ("7", "announcements.txt"),
            ("All", "announcements [7].txt"),
        ] {
            put(&rig.out().join(folder).join("announcements.txt"), b"old");
            let kind = ItemKind::Announcements {
                name: "Aster".into(),
            };
            let mut news = item(folder, kind);
            news.path = format!("{folder}/announcements.txt");
            news.post.post_id = String::new();
            queue(&rig.core, folder, vec![news.clone()]);
            let engine = &rig.core.engine;
            let done = engine.run_text(folder, &news, "new", &options).await;
            let Ok(Outcome::Done { target, .. }) = done else {
                panic!("not saved")
            };
            assert_eq!(target.file_name().unwrap(), name);
        }
    }

    /// Comments and what is behind outside links, in a folder that two posts
    /// of the same title share.
    #[tokio::test]
    async fn comments_and_outside_files_of_two_posts_are_all_kept() {
        for action in [ConflictAction::Overwrite, ConflictAction::Skip] {
            let rig = rig().await;
            rig.core.settings.write().conflict_action = action;
            let options = options_of(&rig.core);
            let engine = &rig.core.engine;
            // (Twice: the second time each finds its own.)
            for post in ["11", "22", "11", "22"] {
                rig.serve(&format!("/h{post}"), format!("file {post}").as_bytes())
                    .await;
                let kind = ItemKind::Comments {
                    title: "Title".into(),
                    url: String::new(),
                };
                let mut comments = item("c", kind);
                comments.post.post_id = post.into();
                comments.path = "A/Title/comments.txt".into();
                queue(&rig.core, post, vec![comments.clone()]);
                engine
                    .run_text(post, &comments, &format!("said {post}"), &options)
                    .await
                    .unwrap();
                let mut link = item("l", ItemKind::Text { text: "".into() });
                link.post.post_id = post.into();
                link.path = "A/Title/Links/Mega".into();
                let mut file = hosted("pack.bin", &format!("{}/h{post}", rig.server.uri()));
                file.size = Some(7);
                let (cancel, progress) = (CancellationToken::new(), Progress::new());
                engine
                    .save_hosted(
                        "j/l",
                        "https://mega.nz/x",
                        listing(vec![file]),
                        &link,
                        &options,
                        &cancel,
                        &progress,
                    )
                    .await
                    .unwrap();
                *engine.state.lock() = State::default();
            }
            let folder = rig.out().join("A/Title");
            let links = pairs(&[("pack (1).bin", "file 22"), ("pack.bin", "file 11")]);
            assert_eq!(saved(&folder.join("Links/Mega")), links, "{action:?}");
            std::fs::remove_dir_all(folder.join("Links")).unwrap();
            let comments = [
                ("comments [22].txt", "said 22"),
                ("comments.txt", "said 11"),
            ];
            assert_eq!(saved(&folder), pairs(&comments), "{action:?}");
        }
    }

    /// The name went from one post to another, whose file is there now.
    #[tokio::test]
    async fn a_name_belongs_to_the_post_that_took_it_last() {
        let rig = rig().await;
        rig.core.settings.write().conflict_action = ConflictAction::Overwrite;
        for post in ["11", "22"] {
            rig.serve(&format!("/data/{post}"), post.as_bytes()).await;
        }
        let folder = rig.out().join("A");
        let hash = sha(b"11");
        for (job, post, hash) in [
            ("j1", "11", Some(&*hash)),
            ("j2", "22", None),
            ("j3", "11", Some(&*hash)),
        ] {
            let _ = (job == "j2").then(|| std::fs::remove_file(folder.join("a.png")));
            queue(&rig.core, job, vec![of_post(post, hash)]);
            assert_eq!(go(&rig.core, job, "a.png").await, "Done");
        }
        let both = [("a [11].png", "11"), ("a.png", "22")];
        assert_eq!(saved(&folder), pairs(&both));
        // Its place stays its place, even when the first name is free again.
        std::fs::remove_file(folder.join("a.png")).unwrap();
        queue(&rig.core, "j4", vec![of_post("11", None)]);
        assert_eq!(go(&rig.core, "j4", "a.png").await, "Done");
        assert_eq!(saved(&folder), pairs(&both[..1]));
    }

    /// With numbering, the same preview twice is two files, as before.
    #[tokio::test]
    async fn numbering_keeps_a_preview_downloaded_twice() {
        let rig = rig().await;
        rig.core.settings.write().conflict_action = ConflictAction::Uniquify;
        rig.core.settings.write().skip_downloaded = false;
        rig.serve("/data/11", b"11").await;
        for job in ["j1", "j2"] {
            queue(&rig.core, job, vec![of_post("11", None)]);
            assert_eq!(go(&rig.core, job, "a.png").await, "Done");
        }
        let both = [("a (1).png", "11"), ("a.png", "11")];
        assert_eq!(saved(&rig.out().join("A")), pairs(&both));
    }

    /// The download list of an earlier version tells whose its files are.
    #[tokio::test]
    async fn files_of_an_earlier_version_are_known_after_the_start() {
        let rig = rig().await;
        rig.serve("/data/22", b"22").await;
        rig.core.settings.write().conflict_action = ConflictAction::Overwrite;
        let there = rig.out().join("A/a.png");
        put(&there, b"11");
        queue(&rig.core, "j1", vec![of_post("11", None)]);
        rig.core.engine.with_item("j1", "a.png", |i| {
            i.status = ItemStatus::Done;
            i.target = Some(there.to_string_lossy().into_owned());
        });
        rig.core.engine.save();
        rig.core.engine.restore();
        assert_eq!(
            rig.core.store.owner_of(&there).as_deref(),
            Some("patreon:7:11")
        );
        queue(&rig.core, "j2", vec![of_post("22", None)]);
        assert_eq!(go(&rig.core, "j2", "a.png").await, "Done");
        let both = [("a [22].png", "22"), ("a.png", "11")];
        assert_eq!(saved(&rig.out().join("A")), pairs(&both));
    }

    #[test]
    fn a_path_names_its_post_only_as_a_whole_word() {
        for path in ["A [12]/a.png", "12_a.png", "A/a 12", "112/12"] {
            assert!(names(path, "12"), "{path}");
        }
        for path in ["A/a.png", "A [123]/a.png", "2012/a.png", "a12.png"] {
            assert!(!names(path, "12"), "{path}");
        }
        assert!(!names("A/a.png", ""));
    }

    #[tokio::test]
    async fn two_downloads_never_share_a_name() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let out = dir.path().join("out");
        let target = out.join("A/a.png");
        for id in ["first", "second"] {
            let mut i = file("a.png", None);
            i.target = Some(target.to_string_lossy().into_owned());
            queue(&core, id, vec![i]);
        }
        let ensure = async |id: &str| {
            let job = core.engine.job(id).unwrap();
            core.engine
                .ensure_target(id, &job.items[0], &job.options)
                .await
                .unwrap()
        };
        assert_eq!(ensure("first").await, target);
        assert_eq!(ensure("second").await, out.join("A").join("a (1).png"));
        // Letting go of another's name leaves it taken.
        core.engine.drop_target("second", "a.png", &target);
        assert_eq!(item_of(&core, "second", "a.png").target, None);
        assert_eq!(
            core.engine.state.lock().reserved.get(&fold(&target)),
            Some(&key("first", "a.png"))
        );
        core.engine.drop_target("first", "a.png", &target);
        assert_eq!(core.engine.state.lock().reserved.get(&fold(&target)), None);
    }

    #[tokio::test]
    async fn preview_only_files_come_through_the_relay_or_are_left() {
        let rig = rig().await;
        rig.on(
            "/patreon/user/7/post/1",
            ResponseTemplate::new(200).set_body_raw(
                "<a href=\"https://t4.pawchive.pw/f/1/a.png?e=4102444800&s=x\" \
                 download=\"a.png\">a</a>",
                "text/html",
            ),
        )
        .await;
        rig.serve("/f/1/a.png", b"full").await;
        let relayed = |id: &str| {
            let mut i = file(id, None);
            if let ItemKind::File { source, .. } = &mut i.kind {
                source.url = None;
                source.relay = true;
            }
            i
        };
        queue(&rig.core, "j", vec![relayed("a.png"), relayed("b.png")]);
        assert_eq!(run(&rig.core, "j", "a.png").await, "done 4");
        assert_eq!(run(&rig.core, "j", "b.png").await, "skipped NoRelay");
        assert!(!rig.out().join("A/b.png").exists());
        // The page was read once, and again only to look for the missing one.
        let pages = rig
            .server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|r| r.url.path() == "/patreon/user/7/post/1")
            .count();
        assert_eq!(pages, 2);
    }

    async fn unpack_saved(core: &Core, target: &Path, item: &Item, options: &JobOptions) {
        let (cancel, progress) = (CancellationToken::new(), Progress::new());
        core.engine
            .maybe_extract("j", target, item, options, &cancel, &progress)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_downloaded_archive_is_unpacked_only_when_it_can_be() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let archive = |name: &str, password: Option<&str>| {
            use std::io::Write;
            let at = dir.path().join(name);
            let mut w = zip::ZipWriter::new(std::fs::File::create(&at).unwrap());
            let mut opts = zip::write::SimpleFileOptions::default();
            if let Some(p) = password {
                opts = opts.with_aes_encryption(zip::AesMode::Aes256, p);
            }
            w.start_file("in.txt", opts).unwrap();
            w.write_all(b"in").unwrap();
            w.finish().unwrap();
            at
        };
        let locked = archive("locked.zip", Some("secret"));
        let plain = archive("plain.zip", None);
        let broken = dir.path().join("broken.zip");
        std::fs::write(&broken, b"not a zip").unwrap();
        let mut options = options_of(&core);
        options.extract_archives = "keep".into();
        let i = file("a.zip", None);
        for target in [&locked, &broken, &plain] {
            unpack_saved(&core, target, &i, &options).await;
            assert!(target.exists(), "{target:?}");
        }
        assert!(!dir.path().join("locked").exists());
        assert!(dir.path().join("plain/in.txt").exists());
        let warned: Vec<String> = core.log.entries().into_iter().map(|e| e.message).collect();
        for name in ["locked.zip", "broken.zip"] {
            let said = format!("Could not unpack {name}");
            assert!(warned.contains(&said), "{warned:?}");
        }
    }

    #[tokio::test]
    async fn an_archive_leaves_out_what_cannot_be_had_and_says_so() {
        let rig = rig().await;
        rig.serve("/ok", b"picture").await;
        rig.on("/gone", ResponseTemplate::new(404)).await;
        rig.on("/busy", ResponseTemplate::new(503)).await;
        rig.serve("/wrong", b"damaged").await;
        rig.on("/patreon/user/7/post/1", ResponseTemplate::new(404))
            .await;
        let url = |name: &str| format!("https://n1.pawchive.pw/{name}");
        let mut relayed = entry("relay.png", Some(&url("x")));
        if let Some(s) = relayed.source.as_mut() {
            s.url = None;
            s.relay = true;
        }
        let mut unlinked = entry("nolink.png", Some(&url("x")));
        if let Some(s) = unlinked.source.as_mut() {
            s.url = None;
        }
        let mut damaged = entry("wrong.png", Some(&url("wrong")));
        damaged.hash = Some(sha(b"right"));
        let mut skipped = entry("failed-before.png", Some(&url("ok")));
        skipped.failed = true;
        queue(
            &rig.core,
            "j",
            vec![zip(
                "z.zip",
                vec![
                    entry("ok.png", Some(&url("ok"))),
                    entry("gone.png", Some(&url("gone"))),
                    entry("busy.png", Some(&url("busy"))),
                    damaged,
                    relayed,
                    unlinked,
                    skipped,
                    entry("content.txt", None),
                ],
            )],
        );
        // (The reason that may pass, not the file that is gone.)
        assert_eq!(
            run(&rig.core, "j", "z.zip").await,
            "failed Incomplete { names: \"gone.png, busy.png, wrong.png, relay.png, nolink.png, \
             failed-before.png\", reason: \"HTTP 503\" }"
        );
        let archive = rig.out().join("A/z.zip");
        assert_eq!(inside(&archive), ["content.txt words", "ok.png picture"]);
        assert!(!rig.out().join(STAGING).join("j/z_zip").exists());
    }

    /// What an archive holds: names and contents, sorted.
    fn inside(archive: &Path) -> Vec<String> {
        use std::io::Read;
        let mut zip = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
        let mut all: Vec<String> = (0..zip.len())
            .map(|i| {
                let mut entry = zip.by_index(i).unwrap();
                let mut text = format!("{} ", entry.name().unwrap());
                entry.read_to_string(&mut text).unwrap();
                text
            })
            .collect();
        all.sort();
        all
    }

    /// A picture of the site that has its name as content.
    fn pic(name: &str) -> ZipEntry {
        let mut e = entry(name, Some(&format!("https://n1.pawchive.pw/{name}")));
        e.hash = Some(sha(name.as_bytes()));
        e
    }

    /// Runs the archive `z.zip` of post 1 with these entries as a job of its
    /// own.
    async fn archived(
        rig: &Rig,
        job: &str,
        entries: Vec<ZipEntry>,
        set: impl Fn(&mut JobOptions, &mut Item),
    ) -> String {
        queue(&rig.core, job, vec![zip("z.zip", entries)]);
        {
            let mut state = rig.core.engine.state.lock();
            let j = state.jobs.iter_mut().find(|j| j.id == job).unwrap();
            set(&mut j.options, &mut j.items[0]);
        }
        let told = run(&rig.core, job, "z.zip").await;
        rig.core.engine.state.lock().reserved.clear();
        told
    }

    async fn asked_for(rig: &Rig) -> Vec<String> {
        let all = rig.server.received_requests().await.unwrap();
        all.iter().map(|r| r.url.path().to_string()).collect()
    }

    #[tokio::test]
    async fn an_archive_that_is_there_only_gets_what_it_lacks() {
        for conflict in [ConflictAction::Skip, ConflictAction::Overwrite] {
            let rig = rig().await;
            for name in ["1.png", "2.png", "3.png"] {
                rig.serve(&format!("/{name}"), name.as_bytes()).await;
            }
            let set = |o: &mut JobOptions, _: &mut Item| o.conflict_action = conflict;
            let text = || entry("content.txt", None);
            let first = vec![pic("1.png"), pic("2.png"), text()];
            assert_eq!(archived(&rig, "a", first, set).await, "done 15");
            // Only what is new is asked for: the others stay in the archive.
            let new = vec![pic("3.png"), text()];
            assert_eq!(archived(&rig, "b", new, set).await, "done 20");
            let archive = rig.out().join("A/z.zip");
            let all = [
                "1.png 1.png",
                "2.png 2.png",
                "3.png 3.png",
                "content.txt words",
            ];
            assert_eq!(inside(&archive), all);
            // All of it there: nothing to do, also when downloaded again.
            let again = || vec![pic("3.png"), pic("1.png"), text()];
            let written = std::fs::read(&archive).unwrap();
            assert_eq!(archived(&rig, "c", again(), set).await, "skipped Exists");
            let forced = |o: &mut JobOptions, i: &mut Item| {
                set(o, i);
                i.force = true;
            };
            assert_eq!(archived(&rig, "d", again(), forced).await, "skipped Exists");
            assert_eq!(std::fs::read(&archive).unwrap(), written);
            assert_eq!(asked_for(&rig).await, ["/1.png", "/2.png", "/3.png"]);
            let known = ["1.png", "2.png", "3.png"].map(|n| sha(n.as_bytes()));
            assert_eq!(rig.core.store.known_hashes(&known).len(), 3);
        }
    }

    #[tokio::test]
    async fn an_archive_that_lacks_files_is_not_done_and_can_be_completed() {
        let rig = rig().await;
        rig.serve("/1.png", b"1.png").await;
        let gone = Mock::given(method("GET"))
            .and(path("/2.png"))
            .respond_with(ResponseTemplate::new(404))
            .up_to_n_times(1);
        gone.mount(&rig.server).await;
        rig.serve("/2.png", b"2.png").await;
        let both = vec![pic("1.png"), pic("2.png"), entry("content.txt", None)];
        let as_is = |_: &mut JobOptions, _: &mut Item| {};
        assert_eq!(
            archived(&rig, "j", both, as_is).await,
            "failed Incomplete { names: \"2.png\", reason: \"HTTP 404\" }"
        );
        let archive = rig.out().join("A/z.zip");
        assert_eq!(inside(&archive), ["1.png 1.png", "content.txt words"]);
        let engine = &rig.core.engine;
        let error = FetchError::Incomplete {
            names: "2.png".into(),
            reason: "HTTP 404".into(),
        };
        engine.settle("j", "z.zip", Outcome::Failed(error));
        let job = engine.job("j").unwrap();
        assert_eq!(job.status, JobStatus::Failed);
        assert_eq!(
            job.items[0].error.as_deref(),
            Some("HTTP 404 (missing: 2.png)")
        );
        let post = [job.items[0].post.key()];
        assert!(rig.core.store.known_posts(&post).is_empty());
        // Tried again, alone or with its job, it only gets the missing one.
        engine.retry_item("j", "z.zip");
        assert_eq!(run(&rig.core, "j", "z.zip").await, "done 15");
        let all = ["1.png 1.png", "2.png 2.png", "content.txt words"];
        assert_eq!(inside(&archive), all);
        assert_eq!(asked_for(&rig).await, ["/1.png", "/2.png", "/2.png"]);
    }

    #[tokio::test]
    async fn a_lost_part_of_a_split_archive_is_made_again() {
        let rig = rig().await;
        let big = |c: u8| vec![c; 700 * 1024];
        let mut entries = Vec::new();
        for (name, c) in [("1.png", b'a'), ("2.png", b'b'), ("3.png", b'c')] {
            rig.serve(&format!("/{name}"), &big(c)).await;
            let mut e = pic(name);
            e.hash = Some(sha(&big(c)));
            entries.push(e);
        }
        let split = |o: &mut JobOptions, _: &mut Item| o.zip_max_size_mb = 1;
        assert!(archived(&rig, "a", entries.clone(), split)
            .await
            .starts_with("done"));
        let part = |n: u32| archive::part_name(&rig.out().join("A/z.zip"), n);
        let ItemKind::Zip { parts, .. } = item_of(&rig.core, "a", "z.zip").kind else {
            panic!();
        };
        assert_eq!(parts, 3);
        // Each file is known by the part it is in.
        let hashes: Vec<String> = entries.iter().filter_map(|e| e.hash.clone()).collect();
        for (n, hash) in (1..).zip(&hashes) {
            let at = rig.core.store.path_of(hash).unwrap();
            assert_eq!(Path::new(&at), part(n));
        }
        let (one, three) = (
            std::fs::read(part(1)).unwrap(),
            std::fs::read(part(3)).unwrap(),
        );
        std::fs::remove_file(part(2)).unwrap();
        let known = rig.core.store.known_hashes(&hashes);
        assert!(!known.contains(&hashes[1]) && known.len() == 2);
        assert!(archived(&rig, "b", entries.clone(), split)
            .await
            .starts_with("done"));
        assert_eq!(
            asked_for(&rig).await,
            ["/1.png", "/2.png", "/3.png", "/2.png"]
        );
        assert_eq!(
            archive::contents(&part(2)).unwrap().unwrap()[0].name,
            "2.png"
        );
        assert_eq!(std::fs::read(part(1)).unwrap(), one);
        assert_eq!(std::fs::read(part(3)).unwrap(), three);
        // The first one, too, and a part of another post is not looked at.
        std::fs::remove_file(part(1)).unwrap();
        rig.core.store.own(&part(3), "patreon:7:other").unwrap();
        assert!(archived(&rig, "c", entries, split)
            .await
            .starts_with("done"));
        assert_eq!(
            archive::contents(&part(1)).unwrap().unwrap()[0].name,
            "1.png"
        );
        assert_eq!(
            archive::contents(&part(4)).unwrap().unwrap()[0].name,
            "3.png"
        );
        assert_eq!(std::fs::read(part(3)).unwrap(), three);
    }

    #[tokio::test]
    async fn a_damaged_archive_is_put_aside_and_a_locked_one_left_alone() {
        let rig = rig().await;
        for name in ["1.png", "2.png"] {
            rig.serve(&format!("/{name}"), name.as_bytes()).await;
        }
        let as_is = |_: &mut JobOptions, _: &mut Item| {};
        archived(&rig, "a", vec![pic("1.png")], as_is).await;
        let archive = rig.out().join("A/z.zip");
        put(&archive, b"cut off");
        // (Nor is a part that cannot be read in the way.)
        put(&archive::part_name(&archive, 2), b"cut off, too");
        assert_eq!(
            archived(&rig, "b", vec![pic("2.png")], as_is).await,
            "done 5"
        );
        assert_eq!(inside(&archive), ["2.png 2.png"]);
        let aside = rig.out().join("A/z (damaged).zip");
        assert_eq!(std::fs::read(aside).unwrap(), b"cut off");
        let part = std::fs::read(archive::part_name(&archive, 2)).unwrap();
        assert_eq!(part, b"cut off, too");
        // What was in it does not count as downloaded any more.
        let hashes = [sha(b"1.png"), sha(b"2.png")];
        let known = rig.core.store.known_hashes(&hashes);
        assert!(known.len() == 1 && known.contains(&hashes[1]));
        let warned = rig.core.log.entries();
        assert!(warned
            .iter()
            .any(|e| e.message.ends_with("z.zip cannot be read")));
    }

    #[tokio::test]
    async fn a_file_called_like_a_text_of_the_app_is_never_replaced() {
        let rig = rig().await;
        rig.serve("/content.txt", b"content.txt").await;
        let text = |t: &str| {
            let mut e = entry("content.txt", None);
            e.text = Some(t.into());
            e
        };
        let both = |t: &str| vec![pic("content.txt"), text(t)];
        let as_is = |_: &mut JobOptions, _: &mut Item| {};
        let forced = |_: &mut JobOptions, i: &mut Item| i.force = true;
        let archive = rig.out().join("A/z.zip");
        archived(&rig, "a", both("old"), as_is).await;
        assert_eq!(
            archived(&rig, "b", both("new"), as_is).await,
            "skipped Exists"
        );
        let known = [sha(b"content.txt")];
        // Not even when the library forgot it, or the job is without it.
        rig.core.store.forget_files(&known, &[]).unwrap();
        archived(&rig, "c", both("new"), forced).await;
        let all = ["content (1).txt new", "content.txt content.txt"];
        assert_eq!(inside(&archive), all);
        rig.core.store.forget_files(&known, &[]).unwrap();
        archived(&rig, "d", vec![text("last")], forced).await;
        let all = ["content (1).txt last", "content.txt content.txt"];
        assert_eq!(inside(&archive), all);
    }

    #[tokio::test]
    async fn a_file_with_the_words_of_a_text_is_in_the_archive_itself() {
        let rig = rig().await;
        rig.serve("/1.png", b"1.png").await;
        rig.on("/gone", ResponseTemplate::new(404)).await;
        let all = |url: &str, words: &str, known: bool| {
            let mut file = entry(
                "content.txt",
                Some(&format!("https://n1.pawchive.pw/{url}")),
            );
            file.hash = known.then(|| sha(b"words"));
            let mut text = entry("content.txt", None);
            text.text = Some(words.into());
            vec![pic("1.png"), file, text]
        };
        let as_is = |_: &mut JobOptions, _: &mut Item| {};
        let forced = |_: &mut JobOptions, i: &mut Item| i.force = true;
        for known in [true, false] {
            let at = if known { "with" } else { "without" };
            let archive = rig.out().join("A/z.zip");
            let _ = std::fs::remove_file(&archive);
            rig.core.store.forget_files_at(&archive).unwrap();
            // The file cannot be had at first: only the text is there.
            let told = archived(&rig, &format!("{at}1"), all("gone", "words", known), as_is).await;
            assert!(told.starts_with("failed Incomplete"), "{told}");
            rig.serve(&format!("/{at}"), b"words").await;
            rig.core
                .store
                .forget_gone(&format!("pawchive:{}", sha(b"words")))
                .unwrap();
            archived(&rig, &format!("{at}2"), all(at, "words", known), as_is).await;
            archived(&rig, &format!("{at}3"), all(at, "new", known), forced).await;
            let has = inside(&archive);
            assert!(has.iter().any(|f| f.ends_with(" words")), "{at}: {has:?}");
            assert!(has.iter().any(|f| f.ends_with(" new")), "{at}: {has:?}");
            assert_eq!(has.len(), 3, "{at}: {has:?}");
        }
    }

    #[tokio::test]
    async fn a_text_of_an_earlier_version_is_known_by_its_name() {
        use std::io::Write;
        let rig = rig().await;
        let archive = rig.out().join("A/z.zip");
        put(&archive, b"");
        rig.core.store.own(&archive, "patreon:7:1").unwrap();
        let mut w = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        let plain = zip::write::SimpleFileOptions::default();
        w.start_file("content.txt", plain).unwrap();
        w.write_all(b"old").unwrap();
        w.finish().unwrap();
        let text = || vec![entry("content.txt", None)];
        let as_is = |_: &mut JobOptions, _: &mut Item| {};
        assert_eq!(archived(&rig, "a", text(), as_is).await, "skipped Exists");
        // It could be a file of the post: it stays beside the new one.
        let forced = |_: &mut JobOptions, i: &mut Item| i.force = true;
        archived(&rig, "b", text(), forced).await;
        assert_eq!(
            inside(&archive),
            ["content (1).txt words", "content.txt old"]
        );
        assert_eq!(archived(&rig, "c", text(), forced).await, "skipped Exists");
    }

    #[tokio::test]
    async fn a_damaged_file_in_an_archive_stays_beside_what_replaces_it() {
        let rig = rig().await;
        rig.serve("/good", b"another picture").await;
        rig.on("/gone", ResponseTemplate::new(404)).await;
        rig.serve("/1.png", b"1.png").await;
        let of = |url: &str, content: &[u8]| {
            let mut e = entry("1.png", Some(&format!("https://n1.pawchive.pw/{url}")));
            e.hash = Some(sha(content));
            e
        };
        let as_is = |_: &mut JobOptions, _: &mut Item| {};
        archived(&rig, "a", vec![pic("1.png")], as_is).await;
        let archive = rig.out().join("A/z.zip");
        let mut bytes = std::fs::read(&archive).unwrap();
        let spot = bytes.windows(10).position(|w| w == b"1.png1.png").unwrap();
        bytes[spot + 5] = b'X';
        put(&archive, &bytes);
        // Its picture is gone from the site; another has the same name.
        let two = vec![of("gone", b"1.png"), of("good", b"another picture")];
        let told = archived(&rig, "b", two, as_is).await;
        assert!(told.starts_with("failed Incomplete"), "{told}");
        let has = archive::contents(&archive).unwrap().unwrap();
        let named: Vec<_> = has.iter().map(|k| (k.name.as_str(), k.broken)).collect();
        assert_eq!(named, [("1.png", true), ("1 (1).png", false)]);
        // Once it can be had again, it is added.
        rig.core
            .store
            .forget_gone(&format!("pawchive:{}", sha(b"1.png")))
            .unwrap();
        let told = archived(&rig, "c", vec![pic("1.png")], as_is).await;
        assert!(told.starts_with("done"), "{told}");
        assert_eq!(
            archived(&rig, "d", vec![pic("1.png")], as_is).await,
            "skipped Exists"
        );
    }

    #[tokio::test]
    async fn a_file_unlike_its_checksum_is_in_the_archive_once() {
        let rig = rig().await;
        rig.serve("/1.png", b"changed on the server").await;
        let unchecked = |o: &mut JobOptions, _: &mut Item| o.verify_hashes = false;
        let one = || vec![pic("1.png")];
        assert_eq!(archived(&rig, "a", one(), unchecked).await, "done 21");
        assert_eq!(
            archived(&rig, "b", one(), unchecked).await,
            "skipped Exists"
        );
        let all = ["1.png changed on the server"];
        assert_eq!(inside(&rig.out().join("A/z.zip")), all);
    }

    #[tokio::test]
    async fn files_without_a_known_content_and_texts_are_kept_too() {
        let rig = rig().await;
        rig.serve("/p", b"preview").await;
        let preview = |name: &str| entry(name, Some("https://n1.pawchive.pw/p"));
        let text = |t: &str| {
            let mut e = entry("content.txt", None);
            e.text = Some(t.into());
            e
        };
        let as_is = |_: &mut JobOptions, _: &mut Item| {};
        let forced = |_: &mut JobOptions, i: &mut Item| i.force = true;
        let archive = rig.out().join("A/z.zip");
        let first = vec![preview("a_preview.png"), text("old")];
        archived(&rig, "a", first, as_is).await;
        // By its name, when only one has it.
        let same = vec![preview("a_preview.png"), text("new")];
        assert_eq!(
            archived(&rig, "b", same.clone(), as_is).await,
            "skipped Exists"
        );
        assert_eq!(asked_for(&rig).await.len(), 1);
        let twice = vec![preview("a_preview.png"), preview("a_preview.png")];
        assert_eq!(archived(&rig, "c", twice, as_is).await, "skipped Exists");
        // (Two from one address are fetched once.)
        assert_eq!(asked_for(&rig).await.len(), 2);
        // Downloaded again: the same preview is not added, the text is new.
        assert_eq!(archived(&rig, "d", same.clone(), forced).await, "done 10");
        assert_eq!(
            inside(&archive),
            ["a_preview.png preview", "content.txt new"]
        );
        assert_eq!(archived(&rig, "e", same, forced).await, "skipped Exists");
        assert_eq!(
            archived(&rig, "f", vec![text("last")], forced).await,
            "done 11"
        );
        assert_eq!(
            inside(&archive),
            ["a_preview.png preview", "content.txt last"]
        );
    }

    #[tokio::test]
    async fn an_archive_goes_on_with_what_was_already_fetched() {
        let rig = rig().await;
        // Only the second file is served, the first after a short wait.
        Mock::given(method("GET"))
            .and(path("/two"))
            .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "1"))
            .up_to_n_times(1)
            .mount(&rig.server)
            .await;
        rig.serve("/two", b"second").await;
        let mut first = entry("1.png", Some("https://n1.pawchive.pw/one"));
        first.fetched = true;
        queue(
            &rig.core,
            "j",
            vec![zip(
                "z.zip",
                vec![first, entry("2.png", Some("https://n1.pawchive.pw/two"))],
            )],
        );
        let options = rig.core.engine.job("j").unwrap().options;
        let folder = Engine::staging_dir(&options, "j", "z.zip");
        let first = entry("1.png", Some("https://n1.pawchive.pw/one"));
        put(&staged(&folder, &first, "bin"), b"first");
        // Meanwhile others have its place.
        let told = run(&rig.core, "j", "z.zip").await;
        assert!(told.starts_with("failed RateLimited"), "{told}");
        assert_eq!(run(&rig.core, "j", "z.zip").await, "done 11");
        let ItemKind::Zip { entries, parts } = item_of(&rig.core, "j", "z.zip").kind else {
            panic!();
        };
        assert_eq!(parts, 1);
        assert!(entries.iter().all(|e| e.fetched && !e.failed));
    }

    #[tokio::test]
    async fn an_archive_with_no_file_at_all_is_an_error() {
        let rig = rig().await;
        rig.on("/gone", ResponseTemplate::new(404)).await;
        queue(
            &rig.core,
            "j",
            vec![zip(
                "z.zip",
                vec![
                    entry("gone.png", Some("https://n1.pawchive.pw/gone")),
                    entry("content.txt", None),
                ],
            )],
        );
        assert_eq!(
            run(&rig.core, "j", "z.zip").await,
            "failed Network(\"no file of this post could be fetched\")"
        );
        assert!(!rig.out().join("A/z.zip").exists());
        assert!(!rig.out().join(STAGING).join("j/z_zip").exists());
    }

    #[tokio::test]
    async fn disk_trouble_and_cancelling_end_an_archive_and_keep_what_it_has() {
        let rig = rig().await;
        rig.serve("/one", b"first").await;
        rig.on("/busy", ResponseTemplate::new(503)).await;
        let url = |name: &str| format!("https://n1.pawchive.pw/{name}");
        let two = || {
            vec![
                entry("1.png", Some(&url("one"))),
                entry("2.png", Some(&url("busy"))),
            ]
        };
        queue(&rig.core, "disk", vec![zip("z.zip", two())]);
        queue(&rig.core, "stop", vec![zip("z.zip", two())]);
        let options = rig.core.engine.job("disk").unwrap().options;
        // A folder has the name the first file is kept under.
        let staging = Engine::staging_dir(&options, "disk", "z.zip");
        let first = staged(&staging, &two()[0], "bin");
        put(&first.join("in the way"), b"x");
        let failed = run(&rig.core, "disk", "z.zip").await;
        assert!(failed.starts_with("failed Disk"), "{failed}");

        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            run_with(&rig.core, "stop", "z.zip", &cancel).await,
            "failed Cancelled"
        );
        assert!(!rig.out().join("A/z.zip").exists());
        // Nor can one start where the staging folder cannot be made.
        std::fs::remove_dir_all(rig.out().join(STAGING)).unwrap();
        put(&rig.out().join(STAGING), b"in the way");
        let failed = run(&rig.core, "stop", "z.zip").await;
        assert!(failed.starts_with("failed Disk"), "{failed}");
    }

    fn hosted(name: &str, url: &str) -> crate::hosts::HostFile {
        crate::hosts::HostFile {
            name: name.into(),
            url: url.into(),
            size: None,
            folder: String::new(),
            headers: vec![],
            mega: None,
            guessed_name: false,
            ..Default::default()
        }
    }

    /// What a link has, as a host lists it.
    fn listing(files: Vec<crate::hosts::HostFile>) -> crate::hosts::Listing {
        crate::hosts::Listing {
            files,
            ..Default::default()
        }
    }

    async fn save(rig: &Rig, files: Vec<crate::hosts::HostFile>) -> String {
        save_with(rig, files, &CancellationToken::new()).await
    }

    async fn save_with(
        rig: &Rig,
        files: Vec<crate::hosts::HostFile>,
        cancel: &CancellationToken,
    ) -> String {
        save_from(rig, "https://mega.nz/folder/x#k", None, files, cancel).await
    }

    async fn save_from(
        rig: &Rig,
        link: &str,
        sizes: Option<crate::jobs::filter::Sizes>,
        files: Vec<crate::hosts::HostFile>,
        cancel: &CancellationToken,
    ) -> String {
        let mut folder = item(
            "Links",
            ItemKind::Text {
                text: String::new(),
            },
        );
        folder.sizes = sizes;
        let options = options_of(&rig.core);
        match rig
            .core
            .engine
            .save_hosted(
                "job/links",
                link,
                listing(files),
                &folder,
                &options,
                cancel,
                &Progress::new(),
            )
            .await
        {
            Ok(outcome) => told(outcome),
            Err(e) => format!("failed {e:?}"),
        }
    }

    /// A captcha for one file of a list, a file that is gone: the others are
    /// saved, and the first reason is said.
    #[tokio::test]
    async fn a_file_that_is_refused_does_not_keep_the_others_from_coming() {
        let rig = rig().await;
        rig.serve("/2", b"second").await;
        Mock::given(path("/1"))
            .respond_with(ResponseTemplate::new(403))
            .mount(&rig.server)
            .await;
        let url = |n: u32| format!("{}/{n}", rig.server.uri());
        let files = vec![
            hosted("a.txt", &url(1)),
            hosted("gone.txt", &url(3)),
            hosted("b.txt", &url(2)),
        ];
        let said = save(&rig, files).await;
        assert!(said.contains(ONLY_BROWSER), "{said}");
        let saved = rig.out().join("A/Links/b.txt");
        assert_eq!(std::fs::read(saved).unwrap(), b"second");
    }

    /// A file the host would not even give an address for: the others are
    /// saved, and the item is not done without it, unless it is here already.
    #[tokio::test]
    async fn a_file_the_host_keeps_back_fails_the_item_after_the_others() {
        use crate::hosts::HostError;
        let rig = rig().await;
        rig.serve("/1", b"first").await;
        let held = |name: &str, why: HostError| {
            let mut file = hosted(name, "");
            file.refused = Some(why);
            file
        };
        let busy = HostError::Refused("Mega is busy, try later".into());
        let gone = held("gone.txt", HostError::NotFound);
        let first = hosted("a.txt", &format!("{}/1", rig.server.uri()));
        let said = save(&rig, vec![gone.clone(), first.clone()]).await;
        assert_eq!(said, "failed Status(404)");
        assert_eq!(
            std::fs::read(rig.out().join("A/Links/a.txt")).unwrap(),
            b"first"
        );
        // What may work another time is what the item says.
        let said = save(&rig, vec![gone, held("busy.txt", busy), first.clone()]).await;
        assert_eq!(said, "failed Network(\"Mega is busy, try later\")");
        put(&rig.out().join("A/Links/b.txt"), b"here");
        rig.core
            .store
            .own(&rig.out().join("A/Links/b.txt"), "patreon:7:1")
            .unwrap();
        let mut here = held("b.txt", HostError::NotFound);
        here.size = Some(4);
        assert_eq!(save(&rig, vec![here, first]).await, "done 9");
    }

    #[tokio::test]
    async fn files_of_an_outside_link_never_replace_each_other() {
        let rig = rig().await;
        for (at, body) in [("/1", "one"), ("/2", "second"), ("/3", "third!!")] {
            rig.serve(at, body.as_bytes()).await;
        }
        let url = |n: u32| format!("{}/{n}", rig.server.uri());
        let at = |name: &str| rig.out().join("A/Links").join(name);
        // Two of one name, one without a name, one in a sub-folder.
        let mut nameless = hosted("", &url(3));
        nameless.size = Some(7);
        let mut deep = hosted("a.txt", &url(1));
        deep.folder = "sub/../more".into();
        let files = vec![
            hosted("a.txt", &url(1)),
            hosted("a.txt", &url(2)),
            nameless,
            deep,
        ];
        assert_eq!(save(&rig, files.clone()).await, "done 19");
        assert_eq!(std::fs::read(at("a.txt")).unwrap(), b"one");
        assert_eq!(std::fs::read(at("a (1).txt")).unwrap(), b"second");
        assert_eq!(std::fs::read(at("file-3")).unwrap(), b"third!!");
        assert_eq!(std::fs::read(at("sub/more/a.txt")).unwrap(), b"one");
        // Run again: what is there is kept, not fetched.
        rig.server.reset().await;
        assert_eq!(save(&rig, files).await, "done 19");
        assert_eq!(save(&rig, vec![]).await, "skipped Empty");
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            save_with(&rig, vec![hosted("b.txt", &url(1))], &cancel).await,
            "failed Cancelled"
        );
        assert!(!at("b.txt").exists());
    }

    /// A file of the same name but another size is not the one from an
    /// earlier try: the setting for files that exist decides.
    #[tokio::test]
    async fn a_file_that_was_there_is_treated_as_the_settings_say() {
        for (action, first, second) in [
            (ConflictAction::Uniquify, "my own", Some("fetched")),
            (ConflictAction::Skip, "my own", None),
            (ConflictAction::Overwrite, "fetched", None),
        ] {
            let rig = rig().await;
            rig.serve("/1", b"fetched").await;
            let mut settings = rig.core.settings();
            settings.conflict_action = action;
            rig.core.apply_settings(settings).unwrap();
            let at = |name: &str| rig.out().join("A/Links").join(name);
            put(&at("a.txt"), b"my own");
            rig.core.store.own(&at("a.txt"), "patreon:7:1").unwrap();
            let mut file = hosted("a.txt", &format!("{}/1", rig.server.uri()));
            file.size = Some(7);
            // The second time finds the file of the first, and adds none.
            for _ in 0..2 {
                let told = save(&rig, vec![file.clone()]).await;
                let skip = action == ConflictAction::Skip;
                assert_eq!(told, if skip { "skipped Exists" } else { "done 7" });
                assert_eq!(std::fs::read(at("a.txt")).unwrap(), first.as_bytes());
                assert_eq!(
                    std::fs::read_to_string(at("a (1).txt")).ok().as_deref(),
                    second,
                    "{action:?}"
                );
                assert!(!at("a (2).txt").exists());
            }
            // A folder of that name is never in the way.
            std::fs::create_dir_all(at("b.txt")).unwrap();
            let mut other = hosted("b.txt", &format!("{}/1", rig.server.uri()));
            other.size = Some(7);
            assert_eq!(save(&rig, vec![other]).await, "done 7");
            assert_eq!(std::fs::read(at("b (1).txt")).unwrap(), b"fetched");
        }
    }

    /// What a failed link left half done is no start for another link's file
    /// of the same name.
    #[tokio::test]
    async fn a_part_file_is_only_continued_by_its_own_link() {
        let target = Path::new("/a/x.zip");
        let mine = hosted_part_path(target, "https://mega.nz/folder/x#k");
        assert_ne!(mine, hosted_part_path(target, "https://mega.nz/folder/y#k"));
        assert!(mine.to_string_lossy().ends_with(".part"));
        let rig = rig().await;
        rig.serve("/1", b"fetched").await;
        let at = |name: &str| rig.out().join("A/Links").join(name);
        put(&at("a.txt.part"), b"of another");
        let file = hosted("a.txt", &format!("{}/1", rig.server.uri()));
        assert_eq!(save(&rig, vec![file]).await, "done 7");
        assert_eq!(std::fs::read(at("a.txt")).unwrap(), b"fetched");
    }

    /// Two links saved to one folder at the same time never write one file.
    #[tokio::test]
    async fn a_name_another_download_holds_is_not_taken() {
        let rig = rig().await;
        rig.serve("/1", b"fetched").await;
        let at = |name: &str| rig.out().join("A/Links").join(name);
        let holds = |name: &str| {
            let mut state = rig.core.engine.state.lock();
            state.reserved.insert(fold(&at(name)), "job/other".into());
        };
        holds("a.txt");
        let file = hosted("a.txt", &format!("{}/1", rig.server.uri()));
        assert_eq!(save(&rig, vec![file]).await, "done 7");
        assert!(!at("a.txt").exists());
        assert_eq!(std::fs::read(at("a (1).txt")).unwrap(), b"fetched");
        // Its own name is free again, the other one is still held.
        let held = rig.core.engine.state.lock().reserved.clone();
        assert_eq!(held.into_values().collect::<Vec<_>>(), ["job/other"]);
        // Nor when the server names it.
        rig.on(
            "/named",
            ResponseTemplate::new(200)
                .set_body_bytes(b"named".to_vec())
                .insert_header("content-disposition", "attachment; filename=\"n.txt\""),
        )
        .await;
        holds("n.txt");
        let mut named = hosted("guess", &format!("{}/named", rig.server.uri()));
        named.guessed_name = true;
        assert_eq!(save(&rig, vec![named]).await, "done 5");
        assert!(!at("n.txt").exists());
        assert_eq!(std::fs::read(at("n (1).txt")).unwrap(), b"named");
    }

    /// A host that does not say how big a file is: with "replace", a file of
    /// the name is fetched anew, but once only.
    #[tokio::test]
    async fn a_file_of_unknown_size_is_replaced_when_asked() {
        let rig = rig().await;
        rig.serve("/1", b"fetched").await;
        let mut settings = rig.core.settings();
        settings.conflict_action = ConflictAction::Overwrite;
        rig.core.apply_settings(settings).unwrap();
        let at = |name: &str| rig.out().join("A/Links").join(name);
        put(&at("a.txt"), b"my own");
        rig.core.store.own(&at("a.txt"), "patreon:7:1").unwrap();
        let url = |path: &str| format!("{}{path}", rig.server.uri());
        let files = vec![hosted("a.txt", &url("/1")), hosted("b.txt", &url("/2"))];
        assert_eq!(save(&rig, files.clone()).await, "failed Status(404)");
        assert_eq!(std::fs::read(at("a.txt")).unwrap(), b"fetched");
        // Tried again: the first one is there already.
        rig.server.reset().await;
        rig.serve("/2", b"second").await;
        assert_eq!(save(&rig, files).await, "done 13");
        assert_eq!(std::fs::read(at("b.txt")).unwrap(), b"second");
        assert!(rig.core.engine.state.lock().hosted.is_empty());
    }

    /// Several posts of a folder can have the same link, and others a file of
    /// the same name.
    #[tokio::test]
    async fn a_link_that_two_posts_have_is_downloaded_once() {
        let rig = rig().await;
        rig.serve("/1", b"fetched").await;
        rig.serve("/2", b"another").await;
        let options = options_of(&rig.core);
        for (post, link, at, bytes) in [
            ("11", "https://mega.nz/x", "/1", 7),
            ("22", "https://mega.nz/x", "/gone", 7),
            ("33", "https://mega.nz/y", "/2", 7),
        ] {
            let kind = ItemKind::External {
                url: link.into(),
                host: crate::hosts::Host::Mega,
            };
            let mut i = item("Links", kind);
            i.post.post_id = post.into();
            let mut file = hosted("pack.bin", &format!("{}{at}", rig.server.uri()));
            file.size = Some(7);
            let (cancel, progress) = (CancellationToken::new(), Progress::new());
            let engine = &rig.core.engine;
            let done = engine
                .save_hosted(
                    post,
                    link,
                    listing(vec![file]),
                    &i,
                    &options,
                    &cancel,
                    &progress,
                )
                .await;
            assert_eq!(told(done.unwrap()), format!("done {bytes}"));
        }
        let expected = [("pack (1).bin", "another"), ("pack.bin", "fetched")];
        assert_eq!(saved(&rig.out().join("A/Links")), pairs(&expected));
    }

    /// Some hosts do not say how large a file is.
    #[tokio::test]
    async fn a_file_nobody_remembers_is_not_taken_for_one_of_unknown_size() {
        let rig = rig().await;
        rig.serve("/1", b"fetched").await;
        rig.core.settings.write().conflict_action = ConflictAction::Skip;
        let at = |name: &str| rig.out().join("A/Links").join(name);
        put(&at("a.txt"), b"whose?");
        let file = hosted("a.txt", &format!("{}/1", rig.server.uri()));
        assert_eq!(save(&rig, vec![file]).await, "done 7");
        assert_eq!(std::fs::read(at("a.txt")).unwrap(), b"whose?");
        assert_eq!(std::fs::read(at("a (1).txt")).unwrap(), b"fetched");
    }

    /// The first part of a split archive was moved away: its name is not
    /// free as long as the second is there.
    #[tokio::test]
    async fn the_other_parts_of_an_archive_are_not_written_over() {
        let rig = rig().await;
        rig.serve("/one", b"one").await;
        rig.core.settings.write().conflict_action = ConflictAction::Overwrite;
        let second = rig.out().join("A/z (part 2).zip");
        put(&second, b"theirs");
        for (whose, name) in [("patreon:7:9", "z [1].zip"), ("patreon:7:1", "z.zip")] {
            rig.core.store.own(&second, whose).unwrap();
            *rig.core.engine.state.lock() = State::default();
            let url = Some("https://n1.pawchive.pw/one");
            queue(
                &rig.core,
                "j",
                vec![zip("z.zip", vec![entry("1.png", url)])],
            );
            let _ = std::fs::remove_file(rig.out().join("A/z [1].zip"));
            assert!(run(&rig.core, "j", "z.zip").await.starts_with("done"));
            assert!(rig.out().join("A").join(name).is_file(), "{name}");
        }
    }

    /// The size filter is for files behind links as well: by the size the
    /// host says before, or the server with the file.
    #[tokio::test]
    async fn outside_files_of_a_size_not_wanted_stay_out() {
        let rig = rig().await;
        rig.serve("/7", b"fetched").await;
        rig.serve("/3", b"big").await;
        let file = |name: &str, size: Option<u64>, at: &str| {
            let mut file = hosted(name, &format!("{}/{at}", rig.server.uri()));
            file.size = size;
            file
        };
        let sizes = Some(crate::jobs::filter::Sizes { min: 0, max: 5 });
        let get = |files: Vec<crate::hosts::HostFile>| {
            let cancel = CancellationToken::new();
            let rig = &rig;
            async move { save_from(rig, "https://pixeldrain.com/l/x", sizes, files, &cancel).await }
        };
        let large = || vec![file("a.txt", Some(7), "gone"), file("b.txt", None, "7")];
        assert_eq!(get(large()).await, "skipped Size");
        let mut some = large();
        some.push(file("c.txt", Some(3), "3"));
        assert_eq!(get(some.clone()).await, "done 3");
        let saved = std::fs::read_dir(rig.out().join("A/Links")).unwrap();
        let names: Vec<_> = saved.flatten().map(|e| e.file_name()).collect();
        assert_eq!(names, ["c.txt"]);
    }

    // ------------------------------------------------------- outside links

    /// A file of a shared folder, as its host lists it.
    fn shared(rig: &Rig, name: &str, id: &str, at: &str) -> crate::hosts::HostFile {
        let mut file = hosted(name, &format!("{}{at}", rig.server.uri()));
        file.id = id.into();
        file
    }

    /// The item of an outside link of post `post`, in a folder of its own.
    fn link_item_of(post: &str, link: &str) -> Item {
        let kind = ItemKind::External {
            url: link.into(),
            host: crate::hosts::detect(link).unwrap(),
        };
        let mut item = item("l", kind);
        item.post.post_id = post.into();
        item.path = format!("A/p{post}/Links");
        item
    }

    /// Saves what a link has for the item `l` of the job `job`, which is in
    /// the queue.
    async fn save_of(rig: &Rig, job: &str, listing: crate::hosts::Listing) -> String {
        let item = item_of(&rig.core, job, "l");
        let ItemKind::External { url, .. } = &item.kind else {
            panic!("no link")
        };
        let options = rig.core.engine.job(job).unwrap().options;
        let (cancel, progress) = (CancellationToken::new(), Progress::new());
        let me = key(job, "l");
        let engine = &rig.core.engine;
        match engine
            .save_hosted(&me, url, listing, &item, &options, &cancel, &progress)
            .await
        {
            Ok(outcome) => told(outcome),
            Err(e) => format!("failed {e:?}"),
        }
    }

    fn states(rig: &Rig, job: &str) -> Vec<FileState> {
        let files = rig.core.engine.item_files(job, "l");
        files.iter().map(|f| f.file.state).collect()
    }

    fn there(rig: &Rig, below: &str) -> bool {
        rig.out().join(below).is_file()
    }

    /// The type and name rules are for the files behind links as well; files
    /// picked by hand come as they are.
    #[tokio::test]
    async fn the_file_filters_are_for_the_files_behind_links() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let named = ResponseTemplate::new(200)
            .insert_header("content-disposition", "attachment; filename=\"layers.psd\"")
            .set_body_bytes(b"fetched".to_vec());
        rig.on("/named", named).await;
        {
            let mut s = rig.core.settings.write();
            s.filter.skip_extensions = vec!["psd".into()];
            s.filter.file_skip_words = vec!["wip".into()];
            s.categories.insert(FileCategory::Video, false);
        }
        let files = || {
            listing(vec![
                shared(&rig, "a.png", "1", "/f"),
                shared(&rig, "b.psd", "2", "/f"),
                shared(&rig, "c.mp4", "3", "/f"),
                shared(&rig, "wip.png", "4", "/f"),
                // Only the server says what it is called.
                shared(&rig, "", "5", "/named"),
            ])
        };
        use FileState::{Done, LeftOut};
        queue(
            &rig.core,
            "j",
            vec![link_item_of("1", "https://mega.nz/file/x#k")],
        );
        assert_eq!(save_of(&rig, "j", files()).await, "done 7");
        assert_eq!(
            states(&rig, "j"),
            [Done, LeftOut, LeftOut, LeftOut, LeftOut]
        );
        assert_eq!(files_in(&rig.out().join("A/p1/Links")), 1);
        // With files left out the link is through for these filters only.
        let link = "https://mega.nz/file/x#k".to_string();
        let post = "patreon:7:1";
        let same = options_of(&rig.core).link_mark(None, &[]);
        assert!(rig.core.store.outside_complete(post, &[&link], &same, 0));
        assert!(!rig.core.store.outside_complete(post, &[&link], "", 0));

        let mut picked = link_item_of("2", "https://mega.nz/file/x#k");
        picked.shared.pick = Some(vec!["2".into(), "3".into()]);
        picked.sizes = Some(crate::jobs::filter::Sizes { min: 0, max: 1 });
        queue(&rig.core, "p", vec![picked]);
        assert_eq!(save_of(&rig, "p", files()).await, "done 14");
        assert!(there(&rig, "A/p2/Links/b.psd") && there(&rig, "A/p2/Links/c.mp4"));
        assert_eq!(files_in(&rig.out().join("A/p2/Links")), 2);

        // All of them left out: said, and nothing made.
        rig.core.settings.write().filter.extensions = vec!["zip".into()];
        queue(
            &rig.core,
            "n",
            vec![link_item_of("3", "https://mega.nz/file/y#k")],
        );
        let outcome = save_of(&rig, "n", listing(vec![shared(&rig, "a.png", "9", "/f")])).await;
        assert_eq!(outcome, "skipped LeftOut");
        // A folder of Dropbox is one ZIP: what is in it is not told.
        rig.core.settings.write().filter.extensions = vec!["png".into()];
        let dropbox = "https://www.dropbox.com/scl/fo/a/b?rlkey=k";
        queue(&rig.core, "d", vec![link_item_of("4", dropbox)]);
        let mut zip = shared(&rig, "b.zip", "folder", "/f");
        zip.guessed_name = true;
        assert_eq!(save_of(&rig, "d", listing(vec![zip])).await, "done 7");
    }

    /// A folder linked under many posts is fetched once, and what was deleted
    /// is fetched again.
    #[tokio::test]
    async fn a_share_is_fetched_once_and_again_when_it_was_deleted() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let asked = || async { rig.server.received_requests().await.unwrap().len() };
        let link = "https://mega.nz/file/x#k".to_string();
        let files = || listing(vec![shared(&rig, "a.png", "1", "/f")]);
        for post in ["1", "2", "3", "4"] {
            queue(&rig.core, post, vec![link_item_of(post, &link)]);
        }
        assert_eq!(save_of(&rig, "1", files()).await, "done 7");
        assert_eq!(save_of(&rig, "2", files()).await, "skipped Duplicate");
        assert_eq!(asked().await, 1);
        assert_eq!(states(&rig, "2"), [FileState::Saved]);
        assert!(!there(&rig, "A/p2/Links/a.png"));
        for post in ["1", "2"] {
            let post = format!("patreon:7:{post}");
            assert!(rig.core.store.outside_complete(&post, &[&link], "", 0));
        }
        // Its own post finds it where it is.
        assert_eq!(save_of(&rig, "1", files()).await, "done 7");
        assert_eq!(asked().await, 1);
        // Deleted: fetched again, into the folder of the post that asks.
        std::fs::remove_file(rig.out().join("A/p1/Links/a.png")).unwrap();
        assert!(!rig
            .core
            .store
            .outside_complete("patreon:7:2", &[&link], "", 0));
        assert_eq!(save_of(&rig, "2", files()).await, "done 7");
        assert!(there(&rig, "A/p2/Links/a.png"));
        assert_eq!(asked().await, 2);
        // With complete folders every post has it, copied, not fetched.
        let mut options = options_of(&rig.core);
        options.complete_folders = true;
        rig.core.engine.state.lock().jobs[2].options = options;
        assert_eq!(save_of(&rig, "3", files()).await, "done 7");
        assert!(there(&rig, "A/p3/Links/a.png"));
        assert_eq!(asked().await, 2);
        // Asked not to skip what was downloaded: fetched.
        let mut options = options_of(&rig.core);
        options.skip_downloaded = false;
        rig.core.engine.state.lock().jobs[3].options = options;
        assert_eq!(save_of(&rig, "4", files()).await, "done 7");
        assert_eq!(asked().await, 3);
    }

    /// The address of a Dropbox or plain link can be filled anew, so what it
    /// gave counts for the other posts of the same download only.
    #[tokio::test]
    async fn a_dropbox_share_is_looked_at_again_by_a_later_download() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let link = "https://www.dropbox.com/scl/fo/a/b?rlkey=k";
        let files = || listing(vec![shared(&rig, "b.zip", "folder", "/f")]);
        for post in ["1", "2", "3"] {
            queue(&rig.core, post, vec![link_item_of(post, link)]);
        }
        assert_eq!(save_of(&rig, "1", files()).await, "done 7");
        assert_eq!(save_of(&rig, "2", files()).await, "skipped Duplicate");
        rig.core.engine.state.lock().jobs[2].created_at = now_ms() + 1000;
        assert_eq!(save_of(&rig, "3", files()).await, "done 7");
        assert!(there(&rig, "A/p3/Links/b.zip"));
    }

    /// A file left out because another has its name is not had: once that one
    /// is gone the link is looked at again, and it is never taken for it.
    #[tokio::test]
    async fn a_link_with_a_name_in_the_way_is_looked_at_again_once_it_is_free() {
        let rig = rig().await;
        rig.serve("/1", b"fetched").await;
        rig.core.settings.write().conflict_action = ConflictAction::Skip;
        let store = &rig.core.store;
        let other = rig.out().join("A/Links/a.txt");
        put(&other, b"else");
        store.own(&other, "patreon:7:1").unwrap();
        // (What else is noted there stays.)
        store
            .record_outside("patreon:7:9", "l", "Mega:old", &other, 4, 1)
            .unwrap();
        let mut file = shared(&rig, "a.txt", "1", "/1");
        file.size = Some(7);
        let link = "https://mega.nz/folder/x#k".to_string();
        let through = || store.outside_complete("patreon:7:1", &[&link], "", 0);
        assert_eq!(save(&rig, vec![file.clone()]).await, "skipped Exists");
        assert!(through());
        assert!(store.outside_places("Mega:1").is_empty());
        assert_eq!(store.outside_places("Mega:old").len(), 1);
        std::fs::remove_file(&other).unwrap();
        assert!(!through());
        assert_eq!(save(&rig, vec![file]).await, "done 7");
        assert_eq!(std::fs::read(&other).unwrap(), b"fetched");
        assert!(through());
    }

    /// The download folder moved by hand: the link is looked at once, its file
    /// is found by name where the folder is now, and is not fetched again.
    #[tokio::test]
    async fn a_file_of_a_link_is_found_again_after_the_folder_was_moved() {
        let rig = rig().await;
        rig.serve("/1", b"fetched").await;
        let files = || {
            let mut file = shared(&rig, "a.txt", "1", "/1");
            file.size = Some(7);
            vec![file]
        };
        let link = "https://mega.nz/folder/x#k".to_string();
        let store = &rig.core.store;
        let through = || store.outside_complete("patreon:7:1", &[&link], "", 0);
        assert_eq!(save(&rig, files()).await, "done 7");
        let moved = rig.dir.path().join("moved");
        std::fs::rename(rig.out(), &moved).unwrap();
        rig.core.settings.write().download_dir = moved.to_string_lossy().into_owned();
        assert!(!through());
        // (Nothing answers any more: whatever is asked for would fail.)
        rig.server.reset().await;
        assert_eq!(save(&rig, files()).await, "done 7");
        assert!(through());
        assert_eq!(
            saved(&moved.join("A/Links")),
            pairs(&[("a.txt", "fetched")])
        );
        let at = &store.outside_places("Mega:1")[0].path;
        assert!(Path::new(at).starts_with(&moved), "{at}");
    }

    /// A record that takes no change does not stop a download, and says so.
    #[tokio::test]
    async fn a_link_is_saved_though_nothing_can_be_noted_of_it() {
        let rig = rig().await;
        rig.core.settings.write().conflict_action = ConflictAction::Skip;
        let other = rig.out().join("A/Links/a.txt");
        put(&other, b"else");
        rig.core.store.own(&other, "patreon:7:1").unwrap();
        let mut file = shared(&rig, "a.txt", "1", "/1");
        file.size = Some(7);
        assert_eq!(save(&rig, vec![file.clone()]).await, "skipped Exists");
        // (A locked link with nothing to open it asks no host.)
        let (shut, _) = crate::hosts::mega::locked_link(false, "hunter2", false);
        rig.core
            .store
            .record_link("patreon:7:1", &shut, "", 0, 1)
            .unwrap();
        rig.core.store.refuse("outside");
        assert_eq!(save(&rig, vec![file]).await, "skipped Exists");
        let (cancel, progress) = (CancellationToken::new(), Progress::new());
        let (item, options) = (link_item_of("1", &shut), options_of(&rig.core));
        let engine = &rig.core.engine;
        let asked = engine.run_external("job", &item, &shut, &options, &cancel, &progress);
        assert!(asked.await.is_err());
        let said: Vec<_> = rig
            .core
            .log
            .entries()
            .into_iter()
            .map(|e| e.message)
            .collect();
        for what in [
            "Could not forget an outside link",
            "Could not remember an outside file",
            "Could not remember an outside link",
        ] {
            assert!(said.iter().any(|m| m == what), "{what}: {said:?}");
        }
    }

    /// Of a Dropbox or plain link no size is told: asked for again, or to be
    /// replaced, what was saved before says nothing and the file is fetched.
    #[tokio::test]
    async fn a_file_without_a_size_is_fetched_when_asked_for_again() {
        let link = "https://www.dropbox.com/scl/fi/a/b.bin?rlkey=k";
        for action in [
            ConflictAction::Skip,
            ConflictAction::Uniquify,
            ConflictAction::Overwrite,
        ] {
            let rig = rig().await;
            rig.core.settings.write().conflict_action = action;
            let overwrite = action == ConflictAction::Overwrite;
            let files = || listing(vec![shared(&rig, "b.bin", "b", "/f")]);
            let at = |name: &str| rig.out().join("A/p1/Links").join(name);
            let ask = |job: &'static str, again: bool| {
                queue(&rig.core, job, vec![link_item_of("1", link)]);
                let mut state = rig.core.engine.state.lock();
                let job = state.jobs.iter_mut().find(|j| j.id == job).unwrap();
                job.created_at = now_ms() + 1;
                job.options.skip_downloaded = !again;
            };
            // Each step a millisecond after the one before.
            let later = || std::thread::sleep(Duration::from_millis(3));
            rig.serve("/f", b"old").await;
            ask("first", false);
            assert_eq!(save_of(&rig, "first", files()).await, "done 3");
            // Asked for again while the link holds the same: no second file.
            later();
            ask("same", true);
            assert_eq!(save_of(&rig, "same", files()).await, "done 3");
            assert_eq!(rig.server.received_requests().await.unwrap().len(), 2);
            assert_eq!(files_in(&at("")), 1, "{action:?}");
            rig.server.reset().await;
            rig.serve("/f", b"newer").await;
            later();
            ask("again", true);
            assert_eq!(save_of(&rig, "again", files()).await, "done 5");
            let now = saved(&at(""));
            let expected = match overwrite {
                true => pairs(&[("b.bin", "newer")]),
                false => pairs(&[("b (1).bin", "newer"), ("b.bin", "old")]),
            };
            assert_eq!(now, expected, "{action:?}");
            // Another try of the same download asks for nothing.
            rig.server.reset().await;
            assert_eq!(save_of(&rig, "again", files()).await, "done 5");
            assert_eq!(saved(&at("")), expected, "{action:?}");
            // A download that skips what it has keeps it, but with
            // "Overwrite" the file is fetched.
            rig.serve("/f", b"newest!").await;
            later();
            ask("plain", false);
            let told = save_of(&rig, "plain", files()).await;
            let requests = rig.server.received_requests().await.unwrap().len();
            assert_eq!(requests, usize::from(overwrite), "{action:?}");
            assert_eq!(told, if overwrite { "done 7" } else { "done 5" });
        }
    }

    /// An unpacked and deleted Dropbox folder is fetched again when asked
    /// for, also when an earlier version had noted it.
    #[tokio::test]
    async fn an_unpacked_dropbox_folder_is_fetched_when_asked_for_again() {
        let rig = rig().await;
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("x.txt", options).unwrap();
        std::io::Write::write_all(&mut writer, b"x").unwrap();
        let body = writer.finish().unwrap().into_inner();
        rig.serve("/f", &body).await;
        rig.core.settings.write().extract_archives = "delete".into();
        let link = "https://www.dropbox.com/scl/fo/a/b?rlkey=k";
        let files = || listing(vec![shared(&rig, "b.zip", "folder", "/f")]);
        let ask = |job: &str| {
            queue(&rig.core, job, vec![link_item_of("1", link)]);
            let mut state = rig.core.engine.state.lock();
            let job = state.jobs.iter_mut().find(|j| j.id == job).unwrap();
            job.created_at = now_ms() + 1;
            job.options.extract_archives = "delete".into();
            job.options.skip_downloaded = false;
        };
        ask("first");
        assert!(save_of(&rig, "first", files()).await.starts_with("done"));
        assert!(there(&rig, "A/p1/Links/b/x.txt"));
        rig.core
            .store
            .record_texts("patreon:7:1", &["outside"])
            .unwrap();
        std::thread::sleep(Duration::from_millis(3));
        ask("again");
        assert!(save_of(&rig, "again", files()).await.starts_with("done"));
        assert_eq!(rig.server.received_requests().await.unwrap().len(), 2);
    }

    /// Posts whose own files are all there still fetch what is gone of their
    /// links.
    #[tokio::test]
    async fn a_deleted_file_of_a_link_is_planned_again_with_its_post() {
        let rig = rig().await;
        let link = "https://mega.nz/folder/x#k";
        let own = rig.out().join("own.png");
        put(&own, b"own");
        rig.core
            .store
            .record_file(&"a".repeat(64), "patreon:7:1", &own.to_string_lossy(), 1)
            .unwrap();
        let mut made = post("7", "1", "Set");
        made.links = vec![link.into(), "https://gofile.io/d/abc".into()];
        made.files = vec![serde_json::from_value(json!({
            "index": 1, "role": "file", "name": "own.png", "ext": "png",
            "hash": "a".repeat(64), "path": "/aa/bb/own.png", "url": null,
            "thumbnailUrl": null, "previewOnly": false, "category": "image",
        }))
        .unwrap()];
        rig.core.settings.write().download_outside_links = true;
        rig.core
            .store
            .record_texts("patreon:7:1", &["outside"])
            .unwrap();
        let links_of = || {
            let id = rig
                .core
                .engine
                .create(posts_request(None, vec![made.clone()]));
            let job = rig.core.engine.job(&id).unwrap();
            // (Out of the list again, so the next one is a new download.)
            rig.core.engine.act(&id, JobAction::Remove);
            let links = job
                .items
                .iter()
                .filter(|i| matches!(i.kind, ItemKind::External { .. }));
            links.count()
        };
        // Saved by an older version: nothing says which files that were.
        assert_eq!(links_of(), 1);
        let file = rig.out().join("linked.png");
        put(&file, b"linked");
        rig.core
            .store
            .record_outside("patreon:7:1", link, "Mega:1", &file, 6, 1)
            .unwrap();
        rig.core
            .store
            .record_link("patreon:7:1", link, "", 0, 1)
            .unwrap();
        assert_eq!(links_of(), 0);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(links_of(), 1);
    }

    /// A link that only a browser opens is listed and counted.
    #[tokio::test]
    async fn links_that_need_a_browser_are_listed_in_the_download() {
        let rig = rig().await;
        {
            let mut s = rig.core.settings.write();
            (s.download_outside_links, s.save_links) = (true, false);
        }
        let mut made = post("7", "1", "Set");
        made.content_html = String::new();
        made.links = vec!["https://gofile.io/d/abc".into()];
        let id = rig.core.engine.create(posts_request(None, vec![made]));
        let job = rig.core.engine.job(&id).unwrap();
        assert_eq!(job.status, JobStatus::Done);
        let stats = compute_stats(&job.items);
        assert_eq!((stats.browser, stats.skipped, stats.total), (1, 1, 1));
        let items = rig.core.engine.items(&id);
        assert_eq!(items[0].kind, "browser");
        assert_eq!(items[0].link.as_deref(), Some("https://gofile.io/d/abc"));
        // Tried again, it is still one for the browser.
        assert_eq!(run(&rig.core, &id, &items[0].id).await, "skipped Browser");
    }

    /// A folder with more than can be listed: what was listed is saved, and
    /// the download does not say it is complete.
    #[tokio::test]
    async fn a_folder_that_was_cut_short_is_not_reported_as_done() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let link = "https://mega.nz/file/x#k".to_string();
        queue(&rig.core, "j", vec![link_item_of("1", &link)]);
        let mut cut = listing(vec![shared(&rig, "a.png", "1", "/f")]);
        cut.cut = true;
        assert_eq!(
            save_of(&rig, "j", cut).await,
            format!("failed Unusable({CUT:?})")
        );
        assert!(there(&rig, "A/p1/Links/a.png"));
        // Looked at again after some days, not with every download.
        assert!(through(&rig, &link, now_ms()));
        assert!(!through(&rig, &link, now_ms() + LOOK_AGAIN_MS + 1));
        // An empty listing that was cut is no empty share.
        let empty = crate::hosts::Listing {
            cut: true,
            ..Default::default()
        };
        assert!(save_of(&rig, "j", empty)
            .await
            .starts_with("failed Unusable"));
    }

    /// Runs an item of a job and settles it, as the engine would.
    async fn turn(rig: &Rig, job: &str, id: &str) -> String {
        let item = item_of(&rig.core, job, id);
        let options = rig.core.engine.job(job).unwrap().options;
        let (cancel, progress) = (CancellationToken::new(), Progress::new());
        let engine = &rig.core.engine;
        let outcome = engine
            .run_item(job, &item, &options, &cancel, &progress)
            .await;
        let said = match &outcome {
            Outcome::Done { bytes, .. } => format!("done {bytes}"),
            Outcome::Skipped(reason) => format!("skipped {reason:?}"),
            Outcome::Failed(error) => format!("failed {error:?}"),
        };
        engine.settle(job, id, outcome);
        said
    }

    /// Whether the link of post 1 is through, for a download that leaves
    /// nothing out.
    fn through(rig: &Rig, link: &str, at: i64) -> bool {
        let link = link.to_string();
        rig.core
            .store
            .outside_complete("patreon:7:1", &[&link], "", at)
    }

    /// One dead file says nothing about the rest of its link.
    #[tokio::test]
    async fn one_dead_file_does_not_mark_a_link_as_had() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        rig.on("/shy", ResponseTemplate::new(403)).await;
        rig.on("/busy", ResponseTemplate::new(500)).await;
        let link = "https://mega.nz/folder/x#k";
        queue(&rig.core, "j", vec![link_item_of("1", link)]);
        let gone = || shared(&rig, "gone.png", "1", "/gone");
        let had = || shared(&rig, "a.png", "2", "/f");
        let with = |more| listing(vec![gone(), more, had()]);

        // One for the browser: that is what is said, and looked at again later.
        let files = with(shared(&rig, "shy.png", "3", "/shy"));
        let said = save_of(&rig, "j", files).await;
        assert_eq!(said, format!("failed Unusable({ONLY_BROWSER:?})"));
        assert!(through(&rig, link, now_ms()));
        assert!(!through(&rig, link, now_ms() + LOOK_AGAIN_MS + 1));

        // One that may work at once: nothing is noted of the link.
        rig.core.store.forget_link("patreon:7:1", link).unwrap();
        let files = with(shared(&rig, "busy.png", "4", "/busy"));
        assert_eq!(save_of(&rig, "j", files).await, "failed Status(500)");
        assert!(!rig.core.store.has_link("patreon:7:1", link));

        // A folder cut short says so, not that a file is gone.
        let mut cut = with(had());
        cut.cut = true;
        let said = save_of(&rig, "j", cut).await;
        assert_eq!(said, format!("failed Unusable({CUT:?})"));

        // Only when all that is missing is gone is the link through for good.
        let files = listing(vec![gone(), had()]);
        assert_eq!(save_of(&rig, "j", files).await, "failed Status(404)");
        assert!(through(&rig, link, i64::MAX - 1));
    }

    /// Drive allows two files of one name in a folder: neither is ever taken
    /// for the other.
    #[tokio::test]
    async fn two_files_of_one_name_are_never_taken_for_each_other() {
        let rig = rig().await;
        rig.serve("/1", b"one").await;
        rig.serve("/2", b"three").await;
        let link = "https://mega.nz/folder/x#k";
        let image = |id: &str, at: &str| shared(&rig, "image.png", id, at);
        let both = || listing(vec![image("1", "/1"), image("2", "/2")]);
        let read = |name: &str| std::fs::read(rig.out().join("A/p1/Links").join(name)).unwrap();

        // Only the second is picked: the name of the first stays free for it.
        let mut picked = link_item_of("1", link);
        picked.shared.pick = Some(vec!["2".into()]);
        queue(&rig.core, "a", vec![picked]);
        assert_eq!(save_of(&rig, "a", both()).await, "done 5");
        assert_eq!(read("image (1).png"), b"three");
        queue(&rig.core, "b", vec![link_item_of("1", link)]);
        assert_eq!(save_of(&rig, "b", both()).await, "done 8");
        assert_eq!(states(&rig, "b"), [FileState::Done, FileState::Saved]);
        assert_eq!(read("image.png"), b"one");

        // Saved while it was alone, then another is listed before it.
        let link = "https://mega.nz/folder/y#k";
        queue(&rig.core, "c", vec![link_item_of("2", link)]);
        let alone = listing(vec![image("4", "/2")]);
        assert_eq!(save_of(&rig, "c", alone).await, "done 5");
        let two = listing(vec![image("3", "/1"), image("4", "/2")]);
        assert_eq!(save_of(&rig, "c", two).await, "done 8");
        assert_eq!(states(&rig, "c"), [FileState::Done, FileState::Saved]);
        assert!(there(&rig, "A/p2/Links/image (1).png"));

        // Uploaded anew under its name: the old one is not taken for it.
        rig.core.engine.state.lock().jobs[2].options.conflict_action = ConflictAction::Uniquify;
        let again = listing(vec![image("5", "/1")]);
        assert_eq!(save_of(&rig, "c", again).await, "done 3");
        assert_eq!(states(&rig, "c"), [FileState::Done]);
        assert!(there(&rig, "A/p2/Links/image (2).png"));
    }

    /// A post with its own files all there and one link.
    fn post_with_link(rig: &Rig, link: &str) -> Post {
        let own = rig.out().join("own.jpg");
        put(&own, b"own");
        rig.core
            .store
            .record_file(&"a".repeat(64), "patreon:7:1", &own.to_string_lossy(), 1)
            .unwrap();
        let mut made = post("7", "1", "Set");
        made.links = vec![link.into()];
        made.files = vec![serde_json::from_value(json!({
            "index": 1, "role": "file", "name": "own.jpg", "ext": "jpg",
            "hash": "a".repeat(64), "path": "/aa/bb/own.jpg", "url": null,
            "thumbnailUrl": null, "previewOnly": false, "category": "image",
        }))
        .unwrap()];
        rig.core.settings.write().download_outside_links = true;
        made
    }

    /// Downloads the post again: the job and the item of its link, if any.
    fn download(rig: &Rig, made: &Post) -> (String, Option<String>) {
        let engine = &rig.core.engine;
        let id = engine.create(posts_request(None, vec![made.clone()]));
        let items = engine.job(&id).unwrap().items;
        let link = items
            .iter()
            .find(|i| matches!(i.kind, ItemKind::External { .. }));
        (id, link.map(|i| i.id.clone()))
    }

    /// A link that cannot work is tried once, not with every download.
    #[tokio::test]
    async fn a_link_that_cannot_work_is_not_asked_about_at_every_download() {
        let rig = rig().await;
        let (link, _) = crate::hosts::mega::locked_link(true, "hunter2", false);
        let made = post_with_link(&rig, &link);
        let (job, item) = download(&rig, &made);
        let said = turn(&rig, &job, &item.clone().unwrap()).await;
        assert_eq!(said, format!("failed Unusable({NEEDS_PASSWORD:?})"));
        rig.core.engine.act(&job, JobAction::Remove);
        let (job, item) = download(&rig, &made);
        assert_eq!(item, None);
        rig.core.engine.act(&job, JobAction::Remove);
    }

    /// The links of a download of the post: where each points and how it is.
    fn links_in(rig: &Rig, job: &str) -> Vec<(String, ItemStatus, Option<SkipReason>)> {
        let items = rig.core.engine.job(job).unwrap().items.into_iter();
        items
            .filter_map(|i| match i.kind {
                ItemKind::External { url, .. } => Some((url, i.status, i.skip_reason)),
                _ => None,
            })
            .collect()
    }

    /// A deleted file whose link has died since, or has it no more, is asked
    /// about once, not with every download.
    #[tokio::test]
    async fn a_deleted_file_that_cannot_be_had_again_is_asked_about_once() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let link = "https://mega.nz/folder/x#k";
        let made = post_with_link(&rig, link);
        let files = |name: &str, id: &str, at: &str| listing(vec![shared(&rig, name, id, at)]);
        let download_is = |expected: &'static str| {
            let (rig, made) = (&rig, &made);
            async move {
                let (job, item) = download(rig, made);
                assert_eq!(turn(rig, &job, &item.expect(expected)).await, expected);
                rig.core.engine.act(&job, JobAction::Remove);
            }
        };
        let not_asked = || {
            let (job, item) = download(&rig, &made);
            assert_eq!(item, None);
            rig.core.engine.act(&job, JobAction::Remove);
        };
        let delete = |id: &str| {
            let places = rig.core.store.outside_places(id);
            std::fs::remove_file(&places[0].path).unwrap();
        };
        rig.core
            .engine
            .listings
            .keep(link, &files("a.png", "1", "/f"));
        download_is("done 7").await;
        // Gone from the host, too.
        delete("Mega:1");
        rig.core
            .engine
            .listings
            .keep(link, &files("a.png", "1", "/gone"));
        download_is("failed Status(404)").await;
        not_asked();
        assert!(rig.core.store.outside_places("Mega:1").is_empty());

        // The creator took that one file out of a share that still works.
        rig.core.store.forget_link("patreon:7:1", link).unwrap();
        rig.core
            .engine
            .listings
            .keep(link, &files("b.png", "2", "/f"));
        download_is("done 7").await;
        delete("Mega:2");
        rig.core
            .engine
            .listings
            .keep(link, &files("c.png", "3", "/f"));
        download_is("done 7").await;
        not_asked();

        // A link that is locked now and opens with no password the post has.
        let (locked, _) = crate::hosts::mega::locked_link(true, "hunter2", false);
        let made = post_with_link(&rig, &locked);
        let file = rig.out().join("locked.png");
        put(&file, b"linked");
        let store = &rig.core.store;
        store
            .record_outside("patreon:7:1", &locked, "Mega:9", &file, 6, 1)
            .unwrap();
        std::fs::remove_file(&file).unwrap();
        let (job, item) = download(&rig, &made);
        let said = turn(&rig, &job, &item.unwrap()).await;
        assert_eq!(said, format!("failed Unusable({NEEDS_PASSWORD:?})"));
        rig.core.engine.act(&job, JobAction::Remove);
        assert_eq!(download(&rig, &made).1, None);
    }

    /// A post that is nothing but its links is not asked about again either,
    /// and each link goes by itself.
    #[tokio::test]
    async fn a_post_of_nothing_but_links_is_asked_about_only_for_what_is_open() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let had = "https://mega.nz/folder/x#k".to_string();
        let (dead, _) = crate::hosts::mega::locked_link(true, "hunter2", false);
        {
            let mut s = rig.core.settings.write();
            (s.download_outside_links, s.save_links) = (true, false);
        }
        let mut made = post("7", "1", "Set");
        made.content_html = String::new();
        made.links = vec![had.clone(), dead.clone()];
        let download = |indexes: Option<Vec<u32>>| {
            let mut request = posts_request(None, vec![made.clone()]);
            if let JobRequest::Posts { posts, .. } = &mut request {
                posts[0].file_indexes = indexes;
            }
            rig.core.engine.create(request)
        };
        let remove = |job: &str| rig.core.engine.act(job, JobAction::Remove);
        let files = || listing(vec![shared(&rig, "a.png", "1", "/f")]);
        rig.core.engine.listings.keep(&had, &files());
        let job = download(None);
        let items = rig.core.engine.job(&job).unwrap().items.into_iter();
        let items = items.filter(|i| matches!(i.kind, ItemKind::External { .. }));
        let ids: Vec<_> = items.map(|i| i.id).collect();
        assert_eq!(turn(&rig, &job, &ids[0]).await, "done 7");
        let said = turn(&rig, &job, &ids[1]).await;
        assert_eq!(said, format!("failed Unusable({NEEDS_PASSWORD:?})"));
        remove(&job);

        // Again: nothing is asked. What was had is listed as had already.
        let job = download(None);
        let saved = (ItemStatus::Skipped, Some(SkipReason::Duplicate));
        assert_eq!(links_in(&rig, &job), [(had.clone(), saved.0, saved.1)]);
        assert_eq!(rig.core.engine.job(&job).unwrap().status, JobStatus::Done);
        remove(&job);
        // Its file deleted: that link is asked about, the dead one is not.
        std::fs::remove_file(&rig.core.store.outside_places("Mega:1")[0].path).unwrap();
        let job = download(None);
        let open = (had.clone(), ItemStatus::Pending, None);
        assert_eq!(links_in(&rig, &job), std::slice::from_ref(&open));
        remove(&job);
        // Asked for by hand, all of them are looked at.
        let job = download(Some(vec![]));
        assert_eq!(links_in(&rig, &job).len(), 2);
        remove(&job);
        // So they are when what was downloaded is not to be skipped.
        rig.core.settings.write().skip_downloaded = false;
        let job = download(None);
        assert_eq!(links_in(&rig, &job).len(), 2);
    }

    /// A Dropbox link that answers with a page, or a Drive file that is not
    /// shared, fails once and is then left alone for a while.
    #[tokio::test]
    async fn a_page_instead_of_the_file_is_not_asked_for_at_every_download() {
        let rig = rig().await;
        let page = ResponseTemplate::new(200).set_body_raw("<html>", "text/html");
        rig.on("/page", page).await;
        for (link, why) in [
            ("https://www.dropbox.com/s/abc/a.png?dl=0", DROPBOX_PAGE),
            (
                "https://drive.google.com/file/d/1AbCdEfGhIjK/view",
                DRIVE_REFUSED,
            ),
        ] {
            let made = post_with_link(&rig, link);
            let files = listing(vec![shared(&rig, "a.png", "1", "/page")]);
            rig.core.engine.listings.keep(link, &files);
            let (job, item) = download(&rig, &made);
            let said = turn(&rig, &job, &item.unwrap()).await;
            assert_eq!(said, format!("failed Host({why:?})"));
            rig.core.engine.act(&job, JobAction::Remove);
            let (job, item) = download(&rig, &made);
            assert_eq!(item, None, "{link}");
            rig.core.engine.act(&job, JobAction::Remove);
        }
    }

    /// A host that refuses one file after another is not asked for them all.
    #[tokio::test]
    async fn a_host_that_keeps_refusing_is_not_asked_for_every_file() {
        let rig = rig().await;
        let page = ResponseTemplate::new(200).set_body_raw("<html>", "text/html");
        rig.on("/page", page).await;
        rig.on("/shy", ResponseTemplate::new(403)).await;
        let link = "https://drive.google.com/drive/folders/1AbCdEfGhIjK";
        for (job, at) in [("1", "/page"), ("2", "/shy")] {
            queue(&rig.core, job, vec![link_item_of(job, link)]);
            let file = |n: u32| shared(&rig, &format!("{n}.png"), &format!("{job}-{n}"), at);
            let files = listing((0..REFUSED_AFTER + 3).map(file).collect());
            let before = rig.server.received_requests().await.unwrap().len();
            assert!(save_of(&rig, job, files).await.starts_with("failed"));
            let asked = rig.server.received_requests().await.unwrap().len() - before;
            assert_eq!(asked, REFUSED_AFTER as usize, "{at}");
            let not_tried = states(&rig, job).into_iter();
            let not_tried = not_tried.filter(|s| *s == FileState::Waiting).count();
            assert_eq!(not_tried, 3, "{at}");
        }
    }

    /// A file that failed and is left out while the others still come does
    /// not leave its item failed.
    #[tokio::test]
    async fn a_failed_file_left_out_while_the_others_come_does_not_fail_the_item() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        rig.on("/shy", ResponseTemplate::new(403)).await;
        let slow = ResponseTemplate::new(200)
            .set_body_bytes(b"slow".to_vec())
            .set_delay(Duration::from_secs(1));
        rig.on("/slow", slow).await;
        rig.on("/busy", ResponseTemplate::new(500)).await;
        rig.core.settings.write().max_retries = 0;
        // Leaves out the failed file once the one after it is being asked for.
        let skip_while = |job: &'static str, id: &'static str, at: &'static str| {
            let (engine, server) = (&rig.core.engine, &rig.server);
            async move {
                asked(server, at, 1).await;
                engine.skip_file(job, "l", id);
            }
        };
        let link = "https://mega.nz/folder/x#k";
        queue(&rig.core, "j", vec![link_item_of("1", link)]);
        rig.core.engine.state.lock().jobs[0].items[0].status = ItemStatus::Active;
        let files = listing(vec![
            shared(&rig, "a.png", "1", "/shy"),
            shared(&rig, "b.png", "2", "/slow"),
        ]);
        rig.core.engine.listings.keep(link, &files);
        let (said, ()) = tokio::join!(turn(&rig, "j", "l"), skip_while("j", "1", "/slow"));
        assert_eq!(said, "done 4");
        assert_eq!(item_of(&rig.core, "j", "l").status, ItemStatus::Done);
        assert_eq!(states(&rig, "j"), [FileState::LeftOut, FileState::Done]);
        // The link is through for that choice only.
        assert!(!through(&rig, link, now_ms()));
    }

    /// Links with files the filters leave out are not listed again until the
    /// filters change.
    #[tokio::test]
    async fn a_link_with_filtered_files_is_listed_again_only_for_other_filters() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let link = "https://mega.nz/folder/x#k";
        let made = post_with_link(&rig, link);
        let skip = |ext: &[&str]| {
            let ext = ext.iter().map(|e| e.to_string()).collect();
            rig.core.settings.write().filter.skip_extensions = ext;
        };
        let keep = || {
            let files = listing(vec![
                shared(&rig, "a.png", "1", "/f"),
                shared(&rig, "b.psd", "2", "/f"),
            ]);
            rig.core.engine.listings.keep(link, &files);
        };
        // What a download of the post does: its link's item, if it has one.
        let downloaded = |expected: Option<&'static str>| {
            let (rig, made) = (&rig, &made);
            async move {
                let (job, item) = download(rig, made);
                assert_eq!(
                    item.is_some(),
                    expected.is_some(),
                    "{expected:?} {item:?} {:?}",
                    rig.core.store.texts_of("patreon:7:1")
                );
                if let (Some(item), Some(expected)) = (item, expected) {
                    assert_eq!(turn(rig, &job, &item).await, expected);
                }
                rig.core.engine.act(&job, JobAction::Remove);
            }
        };
        // All left out, then the same filters again.
        skip(&["png", "psd"]);
        keep();
        downloaded(Some("skipped LeftOut")).await;
        downloaded(None).await;
        // Other filters: looked at again, once.
        skip(&["psd"]);
        keep();
        downloaded(Some("done 7")).await;
        downloaded(None).await;
        skip(&[]);
        keep();
        downloaded(Some("done 14")).await;
        // With all of it had, no filter makes a difference.
        skip(&["psd"]);
        downloaded(None).await;
    }

    /// Files picked by hand that are all there are all that was asked for.
    #[tokio::test]
    async fn picked_files_of_a_folder_cut_short_are_done() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let link = "https://mega.nz/folder/x#k";
        let pick = |post: &str, ids: &[&str]| {
            let mut item = link_item_of(post, link);
            item.shared.pick = Some(ids.iter().map(|i| i.to_string()).collect());
            queue(&rig.core, post, vec![item]);
        };
        let files = |cut| {
            let mut files = listing(vec![
                shared(&rig, "a.png", "1", "/f"),
                shared(&rig, "b.png", "2", "/f"),
            ]);
            files.cut = cut;
            files
        };
        pick("1", &["1"]);
        assert_eq!(save_of(&rig, "1", files(true)).await, "done 7");
        // Even with all that was listed picked, the rest is not had.
        pick("4", &["1", "2"]);
        assert_eq!(save_of(&rig, "4", files(true)).await, "done 7");
        let link_of = link.to_string();
        assert!(!rig
            .core
            .store
            .outside_complete("patreon:7:4", &[&link_of], "", 0));
        // One of them is not among those listed.
        pick("2", &["1", "9"]);
        let said = save_of(&rig, "2", files(true)).await;
        assert_eq!(said, format!("failed Unusable({CUT:?})"));
        // Nor in a share that was listed whole: it is gone.
        pick("3", &["2", "9"]);
        assert_eq!(save_of(&rig, "3", files(false)).await, "failed Status(404)");
        // (The one that is there was had before.)
        assert_eq!(states(&rig, "3"), [FileState::LeftOut, FileState::Saved]);
        assert!(!through(&rig, link, now_ms()));
    }

    /// An archive an earlier version unpacked and deleted is not fetched again:
    /// its name is the link's own, and its folder is there.
    #[tokio::test]
    async fn an_archive_unpacked_before_files_were_noted_is_not_fetched_again() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let link = "https://mega.nz/file/x#k";
        queue(&rig.core, "j", vec![link_item_of("1", link)]);
        let zip = rig.out().join("A/p1/Links/set.zip");
        std::fs::create_dir_all(rig.out().join("A/p1/Links/set")).unwrap();
        let own = owner(&link_item_of("1", link));
        rig.core.store.own(&zip, &own).unwrap();
        // (What such a version noted of a post whose links were had.)
        rig.core
            .store
            .record_texts("patreon:7:1", &["outside"])
            .unwrap();
        let files = || listing(vec![shared(&rig, "set.zip", "1", "/f")]);
        assert_eq!(save_of(&rig, "j", files()).await, "done 0");
        assert!(rig.server.received_requests().await.unwrap().is_empty());
        assert_eq!(rig.core.store.outside_places("Mega:1").len(), 1);
        // Another post of the share, which has its own folder of it, where
        // every post is to have its files.
        let mut settings = rig.core.settings();
        settings.complete_folders = true;
        rig.core.apply_settings(settings).unwrap();
        queue(&rig.core, "k", vec![link_item_of("2", link)]);
        let second = rig.out().join("A/p2/Links/set.zip");
        std::fs::create_dir_all(rig.out().join("A/p2/Links/set")).unwrap();
        rig.core.store.own(&second, &own).unwrap();
        rig.core
            .store
            .record_texts("patreon:7:2", &["outside"])
            .unwrap();
        assert_eq!(save_of(&rig, "k", files()).await, "done 0");
        assert!(rig.server.received_requests().await.unwrap().is_empty());
        // Asked for again: fetched.
        rig.core.engine.state.lock().jobs[0].items[0].force = true;
        assert_eq!(save_of(&rig, "j", files()).await, "done 7");
    }

    /// A name that was only taken says nothing: a download that failed did not
    /// save the archive, whatever folder of its name is there.
    #[tokio::test]
    async fn a_failed_archive_is_not_taken_for_an_unpacked_one() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        Mock::given(path("/zip"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&rig.server)
            .await;
        rig.serve("/zip", b"fetched").await;
        let link = "https://mega.nz/folder/x#k";
        queue(&rig.core, "j", vec![link_item_of("1", link)]);
        // The share has a folder named like the archive.
        let files = || {
            let mut inside = shared(&rig, "a.png", "1", "/f");
            inside.folder = "Set".into();
            listing(vec![inside, shared(&rig, "Set.zip", "2", "/zip")])
        };
        assert_eq!(save_of(&rig, "j", files()).await, "failed Status(500)");
        // (Also where the post's links were had by an earlier version.)
        rig.core
            .store
            .record_texts("patreon:7:1", &["outside"])
            .unwrap();
        assert_eq!(save_of(&rig, "j", files()).await, "done 14");
        assert!(there(&rig, "A/p1/Links/Set.zip"));
        // Nor does a folder that is there, when no version had the link.
        queue(&rig.core, "k", vec![link_item_of("2", link)]);
        std::fs::create_dir_all(rig.out().join("A/p2/Links/other")).unwrap();
        let other = rig.out().join("A/p2/Links/other.zip");
        let own = owner(&link_item_of("2", link));
        rig.core.store.own(&other, &own).unwrap();
        let files = listing(vec![shared(&rig, "other.zip", "3", "/f")]);
        assert_eq!(save_of(&rig, "k", files).await, "done 7");
    }

    /// Nor does another file of the same name take its place.
    #[tokio::test]
    async fn the_folder_of_an_unpacked_archive_stays_its_files_own() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let link = "https://mega.nz/folder/x#k";
        queue(&rig.core, "j", vec![link_item_of("1", link)]);
        let dir = rig.out().join("A/p1/Links");
        std::fs::create_dir_all(dir.join("set")).unwrap();
        let zip = dir.join("set.zip");
        rig.core
            .store
            .own(&zip, &owner(&link_item_of("1", link)))
            .unwrap();
        rig.core
            .store
            .record_outside("patreon:7:1", link, "Mega:1", &zip, 7, 1)
            .unwrap();
        let files = listing(vec![
            shared(&rig, "set.zip", "2", "/f"),
            shared(&rig, "set.zip", "1", "/f"),
        ]);
        assert_eq!(save_of(&rig, "j", files).await, "done 14");
        assert_eq!(states(&rig, "j"), [FileState::Done, FileState::Saved]);
        assert!(there(&rig, "A/p1/Links/set (1).zip"));
        assert!(!there(&rig, "A/p1/Links/set.zip"));
    }

    /// A link that ends like a picture and is a web page is one to open in a
    /// browser, not a failure.
    #[tokio::test]
    async fn a_web_page_behind_a_direct_link_needs_a_browser() {
        let rig = rig().await;
        let page = ResponseTemplate::new(200).set_body_raw("<html>", "text/html");
        rig.on("/page", page).await;
        let link = "https://example.org/wiki/File:Cat.jpg";
        queue(&rig.core, "j", vec![link_item_of("1", link)]);
        let files = listing(vec![shared(&rig, "Cat.jpg", link, "/page")]);
        rig.core.engine.listings.keep(link, &files);
        assert_eq!(turn(&rig, "j", "l").await, "skipped Browser");
        assert_eq!(states(&rig, "j"), [FileState::Failed]);
        assert_eq!(
            compute_stats(&rig.core.engine.job("j").unwrap().items).browser,
            1
        );
        assert!(through(&rig, link, now_ms()));
    }

    /// One file that fails does not stop those after it, many in a row do; what
    /// was not tried is not said to wait, and leaving out what failed goes on
    /// with the rest.
    #[tokio::test]
    async fn the_files_after_a_failed_one_are_fetched_too() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        rig.on("/busy", ResponseTemplate::new(500)).await;
        rig.core.settings.write().max_retries = 0;
        let link = "https://mega.nz/folder/x#k";
        queue(&rig.core, "j", vec![link_item_of("1", link)]);
        let file = |n: u32, at: &str| shared(&rig, &format!("{n}.png"), &n.to_string(), at);
        let mut files = vec![file(1, "/busy"), file(2, "/f")];
        files.extend((3..3 + GIVE_UP_AFTER).map(|n| file(n, "/busy")));
        files.push(file(20, "/f"));
        files.push(file(30, "/f"));
        // The last one is here from an earlier download.
        queue(&rig.core, "e", vec![link_item_of("1", link)]);
        let before = listing(vec![file(30, "/f")]);
        assert_eq!(save_of(&rig, "e", before).await, "done 7");
        rig.core.engine.listings.keep(link, &listing(files));
        assert_eq!(turn(&rig, "j", "l").await, "failed Status(500)");
        assert!(there(&rig, "A/p1/Links/2.png"));
        use FileState::{Done, Failed, LeftOut, NotTried, Saved};
        let mut expected = vec![Failed, Done];
        expected.extend([Failed; GIVE_UP_AFTER as usize]);
        expected.extend([NotTried, Saved]);
        // (The one in the second place was fetched between the failed ones.)
        assert_eq!(states(&rig, "j"), expected);

        // Left out one by one: the last of them sets the item going again.
        let engine = &rig.core.engine;
        engine.skip_file("j", "l", "1");
        assert_eq!(item_of(&rig.core, "j", "l").status, ItemStatus::Failed);
        for n in 3..3 + GIVE_UP_AFTER {
            engine.skip_file("j", "l", &n.to_string());
        }
        assert_eq!(item_of(&rig.core, "j", "l").status, ItemStatus::Pending);
        assert_eq!(states(&rig, "j")[0], LeftOut);
    }

    /// A link that fails before any file is listed: noted when asking again
    /// would give the same answer.
    #[tokio::test]
    async fn a_link_that_cannot_be_listed_is_noted() {
        let rig = rig().await;
        let link = "https://mega.nz/file/a#AAAA";
        queue(&rig.core, "j", vec![link_item_of("1", link)]);
        assert_eq!(run(&rig.core, "j", "l").await, "skipped Empty");
        assert!(through(&rig, link, i64::MAX - 1));
        // A link that stays locked for the host.
        let (locked, _) = crate::hosts::mega::locked_link(false, "hunter2", false);
        rig.core.engine.state.lock().jobs[0].items[0]
            .shared
            .unlocked = Some(locked);
        let said = run(&rig.core, "j", "l").await;
        assert_eq!(said, format!("failed Unusable({NEEDS_PASSWORD:?})"));
        assert!(through(&rig, link, i64::MAX - 1));
        // Tried anew, what was noted of it is forgotten, also when this try
        // ends in a way that says nothing.
        rig.on("/busy", ResponseTemplate::new(500)).await;
        let busy = listing(vec![shared(&rig, "a.png", "1", "/busy")]);
        let unlock = |to| {
            let mut state = rig.core.engine.state.lock();
            std::mem::replace(&mut state.jobs[0].items[0].shared.unlocked, to)
        };
        let locked = unlock(None);
        rig.core.settings.write().max_retries = 0;
        rig.core.engine.listings.keep(link, &busy);
        assert!(rig.core.store.has_link("patreon:7:1", link));
        assert_eq!(turn(&rig, "j", "l").await, "failed Status(500)");
        assert!(!rig.core.store.has_link("patreon:7:1", link));
        unlock(locked);
        // A record that takes no changes does not stop the link.
        rig.core.store.refuse("outside");
        assert_eq!(run(&rig.core, "j", "l").await, said);
    }

    /// A disk that will not take a file stops its link at once.
    #[tokio::test]
    async fn a_disk_error_stops_the_link() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let link = "https://mega.nz/folder/x#k";
        queue(&rig.core, "j", vec![link_item_of("1", link)]);
        let target = rig.out().join("A/p1/Links/a.png");
        std::fs::create_dir_all(hosted_part_path(&target, link)).unwrap();
        let files = listing(vec![
            shared(&rig, "a.png", "1", "/f"),
            shared(&rig, "b.png", "2", "/f"),
        ]);
        let said = save_of(&rig, "j", files).await;
        assert!(said.starts_with("failed Disk"), "{said}");
        assert_eq!(states(&rig, "j"), [FileState::Failed, FileState::Waiting]);
    }

    #[tokio::test]
    async fn a_folder_nobody_may_see_is_asked_about_again_later() {
        use crate::hosts::HostError;
        let private = FetchError::Host(HostError::Private.to_string());
        assert_eq!(settled_until(&private, 5), Some(5 + LOOK_AGAIN_MS));
        let wrong = FetchError::Unusable(HostError::WrongKey.to_string());
        assert_eq!(settled_until(&wrong, 5), Some(0));
        // Google's limit on a file passes within a day.
        let quota = FetchError::Host(DRIVE_REFUSED.into());
        assert_eq!(settled_until(&quota, 5), Some(5 + DAY_MS));
        let page = FetchError::Host(DROPBOX_PAGE.into());
        assert_eq!(settled_until(&page, 5), Some(5 + LOOK_AGAIN_MS));
        // What Mega has taken down is no trouble that passes, being busy is.
        let taken = unresolved(HostError::Refused(crate::hosts::mega::DENIED.into()));
        let taken = taken.err().unwrap();
        assert!(!taken.retryable());
        assert_eq!(settled_until(&taken, 5), Some(5 + LOOK_AGAIN_MS));
        let busy = unresolved(HostError::Refused("Mega is busy, try later".into()));
        assert!(matches!(busy, Err(e) if settled_until(&e, 5).is_none()));
        // What a host may give another time says more than what is gone.
        let mut kept = Some(FetchError::Status(404));
        keep_reason(&mut kept, FetchError::Host(DRIVE_REFUSED.into()));
        assert_eq!(kept, Some(quota));
        // Noted, it does not keep the post's links from counting as looked at.
        let rig = rig().await;
        let link = "https://drive.google.com/drive/folders/1AbCdEfGhIjK";
        queue(&rig.core, "j", vec![link_item_of("1", link)]);
        rig.core
            .store
            .record_link("patreon:7:1", link, "", 9, 1)
            .unwrap();
        rig.core.engine.settle("j", "l", Outcome::Failed(private));
        assert!(item_of(&rig.core, "j", "l").hopeless);
        assert!(rig.core.store.texts_of("patreon:7:1").contains("outside"));
    }

    /// Google's answers for what it will not give are told as such.
    #[tokio::test]
    async fn a_drive_refusal_is_a_failure_with_its_reason() {
        let rig = rig().await;
        let page = ResponseTemplate::new(200).set_body_raw("<html>", "text/html");
        rig.on("/quota", page).await;
        rig.serve("/f", b"fetched").await;
        let link = "https://drive.google.com/drive/folders/1AbCdEfGhIjK";
        queue(&rig.core, "j", vec![link_item_of("1", link)]);
        let files = listing(vec![
            shared(&rig, "a.png", "1", "/quota"),
            shared(&rig, "b.png", "2", "/f"),
        ]);
        let failed = format!("failed Host({DRIVE_REFUSED:?})");
        assert_eq!(save_of(&rig, "j", files).await, failed);
        assert_eq!(states(&rig, "j"), [FileState::Failed, FileState::Done]);
        let private = unresolved(crate::hosts::HostError::Private);
        let why = "Google Drive did not show the folder: it is private or empty";
        assert!(matches!(private, Err(FetchError::Host(w)) if w == why));
        let locked = unresolved(crate::hosts::HostError::Password);
        assert!(matches!(locked, Err(FetchError::Unusable(w)) if w == NEEDS_PASSWORD));
    }

    /// One file can be left out, also while it is being fetched, and asked
    /// for again.
    #[tokio::test]
    async fn one_file_of_a_link_is_skipped_and_asked_for_again() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let slow = ResponseTemplate::new(200)
            .set_body_bytes(b"slow".to_vec())
            .set_delay(Duration::from_secs(30));
        rig.on("/slow", slow).await;
        queue(
            &rig.core,
            "j",
            vec![link_item_of("1", "https://mega.nz/file/x#k")],
        );
        let files = listing(vec![
            shared(&rig, "a.png", "1", "/slow"),
            shared(&rig, "b.png", "2", "/f"),
            shared(&rig, "c.png", "3", "/gone"),
            shared(&rig, "d.png", "4", "/f"),
        ]);
        rig.core.engine.skip_file("j", "l", "4");
        let core = Arc::clone(&rig.core);
        let stop = tokio::spawn(async move {
            loop {
                let files = core.engine.item_files("j", "l");
                if files
                    .first()
                    .is_some_and(|f| f.file.state == FileState::Active)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            core.engine.skip_file("j", "l", "1");
        });
        use FileState::{Done, Failed, LeftOut, Waiting};
        assert_eq!(save_of(&rig, "j", files).await, "failed Status(404)");
        stop.await.unwrap();
        assert_eq!(states(&rig, "j"), [LeftOut, Done, Failed, LeftOut]);
        assert!(!there(&rig, "A/p1/Links/a.png"));
        assert!(there(&rig, "A/p1/Links/b.png"));
        let listed = rig.core.engine.item_files("j", "l");
        let skipped: Vec<bool> = listed.iter().map(|f| f.skipped).collect();
        assert_eq!(skipped, [true, false, false, true]);
        let tally = item_of(&rig.core, "j", "l").shared.tally().unwrap();
        assert_eq!((tally.total, tally.done, tally.failed), (4, 1, 1));

        // Asked for again when the item is over: it goes back in the line.
        let set = |status| {
            let mut state = rig.core.engine.state.lock();
            state.jobs[0].items[0].status = status;
        };
        set(ItemStatus::Done);
        rig.core.engine.retry_file("j", "l", "1");
        let item = item_of(&rig.core, "j", "l");
        assert_eq!(item.status, ItemStatus::Pending);
        assert_eq!(item.shared.skip, ["4"]);
        assert_eq!(states(&rig, "j")[0], Waiting);
        // While it is at work, it is run once more when it is through.
        set(ItemStatus::Active);
        rig.core.engine.retry_file("j", "l", "3");
        assert!(item_of(&rig.core, "j", "l").shared.again);
        rig.core.engine.settle(
            "j",
            "l",
            Outcome::Done {
                target: rig.out().join("A"),
                bytes: 1,
            },
        );
        let item = item_of(&rig.core, "j", "l");
        assert_eq!(
            (item.status, item.shared.again),
            (ItemStatus::Pending, false)
        );
        // What is not there is left alone.
        rig.core.engine.skip_file("j", "nothing", "1");
        rig.core.engine.retry_file("nothing", "l", "1");
        assert!(rig.core.engine.item_files("j", "nothing").is_empty());
    }

    /// The files of a Mega folder get their address when their turn comes.
    #[tokio::test]
    async fn an_address_is_asked_for_when_the_file_is_at_the_turn() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let says = |handle: &str, reply: ResponseTemplate| {
            Mock::given(wiremock::matchers::body_json(
                json!([{"a": "g", "g": 1, "n": handle}]),
            ))
            .respond_with(reply)
        };
        let answer = |body: serde_json::Value| ResponseTemplate::new(200).set_body_json(body);
        let url = format!("{}/f", rig.server.uri());
        says("good", answer(json!([{ "g": url }])))
            .mount(&rig.server)
            .await;
        says("taken", answer(json!([-16]))).mount(&rig.server).await;
        let late = answer(json!([{ "g": url }])).set_delay(Duration::from_secs(30));
        says("slow", late).mount(&rig.server).await;
        let file = |name: &str| {
            let mut file = shared(&rig, name, name, "");
            file.url = String::new();
            file.ask = Some(crate::hosts::mega::Node::at(
                &rig.server.uri(),
                "shared",
                name,
            ));
            file
        };
        queue(
            &rig.core,
            "j",
            vec![link_item_of("1", "https://mega.nz/file/x#k")],
        );
        let core = Arc::clone(&rig.core);
        // Left out while its address is being asked for.
        let stop = tokio::spawn(async move {
            loop {
                let files = core.engine.item_files("j", "l");
                if files
                    .get(2)
                    .is_some_and(|f| f.file.state == FileState::Active)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            core.engine.skip_file("j", "l", "slow");
        });
        let files = listing(vec![file("good"), file("taken"), file("slow")]);
        // (What Mega has taken down stays so: not asked about for a while.)
        let said = save_of(&rig, "j", files).await;
        assert_eq!(said, "failed Host(\"access denied\")");
        assert!(rig
            .core
            .store
            .has_link("patreon:7:1", "https://mega.nz/file/x#k"));
        stop.await.unwrap();
        use FileState::{Done, Failed, LeftOut};
        assert_eq!(states(&rig, "j"), [Done, Failed, LeftOut]);
        assert!(there(&rig, "A/p1/Links/good"));
    }

    /// What was saved is not taken for another file of the same name, a copy
    /// that cannot be made is downloaded, and a record that cannot be written
    /// stops nothing.
    #[tokio::test]
    async fn what_the_record_cannot_give_is_downloaded() {
        let rig = rig().await;
        rig.serve("/f", b"fetched").await;
        let link = "https://mega.nz/file/x#k";
        for post in ["1", "2", "3"] {
            queue(&rig.core, post, vec![link_item_of(post, link)]);
        }
        let sized = |size| {
            let mut file = shared(&rig, "a.zip", "1", "/f");
            file.size = Some(size);
            listing(vec![file])
        };
        assert_eq!(save_of(&rig, "1", sized(7)).await, "done 7");
        // The host says it is another size by now: fetched.
        assert_eq!(save_of(&rig, "2", sized(8)).await, "done 7");
        // Unpacked and deleted, there is nothing to copy from: fetched.
        for post in ["1", "2"] {
            let zip = rig.out().join(format!("A/p{post}/Links/a.zip"));
            std::fs::remove_file(&zip).unwrap();
            std::fs::create_dir_all(zip.with_extension("")).unwrap();
        }
        let mut options = options_of(&rig.core);
        options.complete_folders = true;
        rig.core.engine.state.lock().jobs[2].options = options;
        assert_eq!(save_of(&rig, "3", sized(7)).await, "done 7");
        assert!(there(&rig, "A/p3/Links/a.zip"));
        rig.core.store.refuse("outside");
        let other = listing(vec![shared(&rig, "b.png", "9", "/f")]);
        assert_eq!(save_of(&rig, "3", other).await, "done 7");
    }

    /// A locked link without a password fails, and one of a finished job
    /// whose lookup broke off is looked up again with it.
    #[tokio::test]
    async fn asking_again_takes_up_the_lookup_that_broke_off() {
        let rig = rig().await;
        let (shut, _) = crate::hosts::mega::locked_link(true, "hunter2", false);
        queue(&rig.core, "j", vec![link_item_of("1", &shut)]);
        let asked = format!("failed Unusable({NEEDS_PASSWORD:?})");
        assert_eq!(run(&rig.core, "j", "l").await, asked);
        {
            let mut state = rig.core.engine.state.lock();
            let job = &mut state.jobs[0];
            job.status = JobStatus::Failed;
            job.items[0].status = ItemStatus::Failed;
            job.request = Some(creator_request(|_| {}));
        }
        assert_eq!(rig.core.engine.unlock_item("j", "l", "hunter2"), Ok(()));
        assert!(rig.core.engine.state.lock().resolving.contains_key("j"));
        resolved(&rig.core, "j").await;
    }

    /// The sizes of the filters are for links, unless their files were picked.
    #[tokio::test]
    async fn a_link_keeps_the_sizes_of_the_filters() {
        let rig = rig().await;
        {
            let mut s = rig.core.settings.write();
            (s.download_outside_links, s.save_links) = (true, false);
            s.filter.max_size_kb = 1;
        }
        let mut made = post("7", "1", "Set");
        made.links = vec!["https://mega.nz/file/a#k".into()];
        let sizes = |request: JobRequest| {
            let id = rig.core.engine.create(request);
            let job = rig.core.engine.job(&id).unwrap();
            rig.core.engine.act(&id, JobAction::Remove);
            let link = job
                .items
                .into_iter()
                .find(|i| matches!(i.kind, ItemKind::External { .. }));
            link.unwrap().sizes.is_some()
        };
        let by_itself = |files: Option<Vec<String>>| JobRequest::Link {
            url: "https://mega.nz/file/a#k".into(),
            title: None,
            options: JobOverrides {
                link_files: files,
                ..Default::default()
            },
        };
        assert!(sizes(posts_request(None, vec![made.clone()])));
        assert!(sizes(by_itself(None)));
        assert!(!sizes(by_itself(Some(vec!["a".into()]))));
    }

    /// A link that leads nowhere is not looked at again with its post.
    #[tokio::test]
    async fn a_link_that_is_gone_is_remembered_as_such() {
        let rig = rig().await;
        let link = "https://mega.nz/file/x#k".to_string();
        queue(&rig.core, "j", vec![link_item_of("1", &link)]);
        let gone = listing(vec![shared(&rig, "a.png", "1", "/gone")]);
        assert_eq!(save_of(&rig, "j", gone).await, "failed Status(404)");
        assert!(through(&rig, &link, i64::MAX - 1));
    }

    /// A locked link opens with a password of its post, or with one typed,
    /// which is not kept.
    #[tokio::test]
    async fn a_locked_link_is_opened_with_a_password() {
        let rig = rig().await;
        let (shut, open) = crate::hosts::mega::locked_link(true, "hunter2", false);
        let mut with = link_item_of("1", &shut);
        with.passwords = vec!["nope".into(), "hunter2".into()];
        queue(&rig.core, "j", vec![with.clone()]);
        let engine = &rig.core.engine;
        assert_eq!(engine.open_link("j", &with, &shut).await, Ok(open.clone()));
        let kept = item_of(&rig.core, "j", "l");
        assert_eq!(kept.shared.unlocked.as_ref(), Some(&open));
        assert_eq!(engine.open_link("j", &kept, &shut).await, Ok(open.clone()));
        // Any other link is asked about as it is.
        let plain = "https://mega.nz/file/x#k";
        let other = link_item_of("1", plain);
        assert_eq!(
            engine.open_link("j", &other, plain).await,
            Ok(plain.to_string())
        );

        let without = link_item_of("2", &shut);
        queue(&rig.core, "n", vec![without.clone()]);
        let asked = engine.open_link("n", &without, &shut).await;
        assert_eq!(asked, Err(FetchError::Unusable(NEEDS_PASSWORD.into())));
        engine.state.lock().jobs[1].items[0].status = ItemStatus::Failed;
        assert_eq!(
            engine.unlock_item("n", "l", "wrong"),
            Err("password-wrong".into())
        );
        assert_eq!(engine.unlock_item("n", "l", "hunter2"), Ok(()));
        let opened = item_of(&rig.core, "n", "l");
        assert_eq!(opened.status, ItemStatus::Pending);
        assert_eq!(opened.shared.unlocked.as_ref(), Some(&open));
        // The password is nowhere in what is saved.
        let saved = serde_json::to_string(&engine.job("n").unwrap()).unwrap();
        assert!(!saved.contains("hunter2"), "{saved}");
        queue(&rig.core, "t", vec![file("a.png", None)]);
        for (job, item) in [("t", "a.png"), ("n", "nothing")] {
            assert_eq!(engine.unlock_item(job, item, "x"), Err("not-found".into()));
        }
    }

    /// A link by itself downloads into a folder of its own, and two items of
    /// one link are not run at once.
    #[tokio::test]
    async fn a_shared_link_is_downloaded_by_itself() {
        let rig = rig().await;
        rig.serve("/pack.zip", b"zipped").await;
        let url = format!("{}/pack.zip", rig.server.uri());
        let request = |title: Option<&str>| JobRequest::Link {
            url: url.clone(),
            title: title.map(str::to_string),
            options: Default::default(),
        };
        let id = rig.core.engine.create(request(Some("My set")));
        let job = rig.core.engine.job(&id).unwrap();
        assert_eq!(
            (job.title.as_str(), job.subtitle.as_str(), job.status),
            ("My set", "Direct", JobStatus::Queued)
        );
        assert_eq!(job.items[0].path, "Links/Direct/My set");
        let summary = &rig.core.engine.summaries()[0];
        assert_eq!(summary.browse_url.as_ref(), Some(&url));
        let outcome = rig
            .core
            .engine
            .run_item(
                &id,
                &job.items[0],
                &job.options,
                &CancellationToken::new(),
                &Progress::new(),
            )
            .await;
        rig.core.engine.settle(&id, "link", outcome);
        assert!(there(&rig, "Links/Direct/My set/pack.zip"));
        let job = rig.core.engine.job(&id).unwrap();
        assert_eq!(job.status, JobStatus::Done);
        // It is no post that could count as downloaded.
        let post = job.items[0].post.key();
        assert!(rig
            .core
            .store
            .known_posts(std::slice::from_ref(&post))
            .is_empty());
        assert!(rig.core.store.texts_of(&post).is_empty());
        let history = rig.core.store.list_history();
        assert_eq!(history[0].asked.only_links, Some(vec![url.clone()]));

        // Without a name it is called by the end of its address.
        let other = rig.core.engine.create(request(None));
        let other = rig.core.engine.job(&other).unwrap();
        assert_eq!(other.items[0].path, "Links/Direct/pack.zip");
        assert!(other.title.starts_with("Direct: "), "{}", other.title);
        // Two of the same link wait for one another.
        let marks = |item: &Item| Work::of("j", item, Lane::Regular).hashes;
        assert_eq!(marks(&other.items[0]), [format!("link:{url}")]);
        // What the app cannot download fails, and says so.
        let none = rig.core.engine.create(JobRequest::Link {
            url: "https://gofile.io/d/x".into(),
            title: None,
            options: Default::default(),
        });
        let none = rig.core.engine.job(&none).unwrap();
        assert_eq!(
            (none.status, none.error.as_deref()),
            (JobStatus::Failed, Some("unsupported"))
        );
    }

    /// One link of a post taken by itself goes where it goes with the post.
    #[tokio::test]
    async fn one_link_of_a_post_is_saved_where_the_post_has_it() {
        let rig = rig().await;
        rig.core.settings.write().download_outside_links = true;
        let mut made = post("7", "1", "Set");
        made.links = vec![
            "https://mega.nz/folder/a#k".into(),
            "https://mega.nz/folder/b#k".into(),
        ];
        let folders = |only: Option<Vec<String>>, files: Option<Vec<String>>| {
            let mut request = posts_request(None, vec![made.clone()]);
            let options = request.options_mut();
            options.only_links = only;
            options.link_files = files;
            let id = rig.core.engine.create(request);
            let job = rig.core.engine.job(&id).unwrap();
            let links = job.items.into_iter();
            links
                .filter(|i| matches!(i.kind, ItemKind::External { .. }))
                .map(|i| (i.path, i.shared.pick))
                .collect::<Vec<_>>()
        };
        let all = folders(None, None);
        assert_eq!(all.len(), 2);
        let second = vec!["https://mega.nz/folder/b#k".to_string()];
        let picked = Some(vec!["h1".to_string()]);
        let one = folders(Some(second), picked.clone());
        assert_eq!(one, [(all[1].0.clone(), picked)]);
    }

    /// What a locked link gave goes with the job, not into the history.
    #[tokio::test]
    async fn the_opened_link_stays_out_of_the_history() {
        let rig = rig().await;
        let (shut, open) = crate::hosts::mega::locked_link(true, "hunter2", false);
        let id = rig.core.engine.create(JobRequest::Link {
            url: shut,
            title: None,
            options: JobOverrides {
                opened_link: Some(open.clone()),
                ..Default::default()
            },
        });
        let job = rig.core.engine.job(&id).unwrap();
        assert_eq!(job.items[0].shared.unlocked, Some(open));
        rig.core.engine.act(&id, JobAction::Cancel);
        assert_eq!(rig.core.store.list_history()[0].asked.opened_link, None);
    }

    /// Dropbox has a page for a link that does not work any more, and for one
    /// that asks for a password.
    #[tokio::test]
    async fn a_dropbox_page_is_told_as_what_it_can_mean() {
        let rig = rig().await;
        let page = ResponseTemplate::new(200).set_body_raw("<html>", "text/html");
        rig.on("/dead", page).await;
        for (link, told) in [
            (
                "https://www.dropbox.com/s/x/a.psd",
                "failed Host(\"Dropbox sent a page instead of the file: the link is gone or asks for a password\")",
            ),
            ("https://pixeldrain.com/u/x", "failed NotAFile"),
        ] {
            let files = vec![hosted("a.psd", &format!("{}/dead", rig.server.uri()))];
            let cancel = CancellationToken::new();
            assert_eq!(save_from(&rig, link, None, files, &cancel).await, told);
        }
    }

    /// What a link had so far goes with its download, and only that.
    #[tokio::test]
    async fn no_part_files_are_left_of_what_leaves_the_list() {
        let rig = rig().await;
        let url = "https://mega.nz/folder/x#k";
        let at = |name: &str| rig.out().join(name);
        let external = |id: &str| {
            let kind = ItemKind::External {
                url: url.into(),
                host: crate::hosts::Host::Mega,
            };
            let mut item = item(id, kind);
            item.path = "A/Links/Mega/1".into();
            item
        };
        let part = |name: &str| hosted_part_path(&at(name), url);
        let fill = || {
            put(&part("A/Links/Mega/1/a.zip"), b"some");
            put(&part("A/Links/Mega/1/deep/b.zip"), b"some");
            put(&mega_plain_path(&at("A/Links/Mega/1/a.zip"), url), b"some");
        };
        // Cancelled: with its folders, but not the post's.
        fill();
        put(&at("A/a.png"), b"kept");
        queue(&rig.core, "j", vec![external("x")]);
        rig.core.engine.act("j", JobAction::Cancel);
        assert!(!at("A/Links").exists() && at("A/a.png").exists());
        rig.core.engine.act("j", JobAction::Remove);
        // Failed ones stay for another try, until they leave the list.
        for (n, remove) in [true, false].into_iter().enumerate() {
            fill();
            put(&at("A/Links/Mega/1/done.zip"), b"kept");
            let mut link = external("x");
            link.status = ItemStatus::Failed;
            let mut one = file("f", None);
            one.status = ItemStatus::Failed;
            let target = at("A/f.png");
            put(&part_path(&target), b"some");
            one.target = Some(target.to_string_lossy().into_owned());
            let id = format!("k{n}");
            queue(&rig.core, &id, vec![link, one]);
            rig.core.engine.state.lock().jobs[0].status = JobStatus::Failed;
            // Another download goes on with the file.
            let taken = (fold(&target), "other/1".to_string());
            rig.core.engine.state.lock().reserved.extend([taken]);
            if remove {
                rig.core.engine.act(&id, JobAction::Remove);
            } else {
                rig.core.engine.clear_finished();
            }
            assert!(!part("A/Links/Mega/1/a.zip").exists());
            assert!(!at("A/Links/Mega/1/deep").exists());
            assert!(at("A/Links/Mega/1/done.zip").exists());
            assert!(part_path(&target).exists());
            assert!(rig.core.engine.summaries().is_empty());
        }
    }

    /// The bar stays where it was when a download is paused.
    #[tokio::test]
    async fn a_paused_file_keeps_its_part_of_the_bar() {
        let rig = rig().await;
        let mut waiting = file("f", None);
        (waiting.bytes, waiting.total_bytes) = (3, 4);
        queue(&rig.core, "j", vec![waiting]);
        rig.core.engine.act("j", JobAction::Pause);
        let summary = rig.core.engine.summaries().remove(0);
        assert_eq!(summary.stats.partial, 0.75);
    }

    /// Nobody knows whose the file is, and its folder does not say.
    #[tokio::test]
    async fn an_outside_file_nobody_remembers_is_kept() {
        for action in [ConflictAction::Overwrite, ConflictAction::Skip] {
            let rig = rig().await;
            rig.serve("/1", b"fetched").await;
            rig.core.settings.write().conflict_action = action;
            let at = |name: &str| rig.out().join("A/Links").join(name);
            put(&at("a.txt"), b"whose?");
            let mut file = hosted("a.txt", &format!("{}/1", rig.server.uri()));
            file.size = Some(7);
            assert_eq!(save(&rig, vec![file]).await, "done 7");
            assert_eq!(std::fs::read(at("a.txt")).unwrap(), b"whose?");
            assert_eq!(std::fs::read(at("a (1).txt")).unwrap(), b"fetched");
        }
    }

    #[tokio::test]
    async fn a_name_the_server_gives_later_does_not_replace_another_file() {
        let rig = rig().await;
        Mock::given(method("GET"))
            .and(path("/drive"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-disposition", "attachment; filename=\"real.txt\"")
                    .set_body_bytes(b"fetched".to_vec()),
            )
            .mount(&rig.server)
            .await;
        let at = |name: &str| rig.out().join("A/Links").join(name);
        put(&at("real.txt"), b"someone else's file");
        let mut file = hosted("guess", &format!("{}/drive", rig.server.uri()));
        file.guessed_name = true;
        file.size = Some(7);
        assert_eq!(save(&rig, vec![file]).await, "done 7");
        assert_eq!(
            std::fs::read(at("real.txt")).unwrap(),
            b"someone else's file"
        );
        assert_eq!(std::fs::read(at("real (1).txt")).unwrap(), b"fetched");
    }

    /// A file of the user under the name the server gives, as large as the new
    /// one: only its bytes say whether it is the same.
    #[tokio::test]
    async fn a_name_the_server_gives_replaces_an_unknown_file_only_by_the_same_bytes() {
        for action in [ConflictAction::Skip, ConflictAction::Uniquify] {
            for (mine, second) in [(b"my own!", Some("fetched")), (b"fetched", None)] {
                let rig = rig().await;
                rig.on(
                    "/drive",
                    ResponseTemplate::new(200)
                        .insert_header("content-disposition", "attachment; filename=\"real.txt\"")
                        .set_body_bytes(b"fetched".to_vec()),
                )
                .await;
                rig.core.settings.write().conflict_action = action;
                let at = |name: &str| rig.out().join("A/Links").join(name);
                put(&at("real.txt"), mine);
                let mut file = hosted("guess", &format!("{}/drive", rig.server.uri()));
                file.guessed_name = true;
                assert_eq!(save(&rig, vec![file]).await, "done 7");
                assert_eq!(std::fs::read(at("real.txt")).unwrap(), mine, "{action:?}");
                let numbered = std::fs::read_to_string(at("real (1).txt")).ok();
                assert_eq!(numbered.as_deref(), second, "{action:?}");
            }
        }
    }

    #[tokio::test]
    async fn a_mega_file_is_decrypted_and_checked_before_it_takes_its_name() {
        use aes::cipher::{KeyIvInit, StreamCipher};
        let rig = rig().await;
        let (key, iv) = ([7u8; 16], [9u8; 16]);
        let mut secret = b"the plain file".to_vec();
        ctr::Ctr128BE::<aes::Aes128>::new(&key.into(), &iv.into()).apply_keystream(&mut secret);
        rig.serve("/enc", &secret).await;
        rig.on("/quota", ResponseTemplate::new(509)).await;
        let mega = |name: &str, at: &str, key_hex: String, mac: Option<&str>| {
            let mut f = hosted(name, &format!("{}/{at}", rig.server.uri()));
            f.mega = Some(crate::hosts::mega::FileKey {
                key: key_hex,
                iv: hex::encode(iv),
                mac: mac.map(str::to_string),
            });
            f
        };
        let at = |name: &str| rig.out().join("A/Links").join(name);
        let good = mega("good.txt", "enc", hex::encode(key), None);
        assert_eq!(save(&rig, vec![good]).await, "done 14");
        assert_eq!(std::fs::read(at("good.txt")).unwrap(), b"the plain file");
        assert!(!at("good.txt.part").exists());
        let parts = std::fs::read_dir(at("")).unwrap().flatten();
        let mut parts = parts.map(|e| e.file_name().to_string_lossy().into_owned());
        assert!(!parts.any(|name| name.ends_with(".decrypting.part")));

        // Damaged: nothing is kept.
        let damaged = mega("bad.txt", "enc", hex::encode(key), Some("0000000000000000"));
        assert_eq!(save(&rig, vec![damaged]).await, "failed Checksum");
        assert!(!at("bad.txt").exists() && !at("bad.txt.part").exists());
        // A key that is none.
        let broken = mega("key.txt", "enc", "zz".into(), None);
        assert_eq!(
            save(&rig, vec![broken]).await,
            "failed Disk(\"bad Mega key\")"
        );
        assert!(!at("key.txt").exists());
        // Over Mega's quota: a wait, not a failure.
        let over = mega("q.txt", "quota", hex::encode(key), None);
        let waits = save(&rig, vec![over.clone()]).await;
        assert_eq!(waits, "failed RateLimited(3600s)");
        // It waits that long without using up attempts, and says why.
        let kind = ItemKind::External {
            url: "https://mega.nz/folder/x#k".into(),
            host: crate::hosts::Host::Mega,
        };
        queue(&rig.core, "job", vec![item("links", kind)]);
        assert_eq!(save(&rig, vec![over]).await, "failed RateLimited(3600s)");
        let wait = Outcome::Failed(FetchError::RateLimited(QUOTA_WAIT));
        rig.core.engine.settle("job", "links", wait);
        let held = item_of(&rig.core, "job", "links");
        assert_eq!((held.status, held.attempts), (ItemStatus::Pending, 0));
        let why = held.error.unwrap();
        assert!(
            why.starts_with("Mega's free transfer quota is used up"),
            "{why}"
        );
        let wake = rig.core.engine.next_wake().unwrap();
        assert!((3590..=3600).contains(&wake.as_secs()), "{wake:?}");
        rig.core.engine.pump();
        assert!(active(&rig.core).is_empty());
        let other = hosted("q.txt", &format!("{}/quota", rig.server.uri()));
        assert_eq!(save(&rig, vec![other]).await, "failed Status(509)");
    }

    /// An archive that was unpacked and deleted is not fetched again while the
    /// next one waits for Mega's quota: each try would use the quota up anew.
    #[tokio::test]
    async fn an_unpacked_archive_is_not_fetched_again_after_the_quota() {
        use aes::cipher::{KeyIvInit, StreamCipher};
        let rig = rig().await;
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("x.txt", options).unwrap();
        std::io::Write::write_all(&mut writer, b"x").unwrap();
        let mut secret = writer.finish().unwrap().into_inner();
        ctr::Ctr128BE::<aes::Aes128>::new(&[7; 16].into(), &[9; 16].into())
            .apply_keystream(&mut secret);
        Mock::given(path("/b"))
            .respond_with(ResponseTemplate::new(509))
            .up_to_n_times(3)
            .with_priority(1)
            .mount(&rig.server)
            .await;
        rig.serve("/a", &secret).await;
        rig.serve("/b", &secret).await;
        let files = || {
            ["a", "b"].map(|name| {
                let mut file = hosted(
                    &format!("{name}.zip"),
                    &format!("{}/{name}", rig.server.uri()),
                );
                file.id = name.into();
                file.size = Some(secret.len() as u64);
                file.mega = Some(crate::hosts::mega::FileKey {
                    key: hex::encode([7; 16]),
                    iv: hex::encode([9; 16]),
                    mac: None,
                });
                file
            })
        };
        let mut settings = rig.core.settings();
        settings.extract_archives = "delete".into();
        rig.core.apply_settings(settings).unwrap();
        let first = || async {
            let requests = rig.server.received_requests().await.unwrap();
            requests.iter().filter(|r| r.url.path() == "/a").count()
        };
        let at = |name: &str| rig.out().join("A/Links").join(name);
        for _ in 0..2 {
            let told = save(&rig, files().to_vec()).await;
            assert_eq!(told, "failed RateLimited(3600s)");
            assert_eq!(first().await, 1);
        }
        assert!(at("a/x.txt").exists() && !at("a.zip").exists());
        // Started again, the record still says where each was saved.
        *rig.core.engine.state.lock() = State::default();
        for told in [
            "failed RateLimited(3600s)",
            &format!("done {}", 2 * secret.len()),
        ] {
            assert_eq!(save(&rig, files().to_vec()).await, told);
            assert_eq!(first().await, 1);
        }
        // A folder of that name alone says nothing.
        *rig.core.engine.state.lock() = State::default();
        std::fs::create_dir_all(at("c")).unwrap();
        let mut other = files()[0].clone();
        (other.id, other.name) = ("c".into(), "c.zip".into());
        assert!(save(&rig, vec![other]).await.starts_with("done"));
        assert!(at("c/x.txt").exists());
    }

    /// Someone who changed their connection need not sit the hour out.
    #[tokio::test]
    async fn resume_and_retry_end_the_wait_for_the_quota_and_no_other() {
        let rig = rig().await;
        let engine = &rig.core.engine;
        let later = Some(now_ms() + 3_600_000);
        let waiting = |id: &str, why: &str| {
            let mut item = file(id, None);
            item.not_before = later;
            item.error = Some(why.into());
            item
        };
        // One for the quota, one a site asked to wait.
        let both = || {
            vec![
                waiting("quota.png", MEGA_QUOTA),
                waiting("asked.png", "HTTP 429"),
            ]
        };
        let lifted = |job: &str| {
            let quota = item_of(&rig.core, job, "quota.png");
            assert_eq!(item_of(&rig.core, job, "asked.png").not_before, later);
            quota.not_before.is_none() && quota.error.is_none()
        };
        queue(&rig.core, "a", both());
        engine.act("a", JobAction::Pause);
        assert!(!lifted("a"));
        engine.act("a", JobAction::Resume);
        assert!(lifted("a"));
        // Retry lifts it without anything that failed, and leaves a paused
        // job paused.
        for (job, pause) in [("b", false), ("c", true)] {
            queue(&rig.core, job, both());
            if pause {
                engine.act(job, JobAction::Pause);
            }
            let before = engine.job(job).unwrap().status;
            engine.act(job, JobAction::Retry);
            assert!(lifted(job));
            assert_eq!(engine.job(job).unwrap().status, before);
        }
        queue(&rig.core, "d", both());
        engine.act_all(JobAction::Retry);
        assert!(lifted("d"));
        queue(&rig.core, "e", both());
        engine.retry_item("e", "quota.png");
        engine.retry_item("e", "asked.png");
        assert!(lifted("e"));
    }

    /// An answer asking again at once would not change is not asked for again
    /// for a day; a server in trouble or one that says to wait is.
    #[tokio::test]
    async fn an_answer_that_stays_is_left_alone_for_a_day() {
        use crate::hosts::HostError;
        let listed = |why: &str| {
            let ended = unresolved(HostError::Refused(why.into())).err();
            settled_until(&ended.unwrap(), 0)
        };
        for why in ["HTTP 400", "HTTP 401", "HTTP 403", "HTTP 405", "HTTP 451"] {
            assert_eq!(listed(why), Some(DAY_MS), "{why}");
        }
        let passing = ["HTTP 408", "HTTP 425", "HTTP 429", "HTTP 500", "HTTP 509"];
        for why in passing
            .into_iter()
            .chain(["unexpected answer", "HTTP nothing"])
        {
            assert_eq!(listed(why), None, "{why}");
        }
        assert_eq!(settled_until(&FetchError::Status(404), 0), Some(0));
        assert_eq!(settled_until(&FetchError::Status(503), 0), None);
        // The same for a file the host answers so for.
        let rig = rig().await;
        rig.on("/1", ResponseTemplate::new(451)).await;
        let file = hosted("a.txt", &format!("{}/1", rig.server.uri()));
        assert_eq!(save(&rig, vec![file]).await, "failed Status(451)");
        let link = "https://mega.nz/folder/x#k".to_string();
        let through = |at| {
            let store = &rig.core.store;
            store.outside_complete("patreon:7:1", &[&link], "", at)
        };
        assert!(through(now_ms()) && !through(now_ms() + 2 * DAY_MS));
    }

    #[tokio::test]
    async fn an_outside_link_that_cannot_be_read_is_told_apart() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let link = |id: &str, url: &str| {
            item(
                id,
                ItemKind::External {
                    url: url.into(),
                    host: crate::hosts::Host::Direct,
                },
            )
        };
        queue(
            &core,
            "j",
            vec![
                link("a", "not a link"),
                link("b", "https://www.dropbox.com/s/abc/pack.zip"),
            ],
        );
        assert_eq!(run(&core, "j", "a").await, "skipped Empty");
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(run_with(&core, "j", "b", &cancel).await, "failed Cancelled");
    }

    #[test]
    fn a_refusing_host_is_named_as_it_refused() {
        use crate::hosts::HostError;
        let failed = |e| match unresolved(e) {
            Err(e) => e,
            Ok(_) => panic!("not a failure"),
        };
        assert_eq!(failed(HostError::Cancelled), FetchError::Cancelled);
        assert_eq!(failed(HostError::NotFound), FetchError::Status(404));
        // A wrong key is not tried again.
        assert!(!failed(HostError::WrongKey).retryable());
        for error in [
            HostError::Refused("quota".into()),
            HostError::Network("quota".into()),
        ] {
            assert_eq!(failed(error), FetchError::Network("quota".into()));
        }
    }

    fn post(creator: &str, id: &str, title: &str) -> Post {
        serde_json::from_value(json!({
            "id": id, "service": "patreon", "creatorId": creator, "title": title,
            "contentHtml": "<p>Body</p>", "published": null, "added": null, "edited": null,
            "tags": [], "files": [], "url": "u", "nextId": null, "prevId": null,
        }))
        .unwrap()
    }

    fn posts_request(creator: Option<CreatorInfo>, posts: Vec<Post>) -> JobRequest {
        JobRequest::Posts {
            title: None,
            creator,
            posts: posts
                .into_iter()
                .map(|post| SelectedPost {
                    post,
                    file_indexes: None,
                })
                .collect(),
            options: JobOverrides::default(),
        }
    }

    #[test]
    fn a_new_job_is_named_after_what_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        core.settings.write().save_content = ContentFormat::Txt;
        let cat = CreatorInfo {
            service: "patreon".into(),
            id: "7".into(),
            name: "Cat".into(),
        };
        let made = |request| core.engine.job(&core.engine.create(request)).unwrap();
        let empty = made(posts_request(None, vec![]));
        assert_eq!(
            (empty.title.as_str(), empty.subtitle.as_str()),
            ("Posts", "")
        );
        let untitled = made(posts_request(Some(cat.clone()), vec![post("7", "42", "")]));
        assert_eq!(
            (untitled.title.as_str(), untitled.subtitle.as_str()),
            ("42", "Cat")
        );
        let refs = made(JobRequest::Refs {
            picks: Default::default(),
            title: None,
            creator: Some(cat),
            refs: vec![PostRef {
                service: "patreon".into(),
                creator_id: "7".into(),
                post_id: "1".into(),
            }],
            options: JobOverrides::default(),
        });
        assert_eq!(
            (refs.title.as_str(), refs.subtitle.as_str()),
            ("Posts: 1", "Cat")
        );
        // The same post id at two creators: every item keeps its own id.
        let both = made(posts_request(
            None,
            vec![post("7", "5", "A"), post("8", "5", "B")],
        ));
        let ids: HashSet<&str> = both.items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!((both.items.len(), ids.len()), (2, 2), "{ids:?}");
    }

    struct Told(Mutex<Vec<(String, usize)>>);

    impl Hooks for Told {
        fn job_finished(&self, job: &Job, _: &HistoryEntry, still_running: usize) {
            self.0.lock().push((job.id.clone(), still_running));
        }
    }

    #[test]
    fn a_finished_job_is_reported_and_kept_in_the_history() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let told = Arc::new(Told(Mutex::new(Vec::new())));
        core.engine.set_hooks(Arc::clone(&told) as Arc<dyn Hooks>);
        queue(&core, "j", vec![file("a.png", None)]);
        queue(&core, "other", vec![file("b.png", None)]);
        core.engine.settle(
            "j",
            "a.png",
            Outcome::Done {
                target: dir.path().join("out/A/a.png"),
                bytes: 3,
            },
        );
        assert_eq!(*told.0.lock(), [("j".to_string(), 1)]);
        assert_eq!(core.engine.job("j").unwrap().status, JobStatus::Done);
        let history = core.store.list_history();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, "j");
    }

    #[test]
    fn a_file_that_cannot_be_had_falls_back_to_its_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let mut i = file("a.png", Some("abc"));
        if let ItemKind::File { source, .. } = &mut i.kind {
            source.thumbnail = Some("https://img.pawchive.pw/thumb/a.png".into());
        }
        i.status = ItemStatus::Active;
        queue(&core, "j", vec![i]);
        core.engine.state.lock().jobs[0].options.thumbnail_fallback = true;
        core.engine
            .settle("j", "a.png", Outcome::Failed(FetchError::Status(404)));
        let again = item_of(&core, "j", "a.png");
        assert_eq!(
            (again.status, again.fallback, again.attempts),
            (ItemStatus::Pending, true, 0)
        );
        let ItemKind::File { source, hash, .. } = again.kind else {
            panic!();
        };
        assert_eq!(
            source.url.as_deref(),
            Some("https://img.pawchive.pw/thumb/a.png")
        );
        assert_eq!((source.thumbnail, hash), (None, None));
        // The thumbnail missing too is the end.
        core.engine
            .settle("j", "a.png", Outcome::Failed(FetchError::Status(404)));
        assert_eq!(item_of(&core, "j", "a.png").status, ItemStatus::Failed);
    }

    #[tokio::test]
    async fn resuming_or_retrying_a_job_still_looking_up_looks_again() {
        let rig = rig().await;
        rig.on("/api/v1/patreon/user/7/profile", ResponseTemplate::new(404))
            .await;
        let engine = &rig.core.engine;
        for (id, action, status) in [
            ("paused", JobAction::Resume, JobStatus::Paused),
            ("failed", JobAction::Retry, JobStatus::Failed),
        ] {
            queue(&rig.core, id, vec![]);
            {
                let mut state = engine.state.lock();
                let job = state.jobs.last_mut().unwrap();
                job.status = status;
                job.error = Some("old".into());
                job.request = Some(creator_request(|_| {}));
            }
            engine.act(id, action);
            let job = resolved(&rig.core, id).await;
            // The lookup ran again: this creator is gone.
            assert_eq!(job.status, JobStatus::Failed, "{id}");
            assert!(job.error.unwrap().contains("404"), "{id}");
        }
    }

    /// Cancelled while a creator is looked through, and tried again: the
    /// lookup goes on where it stopped, so no post is left out.
    #[tokio::test]
    async fn trying_again_goes_on_with_a_cancelled_lookup() {
        let rig = rig().await;
        rig.on(
            "/api/v1/patreon/user/7/profile",
            ResponseTemplate::new(200)
                .set_body_json(json!({"id": "7", "name": "Cat", "service": "patreon"})),
        )
        .await;
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200).set_body_json(creator_posts(&["1", "2"])),
        )
        .await;
        let second = "/api/v1/patreon/user/7/post/2";
        Mock::given(method("GET"))
            .and(path(second))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(60)))
            .up_to_n_times(1)
            .mount(&rig.server)
            .await;
        rig.core.settings.write().save_metadata = true;
        let engine = &rig.core.engine;
        let id = engine.create(creator_request(|_| {}));
        asked(&rig.server, second, 1).await;
        engine.act(&id, JobAction::Cancel);
        let job = engine.job(&id).unwrap();
        assert_eq!((job.status, job.refs.len()), (JobStatus::Cancelled, 1));
        engine.act(&id, JobAction::Retry);
        let job = resolved(&rig.core, &id).await;
        assert_eq!((job.refs.len(), job.post_count), (2, 2));
        assert_eq!((job.request, job.error), (None, None));
        assert_eq!(job.status, JobStatus::Queued);
        assert!(job.items.iter().all(|i| i.status == ItemStatus::Pending));
    }

    /// Cancelled while any of the answers a download waits for is on its way.
    #[tokio::test]
    async fn a_lookup_can_be_called_off_at_every_step() {
        const POST: &str = "/api/v1/patreon/user/7/post/1";
        const COMMENTS: &str = "/api/v1/patreon/user/7/post/1/comments";
        const PROFILE: &str = "/api/v1/patreon/user/7/profile";
        const FOUND: &str = "/api/v1/posts";
        let raw = || creator_posts(&["1"])[0].clone();
        let one =
            || crate::pawchive::normalize::normalize_post(serde_json::from_value(raw()).unwrap());
        let search = || JobRequest::Search {
            site: crate::pawchive::urls::Site::Pawchive,
            query: "cat".into(),
            limit: 5,
            options: JobOverrides::default(),
        };
        let refs = || JobRequest::Refs {
            picks: Default::default(),
            title: None,
            creator: None,
            refs: vec![PostRef {
                service: "patreon".into(),
                creator_id: "7".into(),
                post_id: "1".into(),
            }],
            options: JobOverrides::default(),
        };
        let posts = || JobRequest::Posts {
            title: None,
            creator: None,
            posts: vec![SelectedPost {
                post: one(),
                file_indexes: None,
            }],
            options: JobOverrides::default(),
        };
        let steps = [
            (search(), FOUND),
            (search(), POST),
            (search(), COMMENTS),
            (search(), PROFILE),
            (refs(), PROFILE),
            (refs(), COMMENTS),
            (creator_request(|_| {}), COMMENTS),
            (posts(), COMMENTS),
        ];
        for (request, slow) in steps {
            let rig = rig().await;
            rig.core.settings.write().links_in_comments = true;
            for (at, answer) in [
                (FOUND, json!([raw()])),
                ("/api/v1/patreon/user/7/posts", json!([raw()])),
                (POST, raw()),
                (COMMENTS, json!([])),
                (
                    PROFILE,
                    json!({ "id": "7", "name": "Cat", "service": "patreon" }),
                ),
            ] {
                let mut answer = ResponseTemplate::new(200).set_body_json(answer);
                if at == slow {
                    answer = answer.set_delay(Duration::from_secs(60));
                }
                rig.on(at, answer).await;
            }
            let engine = &rig.core.engine;
            let id = engine.create(request);
            asked(&rig.server, slow, 1).await;
            engine.act(&id, JobAction::Cancel);
            // Long enough for the lookup to end, which changes nothing.
            tokio::time::sleep(Duration::from_millis(100)).await;
            let job = engine.job(&id).unwrap();
            assert_eq!(
                (job.status, job.post_count),
                (JobStatus::Cancelled, 0),
                "{slow}"
            );
        }
    }

    /// From the page of a post, too, and for those who only download them.
    #[tokio::test]
    async fn a_link_in_the_comments_of_a_picked_post_is_downloaded() {
        let rig = rig().await;
        {
            let mut s = rig.core.settings.write();
            s.links_in_comments = true;
            s.save_links = false;
            s.download_outside_links = true;
        }
        rig.on(
            "/api/v1/patreon/user/7/post/1/comments",
            ResponseTemplate::new(200).set_body_json(json!([
                { "id": "c", "content": "https://pixeldrain.com/u/xyz" }
            ])),
        )
        .await;
        let picked = |id: &str| {
            let raw = creator_posts(&[id])[0].clone();
            SelectedPost {
                post: crate::pawchive::normalize::normalize_post(
                    serde_json::from_value(raw).unwrap(),
                ),
                file_indexes: Some(vec![1]),
            }
        };
        let id = rig.core.engine.create(JobRequest::Posts {
            title: None,
            creator: None,
            // (One of them twice, and the other without comments.)
            posts: vec![picked("1"), picked("2"), picked("1")],
            options: JobOverrides::default(),
        });
        let job = resolved(&rig.core, &id).await;
        assert_eq!((job.post_count, job.title.as_str()), (2, "Post 1"));
        let is_link =
            |i: &&Item| matches!(&i.kind, ItemKind::External { url, .. } if url.ends_with("/xyz"));
        assert_eq!(job.items.iter().filter(is_link).count(), 1);
    }

    /// The link to a deleted file may be in the comments only, so they are
    /// read again for a downloaded post that lost a file of its links.
    #[tokio::test]
    async fn comments_are_read_again_for_a_post_that_lost_a_file_of_a_link() {
        let rig = rig().await;
        let link = "https://pixeldrain.com/u/xyz";
        rig.on(
            "/api/v1/patreon/user/7/post/1/comments",
            ResponseTemplate::new(200).set_body_json(json!([{ "id": "c", "content": link }])),
        )
        .await;
        let store = &rig.core.store;
        store.record_post("patreon:7:1", "One", 1).unwrap();
        let file = rig.out().join("a.png");
        put(&file, b"a");
        store
            .record_outside("patreon:7:1", link, "Pixeldrain:xyz", &file, 1, 1)
            .unwrap();
        let mut options = options_of(&rig.core);
        options.comment_links = true;
        let links = || async {
            let cancel = CancellationToken::new();
            let post = post("7", "1", "One");
            let read = rig.core.engine.with_comment_links(post, &options, &cancel);
            read.await.unwrap().links
        };
        // All there: nothing is asked.
        assert!(links().await.is_empty());
        assert!(rig.server.received_requests().await.unwrap().is_empty());
        std::fs::remove_file(&file).unwrap();
        assert_eq!(links().await, [link]);
    }

    /// Keys and passwords are in shared links: what a download is called,
    /// its folder and the history's titles never hold them.
    #[tokio::test]
    async fn nothing_a_download_shows_holds_the_key_of_its_link() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let engine = &core.engine;
        for url in [
            "https://me:secret@example.com/a.zip?token=secret#secret",
            "https://me:secret@example.com?token=secret",
            "https://www.dropbox.com/scl/fi/a/b.bin?rlkey=secret",
            "https://me:secret@nowhere.invalid/page?key=secret#secret",
            "me:secret@nowhere/?key=secret",
            "https://me:se?cret@nowhere.invalid/",
        ] {
            let id = engine.create(JobRequest::Link {
                url: url.into(),
                title: None,
                options: JobOverrides::default(),
            });
            let job = engine.job(&id).unwrap();
            let items = job.items.iter().map(|i| (&i.label, &i.path));
            let shown = format!(
                "{} {} {:?}",
                job.title,
                job.subtitle,
                items.collect::<Vec<_>>()
            );
            assert!(
                !shown.contains("secret") && !shown.contains("me:"),
                "{shown}"
            );
            assert!(!shown.contains("cret@"), "{shown}");
            // (The link itself stays, to download it again.)
            assert_eq!(job.asked.only_links, Some(vec![url.to_string()]));
        }
    }

    #[test]
    fn a_lookup_called_off_writes_nothing_any_more() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        queue(&core, "j", vec![]);
        let lookup = CancellationToken::new();
        let write = |id: &str, title: &str| {
            core.engine
                .found(id, &lookup, |job| job.title = title.into());
            core.engine.job("j").unwrap().title
        };
        assert_eq!(write("j", "Found"), "Found");
        assert_eq!(write("nobody", "Lost"), "Found");
        lookup.cancel();
        assert_eq!(write("j", "Late"), "Found");
    }

    /// The app was closed right after an archive got its name. "Keep both" is
    /// for another one of that name.
    #[tokio::test]
    async fn an_archive_that_was_ready_is_not_made_twice() {
        let rig = rig().await;
        rig.core.settings.write().conflict_action = ConflictAction::Uniquify;
        rig.serve("/one", b"one").await;
        let page = || {
            let mut page = entry("1.png", Some("https://n1.pawchive.pw/one"));
            page.hash = Some(sha(b"one"));
            zip("z.zip", vec![page])
        };
        let told = |id: &'static str, change: fn(&mut Job)| {
            queue(&rig.core, id, vec![page()]);
            let mut state = rig.core.engine.state.lock();
            state.reserved.clear();
            change(state.jobs.last_mut().unwrap());
            let rig = &rig;
            async move { run(&rig.core, id, "z.zip").await }
        };
        assert_eq!(told("a", |_| {}).await, "done 3");
        assert_eq!(told("b", |_| {}).await, "skipped Exists");
        // Asked for once more, and with another file in it.
        let again = |j: &mut Job| j.options.skip_downloaded = false;
        assert_eq!(told("c", again).await, "done 3");
        let other = |j: &mut Job| {
            if let ItemKind::Zip { entries, .. } = &mut j.items[0].kind {
                entries[0].hash = None;
            }
        };
        assert_eq!(told("d", other).await, "done 3");
        assert_eq!(files_in(&rig.out().join("A")), 3);
    }

    /// Closed in the middle of an archive, and planned anew with one file less:
    /// what is there is not taken for another file.
    #[tokio::test]
    async fn a_file_waiting_for_its_archive_stays_that_file() {
        let rig = rig().await;
        rig.serve("/two", b"second").await;
        let one = entry("1.png", Some("https://n1.pawchive.pw/one"));
        let two = entry("2.png", Some("https://n1.pawchive.pw/two"));
        queue(&rig.core, "j", vec![zip("z.zip", vec![two])]);
        let folder = Engine::staging_dir(&options_of(&rig.core), "j", "z.zip");
        for ending in ["bin", "part"] {
            put(&staged(&folder, &one, ending), b"first");
        }
        assert_eq!(run(&rig.core, "j", "z.zip").await, "done 6");
        let archive = std::fs::File::open(rig.out().join("A/z.zip")).unwrap();
        let mut archive = zip::ZipArchive::new(archive).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut archive.by_index(0).unwrap(), &mut text).unwrap();
        assert_eq!((archive.len(), text.as_str()), (1, "second"));
    }

    /// A copy of a size that is not wanted is not in the archive either when the
    /// site asked for a pause in between.
    #[tokio::test]
    async fn a_file_refused_for_its_size_stays_refused() {
        let rig = rig().await;
        rig.core.settings.write().complete_folders = true;
        let large = rig.out().join("B/large.png");
        put(&large, b"large");
        let at = large.to_string_lossy();
        let store = &rig.core.store;
        store
            .record_file(&sha(b"large"), "patreon:7:9", &at, 1)
            .unwrap();
        let mut first = entry("1.png", Some("https://n1.pawchive.pw/one"));
        first.hash = Some(sha(b"large"));
        let second = entry("2.png", Some("https://n1.pawchive.pw/two"));
        let mut both = zip("z.zip", vec![first, second]);
        both.sizes = Some(crate::jobs::filter::Sizes { min: 0, max: 3 });
        queue(&rig.core, "j", vec![both]);
        let busy = ResponseTemplate::new(429);
        Mock::given(path("/two"))
            .respond_with(busy)
            .up_to_n_times(1)
            .mount(&rig.server)
            .await;
        rig.serve("/two", b"two").await;
        let told = run(&rig.core, "j", "z.zip").await;
        assert!(told.starts_with("failed RateLimited"), "{told}");
        assert_eq!(run(&rig.core, "j", "z.zip").await, "done 3");
        assert_eq!(inside(&rig.out().join("A/z.zip")), ["2.png two"]);
    }

    fn active(core: &Core) -> Vec<String> {
        let state = core.engine.state.lock();
        let mut all: Vec<String> = state.active.keys().cloned().collect();
        all.sort();
        all
    }

    /// The limits are for all sites, a pause only for the one that asked.
    #[tokio::test]
    async fn a_site_that_asks_to_wait_holds_only_its_own_files() {
        let rig = slow_rig().await;
        let engine = &rig.core.engine;
        rig.core.settings.write().concurrency = 2;
        engine
            .client
            .limiter
            .note("https://n1.pawchive.pw/x", 429, Some("60"));
        let mut other = file("k.png", None);
        other.post.service = "patreon@kemono".into();
        let text = item("t.txt", ItemKind::Text { text: "t".into() });
        queue(&rig.core, "j", vec![file("a.png", None), other, text]);
        engine.pump();
        assert_eq!(active(&rig.core), ["j/k.png", "j/t.txt"]);
        // Its files go on when the pause is over.
        let wake = engine.next_wake().unwrap();
        assert!((55..=60).contains(&wake.as_secs()), "{wake:?}");
        engine.state.lock().rested_at = Some(Instant::now());
        assert_eq!(engine.next_wake(), None);
    }

    #[tokio::test]
    async fn a_clock_set_back_makes_nothing_wait_for_hours() {
        let rig = rig().await;
        let engine = &rig.core.engine;
        let hours = 3 * 3_600_000;
        let mut soon = file("soon.png", None);
        soon.not_before = Some(now_ms() + 60_000);
        let mut late = file("late.png", None);
        late.not_before = Some(now_ms() + hours);
        late.post.post_id = "2".into();
        queue(&rig.core, "j", vec![soon, late]);
        let wake = engine.next_wake().unwrap();
        assert!(wake <= Duration::from_secs(60), "{wake:?}");
        engine.pump();
        assert_eq!(active(&rig.core), ["j/late.png"]);

        let mut failed = file("f.png", None);
        failed.status = ItemStatus::Failed;
        failed.failed_at = Some(now_ms() + hours);
        queue(&rig.core, "f", vec![failed]);
        assert_eq!(engine.auto_retry(60_000, 1), 1);
        assert!(!went_by(5, 9, 5) && went_by(5, 10, 5));
    }

    #[tokio::test]
    async fn a_failed_lookup_is_tried_again_by_itself() {
        let rig = rig().await;
        let engine = &rig.core.engine;
        let profile = "/api/v1/patreon/user/7/profile";
        let posts = "/api/v1/patreon/user/7/posts";
        engine.client.configure(0, Duration::ZERO);
        Mock::given(path(posts))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(2)
            .mount(&rig.server)
            .await;
        for (at, body) in [
            (posts, creator_posts(&["1"])),
            (
                profile,
                json!({"id": "7", "name": "Cat", "service": "patreon"}),
            ),
        ] {
            rig.on(at, ResponseTemplate::new(200).set_body_json(body))
                .await;
        }
        let id = engine.create(creator_request(|_| {}));
        assert_eq!(resolved(&rig.core, &id).await.status, JobStatus::Failed);
        assert_eq!(engine.auto_retry(60_000, 2), 0);
        assert_eq!(engine.auto_retry(0, 2), 1);
        let job = resolved(&rig.core, &id).await;
        assert_eq!((job.status, job.lookups), (JobStatus::Failed, 1));
        assert_eq!(engine.auto_retry(0, 1), 0);
        assert_eq!(engine.auto_retry(0, 2), 1);
        let job = resolved(&rig.core, &id).await;
        assert_eq!((job.status, job.lookups), (JobStatus::Queued, 0));
        assert_eq!(job.refs.len(), 1);
        // A creator the site does not have is not asked for again.
        let nobody = creator_request(|r| match r {
            JobRequest::Creator { creator_id, .. } => *creator_id = "8".into(),
            other => panic!("{other:?}"),
        });
        let id = engine.create(nobody);
        assert!(resolved(&rig.core, &id).await.gone);
        assert_eq!(engine.auto_retry(0, 2), 0);
    }

    /// Two downloads have the same post: one is at it, the other waits, and
    /// finds then what is there.
    #[tokio::test]
    async fn two_downloads_are_never_at_the_same_post() {
        let first = rig().await;
        let text = || {
            let mut text = item("7:content.txt", ItemKind::Text { text: "t".into() });
            text.path = "content.txt".into();
            text
        };
        let mut same = of_post("9", Some("aa"));
        same.id = "same".into();
        queue(&first.core, "one", vec![text(), of_post("8", Some("aa"))]);
        queue(&first.core, "two", vec![text(), same]);
        first.core.engine.pump();
        assert_eq!(active(&first.core), ["one/7:content.txt", "one/a.png"]);

        let rig = rig().await;
        let engine = &rig.core.engine;
        rig.core.settings.write().conflict_action = ConflictAction::Uniquify;
        queue(&rig.core, "one", vec![text()]);
        queue(&rig.core, "two", vec![text()]);
        assert_eq!(go(&rig.core, "one", "7:content.txt").await, "Done");
        assert_eq!(go(&rig.core, "two", "7:content.txt").await, "Skipped");
        assert_eq!(saved(&rig.out()), pairs(&[("content.txt", "t")]));
        // Asked for later, once more is what was wanted. So it is without the
        // skipping, and when the file was deleted.
        let once_more = |id: &str, change: fn(&mut Job)| {
            queue(&rig.core, id, vec![text()]);
            change(engine.state.lock().jobs.last_mut().unwrap());
        };
        once_more("later", |j| j.created_at = now_ms() + 1);
        assert_eq!(go(&rig.core, "later", "7:content.txt").await, "Done");
        once_more("again", |j| j.options.skip_downloaded = false);
        assert_eq!(go(&rig.core, "again", "7:content.txt").await, "Done");
        std::fs::remove_dir_all(rig.out()).unwrap();
        once_more("gone", |_| {});
        assert_eq!(go(&rig.core, "gone", "7:content.txt").await, "Done");

        // Two archives of the post, each with a file of its own picked.
        for (id, name) in [("zip-1", "1.png"), ("zip-2", "2.png")] {
            rig.serve(&format!("/{name}"), name.as_bytes()).await;
            let mut page = entry(name, Some(&format!("https://n1.pawchive.pw/{name}")));
            page.hash = Some(sha(name.as_bytes()));
            queue(&rig.core, id, vec![zip("z.zip", vec![page])]);
        }
        for id in ["zip-1", "zip-2"] {
            assert_eq!(go(&rig.core, id, "z.zip").await, "Done");
        }
        // The lists of links of two downloads are two, and a thumbnail does not
        // stand for the file.
        let options = options_of(&rig.core);
        let mut thumbnail = file("a.png", None);
        assert!(same_work(&options, &thumbnail).is_some());
        thumbnail.fallback = true;
        for other in [
            item("job:links", ItemKind::Links { urls: vec![] }),
            thumbnail,
            file("a.png", Some("aa")),
        ] {
            assert_eq!(same_work(&options, &other), None);
        }
    }

    /// Tried again after a restart, or before the job was saved with it: an older
    /// note does not take that back.
    #[test]
    fn a_retry_counts_more_than_what_was_noted_before() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let engine = &core.engine;
        queue(&core, "j", vec![file("a.png", None), file("b.png", None)]);
        engine.with_job("j", |j| j.status = JobStatus::Running);
        engine.save();
        let status = || core.store.load_jobs()[0].items[0].status;
        let exists = || Outcome::Skipped(SkipReason::Exists);
        engine.settle("j", "a.png", exists());
        assert_eq!(status(), ItemStatus::Skipped);
        engine.retry_item("j", "a.png");
        engine.save();
        assert_eq!(status(), ItemStatus::Pending);

        engine.settle("j", "a.png", exists());
        engine.state.lock().jobs.clear();
        engine.state.lock().noted = 0;
        engine.restore();
        engine.retry_item("j", "a.png");
        engine.save();
        assert_eq!(status(), ItemStatus::Pending);
    }

    /// Notes of a post that is still looked up are saved with the job, and gone
    /// with the lookup, which counts at once when the job is paused, too.
    #[tokio::test]
    async fn a_lookup_that_ends_while_paused_is_saved() {
        let rig = rig().await;
        let engine = &rig.core.engine;
        rig.on(
            "/api/v1/patreon/user/7/profile",
            ResponseTemplate::new(200)
                .set_body_json(json!({"id": "7", "name": "Cat", "service": "patreon"})),
        )
        .await;
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200)
                .set_body_json(creator_posts(&["1"]))
                .set_delay(Duration::from_millis(300)),
        )
        .await;
        let id = engine.create(creator_request(|_| {}));
        let over = file("elsewhere", None);
        engine.with_job(&id, |j| j.noted.insert(over.id.clone(), over));
        engine.act(&id, JobAction::Pause);
        let saved = || rig.core.store.load_jobs().remove(0);
        assert_eq!((saved().noted.len(), saved().refs.len()), (1, 0));
        assert!(resolved(&rig.core, &id).await.request.is_none());
        engine.write_queue(false);
        assert_eq!((saved().noted.len(), saved().refs.len()), (0, 1));
        assert_eq!(saved().status, JobStatus::Paused);
    }

    /// The outside links of a post are there when none has anything left to
    /// bring; one that leads nowhere has not.
    #[test]
    fn texts_are_noted_with_their_post() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let link = |n: u32| {
            let url = format!("https://mediafire.com/file/{n}");
            let host = crate::hosts::Host::Mediafire;
            item(&format!("7:link:{n}"), ItemKind::External { url, host })
        };
        let comments = ItemKind::Comments {
            title: "T".into(),
            url: "u".into(),
        };
        let items = vec![link(1), link(2), item("7:comments", comments)];
        let post = items[0].post.key();
        queue(&core, "j", items);
        let ends = |id: &str, outcome: Outcome| {
            core.engine.settle("j", id, outcome);
            let mut has: Vec<_> = core.store.texts_of(&post).into_iter().collect();
            has.sort();
            has
        };
        let failed = |status| Outcome::Failed(FetchError::Status(status));
        core.settings.write().max_retries = 0;
        assert!(ends("7:link:1", failed(404)).is_empty());
        assert!(ends("7:link:2", failed(500)).is_empty());
        let empty = Outcome::Skipped(SkipReason::Empty);
        assert_eq!(ends("7:comments", empty), ["comments"]);
        core.engine.retry_item("j", "7:link:2");
        let there = Outcome::Skipped(SkipReason::Exists);
        assert_eq!(ends("7:link:2", there), ["comments", "outside"]);
        // Of the post's own file nothing is said.
        assert!(texts_of(&file("a.png", None)).is_empty());
    }

    /// The app was closed between giving a ZIP its name and unpacking it.
    #[tokio::test]
    async fn a_zip_that_was_not_unpacked_yet_is_after_a_restart() {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("in.txt", options).unwrap();
        std::io::Write::write_all(&mut writer, b"inside").unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        // The name can be in the queue already, or not yet.
        for known in [false, true] {
            for action in [ConflictAction::Skip, ConflictAction::Uniquify] {
                let rig = rig().await;
                {
                    let mut s = rig.core.settings.write();
                    s.extract_archives = "keep".into();
                    s.conflict_action = action;
                }
                let mut pack = file("pack.zip", Some(&sha(&bytes)));
                let folder = rig.out().join("A");
                let at = folder.join("pack.zip");
                put(&at, &bytes);
                put(&folder.join("pack/.unpacking-0-0.part"), b"ins");
                rig.core.store.own(&at, &pack.post.key()).unwrap();
                pack.target = known.then(|| at.to_string_lossy().into_owned());
                queue(&rig.core, "j", vec![pack]);
                assert_eq!(go(&rig.core, "j", "pack.zip").await, "Done");
                let there = saved(&folder.join("pack"));
                assert_eq!(there, pairs(&[("in.txt", "inside")]), "{known} {action:?}");
                assert_eq!(files_in(&folder), 2);
            }
        }
    }

    /// A running job of a large creator is megabytes of text: it is not written
    /// each time a file came, but what came is.
    #[test]
    fn a_large_running_job_is_not_written_all_the_time() {
        assert_eq!(save_pause(100_000), Duration::from_millis(720));
        assert_eq!(save_pause(9_000_000).as_secs(), 64);
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let text = "x".repeat(3_000_000);
        let large = item("t.txt", ItemKind::Text { text });
        let files = ["a.png", "b.png"].map(|id| file(id, None));
        queue(&core, "large", [vec![large], files.to_vec()].concat());
        queue(&core, "small", vec![]);
        let engine = &core.engine;
        for job in &mut engine.state.lock().jobs {
            job.status = JobStatus::Running;
        }
        let status = |job: &str, id: &str| {
            let jobs = core.store.load_jobs();
            let job = jobs.into_iter().find(|j| j.id == job).unwrap();
            job.items.into_iter().find(|i| i.id == id).unwrap().status
        };
        let written = || {
            let jobs = core.store.load_jobs();
            jobs.iter().map(|j| j.title.clone()).collect::<Vec<_>>()
        };
        let rename = |to: &str| {
            for job in &mut engine.state.lock().jobs {
                job.title = to.into();
            }
        };
        assert!(!engine.write_queue(false));
        assert_eq!(written(), ["large", "small"]);
        rename("new");
        // Something is left for later.
        assert!(engine.write_queue(false));
        assert_eq!(written(), ["large", "small"]);
        // What came to an end is known all the same.
        let done = |id: &str| {
            let target = dir.path().join(id);
            engine.settle("large", id, Outcome::Done { target, bytes: 1 });
        };
        done("a.png");
        assert_eq!(status("large", "a.png"), ItemStatus::Done);
        // Somebody pressed something: at once. So is a job that is over.
        engine.act("large", JobAction::Pause);
        assert_eq!(written()[0], "new");
        done("b.png");
        engine.write_queue(false);
        rename("newer");
        engine.save();
        assert_eq!(written(), ["newer", "newer"]);
        assert_eq!(status("large", "b.png"), ItemStatus::Done);
    }

    /// The app was closed right after the last file of a download: it is over.
    #[test]
    fn a_download_whose_last_file_was_noted_is_over() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        queue(&core, "j", vec![file("a.png", None)]);
        queue(&core, "open", vec![file("b.png", None)]);
        core.engine.save();
        let target = dir.path().join("a.png");
        (core.engine).settle("j", "a.png", Outcome::Done { target, bytes: 1 });
        core.engine.state.lock().jobs.clear();
        core.engine.restore();
        let status = |id: &str| core.engine.job(id).unwrap().status;
        assert_eq!(status("j"), JobStatus::Done);
        assert_eq!(status("open"), JobStatus::Queued);
    }

    #[test]
    fn a_queue_that_cannot_be_read_is_said_and_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        queue(&core, "j", vec![]);
        core.engine.save();
        core.engine.state.lock().jobs.clear();
        core.store.break_reads("jobs", true);
        core.engine.restore();
        let log = core.log.entries();
        let said = log.iter().filter(|e| e.message.contains("Could not read"));
        assert_eq!(said.count(), 1);
        core.store.break_reads("jobs", false);
        core.engine.restore();
        assert_eq!(core.engine.summaries().len(), 1);
    }

    /// No room for the queue: said once, and saved when there is some again.
    #[test]
    fn a_queue_that_cannot_be_saved_is_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        queue(&core, "j", vec![file("a.png", None)]);
        core.store.fill("jobs", true);
        core.store.fill("job_items", true);
        assert!(core.engine.write_queue(false) && core.engine.write_queue(false));
        assert!(core.engine.library_full());
        let target = dir.path().join("a.png");
        (core.engine).settle("j", "a.png", Outcome::Done { target, bytes: 1 });
        let log = core.log.entries();
        let said = log.iter().filter(|e| e.message.contains("Could not save"));
        assert_eq!(said.count(), 1);
        core.store.fill("jobs", false);
        core.store.fill("job_items", false);
        assert!(!core.engine.write_queue(false) && !core.engine.library_full());
        assert_eq!(core.store.load_jobs()[0].items[0].status, ItemStatus::Done);
    }

    #[tokio::test]
    async fn a_list_that_never_ends_is_left() {
        let rig = rig().await;
        rig.on(
            "/api/v1/patreon/user/7/profile",
            ResponseTemplate::new(200)
                .set_body_json(json!({"id": "7", "name": "Cat", "service": "patreon"})),
        )
        .await;
        let posts: Vec<_> = (100..150)
            .map(|id| json!({"id": id.to_string(), "user": "7", "service": "patreon"}))
            .collect();
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200).set_body_json(posts),
        )
        .await;
        rig.core.settings.write().save_links = false;
        let id = rig.core.engine.create(creator_request(|_| {}));
        let job = resolved(&rig.core, &id).await;
        assert_eq!((job.refs.len(), job.scan.unwrap().pages), (50, 3));
    }

    /// What a transfer is at in tests that are not about it.
    fn at_nothing(job: &str) -> Work {
        let item = item("nothing", ItemKind::Text { text: "".into() });
        Work::of(job, &item, Lane::Regular)
    }

    /// Marks an item as being downloaded.
    fn started(core: &Core, job: &str, item: &str) {
        let mut state = core.engine.state.lock();
        let running = Active {
            cancel: CancellationToken::new(),
            stop: None,
            progress: Progress::new(),
            label: item.into(),
            work: at_nothing(job),
        };
        state.active.insert(key(job, item), running);
        let jobs = state.jobs.iter_mut().filter(|j| j.id == job);
        for i in jobs.flat_map(|j| &mut j.items).filter(|i| i.id == item) {
            i.status = ItemStatus::Active;
        }
    }

    /// A download tried again still knows the name it had, which another one
    /// can have by now.
    #[test]
    fn a_name_another_download_took_stays_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let engine = &core.engine;
        let target = dir.path().join("out/a.png");
        put(&part_path(&target), b"half");
        let mut old = file("a.png", None);
        old.target = Some(target.to_string_lossy().into_owned());
        queue(&core, "old", vec![old, file("b.png", None)]);
        let owner = || engine.state.lock().reserved.get(&fold(&target)).cloned();
        let theirs = key("new", "a.png");
        let held = engine.state.lock().reserved.insert(fold(&target), theirs);
        assert_eq!(held, None);
        for error in [FetchError::Offline, FetchError::Cancelled] {
            started(&core, "old", "a.png");
            if error == FetchError::Cancelled {
                engine.act("old", JobAction::Cancel);
            }
            engine.settle("old", "a.png", Outcome::Failed(error));
            assert_eq!(owner(), Some(key("new", "a.png")));
            assert!(part_path(&target).exists());
        }
    }

    /// Two downloads can have the same link: what one has so far stays when
    /// the other is cancelled.
    #[test]
    fn the_parts_of_a_link_stay_while_another_download_needs_them() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let link = "https://mediafire.com/file/abc";
        let external = |folder: &str, url: &str| {
            let mut i = item(
                "l",
                ItemKind::External {
                    url: url.into(),
                    host: crate::hosts::Host::Mediafire,
                },
            );
            i.path = folder.into();
            i
        };
        let part = hosted_part_path(&dir.path().join("out/A/Links/f.zip"), link);
        put(&part, b"half");
        queue(&core, "elsewhere", vec![external("B", link)]);
        queue(
            &core,
            "other",
            vec![external("A", "https://mediafire.com/file/xyz")],
        );
        queue(&core, "one", vec![external("A", link)]);
        queue(&core, "two", vec![external("A", link)]);
        core.engine.act("one", JobAction::Cancel);
        assert!(part.exists());
        core.engine.act("two", JobAction::Cancel);
        assert!(!part.exists());
    }

    /// An archive still being put together when its job fails keeps its folder
    /// until it is done.
    #[test]
    fn the_work_folder_stays_while_something_writes_there() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        queue(&core, "j", vec![zip("z.zip", vec![])]);
        let work = dir.path().join("out").join(STAGING).join("j");
        put(&work.join("z_zip/0.bin"), b"file");
        started(&core, "j", "z.zip");
        {
            let mut state = core.engine.state.lock();
            state.jobs[0].status = JobStatus::Failed;
            core.engine.finalize(&mut state, "j");
        }
        assert!(work.exists());
        let error = FetchError::Disk("full".into());
        core.engine.settle("j", "z.zip", Outcome::Failed(error));
        assert!(!work.parent().unwrap().exists());
    }

    /// The name of a file still being written stays taken after cancelling, so
    /// that another one does not write to it once the job is tried again.
    #[test]
    fn a_name_is_free_only_once_its_transfer_has_ended() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let engine = &core.engine;
        let target = dir.path().join("out/a.png");
        let owner = || engine.state.lock().reserved.get(&fold(&target)).cloned();
        let run = |id: &str| {
            let mut item = file("a.png", None);
            item.status = ItemStatus::Active;
            item.target = Some(target.to_string_lossy().into_owned());
            queue(&core, id, vec![item, file("b.png", None)]);
            put(&part_path(&target), b"half");
            let mut state = engine.state.lock();
            state.reserved.insert(fold(&target), key(id, "a.png"));
            state.active.insert(
                key(id, "a.png"),
                Active {
                    cancel: CancellationToken::new(),
                    stop: None,
                    progress: Progress::new(),
                    label: "a.png".into(),
                    work: at_nothing(id),
                },
            );
        };
        let end = |id: &str| engine.settle(id, "a.png", Outcome::Failed(FetchError::Cancelled));

        run("again");
        engine.act("again", JobAction::Cancel);
        assert_eq!(owner(), Some(key("again", "a.png")));
        engine.act("again", JobAction::Retry);
        end("again");
        assert_eq!(owner(), Some(key("again", "a.png")));
        assert!(part_path(&target).exists());
        engine.act("again", JobAction::Remove);
        assert_eq!(owner(), None);

        run("over");
        engine.act("over", JobAction::Cancel);
        end("over");
        assert_eq!(owner(), None);
        assert!(!part_path(&target).exists());

        // Removed right after cancelling, before the transfer has ended.
        run("removed");
        engine.act("removed", JobAction::Cancel);
        assert!(part_path(&target).exists());
        engine.act("removed", JobAction::Remove);
        assert_eq!(owner(), None);
        assert!(!part_path(&target).exists());

        // Cleared from the list before the transfer has ended.
        run("cleared");
        engine.act("cleared", JobAction::Cancel);
        engine.clear_finished();
        assert_eq!(owner(), Some(key("cleared", "a.png")));
        end("cleared");
        assert_eq!(owner(), None);

        // The app closed before the transfer had ended.
        run("closed");
        engine.act("closed", JobAction::Cancel);
        engine.state.lock().jobs.clear();
        engine.restore();
        assert_eq!(
            item_of(&core, "closed", "a.png").status,
            ItemStatus::Cancelled
        );
        assert!(!part_path(&target).exists());
    }

    /// Some files of a job whose lookup never came to its end: after a failure
    /// the lookup is tried again with them, after cancelling it is not.
    #[tokio::test]
    async fn files_tried_again_take_up_a_failed_lookup_but_no_cancelled_one() {
        let rig = rig().await;
        let engine = &rig.core.engine;
        rig.on(
            "/api/v1/patreon/user/7/profile",
            ResponseTemplate::new(200)
                .set_body_json(json!({"id": "7", "name": "Cat", "service": "patreon"})),
        )
        .await;
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200).set_body_json(creator_posts(&["1"])),
        )
        .await;
        let job = |id: &str, status: JobStatus| {
            let mut had = file("a.png", None);
            had.status = ItemStatus::Skipped;
            had.skip_reason = Some(SkipReason::Exists);
            let mut broken = file("b.png", None);
            broken.status = ItemStatus::Failed;
            broken.failed_at = Some(1);
            let mut stopped = file("c.png", None);
            stopped.status = ItemStatus::Cancelled;
            queue(&rig.core, id, vec![had, broken, stopped]);
            let mut state = engine.state.lock();
            let job = state.jobs.last_mut().unwrap();
            job.status = status;
            job.error = Some("old".into());
            job.request = Some(creator_request(|_| {}));
        };
        let left = |id: &str| {
            let summary = engine.summaries().into_iter().find(|j| j.id == id);
            summary.unwrap().lookup_left
        };
        type Again = fn(&Arc<Engine>, &str);
        let ways: [(&str, Again); 3] = [
            ("one file", |e, id| e.retry_item(id, "b.png")),
            ("again", |e, id| e.act(id, JobAction::Redownload)),
            ("by itself", |e, _| assert_eq!(e.auto_retry(0, 1), 1)),
        ];
        for (id, again) in ways {
            job(id, JobStatus::Failed);
            assert!(left(id), "{id}");
            again(engine, id);
            assert!(!left(id), "{id}");
            let job = resolved(&rig.core, id).await;
            assert_eq!((job.status, job.refs.len()), (JobStatus::Queued, 1), "{id}");
            assert_eq!((job.request, job.error), (None, None), "{id}");
            engine.act(id, JobAction::Remove);
        }
        for (id, again) in &ways[..2] {
            job(id, JobStatus::Cancelled);
            assert!(left(id), "{id}");
            again(engine, id);
            let job = engine.job(id).unwrap();
            assert_eq!((job.status, job.request), (JobStatus::Queued, None), "{id}");
            engine.act(id, JobAction::Remove);
        }
        // Trying again what failed everywhere leaves alone what was cancelled.
        job("cancelled", JobStatus::Cancelled);
        engine.act_all(JobAction::Retry);
        let job = engine.job("cancelled").unwrap();
        assert_eq!((job.status, job.request), (JobStatus::Queued, None));
        let states: Vec<ItemStatus> = job.items.iter().map(|i| i.status).collect();
        assert_eq!(
            states,
            [
                ItemStatus::Skipped,
                ItemStatus::Pending,
                ItemStatus::Cancelled
            ]
        );
    }

    #[test]
    fn trying_again_what_failed_starts_no_cancelled_job() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        queue(&core, "j", vec![]);
        {
            let mut state = core.engine.state.lock();
            state.jobs[0].status = JobStatus::Cancelled;
            state.jobs[0].request = Some(creator_request(|_| {}));
        }
        core.engine.act_all(JobAction::Retry);
        let job = core.engine.job("j").unwrap();
        assert_eq!(job.status, JobStatus::Cancelled);
        assert!(job.request.is_some());
    }

    /// Pausing says "not now": what failed waits with the rest.
    #[test]
    fn trying_again_what_failed_leaves_a_paused_job_paused() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let url = "https://n1.pawchive.pw/x";
        queue(&core, "j", vec![file("a", Some(url)), file("b", Some(url))]);
        {
            let mut state = core.engine.state.lock();
            state.jobs[0].status = JobStatus::Paused;
            state.jobs[0].request = Some(creator_request(|_| {}));
            state.jobs[0].items[0].status = ItemStatus::Failed;
        }
        core.engine.act_all(JobAction::Retry);
        let job = core.engine.job("j").unwrap();
        assert_eq!(job.status, JobStatus::Paused);
        assert!(job.items.iter().all(|i| i.status == ItemStatus::Pending));
        assert!(core.engine.state.lock().resolving.is_empty());
    }

    /// A lookup that broke off while the job was paused goes on with it.
    #[tokio::test]
    async fn a_paused_job_looks_again_when_it_goes_on() {
        let rig = rig().await;
        rig.on("/api/v1/patreon/user/7/profile", ResponseTemplate::new(500))
            .await;
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200).set_body_json(json!([])),
        )
        .await;
        queue(&rig.core, "j", vec![]);
        {
            let mut state = rig.core.engine.state.lock();
            state.jobs[0].status = JobStatus::Paused;
            state.jobs[0].request = Some(creator_request(|_| {}));
            state.jobs[0].error = Some("HTTP 500".into());
        }
        rig.core.engine.act("j", JobAction::Resume);
        let job = resolved(&rig.core, "j").await;
        assert!(job.request.is_none());
        assert_eq!(job.error, None);
    }

    #[tokio::test]
    async fn a_file_of_an_archive_is_tried_again_after_a_passing_error() {
        let rig = rig().await;
        Mock::given(method("GET"))
            .and(path("/flaky"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .mount(&rig.server)
            .await;
        rig.serve("/flaky", b"later").await;
        queue(
            &rig.core,
            "j",
            vec![zip(
                "z.zip",
                vec![entry("1.png", Some("https://n1.pawchive.pw/flaky"))],
            )],
        );
        assert_eq!(run(&rig.core, "j", "z.zip").await, "done 5");
        assert_eq!(item_of(&rig.core, "j", "z.zip").error, None);
    }

    /// The same rig with the pauses of the real app, for stopping a download
    /// while it waits.
    async fn slow_rig() -> Rig {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let core = Core::new(CoreOptions {
            data_dir: dir.path().join("data"),
            log_file: None,
            origin_override: Some(server.uri()),
            in_memory: true,
            fast_timing: false,
        })
        .unwrap();
        {
            let mut s = core.settings.write();
            s.download_dir = dir.path().join("out").to_string_lossy().into_owned();
            s.max_retries = 1;
        }
        Rig { server, core, dir }
    }

    /// Waits until the server has been asked for `at` this many times.
    async fn asked(server: &MockServer, at: &str, times: usize) {
        tokio::time::timeout(Duration::from_secs(60), async {
            loop {
                let requests = server.received_requests().await.unwrap();
                if requests.iter().filter(|r| r.url.path() == at).count() >= times {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the server is asked");
    }

    /// Runs an item and stops it once the server has had `times` requests for
    /// `at` and `after` has passed.
    async fn run_and_stop(rig: &Rig, id: &str, at: &str, times: usize, after: Duration) -> String {
        let cancel = CancellationToken::new();
        let stop = async {
            asked(&rig.server, at, times).await;
            tokio::time::sleep(after).await;
            cancel.cancel();
        };
        tokio::join!(run_with(&rig.core, "j", id, &cancel), stop).0
    }

    fn overrides(change: impl FnOnce(&mut JobOverrides)) -> JobOverrides {
        let mut options = JobOverrides::default();
        change(&mut options);
        options
    }

    fn relayed(id: &str) -> FileSource {
        FileSource {
            url: None,
            relay: true,
            path: format!("/aa/bb/{id}"),
            name: id.into(),
            thumbnail: None,
        }
    }

    fn messages(core: &Core) -> Vec<String> {
        core.log.entries().into_iter().map(|e| e.message).collect()
    }

    #[test]
    fn no_folder_is_shared_by_no_files() {
        assert_eq!(common_folder(&[]), None);
        assert_eq!(common_folder(&[PathBuf::new()]), None);
    }

    #[tokio::test]
    async fn restoring_an_empty_queue_says_nothing() {
        let rig = rig().await;
        rig.core.engine.restore();
        assert!(rig.core.engine.summaries().is_empty());
        assert!(!messages(&rig.core).iter().any(|m| m.contains("Restored")));
        // Nothing is made of a job that is not there.
        let engine = &rig.core.engine;
        let mut state = engine.state.lock();
        engine.check_finished(&mut state, "gone");
        engine.finalize(&mut state, "gone");
        drop(state);
        assert!(rig.core.store.list_history().is_empty());
        assert_eq!(engine.finished_total(), 0);
    }

    /// A library that refuses writes (a full disk, a damaged file): it is
    /// said in the log, and the next save writes everything again.
    #[test]
    fn a_library_that_refuses_writes_is_reported_and_tried_again() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let core = Core::new(CoreOptions {
            data_dir: data.clone(),
            log_file: None,
            origin_override: Some("http://127.0.0.1:9".into()),
            in_memory: false,
            fast_timing: true,
        })
        .unwrap();
        core.settings.write().download_dir = dir.path().join("out").to_string_lossy().into_owned();
        let other = rusqlite::Connection::open(data.join("library.db")).unwrap();
        other
            .execute_batch(
                "CREATE TRIGGER no_jobs BEFORE INSERT ON jobs
                 BEGIN SELECT RAISE(ABORT, 'full'); END;
                 CREATE TRIGGER no_history BEFORE INSERT ON history
                 BEGIN SELECT RAISE(ABORT, 'full'); END;",
            )
            .unwrap();
        queue(&core, "j", vec![file("a.png", None)]);
        core.engine.save();
        assert!(messages(&core).contains(&"Could not save the download queue".to_string()));
        assert!(core.store.load_jobs().is_empty());
        core.engine.settle(
            "j",
            "a.png",
            Outcome::Done {
                target: dir.path().join("out/A/a.png"),
                bytes: 3,
            },
        );
        assert!(messages(&core).contains(&"Could not write the history".to_string()));
        assert_eq!(core.engine.job("j").unwrap().status, JobStatus::Done);
        other.execute_batch("DROP TRIGGER no_jobs;").unwrap();
        core.engine.save();
        assert_eq!(core.store.load_jobs().len(), 1);
    }

    #[test]
    fn history_can_be_switched_off() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        core.settings.write().record_history = false;
        queue(&core, "j", vec![file("a.png", None)]);
        core.engine.settle(
            "j",
            "a.png",
            Outcome::Done {
                target: dir.path().join("out/A/a.png"),
                bytes: 3,
            },
        );
        assert_eq!(core.engine.job("j").unwrap().status, JobStatus::Done);
        assert!(core.store.list_history().is_empty());
    }

    #[test]
    fn speed_is_measured_over_the_last_seconds() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let mut running = file("a.png", None);
        running.status = ItemStatus::Active;
        queue(&core, "j", vec![running]);
        // Marked active with no transfer behind it: counted, nothing shown.
        let summary = core.engine.summaries().remove(0);
        assert_eq!(summary.stats.active, 1);
        assert!(summary.current.is_empty());

        let progress = Progress::new();
        progress.bytes.store(3000, Ordering::Relaxed);
        let now = Instant::now();
        let ago = |secs| now.checked_sub(Duration::from_secs(secs)).unwrap_or(now);
        {
            let mut state = core.engine.state.lock();
            state.active.insert(
                key("j", "a.png"),
                Active {
                    cancel: CancellationToken::new(),
                    stop: None,
                    progress,
                    label: "a.png".into(),
                    work: at_nothing("j"),
                },
            );
            let samples = state.speed.entry("j".into()).or_default();
            samples.clear();
            samples.extend([(ago(5), 0), (ago(2), 1000)]);
        }
        // The old sample goes: 2000 bytes in two seconds, not 3000 in five.
        let speed = core.engine.summaries().remove(0).speed;
        assert!(speed > 700.0 && speed <= 1100.0, "{speed}");
    }

    #[test]
    fn a_post_picked_twice_is_saved_once_and_a_known_file_only_when_asked_to_skip() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let hash = "a".repeat(64);
        let there = dir.path().join("kept.png");
        put(&there, b"x");
        core.store
            .record_file(&hash, "patreon:7:0", &there.to_string_lossy(), 1)
            .unwrap();
        let mut one = post("7", "1", "One");
        one.files = vec![serde_json::from_value(json!({
            "index": 1, "role": "file", "name": "a.png", "ext": "png",
            "hash": hash, "path": "/aa/bb/a.png",
            "url": "https://n1.pawchive.pw/data/a.png",
            "thumbnailUrl": null, "previewOnly": false, "category": "image",
        }))
        .unwrap()];
        let mut request = posts_request(None, vec![one.clone(), one]);
        *request.options_mut() = overrides(|o| o.skip_downloaded = Some(false));
        let id = core.engine.create(request);
        let job = core.engine.job(&id).unwrap();
        assert_eq!(job.post_count, 1);
        let files: Vec<_> = job.items.iter().filter(|i| i.hash().is_some()).collect();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].status, ItemStatus::Pending);
    }

    #[tokio::test]
    async fn a_job_removed_or_paused_while_looking_up_stays_so() {
        let rig = rig().await;
        let posts = ResponseTemplate::new(200)
            .set_body_json(creator_posts(&["1"]))
            .set_delay(Duration::from_millis(300));
        rig.on("/api/v1/patreon/user/7/profile", ResponseTemplate::new(500))
            .await;
        rig.on("/api/v1/patreon/user/7/posts", posts).await;
        let engine = &rig.core.engine;
        let removed = engine.create(creator_request(|_| {}));
        asked(&rig.server, "/api/v1/patreon/user/7/posts", 1).await;
        engine.act(&removed, JobAction::Remove);
        assert!(engine.job(&removed).is_none());
        assert!(!engine.state.lock().resolving.contains_key(&removed));

        let paused = engine.create(creator_request(|_| {}));
        engine.act(&paused, JobAction::Pause);
        let job = resolved(&rig.core, &paused).await;
        assert_eq!(job.status, JobStatus::Paused);
        assert_eq!(job.post_count, 1);
        assert!(engine.job(&removed).is_none());
    }

    #[tokio::test]
    async fn quitting_during_a_lookup_keeps_it_for_next_time() {
        let rig = rig().await;
        rig.on("/api/v1/patreon/user/7/profile", ResponseTemplate::new(500))
            .await;
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200)
                .set_body_json(creator_posts(&["1"]))
                .set_delay(Duration::from_secs(30)),
        )
        .await;
        let engine = &rig.core.engine;
        let id = engine.create(creator_request(|_| {}));
        asked(&rig.server, "/api/v1/patreon/user/7/posts", 1).await;
        engine.shutdown();
        // Long enough for the lookup to end, which changes nothing.
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(engine.job(&id).unwrap().status, JobStatus::Resolving);
        let saved = rig.core.store.load_jobs();
        assert_eq!(saved.len(), 1);
        assert!(saved[0].request.is_some());
    }

    #[tokio::test]
    async fn a_listing_is_enough_until_the_text_is_wanted() {
        let rig = rig().await;
        {
            let mut s = rig.core.settings.write();
            s.save_links = false;
            s.save_metadata = false;
        }
        rig.on("/api/v1/patreon/user/7/profile", ResponseTemplate::new(500))
            .await;
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200).set_body_json(creator_posts(&["1"])),
        )
        .await;
        let mut full = creator_posts(&["1"])[0].clone();
        full["content"] = json!("<p>the rare word</p>");
        rig.on(
            "/api/v1/patreon/user/7/post/1",
            ResponseTemplate::new(200).set_body_json(full),
        )
        .await;
        let engine = &rig.core.engine;
        let id = engine.create(creator_request(|_| {}));
        assert_eq!(resolved(&rig.core, &id).await.post_count, 1);
        let full_reads = || async {
            let requests = rig.server.received_requests().await.unwrap();
            requests
                .iter()
                .filter(|r| r.url.path().ends_with("/post/1"))
                .count()
        };
        assert_eq!(full_reads().await, 0);
        // A word looked for in the text needs the whole post.
        let id = engine.create(creator_request(|r| {
            r.options_mut().filter = Some(crate::jobs::filter::PostFilter {
                keywords: vec!["rare".into()],
                scope: crate::jobs::filter::FilterScope::All,
                ..Default::default()
            });
        }));
        assert_eq!(resolved(&rig.core, &id).await.post_count, 1);
        assert_eq!(full_reads().await, 1);
    }

    #[tokio::test]
    async fn a_link_only_the_full_text_has_is_found_with_nothing_else_saved() {
        let rig = rig().await;
        {
            let mut s = rig.core.settings.write();
            s.save_content = ContentFormat::None;
            s.save_links = false;
            s.save_metadata = false;
            s.download_outside_links = true;
        }
        rig.on("/api/v1/patreon/user/7/profile", ResponseTemplate::new(500))
            .await;
        // The list has only the start of the text.
        let mut listed = creator_posts(&["1"]);
        listed[0].as_object_mut().unwrap().remove("content");
        listed[0]["substring"] = json!("Body");
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200).set_body_json(listed),
        )
        .await;
        let mut full = creator_posts(&["1"])[0].clone();
        full["content"] = json!("<p>Body</p><p>https://pixeldrain.com/u/xyz</p>");
        rig.on(
            "/api/v1/patreon/user/7/post/1",
            ResponseTemplate::new(200).set_body_json(full),
        )
        .await;
        let id = rig.core.engine.create(creator_request(|_| {}));
        let job = resolved(&rig.core, &id).await;
        let links: Vec<_> = job
            .items
            .iter()
            .filter_map(|i| match &i.kind {
                ItemKind::External { url, .. } => Some(url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(links, ["https://pixeldrain.com/u/xyz"]);
    }

    #[tokio::test]
    async fn a_lookup_can_be_stopped_while_it_reads_a_whole_post() {
        let rig = rig().await;
        rig.on("/api/v1/patreon/user/7/profile", ResponseTemplate::new(500))
            .await;
        let mut listed = creator_posts(&["1"]);
        listed[0]["content"] = json!("<img src=\"/x\">");
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200).set_body_json(listed),
        )
        .await;
        rig.on(
            "/api/v1/patreon/user/7/post/1",
            ResponseTemplate::new(200)
                .set_body_json(creator_posts(&["1"])[0].clone())
                .set_delay(Duration::from_secs(30)),
        )
        .await;
        let engine = &rig.core.engine;
        let id = engine.create(creator_request(|_| {}));
        asked(&rig.server, "/api/v1/patreon/user/7/post/1", 1).await;
        engine.act(&id, JobAction::Cancel);
        let job = resolved(&rig.core, &id).await;
        assert_eq!(job.status, JobStatus::Cancelled);
        assert_eq!(job.post_count, 0);
    }

    /// A lookup that failed half way goes on where it was when tried again.
    #[tokio::test]
    async fn a_lookup_tried_again_takes_no_post_twice() {
        let rig = rig().await;
        rig.on("/api/v1/patreon/user/7/profile", ResponseTemplate::new(500))
            .await;
        let page = |from: u32, many: u32| -> serde_json::Value {
            (from..from + many)
                .map(|id| {
                    json!({
                        "id": id.to_string(), "user": "7", "service": "patreon",
                        "title": "", "content": "", "attachments": [],
                        "published": "2026-05-01T10:00:00",
                        "file": {"name": "a.png", "path": format!("/aa/bb/{id}.png")},
                    })
                })
                .collect()
        };
        Mock::given(method("GET"))
            .and(path("/api/v1/patreon/user/7/posts"))
            .and(wiremock::matchers::query_param("o", "50"))
            .respond_with(ResponseTemplate::new(400))
            .up_to_n_times(1)
            .mount(&rig.server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v1/patreon/user/7/posts"))
            .and(wiremock::matchers::query_param("o", "50"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page(51, 1)))
            .mount(&rig.server)
            .await;
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200).set_body_json(page(1, 50)),
        )
        .await;
        let engine = &rig.core.engine;
        let announcements = |job: &Job| {
            job.items
                .iter()
                .filter(|i| i.id == "creator:announcements")
                .count()
        };
        let id = engine.create(creator_request(|r| {
            r.options_mut().save_announcements = Some(true);
        }));
        let job = resolved(&rig.core, &id).await;
        // (What it found is still downloaded.)
        assert_eq!((job.status, job.post_count), (JobStatus::Queued, 50));
        assert!(job.error.as_deref().unwrap().contains("400"), "{job:?}");
        engine.act(&id, JobAction::Retry);
        let job = resolved(&rig.core, &id).await;
        assert_eq!(job.post_count, 51);
        assert_eq!(announcements(&job), 1);
        let ids: HashSet<&str> = job.refs.iter().map(|r| r.post_id.as_str()).collect();
        assert_eq!(ids.len(), 51);

        // Picked posts are looked for on every page until all are found.
        let id = engine.create(creator_request(|r| {
            if let JobRequest::Creator { post_ids, .. } = r {
                *post_ids = Some(vec!["2".into(), "51".into()]);
            }
        }));
        let job = resolved(&rig.core, &id).await;
        assert_eq!(post_ids(&job), ["2", "51"]);
    }

    #[tokio::test]
    async fn one_link_to_a_post_without_a_title_is_named_after_it() {
        let rig = rig().await;
        rig.on("/api/v1/patreon/user/7/profile", ResponseTemplate::new(500))
            .await;
        let mut plain = creator_posts(&["1"])[0].clone();
        plain["title"] = json!("");
        rig.on(
            "/api/v1/patreon/user/7/post/1",
            ResponseTemplate::new(200).set_body_json(plain),
        )
        .await;
        let id = rig.core.engine.create(JobRequest::Refs {
            picks: Default::default(),
            title: None,
            creator: None,
            refs: vec![PostRef {
                service: "patreon".into(),
                creator_id: "7".into(),
                post_id: "1".into(),
            }],
            options: JobOverrides::default(),
        });
        assert_eq!(resolved(&rig.core, &id).await.title, "1");
    }

    /// A stored job that asks for posts it already holds (written by another
    /// version, say) has nothing to look up.
    #[tokio::test]
    async fn a_restored_job_with_its_posts_has_nothing_to_look_up() {
        let rig = rig().await;
        queue(&rig.core, "j", vec![file("a.png", None)]);
        rig.core.engine.state.lock().jobs[0].request = Some(posts_request(None, vec![]));
        rig.core.engine.save();
        rig.core.engine.state.lock().jobs.clear();
        rig.core.engine.restore();
        let job = resolved(&rig.core, "j").await;
        assert_eq!((job.request, job.items.len()), (None, 1));
        assert!(rig.server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_job_whose_files_are_downloading_does_not_read_as_waiting() {
        let rig = rig().await;
        let engine = &rig.core.engine;
        let under_way = |status| {
            let mut item = file("a.png", None);
            item.status = status;
            item
        };
        // Files start while the posts are still looked up; the lookup ends
        // while one downloads, or before any has started.
        for (job, item, expected) in [
            ("on", ItemStatus::Active, JobStatus::Running),
            ("off", ItemStatus::Pending, JobStatus::Queued),
        ] {
            queue(&rig.core, job, vec![under_way(item)]);
            {
                let mut state = engine.state.lock();
                let added = state.jobs.last_mut().unwrap();
                added.status = JobStatus::Resolving;
                added.request = Some(posts_request(None, vec![]));
            }
            engine.spawn_resolve(job.to_string());
            assert_eq!(resolved(&rig.core, job).await.status, expected);
        }
        // Trying a failed file again leaves the others downloading.
        let mut failed = file("b.png", None);
        failed.status = ItemStatus::Failed;
        queue(
            &rig.core,
            "more",
            vec![under_way(ItemStatus::Active), failed],
        );
        engine.state.lock().jobs.last_mut().unwrap().status = JobStatus::Running;
        engine.act("more", JobAction::Retry);
        assert_eq!(engine.job("more").unwrap().status, JobStatus::Running);
    }

    #[tokio::test]
    async fn a_name_taken_for_a_job_that_is_gone_can_be_let_go() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path(), "http://127.0.0.1:9");
        let engine = &core.engine;
        let options = options_of(&core);
        let taken = item("a.png", ItemKind::Text { text: "x".into() });
        let first = engine
            .ensure_target("gone", &taken, &options)
            .await
            .unwrap();
        let second = engine
            .ensure_target("other", &taken, &options)
            .await
            .unwrap();
        assert_ne!(first, second);
        engine.drop_target("gone", "a.png", &first);
        let third = engine
            .ensure_target("third", &taken, &options)
            .await
            .unwrap();
        assert_eq!(third, first);
    }

    #[tokio::test]
    async fn a_file_under_the_name_that_is_something_else_is_not_recorded() {
        let rig = rig().await;
        let mine = sha(b"the file of the post");
        queue(&rig.core, "j", vec![own(file("a.png", Some(&mine)))]);
        rig.core.engine.state.lock().jobs[0].options.conflict_action = ConflictAction::Skip;
        put(&rig.out().join("A [1]/a.png"), b"another picture");
        assert_eq!(run(&rig.core, "j", "a.png").await, "skipped Exists");
        assert!(rig
            .core
            .store
            .known_hashes(std::slice::from_ref(&mine))
            .is_empty());
        // Saved by another job meanwhile: not fetched again.
        let elsewhere = rig.dir.path().join("elsewhere.png");
        put(&elsewhere, b"the file of the post");
        rig.core
            .store
            .record_file(&mine, "patreon:7:9", &elsewhere.to_string_lossy(), 1)
            .unwrap();
        rig.core.engine.state.lock().jobs[0].options.skip_downloaded = true;
        assert_eq!(run(&rig.core, "j", "a.png").await, "skipped Duplicate");
        assert_eq!(
            std::fs::read(rig.out().join("A [1]/a.png")).unwrap(),
            b"another picture"
        );
        assert!(rig.server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_relay_that_fails_or_a_folder_in_the_way_fails_the_file() {
        let rig = rig().await;
        rig.core.client.configure(0, Duration::ZERO);
        rig.on("/patreon/user/7/post/1", ResponseTemplate::new(503))
            .await;
        rig.serve("/data/b.png", b"bytes").await;
        let mut hidden = file("a.png", None);
        hidden.kind = ItemKind::File {
            source: relayed("a.png"),
            hash: None,
            category: FileCategory::Image,
        };
        queue(&rig.core, "j", vec![hidden, file("b.png", None)]);
        assert_eq!(run(&rig.core, "j", "a.png").await, "failed Status(503)");
        // A folder has the name the file should take.
        rig.core.engine.state.lock().jobs[0].options.conflict_action = ConflictAction::Overwrite;
        put(&rig.out().join("A/b.png/inside"), b"mine");
        let told = run(&rig.core, "j", "b.png").await;
        assert!(told.starts_with("failed Disk"), "{told}");
        assert_eq!(
            std::fs::read(rig.out().join("A/b.png/inside")).unwrap(),
            b"mine"
        );
        let part = rig.out().join("A/b.png.part");
        assert_eq!(std::fs::read(part).unwrap(), b"bytes");
    }

    #[tokio::test]
    async fn a_file_waiting_for_its_turn_can_be_stopped() {
        let rig = slow_rig().await;
        let url = "https://n1.pawchive.pw/data/a.png";
        rig.core.client.limiter.note(url, 429, Some("60"));
        queue(&rig.core, "j", vec![file("a.png", None)]);
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            run_with(&rig.core, "j", "a.png", &cancel).await,
            "failed Cancelled"
        );
        assert!(!rig.out().join("A/a.png").exists());
        assert!(rig.server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn text_and_archives_that_cannot_be_written_are_disk_errors() {
        let rig = rig().await;
        rig.serve("/one", b"one").await;
        let text = item(
            "t.txt",
            ItemKind::Text {
                text: "words".into(),
            },
        );
        let packed = zip(
            "z.zip",
            vec![entry("1.png", Some("https://n1.pawchive.pw/one"))],
        );
        queue(&rig.core, "j", vec![text, packed]);
        rig.core.engine.state.lock().jobs[0].options.conflict_action = ConflictAction::Overwrite;
        put(&rig.out().join("A/t.txt/inside"), b"mine");
        put(&rig.out().join("A/z.zip/inside"), b"mine");
        for id in ["t.txt", "z.zip"] {
            let told = run(&rig.core, "j", id).await;
            assert!(told.starts_with("failed Disk"), "{id}: {told}");
            let inside = rig.out().join("A").join(id).join("inside");
            assert_eq!(std::fs::read(inside).unwrap(), b"mine");
        }
    }

    #[tokio::test]
    async fn an_archive_without_hash_checks_takes_what_it_gets() {
        let rig = rig().await;
        rig.serve("/one", b"one").await;
        let mut unchecked = entry("1.png", Some("https://n1.pawchive.pw/one"));
        unchecked.hash = Some("0".repeat(64));
        queue(&rig.core, "j", vec![zip("z.zip", vec![unchecked])]);
        rig.core.engine.state.lock().jobs[0].options.verify_hashes = false;
        assert_eq!(run(&rig.core, "j", "z.zip").await, "done 3");
        assert_eq!(item_of(&rig.core, "j", "z.zip").error, None);
    }

    /// The queue's item can differ from the one being run (the job was
    /// changed meanwhile): it is left as it is, and the archive still built.
    #[tokio::test]
    async fn an_archive_leaves_a_changed_queue_item_alone() {
        let rig = rig().await;
        rig.serve("/one", b"one").await;
        let running = zip(
            "z.zip",
            vec![entry("1.png", Some("https://n1.pawchive.pw/one"))],
        );
        for (job, queued) in [
            ("fewer", zip("z.zip", vec![])),
            ("other", file("z.zip", None)),
        ] {
            queue(&rig.core, job, vec![queued]);
            let mut options = options_of(&rig.core);
            options.download_dir = rig.dir.path().join(job).to_string_lossy().into_owned();
            let outcome = rig
                .core
                .engine
                .run_item(
                    job,
                    &running,
                    &options,
                    &CancellationToken::new(),
                    &Progress::new(),
                )
                .await;
            assert_eq!(told(outcome), "done 3");
            assert!(rig.dir.path().join(job).join("A/z.zip").is_file());
            assert_eq!(item_of(&rig.core, job, "z.zip").error, None);
        }
    }

    #[tokio::test]
    async fn an_archive_stops_while_it_fetches_or_waits() {
        // Waiting for the answer.
        let rig = rig().await;
        rig.on(
            "/slow",
            ResponseTemplate::new(200).set_delay(Duration::from_secs(30)),
        )
        .await;
        let slow = entry("1.png", Some("https://n1.pawchive.pw/slow"));
        queue(&rig.core, "j", vec![zip("z.zip", vec![slow])]);
        let told = run_and_stop(&rig, "z.zip", "/slow", 1, Duration::ZERO).await;
        assert_eq!(told, "failed Cancelled");
        // Looking for the relay link.
        let mut hidden = entry("2.png", Some("https://n1.pawchive.pw/x"));
        hidden.source = Some(relayed("2.png"));
        queue(&rig.core, "relay", vec![zip("z.zip", vec![hidden])]);
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            run_with(&rig.core, "relay", "z.zip", &cancel).await,
            "failed Cancelled"
        );
        assert!(!rig.out().join("A/z.zip").exists());
    }

    #[tokio::test]
    async fn an_archive_stops_before_its_next_file_waits_its_turn() {
        let rig = slow_rig().await;
        rig.serve("/one", b"one").await;
        // The second file's site asked everyone to wait.
        let later = "http://127.0.0.2:9/two";
        rig.core.client.limiter.note(later, 429, Some("60"));
        let entries = vec![
            entry("1.png", Some("https://n1.pawchive.pw/one")),
            entry("2.png", Some(later)),
        ];
        queue(&rig.core, "j", vec![zip("z.zip", entries)]);
        let told = run_and_stop(&rig, "z.zip", "/one", 1, Duration::from_millis(500)).await;
        assert_eq!(told, "failed Cancelled");
        // The first file is kept for next time.
        let folder = rig.out().join(STAGING).join("j/z_zip");
        let one = entry("1.png", Some("https://n1.pawchive.pw/one"));
        assert_eq!(std::fs::read(staged(&folder, &one, "bin")).unwrap(), b"one");
    }

    #[tokio::test]
    async fn an_archive_stops_while_it_waits_to_try_again() {
        let rig = slow_rig().await;
        rig.core.client.configure(0, Duration::ZERO);
        rig.on("/down", ResponseTemplate::new(503)).await;
        rig.on("/patreon/user/7/post/1", ResponseTemplate::new(503))
            .await;
        let down = entry("1.png", Some("https://n1.pawchive.pw/down"));
        let mut hidden = entry("2.png", Some("https://n1.pawchive.pw/x"));
        hidden.source = Some(relayed("2.png"));
        queue(&rig.core, "j", vec![zip("z.zip", vec![down])]);
        queue(&rig.core, "relay", vec![zip("z.zip", vec![hidden])]);
        // The pause before the next try lasts seconds.
        let after = Duration::from_millis(500);
        for (job, at) in [("j", "/down"), ("relay", "/patreon/user/7/post/1")] {
            let cancel = CancellationToken::new();
            let stop = async {
                asked(&rig.server, at, 1).await;
                tokio::time::sleep(after).await;
                cancel.cancel();
            };
            let told = tokio::join!(run_with(&rig.core, job, "z.zip", &cancel), stop).0;
            assert_eq!(told, "failed Cancelled", "{job}");
        }
        assert!(!rig.out().join("A/z.zip").exists());
    }

    /// No connection at all: the archive waits for the network, and stopping
    /// it does not wait that out.
    #[tokio::test]
    async fn an_archive_without_a_network_goes_back_in_the_queue() {
        let rig = rig().await;
        // Nothing listens there.
        let gone = entry("1.png", Some("http://127.0.0.1:1/file"));
        let mut waiting = zip("z.zip", vec![gone]);
        queue(&rig.core, "j", vec![waiting.clone()]);
        let cancel = CancellationToken::new();
        let told = run_with(&rig.core, "j", "z.zip", &cancel).await;
        assert_eq!(told, "failed Offline");
        // It waited long enough: the file counts as one that cannot be had.
        waiting.waits = OFFLINE_WAITS;
        queue(&rig.core, "late", vec![waiting]);
        let told = run_with(&rig.core, "late", "z.zip", &cancel).await;
        assert!(
            told.starts_with("failed") && !told.contains("Offline"),
            "{told}"
        );
    }

    #[tokio::test]
    async fn a_failure_the_thumbnail_cannot_mend_stays_a_failure() {
        let rig = rig().await;
        let mut pictured = file("a.png", None);
        if let ItemKind::File { source, .. } = &mut pictured.kind {
            source.thumbnail = Some("https://img.pawchive.pw/a.jpg".into());
        }
        queue(&rig.core, "j", vec![pictured]);
        rig.core.engine.state.lock().jobs[0]
            .options
            .thumbnail_fallback = true;
        let full = FetchError::Disk("the disk is full".into());
        rig.core.engine.settle("j", "a.png", Outcome::Failed(full));
        let after = item_of(&rig.core, "j", "a.png");
        assert_eq!(after.status, ItemStatus::Failed);
        assert!(!after.fallback);
        // Putting one file back in a job that still runs leaves the job so.
        rig.core.engine.state.lock().jobs[0].status = JobStatus::Running;
        rig.core.engine.retry_item("j", "a.png");
        assert_eq!(item_of(&rig.core, "j", "a.png").status, ItemStatus::Pending);
        assert_eq!(rig.core.engine.job("j").unwrap().status, JobStatus::Running);
    }

    #[tokio::test]
    async fn an_outside_file_never_takes_a_place_that_is_not_free() {
        let rig = rig().await;
        rig.serve("/1", b"one").await;
        rig.on(
            "/2",
            ResponseTemplate::new(200)
                .set_body_bytes(b"one".to_vec())
                .insert_header("content-disposition", "attachment; filename=\"x.bin\""),
        )
        .await;
        rig.on("/gone", ResponseTemplate::new(404)).await;
        let at = |name: &str| rig.out().join("A/Links").join(name);
        let url = |at: &str| format!("{}{at}", rig.server.uri());
        // A file of the name with another size stays when nothing better
        // arrives, even when it may be replaced.
        let mut settings = rig.core.settings();
        settings.conflict_action = ConflictAction::Overwrite;
        rig.core.apply_settings(settings).unwrap();
        put(&at("a.bin"), b"an older one");
        let mut gone = hosted("a.bin", &url("/gone"));
        gone.size = Some(3);
        assert_eq!(save(&rig, vec![gone]).await, "failed Status(404)");
        assert_eq!(std::fs::read(at("a.bin")).unwrap(), b"an older one");
        // A folder has the name, for a plain file and for a Mega one: the
        // file goes next to it, even when files may be replaced.
        let (key, iv) = ("07".repeat(16), "09".repeat(16));
        for mega in [false, true] {
            let name = format!("dir-{mega}");
            put(&at(&name).join("inside"), b"mine");
            let mut f = hosted(&name, &url("/1"));
            f.size = Some(3);
            f.mega = mega.then(|| crate::hosts::mega::FileKey {
                key: key.clone(),
                iv: iv.clone(),
                mac: None,
            });
            assert_eq!(save(&rig, vec![f]).await, "done 3", "{mega}");
            assert_eq!(std::fs::read(at(&name).join("inside")).unwrap(), b"mine");
            let saved = std::fs::read(at(&format!("{name} (1)"))).unwrap();
            assert_eq!((saved.len(), saved == b"one"), (3, !mega));
        }
        // The server names it, and every name of that kind is taken by
        // something else: it keeps the name it was asked under.
        put(&at("x.bin"), b"other");
        for n in 1..10_000 {
            std::fs::write(at(&format!("x ({n}).bin")), b"other").unwrap();
        }
        let mut guessed = hosted("guess", &url("/2"));
        guessed.guessed_name = true;
        assert_eq!(save(&rig, vec![guessed]).await, "done 3");
        assert_eq!(std::fs::read(at("guess")).unwrap(), b"one");
        assert_eq!(std::fs::read(at("x.bin")).unwrap(), b"other");
        assert_eq!(std::fs::read(at("x (9999).bin")).unwrap(), b"other");
    }

    /// A post page that fails once is asked again, and the file comes.
    #[tokio::test]
    async fn an_archive_asks_again_for_a_link_the_site_did_not_give() {
        let rig = rig().await;
        rig.core.client.configure(0, Duration::ZERO);
        Mock::given(method("GET"))
            .and(path("/patreon/user/7/post/1"))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&rig.server)
            .await;
        rig.on(
            "/patreon/user/7/post/1",
            ResponseTemplate::new(200).set_body_raw(
                "<a href=\"https://t4.pawchive.pw/f/1/a.png?e=4102444800&s=x\" \
                 download=\"a.png\">a</a>",
                "text/html",
            ),
        )
        .await;
        rig.serve("/f/1/a.png", b"full").await;
        let mut hidden = entry("a.png", Some("https://n1.pawchive.pw/x"));
        hidden.source = Some(relayed("a.png"));
        queue(&rig.core, "j", vec![zip("z.zip", vec![hidden])]);
        assert_eq!(run(&rig.core, "j", "z.zip").await, "done 4");
        asked(&rig.server, "/patreon/user/7/post/1", 2).await;
    }

    /// A cancelled lookup does not wait for the post it is reading.
    #[tokio::test]
    async fn a_lookup_is_cancelled_while_it_reads_a_post_in_full() {
        let rig = rig().await;
        rig.on(
            "/api/v1/patreon/user/7/profile",
            ResponseTemplate::new(200)
                .set_body_json(json!({"id": "7", "name": "Cat", "service": "patreon"})),
        )
        .await;
        rig.on(
            "/api/v1/patreon/user/7/posts",
            ResponseTemplate::new(200).set_body_json(creator_posts(&["1"])),
        )
        .await;
        rig.on(
            "/api/v1/patreon/user/7/post/1",
            ResponseTemplate::new(200).set_delay(Duration::from_secs(60)),
        )
        .await;
        rig.core.settings.write().save_metadata = true;
        queue(&rig.core, "j", vec![]);
        rig.core.engine.state.lock().jobs[0].request = Some(creator_request(|_| {}));
        let cancel = CancellationToken::new();
        let stop = async {
            asked(&rig.server, "/api/v1/patreon/user/7/post/1", 1).await;
            cancel.cancel();
        };
        let result = tokio::join!(rig.core.engine.resolve("j", &cancel), stop).0;
        assert!(matches!(result, Err(ApiError::Cancelled)), "{result:?}");
        assert!(rig.core.engine.job("j").unwrap().items.is_empty());
    }

    /// A file of the same name that cannot be read is left alone and is not
    /// taken to be the one wanted.
    #[cfg(windows)]
    #[tokio::test]
    async fn an_unreadable_file_in_the_way_is_not_counted_as_downloaded() {
        use std::os::windows::fs::OpenOptionsExt;
        let rig = rig().await;
        let hash = sha(b"abc");
        queue(&rig.core, "j", vec![file("a.png", Some(&hash))]);
        rig.core.engine.state.lock().jobs[0].options.conflict_action = ConflictAction::Skip;
        let there = rig.out().join("A/a.png");
        put(&there, b"abc");
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&there)
            .unwrap();
        assert_eq!(run(&rig.core, "j", "a.png").await, "skipped Exists");
        drop(lock);
        assert!(rig
            .core
            .store
            .known_hashes(std::slice::from_ref(&hash))
            .is_empty());
        assert_eq!(std::fs::read(&there).unwrap(), b"abc");
    }

    /// The running engine writes the queue to disk by itself, a tick or two
    /// after it changes.
    #[tokio::test(start_paused = true)]
    async fn the_running_engine_saves_the_queue_by_itself() {
        let rig = rig().await;
        queue(&rig.core, "j", vec![]);
        rig.core.engine.state.lock().jobs[0].status = JobStatus::Paused;
        let running = tokio::spawn(Arc::clone(&rig.core.engine).run());
        let saved = || -> Vec<String> {
            let jobs = rig.core.store.load_jobs();
            jobs.into_iter().map(|j| j.title).collect()
        };
        for title in ["j", "new"] {
            {
                let mut state = rig.core.engine.state.lock();
                state.jobs[0].title = title.into();
                state.dirty.insert("j".into());
            }
            rig.core.engine.changed();
            tokio::time::sleep(Duration::from_secs(3)).await;
            assert_eq!(saved(), [title]);
        }
        rig.core.engine.shutdown.cancel();
        running.await.unwrap();
    }

    // ------------------------------------------- faults inside tasks

    /// A step that panics at the place `name`, for work under this rig's
    /// download folder.
    fn fault(rig: &Rig, name: &'static str) -> crate::seam::testing::Stepping {
        let out = rig.out().to_string_lossy().into_owned();
        crate::seam::testing::at(name, out, move |_| panic!("broke: {name}"))
    }

    mod unpacking;

    fn logged(core: &Core, message: &str) -> bool {
        core.log.entries().iter().any(|e| e.message == message)
    }

    #[tokio::test]
    async fn a_fault_while_looking_up_posts_fails_the_job() {
        let rig = rig().await;
        let _fault = fault(&rig, "resolve");
        let id = rig.core.engine.create(JobRequest::Refs {
            picks: Default::default(),
            title: None,
            creator: None,
            refs: vec![PostRef {
                service: "patreon".into(),
                creator_id: "7".into(),
                post_id: "1".into(),
            }],
            options: JobOverrides::default(),
        });
        let job = resolved(&rig.core, &id).await;
        assert_eq!(job.status, JobStatus::Failed);
        let error = job.error.unwrap();
        assert!(error.contains("internal error ("), "{error}");
        assert!(logged(&rig.core, "Looking up posts stopped unexpectedly"));
    }

    #[tokio::test]
    async fn a_fault_in_a_download_fails_that_file_only() {
        let rig = rig().await;
        queue(&rig.core, "j", vec![file("a.png", None)]);
        let _fault = fault(&rig, "run-item");
        rig.core.engine.pump();
        tokio::time::timeout(Duration::from_secs(30), async {
            while item_of(&rig.core, "j", "a.png").status != ItemStatus::Failed {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let error = item_of(&rig.core, "j", "a.png").error.unwrap();
        assert!(error.contains("internal error ("), "{error}");
        assert_eq!(rig.core.engine.active_count(), 0);
    }

    #[tokio::test]
    async fn a_fault_while_unpacking_keeps_the_archive_and_says_so() {
        let rig = rig().await;
        let target = rig.out().join("A/pack.zip");
        put(&target, b"an archive");
        let mut options = options_of(&rig.core);
        options.extract_archives = "delete".into();
        let _fault = fault(&rig, "extract");
        unpack_saved(&rig.core, &target, &file("pack.zip", None), &options).await;
        assert!(logged(&rig.core, "Could not unpack pack.zip"));
        assert_eq!(std::fs::read(&target).unwrap(), b"an archive");
    }

    #[tokio::test]
    async fn a_fault_while_decrypting_or_packing_is_an_error_of_that_file() {
        let rig = rig().await;
        rig.serve("/enc", b"secret").await;
        let mut mega = hosted("good.txt", &format!("{}/enc", rig.server.uri()));
        mega.mega = Some(crate::hosts::mega::FileKey {
            key: "07".repeat(16),
            iv: "09".repeat(16),
            mac: None,
        });
        {
            let _fault = fault(&rig, "decrypt");
            let told = save(&rig, vec![mega]).await;
            assert!(told.starts_with("failed Internal("), "{told}");
            assert!(!rig.out().join("A/Links/good.txt").exists());
        }
        let _fault = fault(&rig, "zip-build");
        queue(
            &rig.core,
            "j",
            vec![zip(
                "z.zip",
                vec![entry("words.txt", None), entry("a.png", Some("u"))],
            )],
        );
        rig.core.engine.with_item("j", "z.zip", |i| {
            if let ItemKind::Zip { entries, .. } = &mut i.kind {
                entries[1].fetched = true;
            }
        });
        let folder = Engine::staging_dir(&options_of(&rig.core), "j", "z.zip");
        let there = staged(&folder, &entry("a.png", Some("u")), "bin");
        put(&there, b"fetched before");
        let told = run(&rig.core, "j", "z.zip").await;
        assert!(told.starts_with("failed Disk("), "{told}");
        assert!(!rig.out().join("A/z.zip").exists());
    }

    /// Something in the way of what has to be written: each is an error of
    /// that file, said as such.
    #[tokio::test]
    async fn folders_in_the_way_of_a_download_are_errors_of_that_file() {
        let rig = rig().await;
        // Where an archive's files are gathered there is a file.
        queue(
            &rig.core,
            "j",
            vec![zip("z.zip", vec![entry("words.txt", None)])],
        );
        put(&rig.out().join(STAGING), b"in the way");
        let told = run(&rig.core, "j", "z.zip").await;
        assert!(told.starts_with("failed Disk("), "{told}");
        std::fs::remove_file(rig.out().join(STAGING)).unwrap();

        // The archive cannot be written: a folder has taken its name.
        let archive = rig.out().join("A/y.zip");
        let taken = archive.clone();
        let _step = crate::seam::testing::at("zip-build", archive.display(), move |_| {
            std::fs::create_dir_all(taken.join("inside")).unwrap();
        });
        queue(
            &rig.core,
            "k",
            vec![zip("y.zip", vec![entry("a.png", Some("u"))])],
        );
        rig.core.engine.with_item("k", "y.zip", |i| {
            if let ItemKind::Zip { entries, .. } = &mut i.kind {
                entries[0].fetched = true;
            }
        });
        let folder = Engine::staging_dir(&options_of(&rig.core), "k", "y.zip");
        let there = staged(&folder, &entry("a.png", Some("u")), "bin");
        put(&there, b"fetched before");
        let told = run(&rig.core, "k", "y.zip").await;
        assert!(told.starts_with("failed Disk("), "{told}");
    }

    /// A folder takes the file's name while it is on the way: it cannot take
    /// its place, and stays as a part to go on with.
    #[tokio::test]
    async fn a_name_taken_by_a_folder_during_a_download_fails_it() {
        let rig = rig().await;
        let secret = b"secret".to_vec();
        rig.serve("/enc", &secret).await;
        let at = |name: &str| rig.out().join("A/Links").join(name);
        for (name, mega) in [("plain.bin", false), ("sealed.bin", true)] {
            let taken = at(name);
            let body = secret.clone();
            Mock::given(method("GET"))
                .and(path(format!("/{name}")))
                .respond_with(move |_: &wiremock::Request| {
                    std::fs::create_dir_all(taken.join("inside")).unwrap();
                    ResponseTemplate::new(200).set_body_bytes(body.clone())
                })
                .mount(&rig.server)
                .await;
            let mut f = hosted(name, &format!("{}/{name}", rig.server.uri()));
            f.mega = mega.then(|| crate::hosts::mega::FileKey {
                key: "07".repeat(16),
                iv: "09".repeat(16),
                mac: None,
            });
            let told = save(&rig, vec![f]).await;
            assert!(told.starts_with("failed Disk("), "{name}: {told}");
            assert!(at(name).join("inside").is_dir());
        }
    }

    #[tokio::test]
    async fn a_link_whose_every_name_is_taken_says_so() {
        let rig = rig().await;
        let wanted = rig.out().join("A/Links/x");
        {
            let mut state = rig.core.engine.state.lock();
            for n in 0..10_000 {
                let taken = fold(&crate::jobs::transfer::numbered(&wanted, n));
                state.reserved.insert(taken, "another/item".into());
            }
        }
        let told = save(&rig, vec![hosted("x", &rig.server.uri())]).await;
        assert_eq!(told, "failed Disk(\"no free name for x\")");
    }

    #[tokio::test]
    async fn a_library_that_cannot_keep_names_says_so_in_the_log() {
        let rig = rig().await;
        rig.core
            .store
            .record_file("h", "patreon:7:1", "/d/a.png", 1)
            .unwrap();
        rig.core.store.sql("DELETE FROM names");
        rig.core.store.refuse("names");
        rig.core.engine.restore();
        assert!(logged(&rig.core, "Could not read whose the files are"));
        // The download goes on all the same.
        queue(&rig.core, "j", vec![file("a.png", None)]);
        let item = item_of(&rig.core, "j", "a.png");
        let options = options_of(&rig.core);
        let target = rig.core.engine.ensure_target("j", &item, &options).await;
        assert_eq!(target, Some(rig.out().join("A/a.png")));
        assert!(logged(&rig.core, "Could not remember whose a file is"));
    }

    #[tokio::test]
    async fn a_name_a_file_is_at_by_now_is_kept_only_for_the_very_file() {
        for (there, name) in [("mine", "A/a.png"), ("another", "A/a [1].png")] {
            let rig = rig().await;
            let taken = rig.out().join("A/a.png");
            put(&taken, there.as_bytes());
            let mut item = file("a.png", Some(&sha(b"mine")));
            item.target = Some(taken.to_string_lossy().into_owned());
            queue(&rig.core, "j", vec![item.clone()]);
            let options = options_of(&rig.core);
            let target = rig.core.engine.ensure_target("j", &item, &options).await;
            assert_eq!(target, Some(rig.out().join(name)), "{there}");
        }
    }

    #[tokio::test]
    async fn a_preview_that_is_the_file_already_there_is_not_kept_twice() {
        let rig = rig().await;
        rig.serve("/data/a.png", b"seen").await;
        let first = rig.out().join("A/a.png");
        put(&first, b"seen");
        queue(&rig.core, "j", vec![file("a.png", None)]);
        assert_eq!(run(&rig.core, "j", "a.png").await, "skipped Exists");
        let owner = rig.core.store.owner_of(&first);
        assert_eq!(owner.as_deref(), Some("patreon:7:1"));
        assert_eq!(std::fs::read_dir(rig.out().join("A")).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn an_archive_whose_every_name_is_taken_is_left() {
        let rig = rig().await;
        let wanted = rig.out().join("A/z.zip");
        {
            let mut state = rig.core.engine.state.lock();
            for n in 0..10_000 {
                let taken = fold(&crate::jobs::transfer::numbered(&wanted, n));
                state.reserved.insert(taken, "another/item".into());
            }
        }
        queue(&rig.core, "j", vec![zip("z.zip", vec![pic("1.png")])]);
        assert_eq!(run(&rig.core, "j", "z.zip").await, "skipped Exists");
        assert!(!wanted.exists());
    }

    /// Held open by another program, as Windows lets it be.
    #[cfg(windows)]
    #[tokio::test]
    async fn an_archive_that_cannot_be_read_or_moved_fails_and_stays() {
        use std::os::windows::fs::OpenOptionsExt;
        let rig = rig().await;
        rig.serve("/1.png", b"1.png").await;
        let archive = rig.out().join("A/z.zip");
        put(&archive, b"no archive");
        rig.core.store.own(&archive, "patreon:7:1").unwrap();
        let as_is = |_: &mut JobOptions, _: &mut Item| {};
        // Others may only read it (1), so it cannot make room; or not even
        // that (0).
        for (job, shared) in [("a", 1), ("b", 0)] {
            let held = std::fs::File::options()
                .read(true)
                .share_mode(shared)
                .open(&archive)
                .unwrap();
            let told = archived(&rig, job, vec![pic("1.png")], as_is).await;
            assert!(told.starts_with("failed Disk("), "{told}");
            drop(held);
            assert_eq!(std::fs::read(&archive).unwrap(), b"no archive");
        }
        // A fault while it is read is told as one.
        let _fault =
            crate::seam::testing::at("zip-contents", archive.display(), |_| panic!("broke"));
        let told = archived(&rig, "c", vec![pic("1.png")], as_is).await;
        assert!(told.starts_with("failed Internal("), "{told}");
    }

    #[tokio::test]
    async fn a_file_a_finished_download_saved_for_another_post_is_left_to_it() {
        let rig = rig().await;
        let wanted = rig.out().join("A/a.png");
        put(&wanted, b"the first");
        let mut done = file("a.png", None);
        done.status = ItemStatus::Done;
        done.target = Some(wanted.to_string_lossy().into_owned());
        queue(&rig.core, "j", vec![done]);
        // As the download did when it took the name.
        let post = owner(&file("a.png", None));
        rig.core.store.own(&wanted, &post).unwrap();
        // The same post writes over its own file, another one next to it.
        let mut theirs = file("a.png", None);
        theirs.post.post_id = "2".into();
        queue(&rig.core, "k", vec![theirs]);
        queue(&rig.core, "l", vec![file("a.png", None)]);
        let mut options = options_of(&rig.core);
        options.conflict_action = ConflictAction::Overwrite;
        for (job, name) in [("k", "A/a [2].png"), ("l", "A/a.png")] {
            let item = item_of(&rig.core, job, "a.png");
            let target = rig.core.engine.ensure_target(job, &item, &options).await;
            assert_eq!(target, Some(rig.out().join(name)), "{job}");
        }
    }

    #[test]
    fn an_archive_tried_again_waits_for_the_network_again() {
        let mut waiting = zip("z.zip", vec![entry("1.png", Some("http://127.0.0.1:1/f"))]);
        waiting.waits = OFFLINE_WAITS;
        waiting.status = ItemStatus::Failed;
        try_again(&mut waiting);
        assert_eq!(
            waiting.waits, 0,
            "after Retry it never waits for the network again"
        );
    }

    /// Download again: one file arrives, then the network goes. What arrived
    /// must still be what ends up in the archive.
    #[tokio::test]
    async fn what_came_before_the_network_left_is_kept() {
        let rig = rig().await;
        rig.serve("/1.png", b"old").await;
        let one = || entry("1.png", Some("https://n1.pawchive.pw/1.png"));
        queue(&rig.core, "a", vec![zip("z.zip", vec![one()])]);
        let told = run(&rig.core, "a", "z.zip").await;
        assert!(told.starts_with("done"), "{told}");
        let archive = rig.out().join("A/z.zip");
        assert_eq!(inside(&archive), ["1.png old"]);
        rig.core.engine.state.lock().reserved.clear();

        rig.server.reset().await;
        rig.serve("/1.png", b"new").await;
        rig.serve("/2.png", b"two").await;
        let gone = entry("2.png", Some("http://127.0.0.1:1/2.png"));
        let mut again = zip("z.zip", vec![one(), gone]);
        again.force = true;
        queue(&rig.core, "b", vec![again]);
        assert_eq!(run(&rig.core, "b", "z.zip").await, "failed Offline");
        rig.core.engine.state.lock().reserved.clear();
        // The network is back.
        rig.core.engine.with_item("b", "z.zip", |i| {
            if let ItemKind::Zip { entries, .. } = &mut i.kind {
                entries[1].source = Some(source("https://n1.pawchive.pw/2.png", "2.png"));
            }
        });
        let told = run(&rig.core, "b", "z.zip").await;
        assert!(told.starts_with("done"), "{told}");
        // (What an archive has is never thrown away.)
        let all = ["1 (1).png new", "1.png old", "2.png two"];
        assert_eq!(inside(&archive), all);
    }

    /// Download again, the network goes, the job is cancelled and tried again.
    #[tokio::test]
    async fn a_cancelled_download_again_still_fetches_anew() {
        let rig = rig().await;
        rig.serve("/1.png", b"old").await;
        let one = || entry("1.png", Some("https://n1.pawchive.pw/1.png"));
        queue(&rig.core, "a", vec![zip("z.zip", vec![one()])]);
        assert!(run(&rig.core, "a", "z.zip").await.starts_with("done"));
        let archive = rig.out().join("A/z.zip");
        rig.core.engine.state.lock().reserved.clear();

        rig.server.reset().await;
        rig.serve("/1.png", b"new").await;
        rig.serve("/2.png", b"two").await;
        let gone = entry("2.png", Some("http://127.0.0.1:1/2.png"));
        let mut again = zip("z.zip", vec![one(), gone]);
        again.force = true;
        queue(&rig.core, "b", vec![again]);
        assert_eq!(run(&rig.core, "b", "z.zip").await, "failed Offline");
        // Cancel, then Retry: the fetched files were thrown away with the job.
        rig.core.engine.act("b", JobAction::Cancel);
        rig.core.engine.act("b", JobAction::Retry);
        rig.core.engine.state.lock().reserved.clear();
        rig.core.engine.with_item("b", "z.zip", |i| {
            if let ItemKind::Zip { entries, .. } = &mut i.kind {
                entries[1].source = Some(source("https://n1.pawchive.pw/2.png", "2.png"));
            }
        });
        let told = run(&rig.core, "b", "z.zip").await;
        assert!(told.starts_with("done"), "{told}");
        let all = ["1 (1).png new", "1.png old", "2.png two"];
        assert_eq!(inside(&archive), all);
    }
}
