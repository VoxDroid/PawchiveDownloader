//! The browser extension bridge (docs/BRIDGE.md): a small HTTP server on
//! 127.0.0.1 that lets a paired browser extension hand downloads to the app.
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

pub const PORTS: [u16; 3] = [49517, 49518, 49519];
const PAIRING_KEY: &str = "bridge.pairings";
const CODE_LIFETIME_MS: i64 = 2 * 60 * 1000;
/// Wrong codes before the code on show is withdrawn. Six digits are a
/// million guesses; without a limit a local program or another extension
/// could try them all within the two minutes.
const MAX_CODE_ATTEMPTS: u32 = 5;
/// How often "last seen" is written for a browser that keeps calling.
const SEEN_EVERY_MS: i64 = 30_000;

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

fn router(bridge: Arc<Bridge>, core: Arc<Core>) -> Router {
    Router::new()
        .route("/v1/hello", get(hello))
        .route("/v1/pair", post(pair))
        .route("/v1/unpair", post(unpair))
        .route("/v1/jobs", get(list_jobs).post(create_job))
        .route("/v1/jobs/{id}/{action}", post(job_action))
        .route("/v1/watch", post(watch))
        .layer(axum::middleware::from_fn(guard))
        .with_state(Ctx { bridge, core })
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

async fn list_jobs(State(ctx): State<Ctx>, headers: HeaderMap) -> Response {
    if !Bridge::check_token(&ctx.core, &headers) {
        return error(StatusCode::UNAUTHORIZED, "not-paired");
    }
    Json(ctx.core.engine.summaries()).into_response()
}

async fn create_job(
    State(ctx): State<Ctx>,
    headers: HeaderMap,
    Json(mut request): Json<JobRequest>,
) -> Response {
    if !Bridge::check_token(&ctx.core, &headers) {
        return error(StatusCode::UNAUTHORIZED, "not-paired");
    }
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
    headers: HeaderMap,
    UrlPath((id, action)): UrlPath<(String, String)>,
) -> Response {
    if !Bridge::check_token(&ctx.core, &headers) {
        return error(StatusCode::UNAUTHORIZED, "not-paired");
    }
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
}

async fn watch(
    State(ctx): State<Ctx>,
    headers: HeaderMap,
    Json(body): Json<WatchBody>,
) -> Response {
    if !Bridge::check_token(&ctx.core, &headers) {
        return error(StatusCode::UNAUTHORIZED, "not-paired");
    }
    // A creator is a short site name and id; anything else is not one, and
    // would only sit in the watchlist unable to be checked.
    let service = body.service.trim();
    let creator_id = body.creator_id.trim();
    let fits = |s: &str| !s.is_empty() && s.chars().count() <= 100;
    if !fits(service)
        || !fits(creator_id)
        || !crate::pawchive::urls::valid_service_and_id(service, creator_id)
    {
        return error(StatusCode::BAD_REQUEST, "bad-creator");
    }
    // A tag cut short would be another tag.
    let tag = body.tag.as_deref().map(str::trim).filter(|t| !t.is_empty());
    if tag.is_some_and(|t| t.chars().count() > 200) {
        return error(StatusCode::BAD_REQUEST, "bad-tag");
    }
    let name: String = body.name.trim().chars().take(200).collect();
    let name = if name.is_empty() {
        creator_id.to_string()
    } else {
        name
    };
    match ctx.core.watcher.add(service, creator_id, tag, &name) {
        Ok(added) => Json(serde_json::json!({ "added": added })).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// The server itself, over 127.0.0.1: who may call what.
    #[tokio::test]
    async fn only_a_paired_extension_can_use_the_server() {
        use serde_json::{json, Value};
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
