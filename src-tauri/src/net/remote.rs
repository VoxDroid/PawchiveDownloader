//! Pictures and videos of the sites, for the window. The web view never
//! connects anywhere itself (its content security policy allows no site): it
//! asks the app through the `pdl-site` protocol, and the app fetches with the
//! same client as everything else, so previews use the proxy or Tor too.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::StreamExt;
use parking_lot::Mutex;
use tokio::sync::Semaphore;

use crate::gallery::Served;
use crate::pawchive::client::PawchiveClient;
use crate::pawchive::urls::{page, qualify, Site};

/// Previews fetched at the same time, about what a browser does.
const AT_ONCE: usize = 8;
/// A video goes to the player in pieces of this size.
const PIECE: u64 = 4 * 1024 * 1024;
/// The largest answer that is held in memory.
const LARGEST: u64 = 64 * 1024 * 1024;
/// Small pictures stay in memory, so scrolling back does not fetch again.
const KEEP_EACH: usize = 1024 * 1024;
const KEEP_ALL: usize = 48 * 1024 * 1024;

type Kept = VecDeque<(String, String, Arc<Vec<u8>>)>;

pub struct SiteMedia {
    slots: Semaphore,
    /// Address, type and content, the ones used last at the end.
    kept: Mutex<Kept>,
}

impl Default for SiteMedia {
    fn default() -> Self {
        SiteMedia {
            slots: Semaphore::new(AT_ONCE),
            kept: Mutex::new(VecDeque::new()),
        }
    }
}

fn failed(status: u16) -> Served {
    Served {
        status,
        headers: vec![],
        body: vec![],
    }
}

fn picture(kind: String, body: Vec<u8>) -> Served {
    Served {
        status: 200,
        headers: vec![
            ("Content-Type", kind),
            ("Cache-Control", "max-age=86400".into()),
        ],
        body,
    }
}

/// The address in a request of the window: `?u=<address>`, and only one of
/// the sites, over https.
fn wanted(query: Option<&str>) -> Option<String> {
    of_a_site(query).map(|(_, url)| url.into())
}

/// `wanted`, with the site it is of.
fn of_a_site(query: Option<&str>) -> Option<(Site, url::Url)> {
    let (_, address) = url::form_urlencoded::parse(query?.as_bytes()).find(|(k, _)| k == "u")?;
    let url = url::Url::parse(&address).ok()?;
    let site = url.host_str().and_then(Site::from_host)?;
    (url.scheme() == "https").then_some((site, url))
}

// The pictures of the creators whose files are here are saved, so that the
// Library shows them without asking any site.

/// Whether the window asks only for what is saved (`&kept=1`).
pub fn only_saved(query: Option<&str>) -> bool {
    let mut pairs = url::form_urlencoded::parse(query.unwrap_or_default().as_bytes());
    pairs.any(|(k, v)| k == "kept" && v == "1")
}

/// The creator whose picture is asked for: `/icons/<service>/<id>` of a site.
/// The service names its site, as everywhere in the library.
pub fn creator_of_icon(query: Option<&str>) -> Option<(String, String)> {
    let (site, url) = of_a_site(query)?;
    let parts: Vec<&str> = url.path().split('/').collect();
    let ["", "icons", service, id] = parts[..] else {
        return None;
    };
    let plain = |text: &str| {
        percent_encoding::percent_decode_str(text)
            .decode_utf8_lossy()
            .into_owned()
    };
    Some((qualify(site, &plain(service)), plain(id)))
}

/// What the window asks a creator's picture with.
pub fn icon_query(service: &str, id: &str) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair("u", &page::icon(service, id))
        .finish()
}

fn saved_path(dir: &Path, service: &str, id: &str) -> PathBuf {
    use sha2::{Digest, Sha256};
    dir.join(hex::encode(Sha256::digest(format!("{service}:{id}"))))
}

/// Whether a creator's picture is saved.
pub fn has_saved(dir: &Path, service: &str, id: &str) -> bool {
    saved_path(dir, service, id).is_file()
}

/// The saved picture of a creator; 404 when there is none.
pub fn saved(dir: &Path, query: Option<&str>) -> Served {
    let read = creator_of_icon(query)
        .and_then(|(service, id)| std::fs::read(saved_path(dir, &service, &id)).ok());
    let Some(body) = read else {
        return failed(404);
    };
    match image::guess_format(&body) {
        Ok(format) => picture(format.to_mime_type().into(), body),
        Err(_) => failed(404),
    }
}

/// Saves the picture of a creator that was just fetched.
pub fn save(dir: &Path, service: &str, id: &str, served: &Served) {
    if served.status != 200 {
        return;
    }
    // (Not saved: the next download or look at the creator tries again.)
    let _ = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(saved_path(dir, service, id), &served.body));
}

/// The part of a video to ask for: from where the player wants it, at most
/// one piece.
fn piece(range: Option<&str>) -> String {
    let span = range.and_then(|r| r.trim().strip_prefix("bytes="));
    let (start, end) = span.and_then(|s| s.split_once('-')).unwrap_or(("0", ""));
    let start: u64 = start.trim().parse().unwrap_or(0);
    let last = start.saturating_add(PIECE - 1);
    let end = end.trim().parse().map_or(last, |e: u64| e.min(last));
    format!("bytes={start}-{end}")
}

impl SiteMedia {
    fn recall(&self, address: &str) -> Option<Served> {
        let mut kept = self.kept.lock();
        let at = kept.iter().position(|(a, _, _)| a == address)?;
        kept.remove(at).map(|entry| {
            let served = picture(entry.1.clone(), entry.2.to_vec());
            kept.push_back(entry);
            served
        })
    }

    fn keep(&self, address: &str, kind: &str, body: &[u8]) {
        if body.len() > KEEP_EACH {
            return;
        }
        let mut kept = self.kept.lock();
        kept.retain(|(a, _, _)| a != address);
        kept.push_back((address.into(), kind.into(), Arc::new(body.to_vec())));
        let mut size: usize = kept.iter().map(|(_, _, b)| b.len()).sum();
        while size > KEEP_ALL {
            size -= kept.pop_front().map_or(size, |(_, _, b)| b.len());
        }
    }

    pub async fn serve(
        &self,
        client: &PawchiveClient,
        query: Option<&str>,
        range: Option<&str>,
    ) -> Served {
        let Some(address) = wanted(query) else {
            return failed(403);
        };
        if let Some(served) = self.recall(&address) {
            return served;
        }
        let Ok(_slot) = self.slots.acquire().await else {
            return failed(503);
        };
        self.fetch(client, &address, range)
            .await
            .unwrap_or_else(|_| failed(502))
    }

    async fn fetch(
        &self,
        client: &PawchiveClient,
        address: &str,
        range: Option<&str>,
    ) -> reqwest::Result<Served> {
        let ask = |range: Option<String>| {
            let request = client.http().get(client.target(address));
            match range {
                Some(r) => request.header("Range", r),
                None => request,
            }
            .send()
        };
        let mut answer = ask(range.map(|_| piece(range))).await?;
        if !answer.status().is_success() {
            return Ok(failed(answer.status().as_u16()));
        }
        let header = |a: &reqwest::Response, name: &str| {
            a.headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        let kind = header(&answer, "content-type")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let moving = kind.starts_with("video/") || kind.starts_with("audio/");
        // Only what the window can show: never a page or a script.
        if !moving && (!kind.starts_with("image/") || kind.contains("svg")) {
            return Ok(failed(415));
        }
        if moving && range.is_none() {
            answer = ask(Some(piece(None))).await?;
        }
        if answer.content_length().is_some_and(|n| n > LARGEST) {
            return Ok(failed(413));
        }
        let part = (answer.status().as_u16() == 206)
            .then(|| header(&answer, "content-range"))
            .flatten();
        let mut body = Vec::new();
        let mut stream = answer.bytes_stream();
        while let Some(bytes) = stream.next().await {
            body.extend_from_slice(&bytes?);
            if body.len() as u64 > LARGEST {
                return Ok(failed(413));
            }
        }
        if let Some(part) = part {
            return Ok(Served {
                status: 206,
                headers: vec![
                    ("Content-Type", kind),
                    ("Accept-Ranges", "bytes".into()),
                    ("Content-Range", part),
                ],
                body,
            });
        }
        if !moving {
            self.keep(address, &kind, &body);
        }
        Ok(picture(kind, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::limiter::SiteLimiter;
    use std::time::Duration;
    use wiremock::matchers::{header, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn creators_pictures_are_saved_and_given_without_asking_a_site() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().join("avatars");
        for (service, id) in [("patreon", "7"), ("fanbox@kemono", "a b")] {
            let q = icon_query(service, id);
            assert_eq!(
                creator_of_icon(Some(&q)),
                Some((service.to_string(), id.to_string()))
            );
            assert!(!only_saved(Some(&q)));
            let asked = format!("{q}&kept=1");
            assert!(only_saved(Some(&asked)));
            assert_eq!(saved(&dir, Some(&asked)).status, 404);
            // What did not come is not saved.
            save(&dir, service, id, &failed(502));
            assert!(!has_saved(&dir, service, id));
            let png = b"\x89PNG\r\n\x1a\n....".to_vec();
            save(&dir, service, id, &picture("image/png".into(), png.clone()));
            assert!(has_saved(&dir, service, id));
            let served = saved(&dir, Some(&asked));
            assert_eq!((served.status, served.body), (200, png));
            assert_eq!(served.headers[0], ("Content-Type", "image/png".into()));
        }
        // Not a picture: not given.
        save(
            &dir,
            "patreon",
            "8",
            &picture("image/png".into(), b"<html>".to_vec()),
        );
        assert_eq!(saved(&dir, Some(&icon_query("patreon", "8"))).status, 404);
        // Only a creator's picture names a creator.
        for other in [
            "https://pawchive.pw/icons/patreon",
            "https://pawchive.pw/banners/patreon/7",
            "https://pawchive.pw/icons/patreon/7/more",
            "https://example.com/icons/patreon/7",
        ] {
            assert_eq!(creator_of_icon(Some(&query(other))), None, "{other}");
        }
        assert_eq!(creator_of_icon(None), None);
        assert!(!only_saved(None));
    }

    fn query(address: &str) -> String {
        url::form_urlencoded::Serializer::new(String::new())
            .append_pair("u", address)
            .finish()
    }

    async fn site() -> (MockServer, PawchiveClient, SiteMedia) {
        let server = MockServer::start().await;
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let client = PawchiveClient::new(http, SiteLimiter::new(5, Duration::ZERO))
            .with_origin_override(server.uri());
        (server, client, SiteMedia::default())
    }

    #[test]
    fn only_the_sites_and_only_https() {
        let ok = "https://n1.pawchive.pw/thumbnail/data/a b.jpg?x=1&y=2";
        assert_eq!(
            wanted(Some(&query(ok))).as_deref(),
            Some("https://n1.pawchive.pw/thumbnail/data/a%20b.jpg?x=1&y=2")
        );
        for bad in [
            "http://pawchive.pw/a.jpg",
            "https://example.com/a.jpg",
            "https://pawchive.pw.example.com/a.jpg",
            "https://127.0.0.1/a.jpg",
            "file:///c:/a.jpg",
            "nonsense",
        ] {
            assert_eq!(wanted(Some(&query(bad))), None, "{bad}");
        }
        assert_eq!(wanted(Some("v=1")), None);
        assert_eq!(wanted(None), None);
    }

    #[test]
    fn a_video_is_asked_for_in_pieces() {
        assert_eq!(piece(None), "bytes=0-4194303");
        assert_eq!(piece(Some("bytes=0-")), "bytes=0-4194303");
        assert_eq!(piece(Some("bytes=100-")), "bytes=100-4194403");
        assert_eq!(piece(Some("bytes=100-199")), "bytes=100-199");
        assert_eq!(piece(Some("bytes=5-99999999")), "bytes=5-4194308");
        assert_eq!(piece(Some("lines=1")), "bytes=0-4194303");
    }

    #[tokio::test]
    async fn pictures_are_fetched_once() {
        let (server, client, media) = site().await;
        Mock::given(path("/a.jpg"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("pic", "image/jpeg"))
            .expect(1)
            .mount(&server)
            .await;
        let q = query("https://pawchive.pw/a.jpg");
        for _ in 0..2 {
            let served = media.serve(&client, Some(&q), None).await;
            assert_eq!((served.status, &served.body[..]), (200, &b"pic"[..]));
            assert_eq!(served.headers[0], ("Content-Type", "image/jpeg".into()));
        }
    }

    #[tokio::test]
    async fn pages_errors_and_strangers_are_turned_away() {
        let (server, client, media) = site().await;
        for (at, kind) in [
            ("/page", "text/html"),
            ("/x.svg", "image/svg+xml"),
            ("/y.svg", "image/SVG+xml"),
        ] {
            Mock::given(path(at))
                .respond_with(ResponseTemplate::new(200).set_body_raw("<script>", kind))
                .mount(&server)
                .await;
        }
        for (address, status) in [
            ("https://pawchive.pw/page", 415),
            ("https://pawchive.pw/x.svg", 415),
            ("https://pawchive.pw/y.svg", 415),
            ("https://pawchive.pw/gone", 404),
            ("https://example.com/a.jpg", 403),
        ] {
            let served = media.serve(&client, Some(&query(address)), None).await;
            assert_eq!(served.status, status, "{address}");
            assert!(served.body.is_empty());
        }
        // Nothing listens on a port that was just given back.
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        let client = client.with_origin_override(origin);
        let q = query("https://pawchive.pw/later.jpg");
        assert_eq!(media.serve(&client, Some(&q), None).await.status, 502);
    }

    #[tokio::test]
    async fn a_player_gets_the_part_it_asks_for() {
        let (server, client, media) = site().await;
        for range in ["bytes=0-4194303", "bytes=7-9"] {
            Mock::given(path("/v.mp4"))
                .and(header("range", range))
                .respond_with(
                    ResponseTemplate::new(206)
                        .insert_header("Content-Range", "bytes 7-9/100")
                        .set_body_raw("abc", "video/mp4"),
                )
                .with_priority(1)
                .mount(&server)
                .await;
        }
        Mock::given(path("/v.mp4"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("whole", "video/mp4"))
            .mount(&server)
            .await;
        let q = query("https://pawchive.pw/v.mp4");
        for range in [None, Some("bytes=7-9")] {
            let served = media.serve(&client, Some(&q), range).await;
            assert_eq!((served.status, &served.body[..]), (206, &b"abc"[..]));
            assert!(served
                .headers
                .contains(&("Content-Range", "bytes 7-9/100".into())));
        }
    }

    #[test]
    fn the_oldest_pictures_make_room() {
        let media = SiteMedia::default();
        let body = vec![0u8; KEEP_EACH];
        for i in 0..50 {
            media.keep(&i.to_string(), "image/png", &body);
        }
        media.keep("large", "image/png", &vec![0u8; KEEP_EACH + 1]);
        assert!(media.recall("0").is_none());
        assert!(media.recall("large").is_none());
        assert!(media.recall("49").is_some());
        assert_eq!(media.kept.lock().len(), KEEP_ALL / KEEP_EACH);
    }

    /// A server that gives each connection the next reply (the last one from
    /// then on), then `more` bytes of nothing, and hangs up.
    async fn raw(replies: Vec<String>, more: usize) -> (PawchiveClient, SiteMedia) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut i = 0;
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let reply = replies[replies.len().min(i + 1) - 1].clone();
                i += 1;
                tokio::spawn(async move {
                    let mut buffer = [0u8; 2048];
                    let _ = stream.read(&mut buffer).await;
                    let _ = stream.write_all(reply.as_bytes()).await;
                    let _ = stream.write_all(&vec![0; more]).await;
                    let _ = stream.shutdown().await;
                });
            }
        });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let client = PawchiveClient::new(http, SiteLimiter::new(5, Duration::ZERO))
            .with_origin_override(origin);
        (client, SiteMedia::default())
    }

    fn head(kind: &str, extra: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nConnection: close\r\n{extra}\r\n")
    }

    async fn status_of(replies: Vec<String>, more: usize, range: Option<&str>) -> u16 {
        let (client, media) = raw(replies, more).await;
        let q = query("https://pawchive.pw/a");
        media.serve(&client, Some(&q), range).await.status
    }

    #[tokio::test]
    async fn too_much_to_hold_is_not_fetched() {
        let said = head("image/png", "Content-Length: 100000000\r\n");
        assert_eq!(status_of(vec![said], 0, None).await, 413);
        // No length given: counted as it comes.
        let endless = head("image/png", "");
        let large = LARGEST as usize + 1;
        assert_eq!(status_of(vec![endless], large, None).await, 413);
    }

    #[tokio::test]
    async fn an_answer_that_breaks_off_is_not_shown() {
        let short = head("image/png", "Content-Length: 100\r\n") + "abc";
        assert_eq!(status_of(vec![short], 0, None).await, 502);
        // A video asked for again, in pieces, to a server that is gone by then.
        let video = head("video/mp4", "Content-Length: 100\r\n");
        assert_eq!(status_of(vec![video, String::new()], 0, None).await, 502);
        // No type at all is not a picture.
        let unnamed = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_string();
        assert_eq!(status_of(vec![unnamed], 0, None).await, 415);
    }

    #[tokio::test]
    async fn a_whole_video_is_passed_on_and_not_kept() {
        let (server, client, media) = site().await;
        Mock::given(path("/v.mp4"))
            .respond_with(ResponseTemplate::new(200).set_body_raw("whole", "video/mp4"))
            .expect(2)
            .mount(&server)
            .await;
        let q = query("https://pawchive.pw/v.mp4");
        for _ in 0..2 {
            let served = media.serve(&client, Some(&q), Some("bytes=0-")).await;
            assert_eq!((served.status, &served.body[..]), (200, &b"whole"[..]));
        }
    }

    #[tokio::test]
    async fn nothing_is_fetched_once_the_app_is_closing() {
        let (server, client, media) = site().await;
        media.slots.close();
        let q = query("https://pawchive.pw/a.jpg");
        assert_eq!(media.serve(&client, Some(&q), None).await.status, 503);
        assert!(server.received_requests().await.unwrap().is_empty());
    }
}
