//! Preview-only files have no permanent URL. The post page instead links them
//! to a signed relay (`https://t4.pawchive.pw/f/<id>/<name>?e=<expiry>&s=<sig>`)
//! that serves the full file for a limited time; a large video comes from
//! `/d/<id>/<name>`, always from its beginning (`/v/` is only for watching it).
//! The API does not always have these links, so they are scraped from the page.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use percent_encoding::percent_decode_str;
use regex::Regex;
use url::Url;

use super::normalize::decode_entities;
use super::types::RelayLink;
use super::urls::{canonical_path, is_site_host};

static ANCHOR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<a\b([^>]*)>(.*?)</a>").unwrap());
static ATTR_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"([:\w-]+)\s*=\s*("([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap());
static IMG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?is)<img\b([^>]*)>").unwrap());

fn attributes(source: &str) -> HashMap<String, String> {
    ATTR_RE
        .captures_iter(source)
        .map(|c| {
            let value = c
                .get(3)
                .or(c.get(4))
                .or(c.get(5))
                .map(|m| m.as_str())
                .unwrap_or("");
            (c[1].to_ascii_lowercase(), decode_entities(value))
        })
        .collect()
}

pub fn is_relay_url(url: &str) -> bool {
    relay_url(url).is_some()
}

/// The address, when it is one of a relay.
fn relay_url(url: &str) -> Option<Url> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let relay = parsed.scheme() == "https"
        && is_site_host(&host)
        && host.starts_with('t')
        && host
            .split('.')
            .next()
            .is_some_and(|label| label[1..].chars().all(|c| c.is_ascii_digit()))
        && ["/f/", "/d/"].iter().any(|p| parsed.path().starts_with(p));
    relay.then_some(parsed)
}

/// Whether this link gives the file only from its beginning.
pub fn starts_over(url: &str) -> bool {
    relay_url(url).is_some_and(|u| u.path().starts_with("/d/"))
}

fn expiry_of(url: &Url) -> Option<i64> {
    url.query_pairs()
        .find(|(k, _)| k == "e")
        .and_then(|(_, v)| v.parse::<i64>().ok())
        .filter(|v| *v > 0)
        .map(|v| v * 1000)
}

#[derive(Debug, Default, Clone)]
pub struct RelayIndex {
    /// Keyed by canonical storage path (`/aa/bb/<hash>.<ext>`).
    pub by_path: HashMap<String, RelayLink>,
    /// Keyed by the file name the page offers.
    pub by_name: HashMap<String, RelayLink>,
    /// The files older versions of the post have in full are in it, too.
    pub older: bool,
}

impl RelayIndex {
    pub fn is_empty(&self) -> bool {
        self.by_path.is_empty() && self.by_name.is_empty()
    }
}

pub fn parse_relay_links(html: &str) -> RelayIndex {
    let mut index = RelayIndex::default();
    // Two files can have one name: then it tells neither.
    let mut shared = HashSet::new();
    for caps in ANCHOR_RE.captures_iter(html) {
        let attrs = attributes(&caps[1]);
        let relay = attrs
            .get("href")
            .and_then(|h| relay_url(h).map(|url| (h, url)));
        let Some((href, url)) = relay else {
            continue;
        };
        let name = attrs
            .get("download")
            .map(|d| d.trim().to_string())
            .filter(|d| !d.is_empty())
            .or_else(|| {
                url.path_segments()
                    .and_then(|mut s| s.next_back())
                    .map(|s| percent_decode_str(s).decode_utf8_lossy().into_owned())
                    .filter(|s| !s.is_empty())
            });
        let link = RelayLink {
            url: href.clone(),
            expires_at: expiry_of(&url),
            name: name.clone(),
        };
        if let Some(img) = IMG_RE.captures(&caps[2]) {
            let img_attrs = attributes(&img[1]);
            let src = img_attrs
                .get("data-src")
                .filter(|s| !s.is_empty())
                .or(img_attrs.get("src"));
            if let Some(src) = src {
                let base = Url::parse("https://img.pawchive.pw").unwrap();
                if let Ok(abs) = base.join(src) {
                    let path = abs.path().trim_start_matches("/thumbnail/data").to_string();
                    if let Some(canonical) = canonical_path(&path) {
                        index.by_path.insert(canonical, link.clone());
                    }
                }
            }
        }
        if let Some(name) = name {
            let url = link.url.clone();
            if index.by_name.entry(name.clone()).or_insert(link).url != url {
                shared.insert(name);
            }
        }
    }
    index.by_name.retain(|name, _| !shared.contains(name));
    index
}

/// The relay link for a file, if the page offered one that has not expired.
pub fn find_relay(index: &RelayIndex, path: &str, name: &str, now_ms: i64) -> Option<RelayLink> {
    let link = canonical_path(path)
        .and_then(|c| index.by_path.get(&c))
        .or_else(|| index.by_name.get(name))?;
    (!dying(link.expires_at, now_ms)).then(|| link.clone())
}

/// With a minute of slack, so a download does not start on a dying link.
fn dying(expires_at: Option<i64>, now_ms: i64) -> bool {
    expires_at.is_some_and(|at| at - 60_000 <= now_ms)
}

/// Whether this is a temporary link that still works, as far as it tells.
pub fn is_live_relay(url: &str, now_ms: i64) -> bool {
    relay_url(url).is_some_and(|u| !dying(expiry_of(&u), now_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_relay_links_by_thumbnail_and_name() {
        let h = "ab".repeat(32);
        let html = format!(
            r#"<a href="https://t4.pawchive.pw/f/1/clip%20one.mp4?e=2000000000&amp;s=sig" download="clip one.mp4">
                 <img data-src="/thumbnail/data/ab/ab/{h}.jpg"></a>
               <a href="https://t2.pawchive.pw/f/2/other.zip?e=1&s=x">x</a>
               <a href="https://n1.pawchive.pw/data/x.png">not relay</a>"#
        );
        let index = parse_relay_links(&html);
        assert_eq!(index.by_path.len(), 1);
        let link = find_relay(&index, &format!("/2ab/ab/{h}.jpg"), "nope", 0).unwrap();
        assert_eq!(
            link.url,
            "https://t4.pawchive.pw/f/1/clip%20one.mp4?e=2000000000&s=sig"
        );
        assert_eq!(link.expires_at, Some(2_000_000_000_000));
        assert_eq!(link.name.as_deref(), Some("clip one.mp4"));
        // Expired links are ignored.
        assert!(find_relay(&index, "/x", "other.zip", 10_000_000).is_none());
        assert!(index.by_name.contains_key("other.zip"));
    }

    /// One of the two would be saved twice, and the other never.
    #[test]
    fn a_name_two_files_have_tells_neither() {
        let html = r#"<a href="https://t1.pawchive.pw/f/1/video.mp4">a</a>
            <a href="https://t1.pawchive.pw/f/2/video.mp4">b</a>
            <a href="https://t1.pawchive.pw/f/3/one.mp4">c</a>
            <a href="https://t1.pawchive.pw/f/3/one.mp4">the same again</a>"#;
        let index = parse_relay_links(html);
        assert_eq!(find_relay(&index, "/x", "video.mp4", 0), None);
        assert!(find_relay(&index, "/x", "one.mp4", 0).is_some());
    }

    #[test]
    fn recognises_relay_hosts() {
        assert!(is_relay_url("https://t4.pawchive.pw/f/1/a"));
        assert!(is_relay_url("https://t.pawchive.pw/f/1/a"));
        assert!(is_relay_url("https://t2.pawchive.pw/d/1/a.mp4"));
        assert!(!is_relay_url("https://t2.pawchive.pw/v/1/master.m3u8"));
        assert!(starts_over("https://t2.pawchive.pw/d/1/a.mp4?e=5"));
        assert!(!starts_over("https://t2.pawchive.pw/f/1/a.mp4?e=5"));
        assert!(!is_relay_url("http://t4.pawchive.pw/f/1/a"));
        assert!(!is_relay_url("https://n4.pawchive.pw/f/1/a"));
        assert!(!is_relay_url("https://t4.pawchive.pw/data/1"));
        assert!(!is_relay_url("https://t4.evil.com/f/1"));
        assert!(is_live_relay("https://t4.pawchive.pw/f/1/a", 0));
        assert!(is_live_relay("https://t4.pawchive.pw/f/1/a?e=100", 0));
        assert!(!is_live_relay("https://t4.pawchive.pw/f/1/a?e=100", 50_000));
        assert!(!is_live_relay("https://t4.evil.com/f/1/a?e=100", 0));
    }

    #[test]
    fn a_link_is_still_offered_by_name_without_a_usable_thumbnail() {
        let html = r#"<a href="https://t1.pawchive.pw/f/1/a.zip"><img alt="none"></a>
            <a href="https://t1.pawchive.pw/f/2/b.zip"><img src="http://["></a>
            <a href="https://t1.pawchive.pw/f/3/c.zip"><img data-src="" src="/thumbnail/x.jpg"></a>
            <a href="https://t1.pawchive.pw/f/4/">no file name</a>
            <a href="nonsense">x</a><a name="top">y</a>"#;
        let index = parse_relay_links(html);
        assert!(index.by_path.is_empty());
        assert_eq!(index.by_name.len(), 3);
        // Without an expiry a link stays good.
        let link = find_relay(&index, "/x", "c.zip", i64::MAX).unwrap();
        assert_eq!(link.expires_at, None);
        assert_eq!(find_relay(&index, "/x", "d.zip", 0), None);
        assert!(!is_relay_url("nonsense"));
    }
}
