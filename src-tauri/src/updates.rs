//! Checks for a newer version. The source code is free to build; official
//! ready-made builds are offered on Ko-fi. The app reads the published
//! releases of the source repository and points to Ko-fi (and to the source
//! for people who build it themselves). It never downloads or installs
//! anything.

use std::future::Future;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

/// Published releases only: a version is tagged before its builds are made
/// and its release is published, and the app must not announce it before
/// there is something to get.
pub const RELEASES_API: &str =
    "https://api.github.com/repos/VoxDroid/PawchiveDownloader/releases?per_page=30";
pub const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/VoxDroid/PawchiveDownloader/releases/latest";
/// While the app runs, a newer version is looked for this often.
pub const EVERY: Duration = Duration::from_secs(12 * 60 * 60);
/// How often it is asked whether a look is due: a look that got no answer is
/// tried again after this.
pub const TICK: Duration = Duration::from_secs(60 * 60);
pub const SOURCE_PAGE: &str = "https://github.com/VoxDroid/PawchiveDownloader";
pub const KOFI_PAGE: &str = "https://ko-fi.com/izeno";

/// "official" for builds from the release repository, "source" otherwise.
pub fn channel() -> &'static str {
    channel_of(option_env!("PAWCHIVE_BUILD_CHANNEL"))
}

fn channel_of(built_as: Option<&str>) -> &'static str {
    match built_as {
        Some("official") => "official",
        _ => "source",
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current: String,
    pub latest: Option<String>,
    pub available: bool,
    /// Where to get the new version (Ko-fi).
    pub url: String,
    /// The source code, for people who build the app themselves.
    pub source_url: String,
    /// Set when the check itself failed (offline, no version yet...).
    pub error: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

fn parse_version(tag: &str) -> Option<semver::Version> {
    semver::Version::parse(tag.trim().trim_start_matches(['v', 'V'])).ok()
}

fn base(current: &str) -> UpdateInfo {
    UpdateInfo {
        current: current.to_string(),
        latest: None,
        available: false,
        url: KOFI_PAGE.to_string(),
        source_url: SOURCE_PAGE.to_string(),
        error: None,
    }
}

/// Picks the newest stable version from a tag listing and compares it.
pub fn evaluate(current: &str, body: &str) -> UpdateInfo {
    let mut info = base(current);
    match serde_json::from_str::<Vec<Release>>(body) {
        Ok(releases) => {
            let latest = releases
                .iter()
                .filter(|r| !r.draft && !r.prerelease)
                .filter_map(|r| parse_version(&r.tag_name))
                .filter(|v| v.pre.is_empty())
                .max();
            match latest {
                Some(latest) => {
                    info.available = parse_version(current).is_some_and(|c| latest > c);
                    info.latest = Some(latest.to_string());
                }
                None => info.error = Some("no-release".into()),
            }
        }
        Err(_) => info.error = Some("unexpected".into()),
    }
    info
}

/// When a look for a newer version last got an answer.
#[derive(Default)]
pub struct Looked(Mutex<Option<Instant>>);

impl Looked {
    /// Takes note of a look, unless it got no answer.
    pub fn note(&self, info: &UpdateInfo) {
        // (No release yet is an answer, too.)
        if matches!(info.error.as_deref(), None | Some("no-release")) {
            *self.0.lock() = Some(Instant::now());
        }
    }

    fn due(&self, every: Duration) -> bool {
        self.0.lock().is_none_or(|at| at.elapsed() >= every)
    }
}

/// Looks whenever one is due, from the first `tick` on: the window looks by
/// itself when it opens. Ends with `stop`.
pub async fn keep_looking<F: Future<Output = UpdateInfo>>(
    looked: &Looked,
    (tick, every): (Duration, Duration),
    stop: &CancellationToken,
    wanted: impl Fn() -> bool,
    look: impl Fn() -> F,
    found: impl Fn(UpdateInfo),
) {
    loop {
        tokio::select! {
            _ = tokio::time::sleep(tick) => {}
            _ = stop.cancelled() => return,
        }
        if wanted() && looked.due(every) {
            let info = look().await;
            looked.note(&info);
            found(info);
        }
    }
}

pub async fn check(http: &reqwest::Client) -> UpdateInfo {
    check_at(http, RELEASES_API, LATEST_RELEASE_API).await
}

/// `check` with the addresses given (tests use a local server).
async fn check_at(http: &reqwest::Client, releases: &str, latest: &str) -> UpdateInfo {
    let current = env!("CARGO_PKG_VERSION");
    let response = http
        .get(releases)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await;
    let failed = |error: String| UpdateInfo {
        error: Some(error),
        ..base(current)
    };
    let list_result = match response {
        Ok(r) if r.status().is_success() => match r.text().await {
            Ok(body) => evaluate(current, &body),
            Err(e) => failed(e.to_string()),
        },
        // A private or missing repository answers 404.
        Ok(r) if r.status().as_u16() == 404 => failed("no-release".into()),
        Ok(r) => failed(format!("HTTP {}", r.status().as_u16())),
        Err(e) => failed(crate::pawchive::client::describe(&e)),
    };
    if list_result.error.as_deref() == Some("no-release") {
        if let Ok(r) = http
            .get(latest)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .await
        {
            if r.status().is_success() {
                if let Ok(body) = r.text().await {
                    if let Ok(rel) = serde_json::from_str::<Release>(&body) {
                        if !rel.draft && !rel.prerelease {
                            let single = format!("[{body}]");
                            return evaluate(current, &single);
                        }
                    }
                }
            }
        }
    }
    list_result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn picks_the_newest_published_release() {
        let tags = r#"[{"tag_name":"v1.2.0"},{"tag_name":"v1.10.0"},
            {"tag_name":"v2.0.0-beta.1"},{"tag_name":"notes"},
            {"tag_name":"v3.0.0","draft":true},{"tag_name":"v4.0.0","prerelease":true}]"#;
        let newer = evaluate("1.2.0", tags);
        assert!(newer.available);
        assert_eq!(newer.latest.as_deref(), Some("1.10.0"));
        assert_eq!(newer.url, KOFI_PAGE);
        assert_eq!(newer.source_url, SOURCE_PAGE);
        assert!(!evaluate("1.10.0", tags).available);
        assert_eq!(evaluate("1.0.0", "[]").error.as_deref(), Some("no-release"));
        assert_eq!(
            evaluate("1.0.0", "nope").error.as_deref(),
            Some("unexpected")
        );
        assert_eq!(channel(), "source");
    }

    use wiremock::matchers::{header, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn looks_again_while_the_app_runs() {
        use std::cell::Cell;
        let looked = Looked::default();
        let stop = CancellationToken::new();
        let (asked, looks, wanted) = (Cell::new(0), Cell::new(0), Cell::new(false));
        let answers = RefCell::new(Vec::new());
        let pace = (Duration::from_millis(1), Duration::from_millis(30));
        keep_looking(
            &looked,
            pace,
            &stop,
            || {
                asked.set(asked.get() + 1);
                // Switched off at first: nothing is looked up.
                wanted.set(asked.get() > 2);
                wanted.get()
            },
            || {
                looks.set(looks.get() + 1);
                // The first look gets no answer.
                let error = (looks.get() == 1).then(|| "could not connect".to_string());
                let info = UpdateInfo {
                    error,
                    ..base("1.0.0")
                };
                async move { info }
            },
            |info| {
                answers.borrow_mut().push(info.error.is_some());
                if looks.get() == 3 {
                    stop.cancel();
                }
            },
        )
        .await;
        // A failed look is tried again at the next tick, a good one only
        // when the time has passed.
        assert_eq!(*answers.borrow(), [true, false, false]);
        assert!(asked.get() > 5, "asked often: {}", asked.get());
    }

    #[test]
    fn only_release_builds_call_themselves_official() {
        assert_eq!(channel_of(Some("official")), "official");
        assert_eq!(channel_of(Some("fork")), "source");
        assert_eq!(channel_of(None), "source");
    }

    async fn answers(server: &MockServer, at: &str, status: u16, body: &str) {
        Mock::given(path(at))
            .and(header("accept", "application/vnd.github+json"))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(server)
            .await;
    }

    /// What the check says when the repository answers like this.
    async fn said(list: (u16, &str), latest: (u16, &str)) -> UpdateInfo {
        let server = MockServer::start().await;
        answers(&server, "/releases", list.0, list.1).await;
        answers(&server, "/latest", latest.0, latest.1).await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        check_at(
            &http,
            &format!("{}/releases", server.uri()),
            &format!("{}/latest", server.uri()),
        )
        .await
    }

    #[tokio::test]
    async fn finds_a_newer_release() {
        let newer = r#"[{"tag_name":"v999.0.0"}]"#;
        let info = said((200, newer), (404, "")).await;
        assert!(info.available);
        assert_eq!(info.latest.as_deref(), Some("999.0.0"));
        assert_eq!(info.current, env!("CARGO_PKG_VERSION"));
        assert_eq!(info.error, None);
    }

    #[tokio::test]
    async fn asks_for_the_latest_release_when_the_list_has_none() {
        let one = r#"{"tag_name":"v999.0.0"}"#;
        for list in [(200, "[]"), (404, "")] {
            let info = said(list, (200, one)).await;
            assert!(info.available, "{list:?}");
            assert_eq!(info.latest.as_deref(), Some("999.0.0"));
        }
        for latest in [
            (404, ""),
            (200, "soon"),
            (200, r#"{"tag_name":"v999.0.0","draft":true}"#),
            (200, r#"{"tag_name":"v999.0.0","prerelease":true}"#),
        ] {
            let info = said((404, ""), latest).await;
            assert!(!info.available, "{latest:?}");
            assert_eq!(info.error.as_deref(), Some("no-release"));
        }
    }

    #[tokio::test]
    async fn a_failed_check_says_why() {
        let info = said((500, ""), (200, "")).await;
        assert_eq!(info.error.as_deref(), Some("HTTP 500"));
        assert_eq!(info.url, KOFI_PAGE);
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let nobody = "http://127.0.0.1:0";
        let info = check_at(&http, nobody, nobody).await;
        assert_eq!(info.error.as_deref(), Some("could not connect"));
        assert!(!info.available);
        // With no way out at all, the real check says so too.
        let info = check(&crate::net::http::blocked_client()).await;
        assert!(info.error.is_some() && info.latest.is_none());
    }

    /// Answers every request with the start of an answer and hangs up: a
    /// whole 404 for paths that have "gone" in them.
    async fn cuts_answers_short() -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buffer = [0u8; 2048];
                    let read = stream.read(&mut buffer).await.unwrap_or(0);
                    let gone = buffer[..read].windows(4).any(|w| w == b"gone");
                    let reply: &[u8] = if gone {
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    } else {
                        b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n[{"
                    };
                    let _ = stream.write_all(reply).await;
                });
            }
        });
        url
    }

    #[tokio::test]
    async fn a_connection_lost_in_the_answer_is_not_a_release() {
        let server = cuts_answers_short().await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let info = check_at(&http, &server, &server).await;
        assert!(info.error.is_some() && !info.available, "{info:?}");
        // The list is missing and the latest release does not arrive.
        let info = check_at(&http, &format!("{server}/gone"), &server).await;
        assert_eq!(info.error.as_deref(), Some("no-release"));
        // Or cannot be asked for at all.
        let info = check_at(&http, &format!("{server}/gone"), "http://127.0.0.1:0").await;
        assert_eq!(info.error.as_deref(), Some("no-release"));
    }
}
