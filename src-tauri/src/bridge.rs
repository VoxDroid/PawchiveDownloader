//! The browser extension bridge (docs/BRIDGE.md): a small HTTP server on
//! 127.0.0.1 that lets a paired browser extension hand downloads to the app,
//! keep the watchlist in step and add favorites.
//!
//! Off by default. It answers only on the loopback address, only requests
//! from browser-extension origins (so web pages cannot use it) with a Host of
//! 127.0.0.1 or localhost (against DNS rebinding), and every call except
//! `hello` and `pair` needs a token from pairing. Only token hashes are kept.

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{Path as UrlPath, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::core::Core;
use crate::jobs::engine::{now_ms, JobAction};
use crate::jobs::model::JobRequest;
use crate::store::records::{watch_key, Favorite};

pub const PORTS: [u16; 3] = [49517, 49518, 49519];
const PAIRING_KEY: &str = "bridge.pairings";
const CODE_LIFETIME_MS: i64 = 2 * 60 * 1000;
/// Wrong codes before the code on show is withdrawn. Six digits are a
/// million guesses; without a limit a local program or another extension
/// could try them all within the two minutes.
const MAX_CODE_ATTEMPTS: u32 = 5;
/// How often "last seen" is written for a browser that keeps calling.
const SEEN_EVERY_MS: i64 = 30_000;
/// What this app can do that an extension cannot tell from the version.
const FEATURES: [&str; 2] = ["unwatch", "favorites"];
/// Favorites taken in one call; the extension splits a longer list.
const MAX_FAVORITES: usize = 500;

/// Pairings are read, changed and written back by the window and by every
/// bridge call; one at a time, so a browser removed in the window cannot be
/// brought back by a call that read the list just before.
static PAIRINGS_LOCK: Mutex<()> = parking_lot::const_mutex(());

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    #[serde(default)]
    pub last_used_at: Option<i64>,
    /// SHA-256 of the token, hex.
    token_hash: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BridgeStatus {
    pub running: bool,
    pub port: Option<u16>,
    pub pairings: Vec<Pairing>,
    /// The pairing code on show, and until when (epoch ms).
    pub code: Option<String>,
    pub code_expires_at: Option<i64>,
}

#[derive(Default)]
struct Inner {
    port: Option<u16>,
    stop: Option<CancellationToken>,
    code: Option<(String, i64)>,
    /// Wrong codes tried against the code on show.
    attempts: u32,
}

#[derive(Debug, PartialEq)]
enum Tried {
    Paired,
    Wrong,
    /// Wrong, and the last try the code allowed: it is gone.
    Withdrawn,
}

impl Inner {
    /// Checks a code a browser sent. A code works once, and is withdrawn
    /// after MAX_CODE_ATTEMPTS wrong ones.
    fn try_code(&mut self, sent: &str, now: i64) -> Tried {
        let Some((code, until)) = &self.code else {
            return Tried::Wrong;
        };
        if *until > now && code == sent.trim() {
            self.code = None;
            return Tried::Paired;
        }
        self.attempts += 1;
        if self.attempts >= MAX_CODE_ATTEMPTS {
            self.code = None;
            return Tried::Withdrawn;
        }
        Tried::Wrong
    }
}

#[derive(Default)]
pub struct Bridge {
    inner: Mutex<Inner>,
}

fn hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn is_extension_origin(origin: &str) -> bool {
    [
        "chrome-extension://",
        "moz-extension://",
        "extension://",
        "safari-web-extension://",
    ]
    .iter()
    .any(|p| origin.starts_with(p))
}

fn is_loopback_host(host: &str) -> bool {
    let (name, port) = host.rsplit_once(':').unwrap_or((host, "0"));
    matches!(name, "127.0.0.1" | "localhost")
        && !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
}

impl Bridge {
    pub fn pairings(core: &Core) -> Vec<Pairing> {
        // One pairing that cannot be read must not lose the others: the next
        // pairing would save the list without them.
        core.store
            .get::<Vec<serde_json::Value>>(PAIRING_KEY)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect()
    }

    pub fn status(&self, core: &Core) -> BridgeStatus {
        let inner = self.inner.lock();
        let code = inner.code.clone().filter(|(_, until)| *until > now_ms());
        BridgeStatus {
            running: inner.port.is_some(),
            port: inner.port,
            pairings: Self::pairings(core),
            code: code.as_ref().map(|c| c.0.clone()),
            code_expires_at: code.map(|c| c.1),
        }
    }

    /// Shows a new six-digit code for two minutes.
    pub fn start_pairing(&self) -> (String, i64) {
        let code = format!("{:06}", rand::random::<u32>() % 1_000_000);
        let until = now_ms() + CODE_LIFETIME_MS;
        let mut inner = self.inner.lock();
        inner.code = Some((code.clone(), until));
        inner.attempts = 0;
        (code, until)
    }

    /// Takes the code on show away before it runs out.
    pub fn cancel_pairing(&self) {
        self.inner.lock().code = None;
    }

    pub fn revoke(core: &Core, id: &str) -> Result<(), String> {
        let _one = PAIRINGS_LOCK.lock();
        let mut list = Self::pairings(core);
        list.retain(|p| p.id != id);
        core.store.set(PAIRING_KEY, &list)
    }

    fn check_token(core: &Core, headers: &HeaderMap) -> bool {
        Self::pairing_for(core, headers).is_some()
    }

    /// The pairing a request's token belongs to; notes that it was used, so
    /// the app can show which browsers are connected.
    fn pairing_for(core: &Core, headers: &HeaderMap) -> Option<Pairing> {
        let token = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))?;
        let wanted = hash(token.trim());
        let _one = PAIRINGS_LOCK.lock();
        let mut list = Self::pairings(core);
        let p = list.iter_mut().find(|p| p.token_hash == wanted)?;
        let now = now_ms();
        // The popup asks every two seconds; a write each time is wasted.
        let stale = p.last_used_at.is_none_or(|t| now - t >= SEEN_EVERY_MS);
        if stale {
            p.last_used_at = Some(now);
        }
        let found = p.clone();
        if stale {
            let _ = core.store.set(PAIRING_KEY, &list);
        }
        Some(found)
    }

    /// Starts or stops the server to match the setting.
    pub async fn apply(self: &Arc<Self>, core: Arc<Core>, enabled: bool) {
        let running = self.inner.lock().port.is_some();
        if enabled == running {
            return;
        }
        if !enabled {
            let mut inner = self.inner.lock();
            if let Some(stop) = inner.stop.take() {
                stop.cancel();
            }
            inner.port = None;
            core.log.info("Browser extension bridge stopped");
            return;
        }
        for port in PORTS {
            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            let Ok(listener) = tokio::net::TcpListener::bind(addr).await else {
                continue;
            };
            let stop = CancellationToken::new();
            {
                let mut inner = self.inner.lock();
                inner.port = Some(port);
                inner.stop = Some(stop.clone());
            }
            let app = router(Arc::clone(self), Arc::clone(&core));
            let log = Arc::clone(&core.log);
            tokio::spawn(async move {
                let served = axum::serve(listener, app)
                    .with_graceful_shutdown(async move { stop.cancelled().await })
                    .await;
                if let Err(e) = served {
                    log.error("The browser extension bridge stopped", Some(e.to_string()));
                }
            });
            core.log.info(format!(
                "Browser extension bridge listening on 127.0.0.1:{port}"
            ));
            return;
        }
        core.log.error(
            "The browser extension bridge could not start",
            Some("ports 49517 to 49519 are in use".into()),
        );
    }
}

#[derive(Clone)]
struct Ctx {
    bridge: Arc<Bridge>,
    core: Arc<Core>,
}

fn error(status: StatusCode, code: &str) -> Response {
    (status, Json(serde_json::json!({ "error": code }))).into_response()
}

/// Every request: loopback Host, extension Origin, CORS for that origin.
async fn guard(
    headers: HeaderMap,
    method: Method,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let host_ok = headers
        .get("host")
        .and_then(|h| h.to_str().ok())
        .is_some_and(is_loopback_host);
    let origin = headers
        .get("origin")
        .and_then(|h| h.to_str().ok())
        .map(str::to_string);
    // No Origin at all means not a browser page (curl, tests); a web page
    // always sends one, so only extension origins pass.
    let origin_ok = origin.as_deref().is_none_or(is_extension_origin);
    if !host_ok || !origin_ok {
        return error(StatusCode::FORBIDDEN, "forbidden");
    }
    let mut response = if method == Method::OPTIONS {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };
    if let Some(origin) = origin.and_then(|o| HeaderValue::from_str(&o).ok()) {
        let h = response.headers_mut();
        h.insert("access-control-allow-origin", origin);
        h.insert(
            "access-control-allow-headers",
            HeaderValue::from_static("authorization, content-type"),
        );
        h.insert(
            "access-control-allow-methods",
            HeaderValue::from_static("GET, POST, OPTIONS"),
        );
    }
    response
}

/// Turns a call without a token away before anything it sent is read.
async fn paired_only(
    State(ctx): State<Ctx>,
    headers: HeaderMap,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if !Bridge::check_token(&ctx.core, &headers) {
        return error(StatusCode::UNAUTHORIZED, "not-paired");
    }
    next.run(request).await
}

fn router(bridge: Arc<Bridge>, core: Arc<Core>) -> Router {
    let ctx = Ctx { bridge, core };
    Router::new()
        .route("/v1/jobs", get(list_jobs).post(create_job))
        .route("/v1/jobs/{id}/{action}", post(job_action))
        .route("/v1/watch", post(watch))
        .route("/v1/unwatch", post(unwatch))
        .route("/v1/favorites", post(add_favorites))
        // For the routes above only.
        .route_layer(axum::middleware::from_fn_with_state(
            ctx.clone(),
            paired_only,
        ))
        .route("/v1/hello", get(hello))
        .route("/v1/pair", post(pair))
        .route("/v1/unpair", post(unpair))
        .layer(axum::middleware::from_fn(guard))
        .with_state(ctx)
}

/// Any program could answer on these ports. So the extension asks with a
/// random text first, and only gives its token to whom knows (the hash of) it.
/// A proof is for one port: a program on another one that passes the question
/// on gets nothing it could show for itself.
fn proofs_of(pairings: &[Pairing], nonce: &str, port: Option<u16>) -> Vec<String> {
    if !(32..=128).contains(&nonce.len()) || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        return vec![];
    }
    let port = port.unwrap_or_default();
    let proof = |p: &Pairing| hash(&format!("{nonce}:{port}:{}", p.token_hash));
    pairings.iter().map(proof).collect()
}

async fn hello(State(ctx): State<Ctx>, uri: Uri, headers: HeaderMap) -> Response {
    let paired = Bridge::check_token(&ctx.core, &headers);
    let nonce = uri.query().and_then(|q| q.strip_prefix("nonce="));
    let port = ctx.bridge.inner.lock().port;
    let proofs = proofs_of(
        &Bridge::pairings(&ctx.core),
        nonce.unwrap_or_default(),
        port,
    );
    Json(serde_json::json!({
        "app": "Pawchive Downloader",
        "version": env!("CARGO_PKG_VERSION"),
        "paired": paired,
        "proofs": proofs,
        "features": FEATURES,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct PairBody {
    code: String,
    #[serde(default)]
    name: String,
}

async fn pair(State(ctx): State<Ctx>, Json(body): Json<PairBody>) -> Response {
    let tried = ctx.bridge.inner.lock().try_code(&body.code, now_ms());
    if tried == Tried::Withdrawn {
        ctx.core
            .log
            .warn("Pairing code withdrawn after too many wrong tries", None);
    }
    if tried != Tried::Paired {
        return error(StatusCode::UNAUTHORIZED, "bad-code");
    }
    let token = hex::encode(rand::random::<[u8; 32]>());
    let _one = PAIRINGS_LOCK.lock();
    let mut list = Bridge::pairings(&ctx.core);
    let name: String = body.name.trim().chars().take(60).collect();
    list.push(Pairing {
        id: uuid::Uuid::new_v4().to_string(),
        name: if name.is_empty() {
            "Browser extension".into()
        } else {
            name
        },
        created_at: now_ms(),
        // Pairing is the browser talking to the app, so it counts as seen.
        last_used_at: Some(now_ms()),
        token_hash: hash(&token),
    });
    if let Err(e) = ctx.core.store.set(PAIRING_KEY, &list) {
        return error(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    ctx.core.log.info("A browser extension was paired");
    Json(serde_json::json!({ "token": token })).into_response()
}

/// The extension forgets the app: the app forgets the extension too.
async fn unpair(State(ctx): State<Ctx>, headers: HeaderMap) -> Response {
    let Some(p) = Bridge::pairing_for(&ctx.core, &headers) else {
        return error(StatusCode::UNAUTHORIZED, "not-paired");
    };
    if let Err(e) = Bridge::revoke(&ctx.core, &p.id) {
        return error(StatusCode::INTERNAL_SERVER_ERROR, &e);
    }
    ctx.core.log.info("A browser extension was unpaired");
    Json(serde_json::json!({ "unpaired": true })).into_response()
}

async fn list_jobs(State(ctx): State<Ctx>) -> Response {
    Json(ctx.core.engine.summaries()).into_response()
}

async fn create_job(State(ctx): State<Ctx>, Json(mut request): Json<JobRequest>) -> Response {
    // Files from the browser go to the folder in Settings only: a caller
    // must not be able to write into any folder (such as Startup).
    request.options_mut().download_dir = None;
    // Nor may it say what a locked link gave: that could be any address.
    request.options_mut().opened_link = None;
    if let JobRequest::Link { url, .. } = &request {
        if !crate::hosts::is_public_http_url(url) {
            return error(StatusCode::BAD_REQUEST, "unsupported");
        }
    }
    if let JobRequest::Posts { posts, .. } = &mut request {
        for selected in posts.iter_mut() {
            only_public_targets(&mut selected.post);
        }
    }
    let (job_id, duplicate) = ctx.core.engine.create_checked(request);
    Json(serde_json::json!({ "jobId": job_id, "duplicate": duplicate })).into_response()
}

/// Keeps a post from the browser to what the app may fetch for it: its file
/// links and the links in its text must point at public `http`/`https`
/// hosts, so a post's text (written by anyone) cannot make the app request
/// something on this computer or the local network.
///
/// Its outside links and passwords are read again from the post's text when
/// it has one, so the app's reading applies (Mega keys written after the
/// link, for one) whatever the extension's version found.
fn only_public_targets(post: &mut crate::pawchive::types::Post) {
    use crate::hosts::{detect, is_public_http_url};
    if !post.content_html.is_empty() {
        post.links = crate::pawchive::links::file_host_links(&post.content_html);
        post.passwords = crate::pawchive::links::passwords(&post.content_html);
    }
    // (One for the browser only is listed for the user, and never fetched.)
    let shown = |l: &str| detect(l).is_some() || crate::pawchive::links::is_on_file_host(l);
    post.links.retain(|l| is_public_http_url(l) && shown(l));
    // An embedded video is no part of the text. Its page counts as a link of
    // the post, as it does for posts the app reads itself.
    post.embed.take_if(|e| !is_public_http_url(&e.url));
    if let Some(embed) = post.embed.as_ref().filter(|e| !post.links.contains(&e.url)) {
        post.links.push(embed.url.clone());
    }
    post.files
        .retain(|f| f.url.as_deref().is_none_or(is_public_http_url));
    for file in &mut post.files {
        if file
            .thumbnail_url
            .as_deref()
            .is_some_and(|t| !is_public_http_url(t))
        {
            file.thumbnail_url = None;
        }
    }
}

async fn job_action(
    State(ctx): State<Ctx>,
    UrlPath((id, action)): UrlPath<(String, String)>,
) -> Response {
    let action = match action.as_str() {
        "pause" => JobAction::Pause,
        "resume" => JobAction::Resume,
        "cancel" => JobAction::Cancel,
        "retry" => JobAction::Retry,
        "redownload" => JobAction::Redownload,
        _ => return error(StatusCode::BAD_REQUEST, "unknown-action"),
    };
    ctx.core.engine.act(&id, action);
    StatusCode::NO_CONTENT.into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WatchBody {
    service: String,
    creator_id: String,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    name: String,
    /// When the person chose this in the extension, in ms since 1970. A newer
    /// choice made in the app counts.
    #[serde(default)]
    at: Option<i64>,
}

/// A creator is a short site name and id; anything else is not one. Also
/// checks a post's id, which is as short and plain.
fn site_and_id<'a>(service: &'a str, id: &'a str) -> Option<(&'a str, &'a str)> {
    let (service, id) = (service.trim(), id.trim());
    let fits = |s: &str| !s.is_empty() && s.chars().count() <= 100;
    (fits(service) && fits(id) && crate::pawchive::urls::valid_service_and_id(service, id))
        .then_some((service, id))
}

/// The service, creator and tag a call about the watchlist names, or why it
/// is not one.
fn followed(body: &WatchBody) -> Result<(&str, &str, Option<&str>), &'static str> {
    let (service, creator_id) =
        site_and_id(&body.service, &body.creator_id).ok_or("bad-creator")?;
    // A tag cut short would be another tag.
    let tag = body.tag.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if tag.is_some_and(|t| t.chars().count() > 200) {
        return Err("bad-tag");
    }
    Ok((service, creator_id, tag))
}

async fn watch(State(ctx): State<Ctx>, Json(body): Json<WatchBody>) -> Response {
    let (service, creator_id, tag) = match followed(&body) {
        Ok(named) => named,
        Err(why) => return error(StatusCode::BAD_REQUEST, why),
    };
    let name: String = body.name.trim().chars().take(200).collect();
    let name = if name.is_empty() {
        creator_id.to_string()
    } else {
        name
    };
    let watcher = &ctx.core.watcher;
    match watcher.add_chosen(service, creator_id, tag, &name, body.at) {
        Ok(added) => {
            ctx.core.lists_changed();
            Json(serde_json::json!({ "added": added })).into_response()
        }
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

/// Stops watching exactly what is named: the whole creator, or one tag of
/// theirs. Nothing else goes: no files, no history, no favorites. As nobody
/// was asked, its settings and posts are kept aside for when it is watched
/// again.
async fn unwatch(State(ctx): State<Ctx>, Json(body): Json<WatchBody>) -> Response {
    let (service, creator_id, tag) = match followed(&body) {
        Ok(named) => named,
        Err(why) => return error(StatusCode::BAD_REQUEST, why),
    };
    let key = watch_key(service, creator_id, tag);
    match ctx.core.watcher.set_aside(&key, body.at) {
        Ok(removed) => {
            ctx.core.lists_changed();
            Json(serde_json::json!({ "removed": removed })).into_response()
        }
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

#[derive(Deserialize)]
struct FavoritesBody {
    /// Read one by one: one that cannot be read does not lose the others.
    favorites: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FavoriteBody {
    service: String,
    creator_id: String,
    #[serde(default)]
    post_id: Option<String>,
    /// Of a creator: only the posts with this tag.
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    title: String,
}

/// The favorite an entry names; None when it is not one.
fn favorite_of(entry: serde_json::Value, now: i64) -> Option<Favorite> {
    let body: FavoriteBody = serde_json::from_value(entry).ok()?;
    let (service, creator_id) = site_and_id(&body.service, &body.creator_id)?;
    let post_id = match &body.post_id {
        Some(id) => Some(site_and_id(service, id)?.1),
        None => None,
    };
    let title: String = body.title.trim().chars().take(300).collect();
    let title = match title.is_empty() {
        true => post_id.unwrap_or(creator_id),
        false => &title,
    };
    Some(match post_id {
        Some(post_id) => Favorite::post(service, creator_id, post_id, title, None, now),
        None => {
            // A tag cut short would be another tag.
            let tag = body.tag.as_deref().map(str::trim);
            if tag.is_some_and(|t| t.chars().count() > 200) {
                return None;
            }
            Favorite::creator(service, creator_id, title, now).tagged(tag)
        }
    })
}

/// Adds what is not a favorite yet; the ones there are stay as they are.
/// `skipped` counts the entries that are none the app takes.
async fn add_favorites(State(ctx): State<Ctx>, Json(body): Json<FavoritesBody>) -> Response {
    // Taking only the first ones would leave the rest out without a word.
    if body.favorites.len() > MAX_FAVORITES {
        return error(StatusCode::PAYLOAD_TOO_LARGE, "too-many");
    }
    let now = now_ms();
    let sent = body.favorites.len();
    let found: Vec<Favorite> = body
        .favorites
        .into_iter()
        .filter_map(|entry| favorite_of(entry, now))
        .collect();
    match ctx.core.store.add_favorites(&found) {
        Ok(added) => {
            ctx.core.lists_changed();
            let skipped = sent - found.len();
            Json(serde_json::json!({ "added": added, "skipped": skipped })).into_response()
        }
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn accepts_only_extensions_on_loopback() {
        assert!(is_extension_origin("chrome-extension://abcdef"));
        assert!(is_extension_origin("moz-extension://1234"));
        assert!(!is_extension_origin("https://evil.example"));
        assert!(!is_extension_origin("null"));
        assert!(is_loopback_host("127.0.0.1:49517"));
        assert!(is_loopback_host("localhost:49517"));
        assert!(!is_loopback_host("evil.example:49517"));
        assert!(!is_loopback_host("localhost:80@evil.example"));
        assert!(!is_loopback_host("localhost:"));
        assert!(is_loopback_host("localhost"));
        assert_ne!(hash("a"), hash("b"));
    }

    #[test]
    fn a_code_works_once_and_not_after_wrong_guesses() {
        let bridge = Bridge::default();
        let (code, _) = bridge.start_pairing();
        let mut inner = bridge.inner.lock();
        assert_eq!(
            inner.try_code(&format!(" {code} "), now_ms()),
            Tried::Paired
        );
        assert_eq!(inner.try_code(&code, now_ms()), Tried::Wrong);
        drop(inner);

        let (code, until) = bridge.start_pairing();
        let mut inner = bridge.inner.lock();
        assert_eq!(inner.try_code(&code, until + 1), Tried::Wrong, "expired");
        for _ in 2..MAX_CODE_ATTEMPTS {
            assert_eq!(inner.try_code("000000x", now_ms()), Tried::Wrong);
        }
        assert_eq!(inner.try_code("000000x", now_ms()), Tried::Withdrawn);
        // Even the right code is refused now: guessing cannot go on.
        assert_eq!(inner.try_code(&code, now_ms()), Tried::Wrong);
        drop(inner);
        // A new code starts with a clean count.
        let (code, _) = bridge.start_pairing();
        assert_eq!(bridge.inner.lock().try_code(&code, now_ms()), Tried::Paired);
    }

    fn file(
        name: &str,
        url: Option<&str>,
        thumb: Option<&str>,
    ) -> crate::pawchive::types::PostFile {
        use crate::pawchive::types::{FileCategory, FileRole, PostFile};
        PostFile {
            index: 1,
            role: FileRole::File,
            name: name.into(),
            ext: "png".into(),
            hash: None,
            path: format!("/{name}"),
            url: url.map(str::to_string),
            thumbnail_url: thumb.map(str::to_string),
            preview_only: false,
            temp_url: None,
            category: FileCategory::Image,
        }
    }

    /// A post's text and files cannot point the app at this computer or the
    /// local network, whether or not the post comes with its text.
    #[test]
    fn posts_from_the_browser_only_reach_public_hosts() {
        use crate::pawchive::types::Post;
        let html = r#"<p><a href="http://127.0.0.1:8080/admin.zip">a</a>
            <a href="http://192.168.1.1/backup.zip">b</a>
            <a href="http://[::ffff:10.0.0.1]/c.zip">c</a>
            <a href="http://2130706433/d.zip">d</a>
            <a href="http://bunkr.local/e.zip">e</a>
            <a href="http://bunkr.lan/f.zip">f</a>
            https://bunkr.internal/g.zip
            <a href="https://files.catbox.moe/pack.zip">fine</a>
            <a href="https://mega.nz/file/abc#key">mega</a></p>"#;
        let mut post = Post {
            id: "1".into(),
            service: "patreon".into(),
            creator_id: "7".into(),
            title: "T".into(),
            content_html: html.into(),
            published: None,
            added: None,
            edited: None,
            tags: vec![],
            files: vec![
                file(
                    "ok.png",
                    Some("https://n1.example.com/data/ok.png"),
                    Some("https://img.example.com/t.png"),
                ),
                file(
                    "evil.png",
                    Some("http://169.254.169.254/latest/meta.png"),
                    None,
                ),
                file(
                    "thumb.png",
                    Some("https://n2.example.com/data/t.png"),
                    Some("http://localhost/t.png"),
                ),
                file("preview.png", None, None),
            ],
            url: "https://pawchive.pw/patreon/user/7/post/1".into(),
            next_id: None,
            prev_id: None,
            incomplete: false,
            // What a caller claims: replaced by what the text says.
            links: vec!["http://10.0.0.1/x.zip".into()],
            passwords: vec![],
            embed: None,
        };
        let mut bare = post.clone();
        // A video embedded in the post is kept, and is a link of it once.
        let video = |url: &str| crate::pawchive::types::Embed {
            url: url.into(),
            title: Some("Film".into()),
        };
        for (url, kept) in [
            ("https://vimeo.com/1", true),
            ("https://files.catbox.moe/pack.zip", true),
            ("http://127.0.0.1/x", false),
            ("javascript:alert(1)", false),
        ] {
            let mut filmed = post.clone();
            filmed.embed = Some(video(url));
            only_public_targets(&mut filmed);
            assert_eq!(filmed.embed.is_some(), kept, "{url}");
            let listed = filmed.links.iter().filter(|l| *l == url).count();
            assert_eq!(listed, usize::from(kept), "{url}");
        }
        only_public_targets(&mut post);
        assert_eq!(
            post.links,
            [
                "https://files.catbox.moe/pack.zip",
                "https://mega.nz/file/abc#key"
            ]
        );
        let names: Vec<&str> = post.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["ok.png", "thumb.png", "preview.png"]);
        assert!(post.files[0].thumbnail_url.is_some());
        assert_eq!(post.files[1].thumbnail_url, None);

        // Without its text, the links the caller sent are checked instead.
        bare.content_html.clear();
        bare.links = vec![
            "http://10.0.0.1/x.zip".into(),
            "http://[fd00::1]/y.zip".into(),
            "file:///etc/passwd.txt".into(),
            "https://twitter.com/someone".into(),
            "https://files.example.com/pack.zip".into(),
            "https://gofile.io/d/abc".into(),
        ];
        only_public_targets(&mut bare);
        assert_eq!(
            bare.links,
            [
                "https://files.example.com/pack.zip",
                "https://gofile.io/d/abc"
            ]
        );
    }

    /// The app's routes on a port of their own, so the ports of the real
    /// server stay free for its test. Calls come from an extension that is
    /// paired.
    struct Served {
        core: Arc<Core>,
        base: String,
        client: reqwest::Client,
        token: String,
        /// How often the window was told that a list changed.
        told: Arc<std::sync::atomic::AtomicUsize>,
        _dir: tempfile::TempDir,
    }

    impl Served {
        async fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let core = crate::testing::core_in(dir.path(), "http://127.0.0.1:9");
            let told = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = Arc::clone(&told);
            core.set_on_lists(Arc::new(move || {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}/v1/", listener.local_addr().unwrap());
            let app = router(Arc::clone(&core.bridge), Arc::clone(&core));
            tokio::spawn(async move { axum::serve(listener, app).await });
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            let mut served = Self {
                core,
                base,
                client,
                token: String::new(),
                told,
                _dir: dir,
            };
            let (code, _) = served.core.bridge.start_pairing();
            let (_, paired) = served.post("pair", &json!({ "code": code })).await;
            served.token = paired["token"].as_str().unwrap().into();
            served
        }

        async fn post(&self, path: &str, body: &Value) -> (u16, Value) {
            let response = self
                .client
                .post(format!("{}{path}", self.base))
                .header("origin", "chrome-extension://abc")
                .bearer_auth(&self.token)
                .json(body)
                .send()
                .await
                .unwrap();
            let status = response.status().as_u16();
            (status, response.json().await.unwrap_or(Value::Null))
        }

        fn told(&self) -> usize {
            self.told.swap(0, std::sync::atomic::Ordering::SeqCst)
        }

        fn break_table(&self, sql: &str) {
            let db = rusqlite::Connection::open(self.core.data_dir.join("library.db")).unwrap();
            db.execute_batch(sql).unwrap();
        }
    }

    /// Nothing is read of a call without a token, and a web page gets nowhere.
    #[tokio::test]
    async fn the_token_is_asked_for_before_anything_else() {
        let mut served = Served::new().await;
        served.token = "nope".into();
        for path in ["jobs", "watch", "unwatch", "favorites"] {
            // What would not be understood is not even looked at.
            let (status, body) = served.post(path, &json!("nonsense")).await;
            assert_eq!(
                (status, &body["error"]),
                (401, &json!("not-paired")),
                "{path}"
            );
        }
        for path in ["unwatch", "favorites"] {
            let web = served
                .client
                .post(format!("{}{path}", served.base))
                .header("origin", "https://evil.example")
                .json(&json!({}));
            assert_eq!(web.send().await.unwrap().status(), 403, "{path}");
        }
        assert_eq!(served.told(), 0);
        let hello = served.client.get(format!("{}hello", served.base));
        let hello: Value = hello.send().await.unwrap().json().await.unwrap();
        assert_eq!(hello["features"], json!(["unwatch", "favorites"]));
    }

    #[tokio::test]
    async fn unwatching_removes_only_what_it_names() {
        let served = Served::new().await;
        let watcher = &served.core.watcher;
        for (service, id, tag) in [
            ("patreon", "7", None),
            ("patreon", "7", Some("Fan Art")),
            ("patreon", "7", Some("wip")),
            ("patreon@kemono", "7", None),
            ("patreon", "8", None),
        ] {
            watcher.add(service, id, tag, "Aster").unwrap();
        }
        let favorite = Favorite::creator("patreon", "7", "Aster", 1);
        served.core.store.add_favorite(&favorite).unwrap();
        let mut history = crate::store::records::HistoryEntry::sample("h", 1);
        history.creator = Some(crate::jobs::model::CreatorInfo {
            service: "patreon".into(),
            id: "7".into(),
            name: "Aster".into(),
        });
        served.core.store.add_history(&history).unwrap();
        let file = served.core.settings().download_dir;
        let file = std::path::Path::new(&file).join("Aster.png");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"kept").unwrap();
        let keys = || -> Vec<String> { watcher.list().into_iter().map(|w| w.key).collect() };
        let unwatch = |body: Value| {
            let served = &served;
            async move { served.post("unwatch", &body).await }
        };

        for (bad, why) in [
            (json!({ "service": "", "creatorId": "7" }), "bad-creator"),
            (
                json!({ "service": "patreon", "creatorId": "../7" }),
                "bad-creator",
            ),
            (
                json!({ "service": "patreon", "creatorId": "7".repeat(101) }),
                "bad-creator",
            ),
            (
                json!({ "service": "patreon", "creatorId": "7", "tag": "t".repeat(201) }),
                "bad-tag",
            ),
        ] {
            let (status, body) = unwatch(bad).await;
            assert_eq!((status, &body["error"]), (400, &json!(why)));
        }
        assert_eq!((keys().len(), served.told()), (5, 0));

        // The tag, however it is written; the creator and the other tag stay.
        let tagged = json!({ "service": "patreon", "creatorId": "7", "tag": " fAN ART " });
        assert_eq!(unwatch(tagged.clone()).await.1, json!({ "removed": true }));
        assert_eq!(served.told(), 1);
        assert_eq!(unwatch(tagged).await.1, json!({ "removed": false }));
        assert_eq!(
            keys(),
            [
                "patreon:7",
                "patreon:7?wip",
                "patreon@kemono:7",
                "patreon:8"
            ]
        );
        // Without a tag the whole creator only, on this site only.
        let creator = json!({ "service": "patreon", "creatorId": "7" });
        assert_eq!(unwatch(creator.clone()).await.1["removed"], true);
        assert_eq!(unwatch(creator.clone()).await.1["removed"], false);
        assert_eq!(keys(), ["patreon:7?wip", "patreon@kemono:7", "patreon:8"]);

        assert_eq!(served.core.store.list_favorites(), [favorite]);
        assert_eq!(served.core.store.counts().history, 1);
        assert_eq!(std::fs::read(&file).unwrap(), b"kept");

        served.told();
        served.break_table(
            "CREATE TRIGGER no_watch BEFORE DELETE ON watch BEGIN SELECT RAISE(ABORT, 'full'); END",
        );
        let other = json!({ "service": "patreon", "creatorId": "8" });
        assert_eq!(unwatch(other).await.0, 500);
        assert_eq!((keys().len(), served.told()), (3, 0));
    }

    /// The extension's button asks nothing: pressed twice by mistake, it must
    /// not cost a creator's settings and new posts.
    #[tokio::test]
    async fn watching_again_brings_back_what_unwatching_took() {
        let served = Served::new().await;
        let watcher = &served.core.watcher;
        watcher.add("patreon", "7", None, "Aster").unwrap();
        watcher
            .update(|entries| {
                let entry = &mut entries[0];
                entry.added_at = 1;
                entry.auto_download = true;
                entry.options.download_dir = Some("Asters own folder".into());
                entry.options.mode = Some(crate::settings::DownloadMode::Cbz);
                entry.options.filter = Some(Default::default());
                entry.seen_ids = vec!["1".into()];
                entry.new_posts = vec![crate::store::records::NewPost {
                    id: "2".into(),
                    title: "Not downloaded yet".into(),
                    published: None,
                    files: 3,
                }];
                entry.last_checked_at = Some(5);
                entry.good_at = Some(5);
            })
            .unwrap();
        let before = watcher.list();
        let named = json!({ "service": "patreon", "creatorId": "7", "name": "Aster" });

        assert_eq!(served.post("unwatch", &named).await.1["removed"], true);
        assert!(watcher.list().is_empty());
        // (Nothing there to take away: what was kept is not lost.)
        assert_eq!(served.post("unwatch", &named).await.1["removed"], false);
        assert_eq!(served.post("watch", &named).await.1["added"], true);
        let mut after = watcher.list();
        // Only since when it counts as on the list is new.
        assert!(after[0].added_at > 1);
        after[0].added_at = 1;
        assert_eq!(after, before);
    }

    /// A change that waited in the extension says when it was chosen.
    #[tokio::test]
    async fn a_change_that_waited_in_the_extension_loses_to_a_newer_choice() {
        let served = Served::new().await;
        let watcher = &served.core.watcher;
        let waited = now_ms() - 60_000;
        watcher.add("patreon", "7", None, "Aster").unwrap();
        let named =
            |at: i64| json!({ "service": "patreon", "creatorId": "7", "name": "Aster", "at": at });

        let answer = served.post("unwatch", &named(waited)).await;
        assert_eq!(answer, (200, json!({ "removed": false })));
        assert_eq!(watcher.list().len(), 1);
        let answer = served.post("unwatch", &named(now_ms())).await;
        assert_eq!(answer.1["removed"], true);
        let answer = served.post("watch", &named(waited)).await;
        assert_eq!(answer, (200, json!({ "added": false })));
        assert!(watcher.list().is_empty());
        let answer = served.post("watch", &named(now_ms())).await;
        assert_eq!(answer.1["added"], true);
    }

    #[test]
    fn a_favorite_of_one_tag_stays_of_that_tag() {
        let entry = |tag: String| {
            let body =
                json!({ "service": "patreon", "creatorId": "7", "title": "Cat", "tag": tag });
            favorite_of(body, 1)
        };
        assert_eq!(entry("Art".into()).unwrap().key, "c:patreon:7?art");
        // A tag cut short would be another tag.
        assert!(entry("x".repeat(201)).is_none());
    }

    #[tokio::test]
    async fn favorites_from_the_extension_are_added_and_those_there_stay() {
        let served = Served::new().await;
        let mine = Favorite {
            note: "mine".into(),
            ..Favorite::creator("patreon", "7", "My title", 1)
        };
        served.core.store.add_favorite(&mine).unwrap();
        let add = |favorites: Vec<Value>| {
            let served = &served;
            async move {
                served
                    .post("favorites", &json!({ "favorites": favorites }))
                    .await
            }
        };
        let creator = |id: &str, title: &str| json!({ "service": "patreon", "creatorId": id, "postId": null, "title": title });
        let post = json!({ "service": "fanbox@kemono", "creatorId": "9", "postId": "77", "title": "Post" });

        let (status, body) = add(vec![
            creator("7", "Another title"),
            creator("8", " Bram "),
            post.clone(),
            // Twice in one call: once.
            post.clone(),
            creator("10", "  "),
            json!({ "service": "patreon", "creatorId": "11", "postId": "12" }),
            json!({ "service": "patreon", "creatorId": "13", "title": "x".repeat(400) }),
            // None of these is one, and they stop none of the others.
            creator("../7", "a"),
            creator(&"7".repeat(101), "a"),
            json!({ "service": "p", "creatorId": "7" }),
            json!({ "service": "patreon", "creatorId": "14", "postId": "../1" }),
            json!({ "service": "patreon", "creatorId": "14", "postId": "" }),
            json!({ "service": "patreon", "creatorId": 14 }),
            json!(null),
        ])
        .await;
        assert_eq!((status, body), (200, json!({ "added": 5, "skipped": 7 })));
        assert_eq!(served.told(), 1);

        let list = served.core.store.list_favorites();
        assert!(list.contains(&mine), "kept as it was: {list:?}");
        let mut titles: Vec<(&str, &str)> = list
            .iter()
            .map(|f| (f.key.as_str(), f.title.as_str()))
            .collect();
        titles.sort_unstable();
        let long = "x".repeat(300);
        assert_eq!(
            titles,
            [
                ("c:patreon:10", "10"),
                ("c:patreon:13", long.as_str()),
                ("c:patreon:7", "My title"),
                ("c:patreon:8", "Bram"),
                ("p:fanbox@kemono:9:77", "Post"),
                ("p:patreon:11:12", "12"),
            ]
        );
        let again = add(vec![post]).await.1;
        assert_eq!(again, json!({ "added": 0, "skipped": 0 }));

        // Too many, or too much, adds nothing.
        let many: Vec<Value> = (0..501).map(|n| creator(&format!("m{n}"), "M")).collect();
        let (status, body) = add(many.clone()).await;
        assert_eq!((status, &body["error"]), (413, &json!("too-many")));
        let heavy = creator("15", &"y".repeat(3_000_000));
        // (Refused before it is all sent: the connection may break off first.)
        let sent = served
            .client
            .post(format!("{}favorites", served.base))
            .bearer_auth(&served.token)
            .json(&json!({ "favorites": [heavy] }))
            .send()
            .await;
        assert!(sent.map_or(true, |answer| answer.status() == 413));
        assert_eq!(served.core.store.list_favorites().len(), 6);
        assert_eq!(add(many[..500].to_vec()).await.1["added"], 500);

        // What cannot be saved is reported, and none of the call is kept.
        served.told();
        served.break_table(
            "CREATE TRIGGER no_fav BEFORE INSERT ON favorites WHEN NEW.key = 'c:patreon:17' \
             BEGIN SELECT RAISE(ABORT, 'full'); END",
        );
        assert_eq!(
            add(vec![creator("16", "a"), creator("17", "b")]).await.0,
            500
        );
        assert_eq!(served.core.store.list_favorites().len(), 506);
        assert_eq!(served.told(), 0);
        // No names or ids in the log.
        let logged = format!("{:?}", served.core.log.entries());
        assert!(
            !logged.contains("Bram") && !logged.contains("patreon"),
            "{logged}"
        );
    }

    /// Switched off, and on again at once, the server is never seen to stop:
    /// the code must go with the switch all the same.
    #[tokio::test]
    async fn a_pairing_code_does_not_outlive_the_switch() {
        let served = Served::new().await;
        let switch = |on: bool| {
            let mut next = served.core.settings();
            next.bridge_enabled = on;
            served.core.apply_settings(next).unwrap();
        };
        switch(true);
        let (code, _) = served.core.bridge.start_pairing();
        // Other settings leave it.
        switch(true);
        assert!(served.core.bridge.status(&served.core).code.is_some());
        switch(false);
        assert_eq!(served.core.bridge.status(&served.core).code, None);
        switch(true);
        assert_eq!(served.core.bridge.status(&served.core).code, None);
        assert_eq!(served.post("pair", &json!({ "code": code })).await.0, 401);
        // Nor does one asked for while it was off count once it is on.
        switch(false);
        let (code, _) = served.core.bridge.start_pairing();
        switch(true);
        assert_eq!(served.post("pair", &json!({ "code": code })).await.0, 401);
        assert_eq!(Bridge::pairings(&served.core).len(), 1);
    }

    /// The server itself, over 127.0.0.1: who may call what.
    #[tokio::test]
    async fn only_a_paired_extension_can_use_the_server() {
        let dir = tempfile::tempdir().unwrap();
        // A site that is slow to answer: a job stays in its lookup.
        let site = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::any())
            .respond_with(
                wiremock::ResponseTemplate::new(404).set_delay(std::time::Duration::from_secs(20)),
            )
            .mount(&site)
            .await;
        let core = crate::testing::core_in(dir.path(), &site.uri());
        let bridge = Arc::new(Bridge::default());
        bridge.apply(Arc::clone(&core), false).await;
        assert!(!bridge.status(&core).running);
        bridge.apply(Arc::clone(&core), true).await;
        let port = bridge.status(&core).port.expect("a free port");
        // Asking again changes nothing.
        bridge.apply(Arc::clone(&core), true).await;
        assert_eq!(bridge.status(&core).port, Some(port));

        let client = reqwest::Client::builder()
            .no_proxy()
            .pool_max_idle_per_host(0)
            .build()
            .unwrap();
        let url = |path: &str| format!("http://127.0.0.1:{port}/v1/{path}");
        let extension = "moz-extension://abc";
        let send = |request: reqwest::RequestBuilder| async move {
            let response = request.send().await.unwrap();
            let status = response.status().as_u16();
            let allowed = response
                .headers()
                .get("access-control-allow-origin")
                .map(|v| v.to_str().unwrap().to_string());
            let body = response.json::<Value>().await.unwrap_or(Value::Null);
            (status, allowed, body)
        };
        let get = |path: &str| client.get(url(path)).header("origin", extension);
        let post = |path: &str| client.post(url(path)).header("origin", extension);

        // Web pages and other host names are turned away.
        let web = client
            .post(url("pair"))
            .header("origin", "https://evil.example")
            .json(&json!({ "code": "000000" }));
        let (status, allowed, _) = send(web).await;
        assert_eq!((status, allowed), (403, None));
        let rebound = get("hello").header("host", "evil.example");
        assert_eq!(send(rebound).await.0, 403);
        let preflight = client
            .request(reqwest::Method::OPTIONS, url("jobs"))
            .header("origin", extension);
        let (status, allowed, _) = send(preflight).await;
        assert_eq!((status, allowed.as_deref()), (204, Some(extension)));
        let (status, _, hello) = send(get("hello")).await;
        assert_eq!((status, &hello["paired"]), (200, &json!(false)));

        // Nothing but hello and pairing without a token.
        let creator = json!({ "service": "patreon", "creatorId": "7" });
        let job = json!({ "kind": "refs", "refs": [] });
        for request in [
            get("jobs"),
            post("jobs").json(&job),
            post("jobs/x/pause"),
            post("watch").json(&creator),
            post("unpair"),
            get("jobs").header("authorization", "Bearer nope"),
        ] {
            assert_eq!(send(request).await.0, 401);
        }
        assert!(core.engine.summaries().is_empty());
        assert!(core.watcher.list().is_empty());

        // Pairing.
        let (code, until) = bridge.start_pairing();
        let status = bridge.status(&core);
        assert_eq!(status.code.as_deref(), Some(code.as_str()));
        assert_eq!(status.code_expires_at, Some(until));
        for i in 0..MAX_CODE_ATTEMPTS {
            let wrong = post("pair").json(&json!({ "code": format!("x{i}") }));
            assert_eq!(send(wrong).await.0, 401);
        }
        let late = post("pair").json(&json!({ "code": code }));
        assert_eq!(send(late).await.0, 401, "withdrawn");
        assert_eq!(bridge.status(&core).code, None);
        assert!(core
            .log
            .entries()
            .iter()
            .any(|e| e.message.starts_with("Pairing code withdrawn")));

        let pair = |name: String| {
            let (code, _) = bridge.start_pairing();
            let request = post("pair").json(&json!({ "code": code, "name": name }));
            async move {
                let (status, _, body) = send(request).await;
                assert_eq!(status, 200);
                format!("Bearer {}", body["token"].as_str().unwrap())
            }
        };
        let token = pair("  ".into()).await;
        let second = pair("N".repeat(90)).await;
        let paired = Bridge::pairings(&core);
        assert_eq!(paired[0].name, "Browser extension");
        assert_eq!(paired[1].name.len(), 60);
        assert!(!format!("{paired:?}").contains(&token[7..]), "only hashes");

        // It shows that it knows them without being given one.
        let nonce = "ab".repeat(32);
        let port = bridge.status(&core).port.unwrap_or_default();
        let (_, _, told) = send(get(&format!("hello?nonce={nonce}"))).await;
        assert_eq!(
            (&told["paired"], told["proofs"].as_array().unwrap().len()),
            (&json!(false), 2)
        );
        assert_eq!(
            told["proofs"][0],
            hash(&format!("{nonce}:{port}:{}", hash(&token[7..])))
        );
        for odd in ["", "?nonce=ab", "?nonce=zz"] {
            assert_eq!(
                send(get(&format!("hello{odd}"))).await.2["proofs"],
                json!([])
            );
        }
        let odd = "hello?nonce=".to_string() + &"g".repeat(64);
        assert_eq!(send(get(&odd)).await.2["proofs"], json!([]));

        // When it was last seen is noted, but not on every call.
        let seen = |at: Option<i64>| {
            let mut list = Bridge::pairings(&core);
            list[0].last_used_at = at;
            core.store.set(PAIRING_KEY, &list).unwrap();
        };
        let last_seen = || Bridge::pairings(&core)[0].last_used_at;
        let hello = || get("hello").header("authorization", &token);
        seen(None);
        assert_eq!(send(hello()).await.2["paired"], true);
        assert!(last_seen().is_some());
        let just_now = now_ms() - 1000;
        seen(Some(just_now));
        send(hello()).await;
        assert_eq!(last_seen(), Some(just_now));

        // Downloads go to the folder in Settings, wherever the caller says.
        let elsewhere = dir.path().join("elsewhere");
        let job = json!({
            "kind": "refs",
            "refs": [{ "service": "patreon", "creatorId": "7", "postId": "1" }],
            "options": { "downloadDir": elsewhere },
        });
        let authed =
            |request: reqwest::RequestBuilder| request.header("authorization", token.clone());
        let (status, _, made) = send(authed(post("jobs")).json(&job)).await;
        assert_eq!((status, &made["duplicate"]), (200, &json!(false)));
        let id = made["jobId"].as_str().unwrap();
        let folder = core.engine.summaries()[0].folder.clone();
        assert!(!folder.contains("elsewhere"), "{folder}");
        let (_, _, jobs) = send(authed(get("jobs"))).await;
        assert_eq!(jobs[0]["id"], id);

        // A post sent along keeps only what points at public hosts.
        let posts = json!({
            "kind": "posts",
            "posts": [{ "post": {
                "id": "2", "service": "patreon", "creatorId": "7", "title": "T",
                "contentHtml": "<a href=\"http://127.0.0.1/a.zip\">a</a>",
                "published": null, "added": null, "edited": null, "tags": [],
                "files": [], "url": "https://pawchive.pw/patreon/user/7/post/2",
                "nextId": null, "prevId": null, "incomplete": false,
                "links": ["http://127.0.0.1/a.zip"], "passwords": [],
            } }],
        });
        assert_eq!(send(authed(post("jobs")).json(&posts)).await.0, 200);

        // Nor can a shared link by itself.
        let local = json!({ "kind": "link", "url": "http://192.168.1.1/a.zip" });
        assert_eq!(send(authed(post("jobs")).json(&local)).await.0, 400);

        let status = || {
            core.engine
                .summaries()
                .into_iter()
                .find(|j| j.id == id)
                .unwrap()
                .status
        };
        use crate::jobs::model::JobStatus;
        for (action, after) in [
            ("pause", JobStatus::Paused),
            ("resume", JobStatus::Resolving),
            ("cancel", JobStatus::Cancelled),
            // The lookup goes on.
            ("retry", JobStatus::Resolving),
            ("redownload", JobStatus::Resolving),
        ] {
            let path = format!("jobs/{id}/{action}");
            assert_eq!(send(authed(post(&path))).await.0, 204, "{action}");
            assert_eq!(status(), after, "{action}");
        }
        let path = format!("jobs/{id}/delete");
        let (code, _, body) = send(authed(post(&path))).await;
        assert_eq!((code, &body["error"]), (400, &json!("unknown-action")));

        // Watching a creator.
        let watch = |body: Value| send(authed(post("watch")).json(&body));
        for bad in [
            json!({ "service": "", "creatorId": "7" }),
            json!({ "service": "patreon", "creatorId": "7".repeat(101) }),
            json!({ "service": "patreon", "creatorId": "../7" }),
            json!({ "service": "patreon", "creatorId": "7", "tag": "t".repeat(201) }),
        ] {
            assert_eq!(watch(bad).await.0, 400);
        }
        assert_eq!(watch(creator.clone()).await.2["added"], true);
        assert_eq!(watch(creator.clone()).await.2["added"], false);
        let named = json!({ "service": "patreon", "creatorId": "8", "name": " Aster " });
        watch(named).await;
        for (tag, added) in [("Fan Art", true), (" fan art ", false), (" ", false)] {
            let tagged = json!({ "service": "patreon", "creatorId": "8", "tag": tag });
            assert_eq!(watch(tagged).await.2["added"], added, "{tag}");
        }
        let names: Vec<String> = core.watcher.list().iter().map(|w| w.title()).collect();
        assert_eq!(names, ["7", "Aster", "8 #Fan Art"]);

        // Unpairing forgets this browser only.
        let leave = post("unpair").header("authorization", &second);
        assert_eq!(send(leave).await.2["unpaired"], true);
        assert_eq!(Bridge::pairings(&core).len(), 1);
        let again = get("jobs").header("authorization", &second);
        assert_eq!(send(again).await.0, 401);

        // What cannot be saved is reported, not claimed as done.
        let db = rusqlite::Connection::open(core.data_dir.join("library.db")).unwrap();
        db.execute_batch(
            "CREATE TRIGGER no_kv_i BEFORE INSERT ON kv BEGIN SELECT RAISE(ABORT, 'full'); END;
             CREATE TRIGGER no_kv_u BEFORE UPDATE ON kv BEGIN SELECT RAISE(ABORT, 'full'); END;
             CREATE TRIGGER no_watch BEFORE INSERT ON watch BEGIN SELECT RAISE(ABORT, 'full'); END;",
        )
        .unwrap();
        let (code, _) = bridge.start_pairing();
        let request = post("pair").json(&json!({ "code": code }));
        assert_eq!(send(request).await.0, 500);
        assert_eq!(send(authed(post("unpair"))).await.0, 500);
        assert_eq!(Bridge::pairings(&core).len(), 1);
        let other = json!({ "service": "patreon", "creatorId": "9" });
        assert_eq!(watch(other).await.0, 500);

        // Off: nobody answers any more.
        bridge.apply(Arc::clone(&core), false).await;
        assert!(!bridge.status(&core).running);
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            while client.get(url("hello")).send().await.is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the server stops");

        // With every port taken it says so and stays off.
        let _taken: Vec<_> = PORTS
            .iter()
            .filter_map(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).ok())
            .collect();
        bridge.apply(Arc::clone(&core), true).await;
        assert!(!bridge.status(&core).running);
        assert!(core.log.entries().iter().any(|e| e
            .message
            .starts_with("The browser extension bridge could not start")));
    }
}
