//! Small client for Pawchive's JSON API. The site (like Kemono) serves JSON
//! only to requests that ask for `text/css`, which is what its front end sends.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::{Mutex, RwLock};
use serde::de::DeserializeOwned;
use tokio::time::{sleep, Instant};
use tokio_util::sync::CancellationToken;

use crate::net::limiter::{is_transient_status, site_key, Cancelled, SiteLimiter};

use super::discord::is_discord;
use super::normalize::{normalize_creator_on, normalize_post_on};
use super::relay::{parse_relay_links, RelayIndex};
use super::types::{usable_id, Announcement, Comment, Creator, Older, Post, RawPost, RawProfile};
use super::urls::{api, is_site_host, page, split_service, Site, PAGE_SIZE};

/// One page of a post listing.
#[derive(Debug, Clone, Default)]
pub struct PostsPage {
    pub posts: Vec<Post>,
    /// Entries the site sent, broken ones included: a page is the last one
    /// when the site sent fewer than a full page, not when some of its posts
    /// could not be read.
    pub sent: usize,
    /// Whether there are more, where that is known.
    pub more: Option<bool>,
    /// How many posts there are in all, where the site says it.
    pub total: Option<u64>,
    /// The ids of what the site sent, also of posts left out here.
    pub ids: Vec<String>,
}

/// Notices a list that has no end: a site that sends the same pages again and
/// again, whatever page is asked for.
#[derive(Debug, Default)]
pub struct Repeats {
    seen: std::collections::HashSet<String>,
    stale: u32,
}

impl Repeats {
    /// Whether this page and the one before brought nothing new. (Just one can
    /// be the last page, moved on by new posts.)
    pub fn ends(&mut self, page: &PostsPage) -> bool {
        let mut new = page.ids.is_empty();
        for id in &page.ids {
            new |= self.seen.insert(id.clone());
        }
        self.stale = if new { 0 } else { self.stale + 1 };
        self.stale > 1
    }
}

impl PostsPage {
    pub fn full(&self) -> bool {
        self.more.unwrap_or(self.sent as u32 >= PAGE_SIZE)
    }
}

/// The entries of a list that can be read; one broken entry does not lose
/// the others.
fn each<T: DeserializeOwned>(items: Vec<serde_json::Value>) -> Vec<T> {
    items
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect()
}

/// Posts that can be read, each once (the site may list one twice).
pub(super) fn read_posts(site: Site, items: Vec<serde_json::Value>) -> PostsPage {
    let sent = items.len();
    let mut seen = std::collections::HashSet::new();
    let ids = items.iter().map(|i| i["id"].to_string()).collect();
    let posts = each::<RawPost>(items)
        .into_iter()
        .filter(|p| usable_id(&p.id) && usable_id(&p.user))
        .map(|p| normalize_post_on(site, p))
        .filter(|p| seen.insert(format!("{}:{}:{}", p.service, p.creator_id, p.id)))
        .collect();
    PostsPage {
        posts,
        sent,
        more: None,
        total: None,
        ids,
    }
}

#[derive(Debug, Clone, thiserror::Error, PartialEq)]
pub enum ApiError {
    #[error("cancelled")]
    Cancelled,
    #[error("HTTP {status}")]
    Status { status: u16, url: String },
    #[error("{message}")]
    Network { message: String, url: String },
    #[error("unexpected answer from the site")]
    Format { url: String },
}

impl ApiError {
    pub fn not_found(&self) -> bool {
        matches!(self, ApiError::Status { status: 404, .. })
    }
    pub fn is_cancelled(&self) -> bool {
        matches!(self, ApiError::Cancelled)
    }
}

impl From<Cancelled> for ApiError {
    fn from(_: Cancelled) -> Self {
        ApiError::Cancelled
    }
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    pub pages: u32,
    pub posts: u32,
    pub offset: u32,
}

/// How long and how often to wait for a lost connection to come back.
const OFFLINE_WAIT: Duration = Duration::from_secs(15);
const OFFLINE_WAITS: u32 = 240;
/// How long a site has to answer when a media server of it does not.
const SITE_ANSWER_TIME: Duration = Duration::from_secs(10);
/// The most one API answer may be once unpacked: the full creator lists are
/// tens of megabytes; more than this is not an answer the app can use.
const MAX_BODY: usize = 256 * 1024 * 1024;
/// How long one API request may take in all, its answer included, so a site
/// that sends a byte now and then cannot hold a scan for ever.
const API_TIMEOUT: Duration = Duration::from_secs(180);
/// The same for a page someone is looking at.
const INTERACTIVE_TIMEOUT: Duration = Duration::from_secs(30);
/// A pause the site asked for that is longer than this fails a page someone
/// is looking at at once ("asked to slow down"), instead of a silent wait.
const INTERACTIVE_MAX_WAIT: Duration = Duration::from_secs(20);

/// The answer's bytes, up to `cap` (None past it).
pub(crate) async fn read_capped(
    mut response: reqwest::Response,
    cap: usize,
) -> Result<Option<String>, reqwest::Error> {
    let mut bytes: Vec<u8> = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > cap {
            return Ok(None);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(Some(match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    }))
}

tokio::task_local! {
    /// Set while a person waits on the answer (the browse pages).
    static INTERACTIVE: bool;
    /// Set for work nobody waits on, which lets others ask first.
    static BACKGROUND: ();
}

/// While downloads or pages ask too, work in the background gets one turn in
/// this many.
const BACKGROUND_SHARE: u32 = 10;
/// The others count as asking for this many intervals after their last turn
/// (a download works on an answer before it asks again).
const STILL_ASKING: u32 = 3;

/// Runs requests a person is waiting on: without a connection they fail after
/// one quick retry, so the page can say so, instead of waiting for the network
/// the way downloads and scans do.
pub async fn interactive<F: std::future::Future>(f: F) -> F::Output {
    INTERACTIVE.scope(true, f).await
}

fn is_interactive() -> bool {
    INTERACTIVE.try_with(|v| *v).unwrap_or(false)
}

/// Runs requests that can wait (a check of the watchlist): while downloads and
/// pages ask the sites too, they go first.
pub async fn background<F: std::future::Future>(f: F) -> F::Output {
    BACKGROUND.scope((), f).await
}

pub type RetryHook = Arc<dyn Fn(&str, u32, Duration, &str) + Send + Sync>;

pub struct PawchiveClient {
    http: RwLock<reqwest::Client>,
    pub limiter: Arc<SiteLimiter>,
    /// Points every pawchive.pw host at another origin (tests use a mock server).
    origin_override: Option<String>,
    max_retries: Mutex<u32>,
    max_rate_limit_retries: u32,
    /// `MAX_BODY`, smaller in tests.
    max_body: usize,
    min_interval: Mutex<Duration>,
    next_call_at: tokio::sync::Mutex<Instant>,
    /// When a request that others wait for last asked for its turn, and when
    /// one from the background last had one.
    turns: Mutex<(Option<Instant>, Option<Instant>)>,
    /// One request from the background waits for a turn at a time.
    background_turn: tokio::sync::Mutex<()>,
    on_retry: Option<RetryHook>,
    /// When each site last answered an API request.
    site_ok: Mutex<std::collections::HashMap<String, String>>,
    /// Sites whose media servers stopped answering, and until when to skip them.
    media_down: Mutex<std::collections::HashMap<String, Instant>>,
    /// What was last read of Discord servers.
    pub(super) answers: Mutex<super::discord::Answers>,
    /// Requests that wait for the network.
    offline: AtomicUsize,
}

/// A request that waits for the network, for as long as it does.
pub struct Offline<'a>(&'a AtomicUsize);

impl<'a> Offline<'a> {
    fn begin(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::Relaxed);
        Self(count)
    }
}

impl Drop for Offline<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// `host` or `host:port` of a URL.
pub fn host_key(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(u) => match (u.host_str(), u.port()) {
            (Some(h), Some(p)) => format!("{h}:{p}"),
            (Some(h), None) => h.to_ascii_lowercase(),
            _ => url.to_string(),
        },
        Err(_) => url.to_string(),
    }
}

impl PawchiveClient {
    /// Whether something waits for the network.
    pub fn is_offline(&self) -> bool {
        self.offline.load(Ordering::Relaxed) > 0
    }

    /// Says so for as long as the answer is kept.
    pub fn waits_for_network(&self) -> Offline<'_> {
        Offline::begin(&self.offline)
    }

    /// The site answered an API request.
    pub fn note_site_ok(&self, url: &str) {
        let Ok(home) = url::Url::parse(&self.target(url)).and_then(|u| u.join("/")) else {
            return;
        };
        self.site_ok.lock().insert(site_key(url), home.into());
    }

    #[cfg(test)]
    pub fn forget_answers(&self) {
        self.answers.lock().clear();
    }

    /// Whether the site behind a media address answers right now, which tells
    /// a media server that is down apart from a lost connection. Only asked
    /// about a site that answered before.
    pub async fn site_answers(&self, url: &str) -> bool {
        let Some(asked) = self.site_ok.lock().get(&site_key(url)).cloned() else {
            return false;
        };
        let request = self.http().get(asked).timeout(SITE_ANSWER_TIME);
        // (An answer of any kind will do.)
        request.send().await.is_ok()
    }

    /// Whether any of the sites answers right now, asked about the address of
    /// an outside host.
    pub async fn others_answer(&self, url: &str) -> bool {
        let sites: Vec<String> = {
            let known = self.site_ok.lock();
            if known.contains_key(&site_key(url)) {
                return false;
            }
            known.values().cloned().collect()
        };
        for site in sites {
            let request = self.http().get(site).timeout(SITE_ANSWER_TIME);
            if request.send().await.is_ok() {
                return true;
            }
        }
        false
    }

    /// Lets every media server be asked again.
    pub fn forget_media_down(&self) {
        self.media_down.lock().clear();
    }

    /// A connection for `url` failed although its site answers: remembers the
    /// media server that did not, the one the site sent the request on to if
    /// it did, and returns its host. None when that is the very host that just
    /// answered, which is no server to skip: every file of the site has it.
    pub fn media_server_failed(
        &self,
        url: &str,
        sent_to: Option<url::Url>,
        for_how_long: Duration,
    ) -> Option<String> {
        let server = sent_to.map_or_else(|| url.to_string(), String::from);
        let asked = self.site_ok.lock().get(&site_key(url)).cloned();
        if asked.is_some_and(|home| host_key(&home) == host_key(&self.target(&server))) {
            return None;
        }
        self.mark_media_down(&server, for_how_long);
        Some(host_key(&server))
    }

    /// Remembers that the media server behind `url` is not answering, so
    /// other files skip the connection timeout for a while. Keyed by host:
    /// thumbnails come from another host of the same site and still work.
    pub fn mark_media_down(&self, url: &str, for_how_long: Duration) {
        self.media_down
            .lock()
            .insert(host_key(url), Instant::now() + for_how_long);
    }

    /// The host when the media server behind `url` is known to be down.
    pub fn media_down(&self, url: &str) -> Option<String> {
        let key = host_key(url);
        let mut down = self.media_down.lock();
        match down.get(&key) {
            Some(until) if *until > Instant::now() => Some(key),
            Some(_) => {
                down.remove(&key);
                None
            }
            None => None,
        }
    }

    /// Media hosts that are down right now.
    pub fn down_sites(&self) -> Vec<String> {
        let now = Instant::now();
        let mut sites: Vec<String> = self
            .media_down
            .lock()
            .iter()
            .filter(|(_, until)| **until > now)
            .map(|(k, _)| k.clone())
            .collect();
        sites.sort();
        sites
    }

    pub fn new(http: reqwest::Client, limiter: Arc<SiteLimiter>) -> Self {
        Self {
            http: RwLock::new(http),
            limiter,
            origin_override: None,
            max_retries: Mutex::new(4),
            max_rate_limit_retries: 8,
            max_body: MAX_BODY,
            min_interval: Mutex::new(Duration::from_millis(1000)),
            next_call_at: tokio::sync::Mutex::new(Instant::now()),
            turns: Default::default(),
            background_turn: Default::default(),
            on_retry: None,
            site_ok: Mutex::new(Default::default()),
            media_down: Mutex::new(Default::default()),
            answers: Mutex::new(Default::default()),
            offline: AtomicUsize::new(0),
        }
    }

    pub fn with_origin_override(mut self, origin: impl Into<String>) -> Self {
        self.origin_override = Some(origin.into().trim_end_matches('/').to_string());
        self
    }

    pub fn with_retry_hook(mut self, hook: RetryHook) -> Self {
        self.on_retry = Some(hook);
        self
    }

    pub fn set_http(&self, http: reqwest::Client) {
        *self.http.write() = http;
    }

    pub fn http(&self) -> reqwest::Client {
        self.http.read().clone()
    }

    pub fn configure(&self, max_retries: u32, min_interval: Duration) {
        *self.max_retries.lock() = max_retries;
        *self.min_interval.lock() = min_interval;
    }

    /// The URL actually requested for a site URL (identity outside tests).
    pub fn target(&self, url: &str) -> String {
        let Some(origin) = &self.origin_override else {
            return url.to_string();
        };
        match url::Url::parse(url) {
            Ok(parsed) if parsed.host_str().map(is_site_host).unwrap_or(false) => {
                let rest = &url[parsed.origin().ascii_serialization().len()..];
                format!("{origin}{rest}")
            }
            _ => url.to_string(),
        }
    }

    pub async fn get_post(
        &self,
        service: &str,
        creator_id: &str,
        post_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Post, ApiError> {
        if is_discord(service) {
            return self.get_message(service, creator_id, post_id, cancel).await;
        }
        let url = api::post(service, creator_id, post_id);
        let value: serde_json::Value = self.json(&url, cancel).await?;
        // Kemono wraps the post in { post }, Pawchive returns it bare; accept both.
        let raw = match value.get("post") {
            Some(inner) if inner.is_object() => inner.clone(),
            _ => value,
        };
        let raw: RawPost = serde_json::from_value(raw)
            .ok()
            .filter(|p: &RawPost| usable_id(&p.id) && usable_id(&p.user))
            .ok_or_else(|| ApiError::Format { url: url.clone() })?;
        Ok(normalize_post_on(split_service(service).0, raw))
    }

    pub async fn get_creator(
        &self,
        service: &str,
        creator_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Creator, ApiError> {
        if is_discord(service) {
            return self.get_server(service, creator_id, cancel).await;
        }
        let raw: RawProfile = self
            .json(&api::profile(service, creator_id), cancel)
            .await?;
        Ok(normalize_creator_on(split_service(service).0, raw))
    }

    /// Comments under a post, oldest first. A post without comments may
    /// answer 404, which counts as none.
    pub async fn get_comments(
        &self,
        service: &str,
        creator_id: &str,
        post_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<Comment>, ApiError> {
        if is_discord(service) {
            return Ok(Vec::new());
        }
        match self
            .json::<Vec<serde_json::Value>>(&api::comments(service, creator_id, post_id), cancel)
            .await
        {
            Ok(items) => Ok(each(items)),
            Err(e) if e.not_found() => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    /// The older versions the site has of a post, newest first. It answers
    /// 404 for a post without any.
    pub async fn get_older(
        &self,
        service: &str,
        creator_id: &str,
        post_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<Older>, ApiError> {
        if is_discord(service) {
            return Ok(Vec::new());
        }
        let items: Vec<serde_json::Value> = match self
            .json(&api::older(service, creator_id, post_id), cancel)
            .await
        {
            Ok(items) => items,
            Err(e) if e.not_found() => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let site = split_service(service).0;
        let older = items.into_iter().filter_map(|value| {
            let id = match value.get("revision_id")? {
                serde_json::Value::Number(n) => n.to_string(),
                other => other.as_str()?.to_string(),
            };
            let raw: RawPost = serde_json::from_value(value).ok()?;
            let usable = usable_id(&id) && usable_id(&raw.id) && usable_id(&raw.user);
            usable.then(|| Older {
                id,
                post: normalize_post_on(site, raw),
            })
        });
        Ok(older.collect())
    }

    /// The posts of a site that have a file with this SHA-256, whatever the
    /// file is called. For one it does not know Pawchive answers 404 and the
    /// others `null`.
    pub async fn get_posts_with_file(
        &self,
        site: Site,
        hash: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<Post>, ApiError> {
        let answer: serde_json::Value = match self.json(&api::with_file(site, hash), cancel).await {
            Ok(answer) => answer,
            Err(e) if e.not_found() => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let posts = answer.get("posts").and_then(|p| p.as_array());
        let posts = each::<RawPost>(posts.cloned().unwrap_or_default());
        Ok(posts
            .into_iter()
            .filter(|p| usable_id(&p.id) && usable_id(&p.user))
            .map(|p| normalize_post_on(site, p))
            .collect())
    }

    /// Every creator on the site (a large list; see `directory`).
    pub async fn get_creator_list(
        &self,
        site: Site,
        cancel: &CancellationToken,
    ) -> Result<Vec<super::directory::Entry>, ApiError> {
        let items: Vec<serde_json::Value> = self.json(&api::creators(site), cancel).await?;
        // One odd entry among a hundred thousand must not lose the list,
        // and a creator listed twice is kept once.
        let mut seen = std::collections::HashSet::new();
        Ok(each::<super::directory::Entry>(items)
            .into_iter()
            .filter(|e| usable_id(&e.id) && !e.service.trim().is_empty())
            .filter(|e| seen.insert(format!("{}:{}", e.service, e.id)))
            .collect())
    }

    /// Other accounts of the same creator (Patreon and Fanbox, for example).
    pub async fn get_linked(
        &self,
        service: &str,
        creator_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<Creator>, ApiError> {
        if is_discord(service) {
            return Ok(Vec::new());
        }
        match self
            .json::<Vec<serde_json::Value>>(&api::linked(service, creator_id), cancel)
            .await
        {
            Ok(list) => {
                let site = split_service(service).0;
                let mut seen = std::collections::HashSet::new();
                Ok(each::<RawProfile>(list)
                    .into_iter()
                    .filter(|c| usable_id(&c.id) && !c.service.trim().is_empty())
                    .map(|c| normalize_creator_on(site, c))
                    .filter(|c| !(c.service == service && c.id == creator_id))
                    .filter(|c| seen.insert(format!("{}:{}", c.service, c.id)))
                    .collect())
            }
            Err(e) if e.not_found() => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    pub async fn get_announcements(
        &self,
        service: &str,
        creator_id: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<Announcement>, ApiError> {
        if is_discord(service) {
            return Ok(Vec::new());
        }
        match self
            .json::<Vec<serde_json::Value>>(&api::announcements(service, creator_id), cancel)
            .await
        {
            Ok(items) => Ok(each::<Announcement>(items)),
            Err(e) if e.not_found() => Ok(Vec::new()),
            Err(e) => Err(e),
        }
    }

    pub async fn get_creator_page(
        &self,
        service: &str,
        creator_id: &str,
        offset: u32,
        query: Option<&str>,
        tag: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<PostsPage, ApiError> {
        if is_discord(service) {
            return self
                .get_server_page(service, creator_id, offset, query, tag, cancel)
                .await;
        }
        let url = api::creator_posts(service, creator_id, offset, query, tag);
        let items: Vec<serde_json::Value> = self.json(&url, cancel).await?;
        let mut page = read_posts(split_service(service).0, items);
        // A site that does not know the tag parameter sends every post: what
        // plainly has other tags is left out. (Not every listing has tags.)
        if let Some(tag) = tag {
            page.posts.retain(|p| p.tags.is_empty() || p.has_tag(tag));
        }
        Ok(page)
    }

    /// Every post of a creator, newest first, fetched page by page.
    #[allow(clippy::too_many_arguments)]
    pub async fn get_all_creator_posts(
        &self,
        service: &str,
        creator_id: &str,
        query: Option<&str>,
        max_posts: Option<usize>,
        cancel: &CancellationToken,
        mut on_progress: impl FnMut(ScanProgress, &[Post]),
        mut stop_when: impl FnMut(&[Post]) -> bool,
    ) -> Result<Vec<Post>, ApiError> {
        let mut posts = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let max = max_posts.unwrap_or(usize::MAX);
        let mut offset = 0;
        let mut pages = 0;
        let mut repeats = Repeats::default();
        loop {
            let page = self
                .get_creator_page(service, creator_id, offset, query, None, cancel)
                .await?;
            pages += 1;
            let full = page.full() && !repeats.ends(&page);
            let page = page.posts;
            for post in &page {
                if seen.insert(post.id.clone()) {
                    posts.push(post.clone());
                }
            }
            on_progress(
                ScanProgress {
                    pages,
                    posts: posts.len() as u32,
                    offset,
                },
                &page,
            );
            if !full || posts.len() >= max || stop_when(&page) {
                break;
            }
            offset += PAGE_SIZE;
        }
        posts.truncate(max);
        Ok(posts)
    }

    pub async fn get_recent_posts(
        &self,
        site: Site,
        offset: u32,
        query: Option<&str>,
        cancel: &CancellationToken,
    ) -> Result<PostsPage, ApiError> {
        let url = api::recent_posts(site, offset, query);
        let raw: serde_json::Value = self.json(&url, cancel).await?;
        // The listing may come bare or wrapped as { posts: [...] }. Anything
        // else is a broken answer, not an empty page: it would end the list.
        let total = raw["count"].as_u64();
        let items = match raw {
            serde_json::Value::Array(items) => items,
            serde_json::Value::Object(mut map) => match map.remove("posts") {
                Some(serde_json::Value::Array(items)) => items,
                _ => return Err(ApiError::Format { url }),
            },
            _ => return Err(ApiError::Format { url }),
        };
        Ok(PostsPage {
            total,
            ..read_posts(site, items)
        })
    }

    /// Temporary relay links for the post's preview-only files.
    pub async fn get_relay_index(
        &self,
        service: &str,
        creator_id: &str,
        post_id: &str,
        cancel: &CancellationToken,
    ) -> Result<RelayIndex, ApiError> {
        // Only Pawchive offers relay links for preview-only files.
        if split_service(service).0 != Site::Pawchive {
            return Ok(RelayIndex::default());
        }
        let html = self
            .text(
                &page::post(service, creator_id, post_id),
                "text/html",
                cancel,
            )
            .await?;
        let index = parse_relay_links(&html);
        // The page of a post has its number in many places. Another one ("checking
        // your browser") says nothing about the links.
        if index.is_empty() && !html.contains(post_id) {
            return Err(ApiError::Format {
                url: page::post(service, creator_id, post_id),
            });
        }
        Ok(index)
    }

    pub(super) async fn json<T: DeserializeOwned>(
        &self,
        url: &str,
        cancel: &CancellationToken,
    ) -> Result<T, ApiError> {
        let body = self.text(url, "text/css", cancel).await?;
        serde_json::from_str(&body).map_err(|_| ApiError::Format {
            url: url.to_string(),
        })
    }

    /// Waits with a request from the background while others ask.
    async fn give_way(
        &self,
        cancel: &CancellationToken,
    ) -> Result<tokio::sync::MutexGuard<'_, ()>, ApiError> {
        let turn = tokio::select! {
            guard = self.background_turn.lock() => guard,
            _ = cancel.cancelled() => return Err(ApiError::Cancelled),
        };
        loop {
            let interval = *self.min_interval.lock();
            let now = Instant::now();
            {
                let mut turns = self.turns.lock();
                let (asked, went) = *turns;
                let others = asked.is_some_and(|at| now < at + interval * STILL_ASKING);
                if !others || went.is_none_or(|at| now >= at + interval * BACKGROUND_SHARE) {
                    turns.1 = Some(now);
                    return Ok(turn);
                }
            }
            self.backoff_sleep(interval, cancel).await?;
        }
    }

    /// Waits until the next request may start.
    async fn pace(&self, cancel: &CancellationToken) -> Result<(), ApiError> {
        let _turn = match BACKGROUND.try_with(|_| ()) {
            Ok(()) => Some(self.give_way(cancel).await?),
            Err(_) => {
                self.turns.lock().0 = Some(Instant::now());
                None
            }
        };
        let mut next = tokio::select! {
            guard = self.next_call_at.lock() => guard,
            _ = cancel.cancelled() => return Err(ApiError::Cancelled),
        };
        let wait = next.saturating_duration_since(Instant::now());
        if !wait.is_zero() {
            tokio::select! {
                _ = sleep(wait) => {},
                _ = cancel.cancelled() => return Err(ApiError::Cancelled),
            }
        }
        *next = Instant::now() + *self.min_interval.lock();
        Ok(())
    }

    async fn backoff_sleep(
        &self,
        delay: Duration,
        cancel: &CancellationToken,
    ) -> Result<(), ApiError> {
        tokio::select! {
            _ = sleep(delay) => Ok(()),
            _ = cancel.cancelled() => Err(ApiError::Cancelled),
        }
    }

    fn retried(&self, url: &str, attempt: u32, delay: Duration, reason: &str) {
        if let Some(hook) = &self.on_retry {
            hook(url, attempt, delay, reason);
        }
    }

    pub async fn text(
        &self,
        url: &str,
        accept: &str,
        cancel: &CancellationToken,
    ) -> Result<String, ApiError> {
        let mut failures = 0u32;
        let mut rate_limits = 0u32;
        let mut offline = 0u32;
        let mut without = None;
        let waiting = is_interactive();
        let max_retries = *self.max_retries.lock();
        let max_rate_limits = if waiting {
            self.max_rate_limit_retries.min(1)
        } else {
            self.max_rate_limit_retries
        };
        loop {
            if cancel.is_cancelled() {
                return Err(ApiError::Cancelled);
            }
            // The site asked every request to wait (a download got 429, say):
            // a page someone is looking at says so instead of hanging.
            if waiting && self.limiter.remaining(url) > INTERACTIVE_MAX_WAIT {
                return Err(ApiError::Status {
                    status: 429,
                    url: url.to_string(),
                });
            }
            self.limiter.wait_for_site(url, cancel).await?;
            self.pace(cancel).await?;
            let request = self
                .http()
                .get(self.target(url))
                .header("Accept", accept)
                .timeout(if waiting {
                    INTERACTIVE_TIMEOUT
                } else {
                    API_TIMEOUT
                })
                .send();
            let response = tokio::select! {
                r = request => r,
                _ = cancel.cancelled() => return Err(ApiError::Cancelled),
            };
            let response = match response {
                Ok(r) => {
                    without = None;
                    r
                }
                Err(error) => {
                    // No connection at all: wait for the network (up to about
                    // an hour) instead of failing the whole scan.
                    if error.is_connect() && !waiting && offline < OFFLINE_WAITS {
                        offline += 1;
                        without.get_or_insert_with(|| self.waits_for_network());
                        let delay = self.limiter.policy.backoff_cap.min(OFFLINE_WAIT);
                        self.retried(url, offline, delay, "no connection");
                        self.backoff_sleep(delay, cancel).await?;
                        continue;
                    }
                    // Someone waiting on the page hears of it after one retry.
                    let limit = if waiting {
                        max_retries.min(1)
                    } else {
                        max_retries
                    };
                    if failures >= limit {
                        return Err(ApiError::Network {
                            message: describe(&error),
                            url: url.to_string(),
                        });
                    }
                    let delay = self.limiter.backoff(failures);
                    self.retried(url, failures + 1, delay, "network");
                    failures += 1;
                    self.backoff_sleep(delay, cancel).await?;
                    continue;
                }
            };
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let cooldown = self.limiter.note(url, status, retry_after.as_deref());
            if response.status().is_success() {
                let body = tokio::select! {
                    b = read_capped(response, self.max_body) => b,
                    _ = cancel.cancelled() => return Err(ApiError::Cancelled),
                };
                let limit = if waiting {
                    max_retries.min(1)
                } else {
                    max_retries
                };
                match body {
                    Ok(Some(body)) => {
                        self.note_site_ok(url);
                        return Ok(body);
                    }
                    Ok(None) => {
                        return Err(ApiError::Format {
                            url: url.to_string(),
                        })
                    }
                    Err(error) if failures < limit => {
                        let delay = self.limiter.backoff(failures);
                        self.retried(url, failures + 1, delay, &describe(&error));
                        failures += 1;
                        self.backoff_sleep(delay, cancel).await?;
                        continue;
                    }
                    Err(error) => {
                        return Err(ApiError::Network {
                            message: describe(&error),
                            url: url.to_string(),
                        })
                    }
                }
            }
            if let Some(cooldown) = cooldown {
                if rate_limits < max_rate_limits && !(waiting && cooldown > INTERACTIVE_MAX_WAIT) {
                    rate_limits += 1;
                    self.retried(url, rate_limits, cooldown, &format!("HTTP {status}"));
                    continue;
                }
            }
            let limit = if waiting {
                max_retries.min(1)
            } else {
                max_retries
            };
            if is_transient_status(status) && cooldown.is_none() && failures < limit {
                let delay = self.limiter.backoff(failures);
                self.retried(url, failures + 1, delay, &format!("HTTP {status}"));
                failures += 1;
                self.backoff_sleep(delay, cancel).await?;
                continue;
            }
            return Err(ApiError::Status {
                status,
                url: url.to_string(),
            });
        }
    }
}

/// A short, human readable description of a request error.
pub fn describe(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "timed out".into()
    } else if error.is_connect() {
        "could not connect".into()
    } else if error.is_body() || error.is_decode() {
        "connection dropped".into()
    } else {
        let text = error.to_string();
        // (Without the address, which can hold a key.)
        let text = text.split(" for url (").next().unwrap_or(&text);
        text.split(": ").last().unwrap_or(text).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unreachable() -> PawchiveClient {
        PawchiveClient::new(reqwest::Client::new(), SiteLimiter::new(5, Duration::ZERO))
            .with_origin_override("http://127.0.0.1:9")
    }

    /// A check of the watchlist takes every turn when nobody else asks, and
    /// one in ten while downloads or pages do.
    #[tokio::test(start_paused = true)]
    async fn work_in_the_background_lets_others_go_first() {
        let client = unreachable();
        client.configure(0, Duration::from_secs(1));
        let cancel = CancellationToken::new();
        let turns = |count: usize| {
            let (client, cancel) = (&client, &cancel);
            async move {
                for _ in 0..count {
                    client.pace(cancel).await.unwrap();
                }
            }
        };
        let start = Instant::now();
        background(turns(4)).await;
        assert_eq!(start.elapsed(), Duration::from_secs(3));

        let taken = std::sync::atomic::AtomicUsize::new(0);
        let start = Instant::now();
        let check = background(async {
            loop {
                client.pace(&cancel).await.unwrap();
                taken.fetch_add(1, Ordering::Relaxed);
            }
        });
        tokio::select! {
            _ = check => {}
            _ = turns(20) => {}
        }
        let (waited, taken) = (start.elapsed().as_secs(), taken.load(Ordering::Relaxed));
        // Twenty turns for the others and a few between: never starved.
        assert!((2..=4).contains(&taken), "{taken}");
        assert!(waited <= 25, "{waited}");
    }

    #[tokio::test(start_paused = true)]
    async fn work_in_the_background_stops_while_it_gives_way() {
        let client = unreachable();
        client.configure(0, Duration::from_secs(1));
        let cancel = CancellationToken::new();
        let stop = CancellationToken::new();
        client.pace(&cancel).await.unwrap();
        client.turns.lock().1 = Some(Instant::now());
        let waiting = || background(client.pace(&stop));
        let (first, second, ()) = tokio::join!(waiting(), waiting(), async {
            sleep(Duration::from_millis(500)).await;
            stop.cancel();
        });
        assert!(matches!(first, Err(ApiError::Cancelled)), "{first:?}");
        assert!(matches!(second, Err(ApiError::Cancelled)), "{second:?}");
        // Also while another waits in front of it.
        let held = client.background_turn.lock().await;
        let behind = waiting().await;
        assert!(matches!(behind, Err(ApiError::Cancelled)), "{behind:?}");
        drop(held);
    }

    #[tokio::test]
    async fn a_page_someone_waits_on_fails_fast_offline() {
        let client = unreachable();
        let cancel = CancellationToken::new();
        let quick = tokio::time::timeout(
            Duration::from_secs(10),
            interactive(client.get_post("patreon", "1", "2", &cancel)),
        )
        .await
        .expect("gave up within seconds");
        assert!(matches!(quick, Err(ApiError::Network { .. })), "{quick:?}");
        // Downloads and scans keep waiting for the network.
        let waits = tokio::time::timeout(
            Duration::from_secs(4),
            client.get_post("patreon", "1", "2", &cancel),
        )
        .await;
        assert!(waits.is_err());
        // Meanwhile it is told, and no longer than that.
        assert!(!client.is_offline());
        let _ = tokio::join!(
            tokio::time::timeout(
                Duration::from_secs(3),
                client.get_post("patreon", "1", "2", &cancel)
            ),
            async {
                while !client.is_offline() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }
        );
        assert!(!client.is_offline());
    }

    use crate::net::limiter::RateLimitPolicy;
    use serde_json::json;
    use wiremock::matchers::{path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    type Retries = Arc<Mutex<Vec<(u32, String)>>>;

    /// Waits of a few milliseconds instead of seconds.
    fn quick() -> RateLimitPolicy {
        RateLimitPolicy {
            min_cooldown: Duration::from_millis(5),
            max_cooldown: Duration::from_secs(100),
            backoff_base: Duration::from_millis(2),
            backoff_cap: Duration::from_millis(5),
            resume_spread: Duration::ZERO,
        }
    }

    /// A client of this origin with its retries written down.
    fn client_of(origin: &str, policy: RateLimitPolicy) -> (PawchiveClient, Retries) {
        let retries = Retries::default();
        let log = retries.clone();
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let limiter = SiteLimiter::with_policy(5, Duration::ZERO, policy);
        let client = PawchiveClient::new(http, limiter)
            .with_origin_override(origin)
            .with_retry_hook(Arc::new(move |_, attempt, _, reason| {
                log.lock().push((attempt, reason.to_string()));
            }));
        client.configure(2, Duration::ZERO);
        (client, retries)
    }

    async fn mock_site() -> (MockServer, PawchiveClient, Retries) {
        let server = MockServer::start().await;
        let (client, retries) = client_of(&server.uri(), quick());
        (server, client, retries)
    }

    async fn answers(server: &MockServer, at: &str, status: u16, body: &str) {
        Mock::given(path(at))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(server)
            .await;
    }

    fn post_json(id: u32) -> serde_json::Value {
        json!({ "id": id.to_string(), "user": "7", "service": "patreon" })
    }

    const POST: &str = "/api/v1/patreon/user/7/post/1";
    const PAGE_URL: &str = "https://pawchive.pw/patreon/user/7";

    #[tokio::test]
    async fn reads_a_post_bare_or_wrapped() {
        let (server, client, _) = mock_site().await;
        let cancel = CancellationToken::new();
        answers(&server, POST, 200, &post_json(1).to_string()).await;
        let wrapped = json!({ "post": post_json(2) }).to_string();
        answers(&server, "/api/v1/patreon/user/7/post/2", 200, &wrapped).await;
        for (id, body) in [
            ("3", r#"{"post":"gone"}"#),
            ("4", r#"{"id":"../x","user":"7","service":"patreon"}"#),
            ("5", "<html>"),
        ] {
            let at = format!("/api/v1/patreon/user/7/post/{id}");
            answers(&server, &at, 200, body).await;
            let error = client.get_post("patreon", "7", id, &cancel).await;
            assert!(
                matches!(error, Err(ApiError::Format { .. })),
                "{id} {error:?}"
            );
        }
        for id in ["1", "2"] {
            let post = client.get_post("patreon", "7", id, &cancel).await;
            assert_eq!(post.unwrap().id, id);
        }
        let gone = client.get_post("patreon", "7", "9", &cancel).await;
        let gone = gone.unwrap_err();
        assert!(gone.not_found() && !gone.is_cancelled(), "{gone:?}");
        assert!(client.site_answers("https://n1.pawchive.pw/x").await);
    }

    #[tokio::test]
    async fn reads_a_creator_and_what_hangs_on_it() {
        let (server, client, _) = mock_site().await;
        let cancel = CancellationToken::new();
        let base = "/api/v1/patreon/user/7";
        let profile = r#"{"id":"7","name":"Cat","service":"patreon"}"#;
        answers(&server, &format!("{base}/profile"), 200, profile).await;
        let comments = json!([{ "id": "c1", "content": "hi" }, { "content": "no id" }]);
        answers(
            &server,
            &format!("{base}/post/1/comments"),
            200,
            &comments.to_string(),
        )
        .await;
        let notes = r#"[{"content":"news"},"junk"]"#;
        answers(&server, &format!("{base}/announcements"), 200, notes).await;
        let linked = json!([
            { "id": "9", "service": "fanbox", "name": "Cat JP" },
            { "id": "9", "service": "fanbox", "name": "again" },
            { "id": "7", "service": "patreon" },
            { "id": "a/b", "service": "fanbox" },
            { "id": "8", "service": " " },
        ]);
        answers(&server, &format!("{base}/links"), 200, &linked.to_string()).await;
        let creator = client.get_creator("patreon", "7", &cancel).await.unwrap();
        assert_eq!(creator.name, "Cat");
        let comments = client.get_comments("patreon", "7", "1", &cancel).await;
        assert_eq!(comments.unwrap().len(), 1);
        let notes = client.get_announcements("patreon", "7", &cancel).await;
        assert_eq!(notes.unwrap()[0].content.as_deref(), Some("news"));
        let linked = client.get_linked("patreon", "7", &cancel).await.unwrap();
        assert_eq!(linked.len(), 1);
        assert_eq!(linked[0].name, "Cat JP");

        // None of these exist for another creator: that is no error...
        let none = client.get_comments("patreon", "8", "1", &cancel).await;
        assert_eq!(none, Ok(vec![]));
        let none = client.get_announcements("patreon", "8", &cancel).await;
        assert_eq!(none, Ok(vec![]));
        let none = client.get_linked("patreon", "8", &cancel).await;
        assert_eq!(none, Ok(vec![]));
        let missing = client.get_creator("patreon", "8", &cancel).await;
        assert!(missing.unwrap_err().not_found());
        // ...but a site in trouble is one.
        client.configure(0, Duration::ZERO);
        for at in ["post/1/comments", "announcements", "links"] {
            let at = format!("/api/v1/patreon/user/6/{at}");
            answers(&server, &at, 500, "").await;
        }
        let trouble = |e: &ApiError| matches!(e, ApiError::Status { status: 500, .. });
        let comments = client.get_comments("patreon", "6", "1", &cancel).await;
        assert!(trouble(&comments.unwrap_err()));
        let notes = client.get_announcements("patreon", "6", &cancel).await;
        assert!(trouble(&notes.unwrap_err()));
        let linked = client.get_linked("patreon", "6", &cancel).await;
        assert!(trouble(&linked.unwrap_err()));
    }

    #[tokio::test]
    async fn reads_the_creator_list_once_per_creator() {
        let (server, client, _) = mock_site().await;
        let cancel = CancellationToken::new();
        let list = json!([
            { "id": "1", "name": "A", "service": "patreon" },
            { "id": "1", "name": "A again", "service": "patreon" },
            { "id": "1", "name": "B", "service": "fanbox" },
            { "id": "..", "name": "path", "service": "patreon" },
            { "id": "2", "name": "no service", "service": "" },
            "junk",
        ]);
        answers(&server, "/api/v1/creators", 200, &list.to_string()).await;
        let found = client.get_creator_list(Site::Pawchive, &cancel).await;
        let names: Vec<String> = found.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["A", "B"]);
    }

    fn quiet(_: ScanProgress, _: &[Post]) {}

    fn all_of_them(_: &[Post]) -> bool {
        false
    }

    /// Two pages of posts: a full one, then two more.
    async fn two_pages(server: &MockServer) {
        let first: Vec<_> = (0..PAGE_SIZE).map(post_json).collect();
        // The site repeats a post across the pages.
        let second = json!([post_json(49), post_json(50)]);
        for (offset, body) in [("0", json!(first)), ("50", second)] {
            Mock::given(path("/api/v1/patreon/user/7/posts"))
                .and(query_param("o", offset))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(server)
                .await;
        }
    }

    #[tokio::test]
    async fn walks_the_pages_of_a_creator() {
        let (server, client, _) = mock_site().await;
        two_pages(&server).await;
        let cancel = CancellationToken::new();
        let mut progress = Vec::new();
        let posts = client
            .get_all_creator_posts(
                "patreon",
                "7",
                None,
                None,
                &cancel,
                |p, page| progress.push((p.pages, p.posts, p.offset, page.len())),
                all_of_them,
            )
            .await
            .unwrap();
        assert_eq!(posts.len(), 51);
        assert_eq!(progress, [(1, 50, 0, 50), (2, 51, 50, 2)]);
        let all = client
            .get_all_creator_posts("patreon", "7", None, None, &cancel, quiet, all_of_them)
            .await;
        assert_eq!(all.unwrap().len(), 51);

        // No further than asked for, by count or by the caller's word.
        let some = client
            .get_all_creator_posts("patreon", "7", None, Some(3), &cancel, quiet, all_of_them)
            .await
            .unwrap();
        assert_eq!(some.len(), 3);
        let first = client
            .get_all_creator_posts("patreon", "7", None, None, &cancel, quiet, |page| {
                page.iter().any(|p| p.id == "10")
            })
            .await
            .unwrap();
        assert_eq!(first.len(), 50);
        let failed = client
            .get_all_creator_posts("patreon", "8", None, None, &cancel, quiet, all_of_them)
            .await;
        assert!(failed.unwrap_err().not_found());
    }

    #[tokio::test]
    async fn reads_recent_posts_bare_or_wrapped_but_nothing_else() {
        let (server, client, _) = mock_site().await;
        let cancel = CancellationToken::new();
        let at =
            |offset: &'static str| Mock::given(path("/api/v1/posts")).and(query_param("o", offset));
        for (offset, body) in [
            ("0", json!([post_json(1)])),
            ("50", json!({ "posts": [post_json(2)] })),
            ("100", json!({ "posts": "soon" })),
            ("150", json!({ "count": 3 })),
            ("200", json!("maintenance")),
        ] {
            at(offset)
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&server)
                .await;
        }
        for (offset, id) in [(0, "1"), (50, "2")] {
            let page = client.get_recent_posts(Site::Kemono, offset, None, &cancel);
            let page = page.await.unwrap();
            assert_eq!(page.posts[0].id, id);
            assert_eq!(page.posts[0].service, "patreon@kemono");
        }
        for offset in [100, 150, 200] {
            let page = client.get_recent_posts(Site::Pawchive, offset, None, &cancel);
            let error = page.await.unwrap_err();
            assert!(
                matches!(error, ApiError::Format { .. }),
                "{offset} {error:?}"
            );
        }
        let gone = client.get_recent_posts(Site::Pawchive, 250, None, &cancel);
        assert!(gone.await.unwrap_err().not_found());
    }

    #[test]
    fn a_list_that_only_repeats_itself_has_ended() {
        let page = |ids: &[u32]| {
            let items = ids.iter().map(|id| serde_json::json!({ "id": id }));
            read_posts(Site::Pawchive, items.collect())
        };
        let mut repeats = Repeats::default();
        // One page moved on by new posts, one with a new post, and none at all.
        for ids in [&[1, 2][..], &[1, 2], &[2, 3], &[3], &[]] {
            assert!(!repeats.ends(&page(ids)), "{ids:?}");
        }
        assert!(!repeats.ends(&page(&[1])) && repeats.ends(&page(&[2])));
    }

    #[tokio::test]
    async fn asks_for_relay_links_only_where_there_are_some() {
        let (server, client, _) = mock_site().await;
        let cancel = CancellationToken::new();
        let html = r#"<a href="https://t1.pawchive.pw/f/1/a.zip?s=x">a</a>"#;
        answers(&server, "/patreon/user/7/post/1", 200, html).await;
        let index = client.get_relay_index("patreon", "7", "1", &cancel).await;
        assert!(index.unwrap().by_name.contains_key("a.zip"));
        let other = client.get_relay_index("patreon@kemono", "7", "1", &cancel);
        assert!(other.await.unwrap().by_name.is_empty());
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        let gone = client.get_relay_index("patreon", "7", "2", &cancel).await;
        assert!(gone.unwrap_err().not_found());
        // A page without links says that there are none; one that is not the
        // post's does not.
        for (id, html, right) in [
            ("33", "<a href=\"/patreon/user/7/post/33\">Cat</a>", true),
            ("44", "<title>Checking your browser</title>", false),
        ] {
            answers(&server, &format!("/patreon/user/7/post/{id}"), 200, html).await;
            let index = client.get_relay_index("patreon", "7", id, &cancel).await;
            assert_eq!(index.is_ok_and(|i| i.is_empty()), right, "{id}");
        }
    }

    #[tokio::test]
    async fn retries_a_site_in_trouble_a_few_times() {
        let (server, client, retries) = mock_site().await;
        let cancel = CancellationToken::new();
        Mock::given(path("/once"))
            .respond_with(ResponseTemplate::new(500))
            .up_to_n_times(2)
            .with_priority(1)
            .mount(&server)
            .await;
        answers(&server, "/once", 200, "fine").await;
        answers(&server, "/down", 502, "").await;
        answers(&server, "/no", 403, "").await;
        let url = |p: &str| format!("https://pawchive.pw{p}");
        let text = client.text(&url("/once"), "text/css", &cancel).await;
        assert_eq!(text.as_deref(), Ok("fine"));
        let logged = [(1, "HTTP 500".to_string()), (2, "HTTP 500".to_string())];
        assert_eq!(*retries.lock(), logged);
        for (p, status, tries) in [("/down", 502, 3), ("/no", 403, 1)] {
            let before = server.received_requests().await.unwrap().len();
            let error = client.text(&url(p), "text/css", &cancel).await;
            assert_eq!(
                error,
                Err(ApiError::Status {
                    status,
                    url: url(p)
                })
            );
            let after = server.received_requests().await.unwrap().len();
            assert_eq!(after - before, tries, "{p}");
        }
        // Someone waiting on the page gets one retry.
        let before = server.received_requests().await.unwrap().len();
        let waited = interactive(client.text(&url("/down"), "text/css", &cancel)).await;
        assert!(waited.is_err());
        let after = server.received_requests().await.unwrap().len();
        assert_eq!(after - before, 2);
    }

    #[tokio::test]
    async fn waits_as_long_as_the_site_asks() {
        let (server, client, retries) = mock_site().await;
        let cancel = CancellationToken::new();
        let slow_down =
            |after: &str| ResponseTemplate::new(429).insert_header("Retry-After", after);
        Mock::given(path("/a"))
            .respond_with(slow_down("0.01"))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        answers(&server, "/a", 200, "fine").await;
        Mock::given(path("/always"))
            .respond_with(slow_down("0.01"))
            .mount(&server)
            .await;
        Mock::given(path("/long"))
            .respond_with(slow_down("60"))
            .mount(&server)
            .await;
        let text = client.text("https://pawchive.pw/a", "text/css", &cancel);
        assert_eq!(text.await.as_deref(), Ok("fine"));
        assert_eq!(*retries.lock(), [(1, "HTTP 429".to_string())]);

        // Not for ever.
        let always = "https://pawchive.pw/always";
        let error = client.text(always, "text/css", &cancel).await.unwrap_err();
        assert!(matches!(error, ApiError::Status { status: 429, .. }));
        assert_eq!(retries.lock().len(), 1 + 8);
        // A page someone looks at tries once more, then says so.
        let error = interactive(client.text(always, "text/css", &cancel)).await;
        assert!(error.is_err());
        assert_eq!(retries.lock().len(), 1 + 8 + 1);

        // A long pause is not waited out in front of a person...
        let long = "https://pawchive.pw/long";
        let error = interactive(client.text(long, "text/css", &cancel)).await;
        assert!(matches!(error, Err(ApiError::Status { status: 429, .. })));
        assert_eq!(retries.lock().len(), 1 + 8 + 1);
        // ...and the next page is not even asked for.
        let asked = server.received_requests().await.unwrap().len();
        let error = interactive(client.text(always, "text/css", &cancel)).await;
        assert!(matches!(error, Err(ApiError::Status { status: 429, .. })));
        assert_eq!(server.received_requests().await.unwrap().len(), asked);
        // A download waits, and can be stopped while it does.
        let stop = cancel.clone();
        tokio::spawn(async move {
            sleep(Duration::from_millis(100)).await;
            stop.cancel();
        });
        let error = client.text(always, "text/css", &cancel).await;
        assert_eq!(error, Err(ApiError::Cancelled));
    }

    /// The start of an answer whose rest never comes.
    const HALF: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc";
    const WHOLE: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nfine";

    /// A server that gives each connection the next reply (the last one from
    /// then on) and closes it, or with `hold` keeps it open and says no more.
    async fn scripted(replies: Vec<&'static [u8]>, hold: bool) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut i = 0;
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let reply = replies[replies.len().min(i + 1) - 1];
                i += 1;
                tokio::spawn(async move {
                    let mut buffer = [0u8; 2048];
                    let _ = stream.read(&mut buffer).await;
                    let _ = stream.write_all(reply).await;
                    if hold {
                        sleep(Duration::from_secs(60)).await;
                    }
                });
            }
        });
        url
    }

    const URL: &str = "https://pawchive.pw/x";

    #[tokio::test]
    async fn an_answer_cut_short_is_asked_for_again() {
        let cancel = CancellationToken::new();
        let (client, retries) = client_of(&scripted(vec![HALF, WHOLE], false).await, quick());
        let text = client.text(URL, "text/css", &cancel).await;
        assert_eq!(text.as_deref(), Ok("fine"));
        assert_eq!(*retries.lock(), [(1, "connection dropped".to_string())]);

        let (client, retries) = client_of(&scripted(vec![HALF], false).await, quick());
        let dropped = Err(ApiError::Network {
            message: "connection dropped".into(),
            url: URL.into(),
        });
        assert_eq!(client.text(URL, "text/css", &cancel).await, dropped);
        assert_eq!(retries.lock().len(), 2);
        let waited = interactive(client.text(URL, "text/css", &cancel)).await;
        assert_eq!(waited, dropped);
        assert_eq!(retries.lock().len(), 2 + 1);
    }

    #[tokio::test]
    async fn a_server_that_hangs_up_is_retried_then_reported() {
        let cancel = CancellationToken::new();
        let (client, retries) = client_of(&scripted(vec![b""], false).await, quick());
        let error = client.text(URL, "text/css", &cancel).await.unwrap_err();
        assert!(matches!(error, ApiError::Network { .. }), "{error:?}");
        let logged = [(1, "network".to_string()), (2, "network".to_string())];
        assert_eq!(*retries.lock(), logged);
    }

    #[tokio::test]
    async fn downloads_wait_for_the_connection_to_come_back() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = free.local_addr().unwrap();
        drop(free);
        let cancel = CancellationToken::new();
        let (client, _) = client_of(&format!("http://{address}"), quick());
        // The network returns as the client is about to wait for it.
        let reasons = Retries::default();
        let log = reasons.clone();
        let client = client.with_retry_hook(Arc::new(move |_, attempt, _, reason| {
            log.lock().push((attempt, reason.to_string()));
            let listener = std::net::TcpListener::bind(address).unwrap();
            std::thread::spawn(move || {
                use std::io::{Read, Write};
                let (mut stream, _) = listener.accept().unwrap();
                let mut buffer = [0u8; 2048];
                let _ = stream.read(&mut buffer);
                stream.write_all(WHOLE).unwrap();
            });
        }));
        let text = client.text(URL, "text/css", &cancel).await;
        assert_eq!(text.as_deref(), Ok("fine"));
        assert_eq!(*reasons.lock(), [(1, "no connection".to_string())]);
    }

    #[tokio::test]
    async fn an_endless_answer_is_refused() {
        let (server, mut client, _) = mock_site().await;
        let cancel = CancellationToken::new();
        client.max_body = 8;
        answers(&server, "/x", 200, "12345678").await;
        answers(&server, "/y", 200, "123456789").await;
        let fits = client.text(URL, "text/css", &cancel).await;
        assert_eq!(fits.as_deref(), Ok("12345678"));
        let url = "https://pawchive.pw/y";
        let error = client.text(url, "text/css", &cancel).await;
        assert_eq!(error, Err(ApiError::Format { url: url.into() }));
    }

    #[tokio::test]
    async fn bytes_that_are_not_text_are_still_read() {
        let (server, client, _) = mock_site().await;
        let cancel = CancellationToken::new();
        Mock::given(path("/x"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![b'a', 0xff, b'b']))
            .mount(&server)
            .await;
        let text = client.text(URL, "text/css", &cancel).await;
        assert_eq!(text.as_deref(), Ok("a\u{fffd}b"));
    }

    /// Cancels the token in a moment.
    fn stop_soon(cancel: &CancellationToken) {
        let stop = cancel.clone();
        tokio::spawn(async move {
            sleep(Duration::from_millis(200)).await;
            stop.cancel();
        });
    }

    #[tokio::test]
    async fn stop_stops_at_every_wait() {
        // Before anything is sent.
        let (server, client, _) = mock_site().await;
        let cancel = CancellationToken::new();
        cancel.cancel();
        let error = client.text(URL, "text/css", &cancel).await;
        assert_eq!(error, Err(ApiError::Cancelled));
        assert!(error.unwrap_err().is_cancelled());
        assert!(server.received_requests().await.unwrap().is_empty());

        // While the site has not answered.
        Mock::given(path("/x"))
            .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(60)))
            .mount(&server)
            .await;
        let cancel = CancellationToken::new();
        stop_soon(&cancel);
        let error = client.text(URL, "text/css", &cancel).await;
        assert_eq!(error, Err(ApiError::Cancelled));

        // While the answer is coming.
        let (client, _) = client_of(&scripted(vec![HALF], true).await, quick());
        let cancel = CancellationToken::new();
        stop_soon(&cancel);
        let error = client.text(URL, "text/css", &cancel).await;
        assert_eq!(error, Err(ApiError::Cancelled));
    }

    #[tokio::test]
    async fn stop_cuts_a_wait_before_a_retry() {
        let slow = RateLimitPolicy {
            backoff_base: Duration::from_secs(600),
            backoff_cap: Duration::from_secs(600),
            ..quick()
        };
        let server = MockServer::start().await;
        answers(&server, "/x", 500, "").await;
        let cut = scripted(vec![HALF], false).await;
        let hangs_up = scripted(vec![b""], false).await;
        // Nothing listens on port 0: there is no connection to wait for.
        for origin in [server.uri(), cut, hangs_up, "http://127.0.0.1:0".into()] {
            let (client, _) = client_of(&origin, slow);
            let cancel = CancellationToken::new();
            stop_soon(&cancel);
            let error = client.text(URL, "text/css", &cancel).await;
            assert_eq!(error, Err(ApiError::Cancelled), "{origin}");
        }
    }

    #[tokio::test]
    async fn stop_cuts_the_wait_for_a_turn() {
        let (server, client, _) = mock_site().await;
        answers(&server, "/x", 200, "fine").await;
        client.configure(0, Duration::from_secs(600));
        let cancel = CancellationToken::new();
        assert!(client.text(URL, "text/css", &cancel).await.is_ok());
        // One waits out the interval, the other waits behind it.
        stop_soon(&cancel);
        let (first, second) = tokio::join!(
            client.text(URL, "text/css", &cancel),
            client.text(URL, "text/css", &cancel),
        );
        assert_eq!(first, Err(ApiError::Cancelled));
        assert_eq!(second, Err(ApiError::Cancelled));
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn remembers_media_servers_that_are_down() {
        let (client, _) = client_of("http://127.0.0.1:0", quick());
        let url = "https://N2.pawchive.pw/data/x";
        assert_eq!(client.media_down(url), None);
        client.mark_media_down(url, Duration::from_secs(30));
        client.mark_media_down("http://127.0.0.1:81/x", Duration::from_secs(90));
        assert_eq!(client.media_down(url).as_deref(), Some("n2.pawchive.pw"));
        assert_eq!(client.media_down("https://img.pawchive.pw/x"), None);
        assert_eq!(client.down_sites(), ["127.0.0.1:81", "n2.pawchive.pw"]);
        sleep(Duration::from_secs(31)).await;
        assert_eq!(client.down_sites(), ["127.0.0.1:81"]);
        assert_eq!(client.media_down(url), None);
        assert!(!client.down_sites().is_empty());
        client.forget_media_down();
        assert!(client.down_sites().is_empty());
    }

    #[tokio::test]
    async fn a_site_is_asked_whether_it_answers_now() {
        let (server, client, _) = mock_site().await;
        let file = "https://n2.pawchive.pw/data/x.png";
        // Nobody knows a site that never answered.
        assert!(!client.site_answers(file).await);
        client.note_site_ok("nonsense");
        // The whole site counts, not the one server, and any answer does.
        client.note_site_ok(PAGE_URL);
        assert!(client.site_answers(file).await);
        assert!(!client.site_answers("https://n2.example.com/x").await);
        let asked = server.received_requests().await.unwrap();
        assert_eq!(asked.len(), 1);
        assert_eq!(asked[0].url.path(), "/");
        // The connection is lost.
        client.note_site_ok("http://127.0.0.1:9/a/b?c");
        assert!(!client.site_answers("http://127.0.0.1:9/x").await);
    }

    #[test]
    fn names_hosts_and_moves_only_the_sites_to_the_test_origin() {
        assert_eq!(host_key("https://N1.pawchive.pw/a"), "n1.pawchive.pw");
        assert_eq!(host_key("http://h:81/a"), "h:81");
        assert_eq!(host_key("data:text/plain,x"), "data:text/plain,x");
        assert_eq!(host_key("nonsense"), "nonsense");
        let limiter = SiteLimiter::new(1, Duration::ZERO);
        let real = PawchiveClient::new(reqwest::Client::new(), limiter);
        assert_eq!(real.target(PAGE_URL), PAGE_URL);
        let tested = real.with_origin_override("http://127.0.0.1:5/");
        assert_eq!(tested.target(PAGE_URL), "http://127.0.0.1:5/patreon/user/7");
        for other in ["https://mega.nz/a", "data:x", "nonsense"] {
            assert_eq!(tested.target(other), other);
        }
    }

    #[tokio::test]
    async fn the_connection_can_be_changed_while_running() {
        let (server, client, _) = mock_site().await;
        answers(&server, "/x", 200, "fine").await;
        let cancel = CancellationToken::new();
        client.configure(0, Duration::ZERO);
        client.set_http(crate::net::http::blocked_client());
        // The blocked client goes through a proxy that does not exist.
        let error = interactive(client.text(URL, "text/css", &cancel)).await;
        assert!(matches!(error, Err(ApiError::Network { .. })), "{error:?}");
        assert!(server.received_requests().await.unwrap().is_empty());
        client.set_http(reqwest::Client::builder().no_proxy().build().unwrap());
        assert!(client.http().get(server.uri()).send().await.is_ok());
        assert!(client.text(URL, "text/css", &cancel).await.is_ok());
    }

    #[tokio::test]
    async fn describes_request_errors_in_a_few_words() {
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let silent = scripted(vec![b""], true).await;
        let slow = http.get(&silent).timeout(Duration::from_millis(50));
        assert_eq!(describe(&slow.send().await.unwrap_err()), "timed out");
        let nobody = http.get("http://127.0.0.1:0").send().await;
        assert_eq!(describe(&nobody.unwrap_err()), "could not connect");
        let cut = scripted(vec![HALF], false).await;
        let body = http.get(&cut).send().await.unwrap().bytes().await;
        assert_eq!(describe(&body.unwrap_err()), "connection dropped");
        let bad = http.get("nonsense").send().await;
        assert_eq!(describe(&bad.unwrap_err()), "builder error");
        // The address, with the key that may be in it, is never part of it.
        let ftp = http.get("ftp://127.0.0.1/a?key=secret").send().await;
        let why = describe(&ftp.unwrap_err());
        assert!(!why.contains("secret"), "{why}");
    }
}

#[cfg(test)]
mod page_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn broken_and_repeated_posts_are_dropped_but_still_count_toward_a_full_page() {
        let mut items: Vec<serde_json::Value> = (0..PAGE_SIZE)
            .map(|i| json!({ "id": i.to_string(), "user": "7", "service": "patreon" }))
            .collect();
        items[3] = json!({ "junk": true });
        items[4] = json!({ "id": "../x", "user": "7", "service": "patreon" });
        items[5] = json!({ "id": "0", "user": "7", "service": "patreon" });
        let page = read_posts(Site::Pawchive, items);
        assert_eq!(page.posts.len(), PAGE_SIZE as usize - 3);
        assert!(
            page.full(),
            "a page the site sent in full goes on to the next"
        );
        let short = read_posts(
            Site::Pawchive,
            vec![json!({ "id": "1", "user": "7", "service": "patreon" })],
        );
        assert!(!short.full());
    }

    #[test]
    fn the_same_post_number_under_two_creators_is_kept_twice() {
        let page = read_posts(
            Site::Pawchive,
            vec![
                json!({ "id": "1", "user": "7", "service": "patreon" }),
                json!({ "id": "1", "user": "8", "service": "patreon" }),
                json!({ "id": 1, "user": 7, "service": "patreon" }),
            ],
        );
        assert_eq!(page.posts.len(), 2);
    }
}
