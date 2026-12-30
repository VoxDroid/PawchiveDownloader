//! Downloads from the file hosts creators share links to: Mega, Google Drive,
//! Dropbox, Pixeldrain, MediaFire and plain file links.
//!
//! `list` turns a share link into the files behind it (a folder link gives
//! many); each comes with a direct URL, or for a Mega folder with what is
//! needed to ask for one, and Mega files with the key to decrypt them, which
//! never leaves this computer.

pub mod mega;

use std::sync::LazyLock;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::pawchive::client::{describe, read_capped};
use crate::pawchive::normalize::category_of;
use crate::pawchive::types::FileCategory;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Host {
    Mega,
    Drive,
    Dropbox,
    Pixeldrain,
    Mediafire,
    /// A link straight to a file (catbox and similar). A queue saved before
    /// 2.5.0 can have links to GoFile, which lets no program in any more: they
    /// are left out when their turn comes (`detect` does not know them).
    #[serde(alias = "gofile")]
    Direct,
}

impl Host {
    pub fn name(self) -> &'static str {
        match self {
            Host::Mega => "Mega",
            Host::Drive => "Google Drive",
            Host::Dropbox => "Dropbox",
            Host::Pixeldrain => "Pixeldrain",
            Host::Mediafire => "MediaFire",
            Host::Direct => "Direct",
        }
    }
}

/// What a share link has.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Listing {
    /// What the share is called, when the host says.
    pub title: Option<String>,
    pub files: Vec<HostFile>,
    /// It has more than could be listed: what is here is not all of it.
    pub cut: bool,
}

/// How long a listing is good for without asking again, and how many are kept.
const KEPT_FOR: Duration = Duration::from_secs(5 * 60);
const MOST_KEPT: usize = 4;

/// What the file picker listed. One listing is at work at a time, so that
/// closing the picker or asking anew ends it, and each is kept a few minutes,
/// so that reopening or downloading does not ask the host again.
#[derive(Default)]
pub struct Listings {
    at_work: Mutex<Option<(u64, CancellationToken)>>,
    kept: Mutex<Vec<(String, Instant, Listing)>>,
}

impl Listings {
    /// Ends the listing at work and begins the one called `id`.
    pub fn start(&self, id: u64) -> CancellationToken {
        let cancel = CancellationToken::new();
        let before = self.at_work.lock().replace((id, cancel.clone()));
        if let Some((_, before)) = before {
            before.cancel();
        }
        cancel
    }

    /// Ends the listing `id`, when it is still the one at work.
    pub fn cancel(&self, id: u64) {
        if let Some((_, cancel)) = self.at_work.lock().as_ref().filter(|(at, _)| *at == id) {
            cancel.cancel();
        }
    }

    pub fn keep(&self, link: &str, listing: &Listing) {
        let mut kept = self.kept.lock();
        kept.retain(|(l, at, _)| l != link && at.elapsed() < KEPT_FOR);
        if kept.len() == MOST_KEPT {
            kept.remove(0);
        }
        kept.push((link.to_string(), Instant::now(), listing.clone()));
    }

    /// What was listed a moment ago, for the picker opened again.
    pub fn kept(&self, link: &str) -> Option<Listing> {
        let kept = self.kept.lock();
        let found = kept
            .iter()
            .find(|(l, at, _)| l == link && at.elapsed() < KEPT_FOR);
        found.map(|(_, _, listing)| listing.clone())
    }

    /// The same for the download, once: a later try asks the host again.
    pub fn take(&self, link: &str) -> Option<Listing> {
        let found = self.kept(link);
        self.kept.lock().retain(|(l, _, _)| l != link);
        found
    }
}

/// One file behind a share link.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostFile {
    /// What the host calls this file, the same whichever link leads to it.
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub size: Option<u64>,
    /// Sub-folder inside a shared folder ("" at the top).
    #[serde(default)]
    pub folder: String,
    /// Extra request headers.
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    /// Mega's file key and nonce, to decrypt the download.
    #[serde(default)]
    pub mega: Option<mega::FileKey>,
    /// The name is only guessed from the link: the name the server gives
    /// with the file (Content-Disposition) is used when there is one.
    #[serde(default)]
    pub guessed_name: bool,
    /// Why the host would not give this file of a folder: there is nothing to
    /// download, and what was asked for is not complete without it.
    #[serde(skip)]
    pub refused: Option<HostError>,
    /// The address is still to be asked for (Mega folders).
    #[serde(skip)]
    pub ask: Option<mega::Node>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum HostError {
    #[error("the link is not supported")]
    Unsupported,
    #[error("the file or folder is gone or private")]
    NotFound,
    #[error("the host refused: {0}")]
    Refused(String),
    /// A Mega link whose key does not open its files (wrong or cut short):
    /// trying again cannot help.
    #[error("the key in the Mega link does not open its files")]
    WrongKey,
    /// A locked Mega link: it opens with its password only.
    #[error("the link needs a password")]
    Password,
    /// A Drive folder that shows nothing to who is not signed in.
    #[error("Google Drive did not show the folder: it is private or empty")]
    Private,
    #[error("{0}")]
    Network(String),
    #[error("cancelled")]
    Cancelled,
}

fn host_name(url: &Url) -> String {
    url.host_str()
        .unwrap_or("")
        .trim_start_matches("www.")
        .to_ascii_lowercase()
}

/// An IPv4 address on the public internet: not this computer, the local
/// network, a carrier's shared space, multicast, or a reserved range.
fn is_public_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0                                    // "this network", 0.0.0.0/8
        || a == 10                              // private
        || a == 127                             // loopback
        || (a == 100 && (64..128).contains(&b)) // carrier-grade NAT, 100.64/10
        || (a == 169 && b == 254)               // link-local (cloud metadata)
        || (a == 172 && (16..32).contains(&b))  // private
        || (a == 192 && b == 0 && c == 0)       // IETF protocol assignments
        || (a == 192 && b == 0 && c == 2)       // documentation
        || (a == 192 && b == 168)               // private
        || (a == 198 && (18..20).contains(&b))  // benchmarking
        || (a == 198 && b == 51 && c == 100)    // documentation
        || (a == 203 && b == 0 && c == 113)     // documentation
        || a >= 224) // multicast, reserved, broadcast
}

/// An IPv6 address on the public internet. Forms that carry an IPv4 address
/// (mapped, compatible, NAT64, 6to4, Teredo) are judged by that address.
fn is_public_ipv6(ip: std::net::Ipv6Addr) -> bool {
    let s = ip.segments();
    let v4 = |hi: u16, lo: u16| {
        let [a, b] = hi.to_be_bytes();
        let [c, d] = lo.to_be_bytes();
        std::net::Ipv4Addr::new(a, b, c, d)
    };
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_public_ipv4(mapped);
    }
    match s {
        // Unspecified, loopback, and the old IPv4-compatible ::a.b.c.d.
        [0, 0, 0, 0, 0, 0, _, _] => false,
        // NAT64 (64:ff9b::/96 and the local 64:ff9b:1::/48).
        [0x64, 0xff9b, 0, 0, 0, 0, hi, lo] => is_public_ipv4(v4(hi, lo)),
        [0x64, 0xff9b, 1, ..] => false,
        // 6to4: 2002:AABB:CCDD::/48 reaches AA.BB.CC.DD.
        [0x2002, hi, lo, ..] => is_public_ipv4(v4(hi, lo)),
        // Teredo: the client's address is in the last 32 bits, inverted.
        [0x2001, 0, _, _, _, _, hi, lo] => is_public_ipv4(v4(!hi, !lo)),
        // Documentation, 2001:db8::/32.
        [0x2001, 0xdb8, ..] => false,
        [first, ..] => {
            first & 0xfe00 != 0xfc00     // unique local, fc00::/7
                && first & 0xffc0 != 0xfe80 // link-local, fe80::/10
                && first & 0xffc0 != 0xfec0 // old site-local, fec0::/10
                && first & 0xff00 != 0xff00 // multicast
        }
    }
}

/// Names that only mean something on this computer or the local network.
fn is_local_name(domain: &str) -> bool {
    let name = domain.trim_end_matches('.').to_ascii_lowercase();
    const LOCAL: &[&str] = &[
        "localhost",
        "local",
        "internal",
        "intranet",
        "lan",
        "home.arpa",
    ];
    // A single label ("http://router/") is looked up on the local network.
    !name.contains('.')
        || LOCAL
            .iter()
            .any(|l| name == *l || name.ends_with(&format!(".{l}")))
}

/// Whether a URL's host is on the public internet, as far as its text
/// shows. Every way of writing an address the URL parser accepts (decimal
/// `2130706433`, hex `0x7f.1`, short `127.1`, IPv6 forms) is read as the
/// address it is. A public name that resolves to a local address is not
/// caught here.
pub fn is_public_host(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(domain)) => !is_local_name(domain),
        Some(url::Host::Ipv4(ip)) => is_public_ipv4(ip),
        Some(url::Host::Ipv6(ip)) => is_public_ipv6(ip),
        None => false,
    }
}

/// A link the app may fetch for someone else (the browser extension): an
/// `http`/`https` URL to a public host.
pub fn is_public_http_url(link: &str) -> bool {
    let Ok(url) = Url::parse(link.trim()) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https") && is_public_host(&url)
}

/// Whether an address ends in the ending of a kind of file the app knows.
/// (A web page, or what a program answers, is none to have.)
pub(crate) fn ends_like_a_file(path: &str) -> bool {
    let ext = path.rsplit_once('.').map_or("", |(_, ext)| ext);
    let ext = ext.to_ascii_lowercase();
    !matches!(ext.as_str(), "html" | "htm" | "xml" | "json" | "md")
        && category_of(&ext) != FileCategory::Other
}

/// Every link to an outside host in free text that the app can download
/// from, each once: what people paste into the app.
pub fn share_links(text: &str) -> Vec<String> {
    static LINK_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?i)\bhttps?://[^\s<>"'`]+|\b(?:www\.)?(?:mega\.nz|mega\.co\.nz|mega\.io|drive\.google\.com|docs\.google\.com|dropbox\.com|pixeldrain\.com|mediafire\.com)/[^\s<>"'`]+"#,
        )
        .unwrap()
    });
    let mut out: Vec<String> = Vec::new();
    for found in LINK_RE.find_iter(text) {
        let found = found
            .as_str()
            .trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '>']);
        let link = if found.contains("://") {
            found.to_string()
        } else {
            format!("https://{found}")
        };
        // (The sites' own pages and files are no outside share.)
        let of_a_site = Url::parse(&link)
            .ok()
            .and_then(|u| u.host_str().map(crate::pawchive::urls::is_site_host));
        if of_a_site == Some(false)
            && is_public_http_url(&link)
            && detect(&link).is_some()
            && !out.contains(&link)
        {
            out.push(link);
        }
    }
    out
}

/// Which host a link belongs to, when the app can download from it.
pub fn detect(link: &str) -> Option<Host> {
    let url = Url::parse(link).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = host_name(&url);
    let path = url.path();
    let in_domain = |d: &str| host == d || host.ends_with(&format!(".{d}"));
    if in_domain("mega.nz") || in_domain("mega.co.nz") || in_domain("mega.io") {
        return mega::parse_link(link).map(|_| Host::Mega);
    }
    if host == "drive.google.com"
        || host == "docs.google.com"
        || host == "drive.usercontent.google.com"
    {
        let known = drive_file_id(&url).is_some()
            || drive_folder_id(&url).is_some()
            || google_doc(link).is_some();
        return known.then_some(Host::Drive);
    }
    if in_domain("dropbox.com") || host == "db.tt" {
        return Some(Host::Dropbox);
    }
    if in_domain("pixeldrain.com") {
        return pixeldrain_id(&url).map(|_| Host::Pixeldrain);
    }
    if in_domain("mediafire.com") && (path.contains("/file/") || path.contains("/view/")) {
        return Some(Host::Mediafire);
    }
    if in_domain("catbox.moe") || ends_like_a_file(path) {
        return Some(Host::Direct);
    }
    None
}

fn drive_file_id(url: &Url) -> Option<String> {
    static FILE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"/file/d/([\w-]{10,})").unwrap());
    if let Some(c) = FILE_RE.captures(url.path()) {
        return Some(c[1].to_string());
    }
    let path = url.path();
    if path.starts_with("/uc") || path.starts_with("/open") || path.starts_with("/download") {
        return url
            .query_pairs()
            .find(|(k, _)| k == "id")
            .map(|(_, v)| v.into_owned())
            .filter(|v| v.len() >= 10);
    }
    None
}

/// A document written in Google Docs, Sheets or Slides: where Google gives it
/// as a file, and the ending of that.
pub(crate) fn google_doc(link: &str) -> Option<(String, &'static str)> {
    static DOC_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^https?://docs\.google\.com/(document|spreadsheets|presentation)/(?:u/\d+/)?d/([\w-]{10,})",
        )
        .unwrap()
    });
    let c = DOC_RE.captures(link)?;
    let (how, ext) = match &c[1] {
        "document" => ("export?format=docx", "docx"),
        "spreadsheets" => ("export?format=xlsx", "xlsx"),
        _ => ("export/pptx", "pptx"),
    };
    let (kind, id) = (&c[1], &c[2]);
    let url = format!("https://docs.google.com/{kind}/d/{id}/{how}");
    Some((url, ext))
}

fn drive_folder_id(url: &Url) -> Option<String> {
    static FOLDER_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"/folders/([\w-]{10,})").unwrap());
    FOLDER_RE.captures(url.path()).map(|c| c[1].to_string())
}

fn pixeldrain_id(url: &Url) -> Option<(bool, String)> {
    let parts: Vec<&str> = url.path().split('/').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        ["u", id, ..] => Some((false, id.to_string())),
        ["l", id, ..] => Some((true, id.to_string())),
        ["api", "file", id, ..] => Some((false, id.to_string())),
        _ => None,
    }
}

/// The file name a server offers in Content-Disposition, if any.
pub fn disposition_name(header: &str) -> Option<String> {
    static STAR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)filename\*\s*=\s*(?:UTF-8|utf-8)''([^;]+)"#).unwrap());
    static PLAIN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?i)filename\s*=\s*"?([^";]+)"?"#).unwrap());
    if let Some(c) = STAR.captures(header) {
        return percent_encoding::percent_decode_str(c[1].trim())
            .decode_utf8()
            .ok()
            .map(|s| s.into_owned());
    }
    PLAIN.captures(header).map(|c| c[1].trim().to_string())
}

fn last_segment(url: &Url) -> String {
    url.path_segments()
        .and_then(|mut s| s.next_back().map(str::to_string))
        .map(|s| {
            percent_encoding::percent_decode_str(&s)
                .decode_utf8_lossy()
                .into_owned()
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "download".into())
}

async fn send(
    request: reqwest::RequestBuilder,
    cancel: &CancellationToken,
) -> Result<reqwest::Response, HostError> {
    let response = tokio::select! {
        r = request.send() => r.map_err(|e| HostError::Network(describe(&e)))?,
        _ = cancel.cancelled() => return Err(HostError::Cancelled),
    };
    match response.status().as_u16() {
        200..=299 => Ok(response),
        404 | 410 => Err(HostError::NotFound),
        s => Err(HostError::Refused(format!("HTTP {s}"))),
    }
}

/// No list of a host's files is longer, in bytes.
const LONGEST_ANSWER: usize = 32 << 20;

async fn text(
    request: reqwest::RequestBuilder,
    cancel: &CancellationToken,
) -> Result<String, HostError> {
    let response = send(request, cancel).await?;
    body(response, cancel).await
}

async fn body(
    response: reqwest::Response,
    cancel: &CancellationToken,
) -> Result<String, HostError> {
    tokio::select! {
        r = read_capped(response, LONGEST_ANSWER) => r
            .map_err(|e| HostError::Network(describe(&e)))?
            .ok_or_else(|| HostError::Refused("unexpected answer".into())),
        _ = cancel.cancelled() => Err(HostError::Cancelled),
    }
}

async fn json(
    request: reqwest::RequestBuilder,
    cancel: &CancellationToken,
) -> Result<serde_json::Value, HostError> {
    let body = text(request, cancel).await?;
    serde_json::from_str(&body).map_err(|_| HostError::Refused("unexpected answer".into()))
}

/// Where the hosts answer from (tests point them at a local server).
struct Origins<'a> {
    pixeldrain: &'a str,
    drive: &'a str,
    mega_api: &'a str,
}

const ORIGINS: Origins<'static> = Origins {
    pixeldrain: "https://pixeldrain.com",
    drive: "https://drive.google.com",
    mega_api: mega::API,
};

/// The files behind a share link, each with its address. (A download asks
/// for the addresses one at a time; this is how the live tests look.)
pub async fn resolve(
    http: &reqwest::Client,
    link: &str,
    cancel: &CancellationToken,
) -> Result<Vec<HostFile>, HostError> {
    let files = list(http, link, cancel).await?.files;
    mega::addresses(http, files, cancel).await
}

/// What is behind a share link.
pub async fn list(
    http: &reqwest::Client,
    link: &str,
    cancel: &CancellationToken,
) -> Result<Listing, HostError> {
    list_at(&ORIGINS, http, link, cancel).await
}

async fn list_at(
    at: &Origins<'_>,
    http: &reqwest::Client,
    link: &str,
    cancel: &CancellationToken,
) -> Result<Listing, HostError> {
    let url = Url::parse(link).map_err(|_| HostError::Unsupported)?;
    let host = detect(link).ok_or(HostError::Unsupported)?;
    let one = |file: HostFile| Listing {
        files: vec![file],
        ..Listing::default()
    };
    match host {
        Host::Mega => mega::list_at(at.mega_api, http, link, cancel).await,
        Host::Drive => drive(at, http, &url, cancel).await,
        Host::Dropbox => Ok(one(dropbox(&url))),
        Host::Pixeldrain => pixeldrain(at, http, &url, cancel).await,
        Host::Mediafire => Ok(one(mediafire(http, &url, cancel).await?)),
        Host::Direct => Ok(one(HostFile {
            // (Not the address: it can hold a password, and this is noted.)
            id: hex::encode(Sha256::digest(link.as_bytes())),
            name: last_segment(&url),
            url: link.to_string(),
            ..HostFile::default()
        })),
    }
}

/// `dl=1` makes Dropbox send the file itself (a folder comes as a ZIP).
fn dropbox(url: &Url) -> HostFile {
    let mut direct = url.clone();
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(k, _)| k != "dl" && k != "raw")
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    {
        let mut q = direct.query_pairs_mut();
        q.clear();
        for (k, v) in &pairs {
            q.append_pair(k, v);
        }
        q.append_pair("dl", "1");
    }
    let is_folder = url.path().contains("/fo/") || url.path().starts_with("/sh/");
    // A folder link ends in an id, not a name ("/scl/fo/x/ANWbAG8R..."):
    // the folder's zip is named from Dropbox's answer instead
    // ("Process Videos.zip"), with the id only when there is none.
    let name = if is_folder {
        format!("{}.zip", last_segment(url))
    } else {
        last_segment(url)
    };
    HostFile {
        // (The same share whatever else its link asks for.)
        id: url.path().to_string(),
        name,
        url: direct.to_string(),
        guessed_name: is_folder,
        ..HostFile::default()
    }
}

async fn pixeldrain(
    at: &Origins<'_>,
    http: &reqwest::Client,
    url: &Url,
    cancel: &CancellationToken,
) -> Result<Listing, HostError> {
    let (is_list, id) = pixeldrain_id(url).ok_or(HostError::Unsupported)?;
    let file = |id: &str, name: &str, size: Option<u64>| HostFile {
        id: id.to_string(),
        name: name.to_string(),
        url: format!("https://pixeldrain.com/api/file/{id}?download"),
        size,
        ..HostFile::default()
    };
    if is_list {
        let v = json(http.get(format!("{}/api/list/{id}", at.pixeldrain)), cancel).await?;
        let files = v["files"].as_array().cloned().unwrap_or_default();
        return Ok(Listing {
            title: v["title"].as_str().map(str::to_string),
            cut: files.len() > MOST_FILES,
            files: files
                .iter()
                .take(MOST_FILES)
                .filter_map(|f| {
                    let id = f["id"].as_str()?;
                    Some(file(
                        id,
                        f["name"].as_str().unwrap_or(id),
                        f["size"].as_u64(),
                    ))
                })
                .collect(),
        });
    }
    let info = json(
        http.get(format!("{}/api/file/{id}/info", at.pixeldrain)),
        cancel,
    )
    .await?;
    Ok(Listing {
        files: vec![file(
            &id,
            info["name"].as_str().unwrap_or(&id),
            info["size"].as_u64(),
        )],
        ..Listing::default()
    })
}

/// A share with more files than this is cut there, and says so.
pub const MOST_FILES: usize = 10_000;
/// So are folders inside folders, and so many folders of one share.
const DEEPEST: u8 = 20;
const MOST_FOLDERS: u32 = 1000;

/// The page of one Drive folder. A folder that is not shared with everyone
/// answers with a refusal, or sends to the sign-in page.
async fn folder_page(
    request: reqwest::RequestBuilder,
    cancel: &CancellationToken,
) -> Result<String, HostError> {
    let response = match send(request, cancel).await {
        Err(HostError::Refused(why)) if why == "HTTP 401" || why == "HTTP 403" => {
            return Err(HostError::Private)
        }
        other => other?,
    };
    if response.url().host_str() == Some("accounts.google.com") {
        return Err(HostError::Private);
    }
    body(response, cancel).await
}

async fn drive(
    at: &Origins<'_>,
    http: &reqwest::Client,
    url: &Url,
    cancel: &CancellationToken,
) -> Result<Listing, HostError> {
    let one = |file: HostFile| Listing {
        files: vec![file],
        ..Listing::default()
    };
    if let Some(id) = drive_file_id(url) {
        return Ok(one(drive_file(&id, resource_key(url), None, "")));
    }
    if let Some((export, _)) = google_doc(url.as_str()) {
        let mut doc = drive_file("", None, None, "");
        doc.id = export.clone();
        doc.url = export;
        return Ok(one(doc));
    }
    static TITLE_RE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)<title>([^<]*)</title>").unwrap());
    let folder = drive_folder_id(url).ok_or(HostError::Unsupported)?;
    let mut found = Listing::default();
    let mut queue = vec![(folder, resource_key(url), String::new(), 0u8)];
    let mut asked = 0;
    while let Some((id, key, path, depth)) = queue.pop() {
        if asked == MOST_FOLDERS {
            found.cut = true;
            break;
        }
        asked += 1;
        let request = http.get(format!(
            "{}/embeddedfolderview?id={id}{}",
            at.drive,
            with_key(key)
        ));
        let html = match folder_page(request, cancel).await {
            // One folder inside that is closed: the rest is not all.
            Err(HostError::Private) if depth > 0 => {
                found.cut = true;
                continue;
            }
            other => other?,
        };
        let entries = drive_folder_entries(&html);
        if depth == 0 {
            // (Nothing to tell a folder nobody may see from an empty one.)
            if entries.is_empty() {
                return Err(HostError::Private);
            }
            found.title = TITLE_RE
                .captures(&html)
                .map(|c| html_unescape(c[1].trim()))
                .filter(|t| !t.is_empty());
        }
        for entry in entries {
            let file = match entry {
                DriveEntry::File { id, key, name } => drive_file(&id, key, Some(name), &path),
                DriveEntry::Doc { url, name } => {
                    let mut doc = drive_file("", None, Some(name), &path);
                    doc.id = url.clone();
                    doc.url = url;
                    doc
                }
                DriveEntry::Folder { id, key, name } => {
                    if depth < DEEPEST {
                        let sub = if path.is_empty() {
                            name
                        } else {
                            format!("{path}/{name}")
                        };
                        queue.push((id, key, sub, depth + 1));
                    } else {
                        found.cut = true;
                    }
                    continue;
                }
            };
            if found.files.len() == MOST_FILES {
                found.cut = true;
                return Ok(found);
            }
            found.files.push(file);
        }
    }
    Ok(found)
}

/// The key that some files and folders shared before 2021 also need: without
/// it Google asks to sign in, though the link opens them.
fn resource_key(url: &Url) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    url.query_pairs()
        .find(|(k, _)| k == "resourcekey")
        .map(|(_, v)| v.into_owned())
        .filter(|v| !v.is_empty() && v.chars().all(plain))
}

fn with_key(key: Option<String>) -> String {
    key.map(|k| format!("&resourcekey={k}")).unwrap_or_default()
}

fn drive_file(id: &str, key: Option<String>, name: Option<String>, folder: &str) -> HostFile {
    HostFile {
        id: id.to_string(),
        // Named from the server's answer when the listing did not say.
        name: name.unwrap_or_default(),
        // confirm=t skips the "cannot scan for viruses" page of large files.
        url: format!(
            "https://drive.usercontent.google.com/download?id={id}&export=download&confirm=t{}",
            with_key(key)
        ),
        folder: folder.to_string(),
        ..HostFile::default()
    }
}

#[derive(Debug, PartialEq)]
enum DriveEntry {
    File {
        id: String,
        key: Option<String>,
        name: String,
    },
    Doc {
        url: String,
        name: String,
    },
    Folder {
        id: String,
        key: Option<String>,
        name: String,
    },
}

/// Entries of Drive's embedded folder view.
fn drive_folder_entries(html: &str) -> Vec<DriveEntry> {
    static ENTRY_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?s)<a href="(https://(?:drive|docs)\.google\.com/(?:(file/d|drive/folders)/([\w-]+))?[^"]*)".*?<div class="flip-entry-title">([^<]*)</div>"#,
        )
        .unwrap()
    });
    ENTRY_RE
        .captures_iter(html)
        .filter_map(|c| {
            let name = html_unescape(c[4].trim());
            let id = c.get(3).map(|id| id.as_str().to_string());
            let key = Url::parse(&html_unescape(&c[1]))
                .ok()
                .and_then(|link| resource_key(&link));
            match (c.get(2).map(|kind| kind.as_str()), id) {
                (Some("file/d"), Some(id)) => Some(DriveEntry::File { id, key, name }),
                (Some(_), Some(id)) => Some(DriveEntry::Folder { id, key, name }),
                // (A form, a drawing or a map is no file.)
                _ => google_doc(&c[1]).map(|(url, ext)| DriveEntry::Doc {
                    url,
                    name: format!("{name}.{ext}"),
                }),
            }
        })
        .collect()
}

fn html_unescape(s: &str) -> String {
    crate::pawchive::normalize::decode_entities(s)
}

async fn mediafire(
    http: &reqwest::Client,
    url: &Url,
    cancel: &CancellationToken,
) -> Result<HostFile, HostError> {
    let html = text(http.get(url.as_str()), cancel).await?;
    static BUTTON_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)id="downloadButton"[^>]*href="(https?://download[^"]+)""#).unwrap()
    });
    static BUTTON_RE2: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"href="(https?://download\d*\.mediafire\.com/[^"]+)""#).unwrap()
    });
    let link = BUTTON_RE
        .captures(&html)
        .or_else(|| BUTTON_RE2.captures(&html))
        // (A page asked for without encryption gives such a link, too.)
        .map(|c| html_unescape(&c[1]).replacen("http://", "https://", 1))
        .ok_or(HostError::NotFound)?;
    // The download address writes spaces as '+' ("C.+Valley+1.1.zip"): a
    // guess only, the name MediaFire gives with the file comes first.
    let name = Url::parse(&link)
        .map(|u| last_segment(&u).replace('+', " "))
        .unwrap_or_else(|_| "download".into());
    // The address of a file has its own key: "/file/<key>/<name>/file".
    let id = url.path_segments().and_then(|mut s| s.nth(1));
    Ok(HostFile {
        id: id.unwrap_or_default().to_string(),
        name,
        url: link,
        guessed_name: true,
        ..HostFile::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One listing at work, and each kept for the picker and one download.
    #[test]
    fn a_listing_is_ended_by_the_next_and_kept_for_a_download() {
        let listings = Listings::default();
        let first = listings.start(1);
        let second = listings.start(2);
        assert!(first.is_cancelled() && !second.is_cancelled());
        listings.cancel(1);
        assert!(!second.is_cancelled());
        listings.cancel(2);
        assert!(second.is_cancelled());

        let named = |title: &str| Listing {
            title: Some(title.into()),
            ..Listing::default()
        };
        for n in 0..=MOST_KEPT {
            listings.keep(&n.to_string(), &named("old"));
        }
        assert_eq!(listings.kept("0"), None);
        listings.keep("1", &named("new"));
        assert_eq!(listings.kept("1"), Some(named("new")));
        assert_eq!(listings.kept("2"), Some(named("old")));
        assert_eq!(listings.take("1"), Some(named("new")));
        assert_eq!(listings.take("1"), None);
    }

    /// Every ending the app knows as a kind of file, and no web page.
    #[test]
    fn takes_the_endings_of_the_files_the_app_knows() {
        for ext in [
            "zip", "rar", "7z", "tar", "gz", "cbz", "avi", "m4v", "wmv", "m4a", "ogg", "aac",
            "docx", "epub", "png", "JPEG", "psd", "clip", "txt", "pdf",
        ] {
            assert!(ends_like_a_file(&format!("/a/pack.{ext}")), "{ext}");
        }
        for path in ["/page.html", "/a.htm", "/feed.xml", "/api.json", "/read.md"] {
            assert!(!ends_like_a_file(path), "{path}");
        }
        assert!(!ends_like_a_file("/about") && !ends_like_a_file("/v1.2/about"));
    }

    #[test]
    fn detects_supported_hosts() {
        assert_eq!(
            detect("https://mega.nz/file/AbCd1234#kkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkkk"),
            Some(Host::Mega)
        );
        assert_eq!(
            detect("https://mega.nz/folder/AbCd1234#kkkkkkkkkkkkkkkkkkkkkk"),
            Some(Host::Mega)
        );
        assert_eq!(
            detect("https://drive.google.com/file/d/1AbCdEfGhIjK/view?usp=sharing"),
            Some(Host::Drive)
        );
        assert_eq!(
            detect("https://drive.google.com/drive/folders/1AbCdEfGhIjK"),
            Some(Host::Drive)
        );
        assert_eq!(
            detect("https://docs.google.com/document/d/1AbCdEfGhIjK"),
            Some(Host::Drive)
        );
        assert_eq!(
            detect("https://www.dropbox.com/scl/fi/x/a.zip?rlkey=y&dl=0"),
            Some(Host::Dropbox)
        );
        assert_eq!(
            detect("https://pixeldrain.com/u/aBc123"),
            Some(Host::Pixeldrain)
        );
        assert_eq!(
            detect("https://pixeldrain.com/l/aBc123"),
            Some(Host::Pixeldrain)
        );
        assert_eq!(
            detect("https://www.mediafire.com/file/abc/pack.zip/file"),
            Some(Host::Mediafire)
        );
        assert_eq!(
            detect("https://files.catbox.moe/abc.png"),
            Some(Host::Direct)
        );
        assert_eq!(detect("https://twitter.com/someone"), None);
        assert_eq!(detect("file:///etc/passwd.txt"), None);
    }

    /// Every way of writing a local address is refused; public ones pass.
    #[test]
    fn public_links_only() {
        let local = [
            "http://127.0.0.1/secret.zip",
            "http://127.1/a.zip",
            "http://2130706433/a.zip",
            "http://0x7f000001/a.zip",
            "http://0x7f.0.0.1/a.zip",
            "http://0177.0.0.1/a.zip",
            "http://017700000001/a.zip",
            "http://0/a.zip",
            "http://0.0.0.0/a.zip",
            "http://0.1.2.3/a.zip",
            "http://10.0.0.5/a.zip",
            "http://172.16.0.1/a.zip",
            "http://172.31.255.255/a.zip",
            "http://192.168.1.1/a.zip",
            "http://169.254.169.254/latest.txt",
            "http://100.64.0.1/a.zip",
            "http://100.127.255.254/a.zip",
            "http://192.0.0.8/a.zip",
            "http://198.18.0.1/a.zip",
            "http://224.0.0.1/a.zip",
            "http://255.255.255.255/a.zip",
            "http://[::1]/a.zip",
            "http://[::]/a.zip",
            "http://[0:0:0:0:0:0:0:1]/a.zip",
            "http://[::ffff:127.0.0.1]/a.zip",
            "http://[::ffff:7f00:1]/a.zip",
            "http://[::ffff:192.168.0.1]/a.zip",
            "http://[::127.0.0.1]/a.zip",
            "http://[64:ff9b::7f00:1]/a.zip",
            "http://[64:ff9b::a9fe:a9fe]/a.zip",
            "http://[2002:7f00:1::]/a.zip",
            "http://[2002:c0a8:101::1]/a.zip",
            "http://[2001:0:4136:e378:8000:63bf:80ff:fffe]/a.zip",
            "http://[fc00::1]/a.zip",
            "http://[fd12:3456::1]/a.zip",
            "http://[fe80::1]/a.zip",
            "http://[fec0::1]/a.zip",
            "http://[ff02::1]/a.zip",
            "http://[2001:db8::1]/a.zip",
            "http://[64:ff9b:1::808:808]/a.zip",
            "http://192.0.2.1/a.zip",
            "http://198.51.100.1/a.zip",
            "http://203.0.113.1/a.zip",
            "http://localhost/secret.zip",
            "http://LOCALHOST./a.zip",
            "http://localhost:8080/a.zip",
            "http://a.b.localhost/a.zip",
            "http://router/a.zip",
            "http://router./a.zip",
            "http://nas.local/a.zip",
            "http://db.internal/a.zip",
            "http://box.lan/a.zip",
            "http://printer.home.arpa/a.zip",
            "http://user:pw@127.0.0.1/a.zip",
            "http://example.com@127.0.0.1/a.zip",
            "http://%31%32%37.0.0.1/a.zip",
            "http://１２７.0.0.1/a.zip",
            "file:///etc/passwd.txt",
            "ftp://example.com/a.zip",
            "javascript:alert(1)//a.zip",
            "data:text/plain,a.zip",
            "not a url",
            "",
        ];
        for link in local {
            assert!(!is_public_http_url(link), "{link}");
        }
        let public = [
            "https://example.com/pack.zip",
            "https://files.catbox.moe/abc.png",
            "http://93.184.216.34/a.zip",
            "http://8.8.8.8/a.zip",
            "http://100.63.255.255/a.zip",
            "http://100.128.0.1/a.zip",
            "http://172.15.0.1/a.zip",
            "http://172.32.0.1/a.zip",
            "http://192.0.3.1/a.zip",
            "http://198.51.101.1/a.zip",
            "http://203.0.114.1/a.zip",
            "http://[2606:4700::1111]/a.zip",
            "http://[::ffff:8.8.8.8]/a.zip",
            "http://[64:ff9b::808:808]/a.zip",
            "http://[2002:808:808::1]/a.zip",
            "https://example.com./a.zip",
            "  https://example.com/a.zip  ",
            "https://xn--bcher-kva.example/a.zip",
        ];
        for link in public {
            assert!(is_public_http_url(link), "{link}");
        }
    }

    #[test]
    fn a_link_without_a_host_is_not_public() {
        let data = Url::parse("data:text/plain,a.zip").unwrap();
        assert!(!is_public_host(&data));
    }

    #[test]
    fn makes_dropbox_links_direct() {
        let f = dropbox(
            &Url::parse("https://www.dropbox.com/scl/fi/abc/pack.zip?rlkey=k&dl=0").unwrap(),
        );
        assert_eq!(
            f.url,
            "https://www.dropbox.com/scl/fi/abc/pack.zip?rlkey=k&dl=1"
        );
        assert_eq!(f.name, "pack.zip");
        // Named from the server's answer, not the id the link ends in.
        let folder = dropbox(
            &Url::parse("https://www.dropbox.com/scl/fo/3b4l2/ANWbAG8RyBLPwlfB2xh4LA0?rlkey=k")
                .unwrap(),
        );
        assert_eq!(folder.name, "ANWbAG8RyBLPwlfB2xh4LA0.zip");
        assert!(folder.guessed_name);
        assert!(!f.guessed_name);
    }

    #[test]
    fn reads_drive_ids_and_folder_views() {
        let u = Url::parse("https://drive.google.com/uc?id=1AbCdEfGhIjK&export=download").unwrap();
        assert_eq!(drive_file_id(&u).as_deref(), Some("1AbCdEfGhIjK"));
        let html = r#"<div class="flip-entry"><a href="https://drive.google.com/file/d/1FileIdAAAA/view?usp=drive_web" target="_blank"><div class="flip-entry-title">a &amp; b.png</div></a></div>
            <div class="flip-entry"><a href="https://drive.google.com/drive/folders/1FolderIdBB" target="_blank"><div class="flip-entry-title">Sub</div></a></div>"#;
        assert_eq!(
            drive_folder_entries(html),
            [
                DriveEntry::File {
                    key: None,
                    id: "1FileIdAAAA".into(),
                    name: "a & b.png".into()
                },
                DriveEntry::Folder {
                    key: None,
                    id: "1FolderIdBB".into(),
                    name: "Sub".into()
                },
            ]
        );
    }

    #[test]
    fn reads_disposition_names() {
        assert_eq!(
            disposition_name(r#"attachment; filename="a b.zip""#).as_deref(),
            Some("a b.zip")
        );
        assert_eq!(
            disposition_name("attachment; filename=\"x\"; filename*=UTF-8''%E7%8C%AB.png")
                .as_deref(),
            Some("\u{732b}.png")
        );
    }

    use wiremock::matchers::{path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Every host's API played by one local server.
    fn local(base: &str) -> Origins<'_> {
        Origins {
            pixeldrain: base,
            drive: base,
            mega_api: base,
        }
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    async fn serves(server: &MockServer, at: &str, status: u16, body: &str) {
        Mock::given(path(at))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(server)
            .await;
    }

    /// The files behind a link with all their addresses.
    async fn resolve_at(
        at: &Origins<'_>,
        http: &reqwest::Client,
        link: &str,
        cancel: &CancellationToken,
    ) -> Result<Vec<HostFile>, HostError> {
        match detect(link) {
            Some(Host::Mega) => mega::resolve_at(at.mega_api, http, link, cancel).await,
            _ => Ok(list_at(at, http, link, cancel).await?.files),
        }
    }

    async fn listed(server: &MockServer, link: &str) -> Result<Listing, HostError> {
        let cancel = CancellationToken::new();
        list_at(&local(&server.uri()), &client(), link, &cancel).await
    }

    async fn files_of(server: &MockServer, link: &str) -> Result<Vec<HostFile>, HostError> {
        let cancel = CancellationToken::new();
        resolve_at(&local(&server.uri()), &client(), link, &cancel).await
    }

    fn names(files: &[HostFile]) -> Vec<String> {
        let mut names: Vec<String> = files
            .iter()
            .map(|f| format!("{}/{}", f.folder, f.name))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn names_the_hosts_and_knows_their_other_addresses() {
        for (link, host, name) in [
            ("https://db.tt/abc", Host::Dropbox, "Dropbox"),
            (
                "https://pixeldrain.com/api/file/abc",
                Host::Pixeldrain,
                "Pixeldrain",
            ),
            (
                "https://drive.usercontent.google.com/download?id=1AbCdEfGhIjK",
                Host::Drive,
                "Google Drive",
            ),
            (
                "https://docs.google.com/file/d/1AbCdEfGhIjK/edit",
                Host::Drive,
                "Google Drive",
            ),
            (
                "https://mediafire.com/view/abc/a.png",
                Host::Mediafire,
                "MediaFire",
            ),
            ("https://mega.io/#!a!b", Host::Mega, "Mega"),
            ("http://example.com/a/b.ZIP", Host::Direct, "Direct"),
        ] {
            assert_eq!(detect(link), Some(host), "{link}");
            assert_eq!(host.name(), name);
        }
        // A share page without what names the share, or too short an id.
        for link in [
            "https://mega.nz/file/abc",
            "https://drive.google.com/uc?id=short",
            "https://drive.google.com/uc?export=download",
            "https://pixeldrain.com/about",
            // (It refuses programs: its links are for the browser.)
            "https://gofile.io/d/abc",
            "https://mediafire.com/folder/abc",
            "ftp://files.catbox.moe/a.zip",
            "not a link",
        ] {
            assert_eq!(detect(link), None, "{link}");
        }
    }

    #[tokio::test]
    async fn plain_files_and_dropbox_need_no_request() {
        let cancel = CancellationToken::new();
        // A client that could reach nothing.
        let http = crate::net::http::blocked_client();
        let found = resolve(&http, "https://files.catbox.moe/my%20set.zip", &cancel)
            .await
            .unwrap();
        assert_eq!(found[0].name, "my set.zip");
        assert_eq!(found[0].url, "https://files.catbox.moe/my%20set.zip");
        let bare = resolve(&http, "https://catbox.moe", &cancel).await.unwrap();
        assert_eq!(bare[0].name, "download");
        let shared = resolve(&http, "https://www.dropbox.com/sh/x/y?raw=1", &cancel)
            .await
            .unwrap();
        assert_eq!(shared[0].url, "https://www.dropbox.com/sh/x/y?dl=1");
        assert_eq!(shared[0].name, "y.zip");
        for link in ["https://twitter.com/x", "nonsense"] {
            assert_eq!(
                resolve(&http, link, &cancel).await,
                Err(HostError::Unsupported),
                "{link}"
            );
        }
    }

    #[tokio::test]
    async fn a_host_asked_about_the_wrong_link_refuses_it() {
        let cancel = CancellationToken::new();
        let http = client();
        let url = Url::parse("https://example.com/nothing").unwrap();
        let unsupported = Err(HostError::Unsupported);
        assert_eq!(
            pixeldrain(&ORIGINS, &http, &url, &cancel).await,
            unsupported
        );
        assert_eq!(drive(&ORIGINS, &http, &url, &cancel).await, unsupported);
    }

    #[test]
    fn reads_names_the_server_cannot_spell() {
        assert_eq!(
            disposition_name("attachment; filename*=UTF-8''%FF%FE"),
            None
        );
        assert_eq!(disposition_name("inline"), None);
    }

    #[test]
    fn finds_the_links_of_outside_hosts_in_pasted_text() {
        let text = "Here: https://mega.nz/folder/AbCd#k-_ and mega.nz/#P!abc, \
            (https://drive.google.com/drive/folders/1AbCdEfGhIjK?usp=sharing). \
            www.dropbox.com/scl/fi/x/a.zip?dl=0 https://example.com/pack.zip \
            https://mega.nz/folder/AbCd#k-_ https://twitter.com/x \
            https://pawchive.pw/data/a.zip http://127.0.0.1/a.zip";
        assert_eq!(
            share_links(text),
            [
                "https://mega.nz/folder/AbCd#k-_",
                "https://mega.nz/#P!abc",
                "https://drive.google.com/drive/folders/1AbCdEfGhIjK?usp=sharing",
                "https://www.dropbox.com/scl/fi/x/a.zip?dl=0",
                "https://example.com/pack.zip",
            ]
        );
        assert!(share_links("plain words").is_empty());
    }

    #[tokio::test]
    async fn pixeldrain_files_and_lists() {
        let server = MockServer::start().await;
        serves(
            &server,
            "/api/file/one/info",
            200,
            r#"{"name":"a.zip","size":7}"#,
        )
        .await;
        serves(&server, "/api/file/bare/info", 200, "{}").await;
        serves(
            &server,
            "/api/list/set",
            200,
            r#"{"title":"Pack","files":[{"id":"f1","name":"1.png","size":3},{"name":"no id"},{"id":"f2"}]}"#,
        )
        .await;
        serves(&server, "/api/list/none", 200, "{}").await;
        let one = files_of(&server, "https://pixeldrain.com/u/one")
            .await
            .unwrap();
        assert_eq!((one[0].name.as_str(), one[0].size), ("a.zip", Some(7)));
        assert_eq!(one[0].url, "https://pixeldrain.com/api/file/one?download");
        let bare = files_of(&server, "https://pixeldrain.com/u/bare")
            .await
            .unwrap();
        assert_eq!((bare[0].name.as_str(), bare[0].size), ("bare", None));
        let set = files_of(&server, "https://pixeldrain.com/l/set")
            .await
            .unwrap();
        assert_eq!(names(&set), ["/1.png", "/f2"]);
        assert_eq!(set[0].url, "https://pixeldrain.com/api/file/f1?download");
        assert_eq!(set[0].size, Some(3));
        let whole = listed(&server, "https://pixeldrain.com/l/set")
            .await
            .unwrap();
        assert_eq!((whole.title.as_deref(), whole.cut), (Some("Pack"), false));
        let none = files_of(&server, "https://pixeldrain.com/l/none").await;
        assert_eq!(none, Ok(vec![]));
    }

    #[tokio::test]
    async fn an_answer_without_an_end_is_not_kept_in_memory() {
        let server = MockServer::start().await;
        let endless = " ".repeat(LONGEST_ANSWER + 1);
        serves(&server, "/api/list/long", 200, &endless).await;
        let found = files_of(&server, "https://pixeldrain.com/l/long").await;
        assert_eq!(found, Err(HostError::Refused("unexpected answer".into())));
    }

    #[tokio::test]
    async fn says_what_a_host_answered() {
        let server = MockServer::start().await;
        for (id, status, body) in [
            ("gone", 404, ""),
            ("removed", 410, ""),
            ("broken", 500, ""),
            ("page", 200, "<html>"),
        ] {
            serves(&server, &format!("/api/file/{id}/info"), status, body).await;
            serves(&server, &format!("/api/list/{id}"), status, body).await;
        }
        for (id, error) in [
            ("gone", HostError::NotFound),
            ("removed", HostError::NotFound),
            ("broken", HostError::Refused("HTTP 500".into())),
            ("page", HostError::Refused("unexpected answer".into())),
        ] {
            for kind in ["u", "l"] {
                let link = format!("https://pixeldrain.com/{kind}/{id}");
                assert_eq!(files_of(&server, &link).await, Err(error.clone()), "{link}");
            }
        }
    }

    /// A server that sends the start of an answer and then closes, or with
    /// `hold` keeps the connection open and says no more.
    async fn half_answers(hold: bool) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                tokio::spawn(async move {
                    let mut buffer = [0u8; 2048];
                    let _ = stream.read(&mut buffer).await;
                    let start = b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n{\"a\"";
                    let _ = stream.write_all(start).await;
                    if hold {
                        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    }
                });
            }
        });
        url
    }

    #[tokio::test]
    async fn a_lost_or_cancelled_request_is_told_apart() {
        let http = client();
        let cancel = CancellationToken::new();
        let cut = half_answers(false).await;
        let answer = text(http.get(&cut), &cancel).await;
        assert!(matches!(answer, Err(HostError::Network(_))), "{answer:?}");
        // Nothing listens on port 0.
        let answer = text(http.get("http://127.0.0.1:0"), &cancel).await;
        assert!(matches!(answer, Err(HostError::Network(_))), "{answer:?}");

        // Stopped while the rest of the answer is awaited.
        let stuck = half_answers(true).await;
        let stop = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            stop.cancel();
        });
        assert_eq!(
            text(http.get(&stuck), &cancel).await,
            Err(HostError::Cancelled)
        );
        // And before anything came.
        assert_eq!(
            text(http.get(&stuck), &cancel).await,
            Err(HostError::Cancelled)
        );
    }

    fn entry(kind: &str, id: &str, name: &str) -> String {
        format!(
            r#"<a href="https://drive.google.com/{kind}/{id}"><div class="flip-entry-title">{name}</div></a>"#
        )
    }

    async fn drive_folder(server: &MockServer, id: &str, body: String) {
        Mock::given(path("/embeddedfolderview"))
            .and(query_param("id", id))
            .respond_with(ResponseTemplate::new(200).set_body_string(body))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn walks_a_drive_folder_to_a_limited_depth_and_says_when_it_stops() {
        let server = MockServer::start().await;
        let deepest = usize::from(DEEPEST);
        // Folders inside folders, a file in each.
        for i in 0..=deepest + 1 {
            let mut inside = entry(
                "drive/folders",
                &format!("folder{:04}", i + 1),
                &format!("d{}", i + 1),
            );
            if i == deepest + 1 {
                inside.clear();
            }
            let file = entry("file/d", &format!("file{i}"), &format!("{i}.png"));
            let title = "<title>Set &amp; more</title>";
            let body = format!("{title}{file}{inside}");
            drive_folder(&server, &format!("folder{i:04}"), body).await;
        }
        let link = "https://drive.google.com/drive/folders/folder0000";
        let found = listed(&server, link).await.unwrap();
        assert_eq!(found.title.as_deref(), Some("Set & more"));
        assert_eq!(found.files.len(), deepest + 1);
        assert!(found.cut, "what is deeper was left out, and that is said");
        assert_eq!(found.files[1].folder, "d1");
        assert_eq!(found.files[1].id, "file1");
        assert!(found.files[0].url.contains("download?id=file0&"));
        // From one level further down all of it is within reach.
        let link = "https://drive.google.com/drive/folders/folder0001";
        let all = listed(&server, link).await.unwrap();
        assert!(!all.cut);
        assert_eq!(all.files.len(), deepest + 1);
    }

    #[tokio::test]
    async fn a_huge_drive_folder_stops_at_the_most_and_says_so() {
        let server = MockServer::start().await;
        let body: String = (0..=MOST_FILES)
            .map(|i| entry("file/d", &format!("f{i}"), "x.png"))
            .collect();
        drive_folder(&server, "folder0000", body).await;
        let link = "https://drive.google.com/drive/folders/folder0000";
        let found = listed(&server, link).await.unwrap();
        assert_eq!((found.files.len(), found.cut), (MOST_FILES, true));
        // A single file is not looked up at all.
        let one = files_of(&server, "https://drive.google.com/file/d/1AbCdEfGhIjK")
            .await
            .unwrap();
        assert_eq!(one[0].name, "");
        assert_eq!(one[0].id, "1AbCdEfGhIjK");
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        let gone = "https://drive.google.com/drive/folders/folder9999";
        assert_eq!(files_of(&server, gone).await, Err(HostError::NotFound));
    }

    #[tokio::test]
    async fn folders_without_end_are_not_followed_for_ever() {
        let server = MockServer::start().await;
        // Every folder has two inside: more than will ever be asked for.
        let body = entry("drive/folders", "folderAAAAAA", "a")
            + &entry("drive/folders", "folderBBBBBB", "b");
        serves(&server, "/embeddedfolderview", 200, &body).await;
        let link = "https://drive.google.com/drive/folders/folder0000";
        let found = listed(&server, link).await.unwrap();
        assert!(found.cut);
        let asked = server.received_requests().await.unwrap().len();
        assert_eq!(asked, MOST_FOLDERS as usize);
    }

    /// A folder that shows nothing to who is not signed in is no empty one.
    #[tokio::test]
    async fn a_private_drive_folder_is_said_to_be() {
        let server = MockServer::start().await;
        let inner = entry("file/d", "file1234567", "a.png")
            + &entry("drive/folders", "closed00000", "Closed");
        drive_folder(&server, "folder0000", inner).await;
        drive_folder(&server, "nothing0000", "<html>Sign in</html>".into()).await;
        for (id, status) in [("closed00000", 403), ("denied00000", 401)] {
            Mock::given(path("/embeddedfolderview"))
                .and(query_param("id", id))
                .respond_with(ResponseTemplate::new(status))
                .mount(&server)
                .await;
        }
        let of = |id: &str| format!("https://drive.google.com/drive/folders/{id}");
        for id in ["nothing0000", "denied00000"] {
            let found = listed(&server, &of(id)).await;
            assert_eq!(found, Err(HostError::Private), "{id}");
        }
        // One folder inside that is closed: the rest comes, and it is said.
        let found = listed(&server, &of("folder0000")).await.unwrap();
        assert_eq!((found.files.len(), found.cut), (1, true));
        // Sent to the sign-in page. (The local server is the proxy, so it
        // answers for Google.)
        let server = MockServer::start().await;
        Mock::given(path("/embeddedfolderview"))
            .respond_with(
                ResponseTemplate::new(302)
                    .insert_header("location", "http://accounts.google.com/signin"),
            )
            .mount(&server)
            .await;
        serves(&server, "/signin", 200, "<html>Sign in</html>").await;
        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(server.uri()).unwrap())
            .build()
            .unwrap();
        let at = local("http://drive.google.com");
        let cancel = CancellationToken::new();
        let found = list_at(&at, &http, &of("folder0000"), &cancel).await;
        assert_eq!(found, Err(HostError::Private));
    }

    /// Old shares open only with the key their link carries, in the folder
    /// listing too.
    #[tokio::test]
    async fn carries_the_resource_key_of_an_old_drive_link() {
        use wiremock::matchers::{query_param, query_param_is_missing};
        let server = MockServer::start().await;
        let link =
            "https://drive.google.com/file/d/1AbCdEfGhIjK/view?usp=sharing&resourcekey=0-a_B";
        let file = files_of(&server, link).await.unwrap();
        assert_eq!(
            file[0].url,
            "https://drive.usercontent.google.com/download?id=1AbCdEfGhIjK&export=download&confirm=t&resourcekey=0-a_B"
        );
        // Anything that is no key is not put into an address.
        for odd in ["0-a%26id%3Dx", "a%20b", ""] {
            let link = format!("https://drive.google.com/uc?id=1AbCdEfGhIjK&resourcekey={odd}");
            let file = files_of(&server, &link).await.unwrap();
            assert!(file[0].url.ends_with("&confirm=t"), "{odd}");
        }
        let entry = |href: &str, name: &str| {
            format!(r#"<a href="{href}"><div class="flip-entry-title">{name}</div></a>"#)
        };
        let listed = [
            entry(
                "https://drive.google.com/file/d/2AbCdEfGhIjK/view?usp=drive_web&amp;resourcekey=0-file",
                "a.png",
            ),
            entry(
                "https://drive.google.com/drive/folders/1SubfolderId?resourcekey=0-sub",
                "Sub",
            ),
        ];
        let inner = entry("https://drive.google.com/file/d/3AbCdEfGhIjK/view", "b.png");
        for (id, key, body) in [
            ("folder1234", "0-top", listed.concat()),
            ("1SubfolderId", "0-sub", inner),
        ] {
            Mock::given(query_param("id", id))
                .and(query_param("resourcekey", key))
                .respond_with(ResponseTemplate::new(200).set_body_string(body))
                .mount(&server)
                .await;
        }
        let link = "https://drive.google.com/drive/folders/folder1234?resourcekey=0-top";
        let found = files_of(&server, link).await.unwrap();
        assert_eq!(names(&found), ["/a.png", "Sub/b.png"]);
        assert!(found[0].url.ends_with("&resourcekey=0-file"));
        assert!(found[1].url.ends_with("&confirm=t"));
        // A link without one asks as before.
        Mock::given(query_param("id", "folder5678"))
            .and(query_param_is_missing("resourcekey"))
            .respond_with(ResponseTemplate::new(200))
            .mount(&server)
            .await;
        let link = "https://drive.google.com/drive/folders/folder5678";
        assert_eq!(files_of(&server, link).await, Err(HostError::Private));
    }

    #[tokio::test]
    async fn google_documents_come_as_office_files() {
        let id = "1AbCdEfGhIjK";
        for (kind, how) in [
            ("document", "export?format=docx"),
            ("spreadsheets", "export?format=xlsx"),
            ("presentation", "export/pptx"),
        ] {
            let link = format!("https://docs.google.com/{kind}/u/0/d/{id}/edit?usp=sharing");
            assert_eq!(detect(&link), Some(Host::Drive));
            let server = MockServer::start().await;
            let found = files_of(&server, &link).await.unwrap();
            assert_eq!(names(&found), ["/"]);
            let export = format!("https://docs.google.com/{kind}/d/{id}/{how}");
            assert_eq!(found[0].url, export);
        }
        assert_eq!(
            detect("https://docs.google.com/forms/d/1AbCdEfGhIjK/edit"),
            None
        );
        let entry = |href: &str, name: &str| {
            format!(
                r#"<a href="{href}" target="_blank"><div class="flip-entry-title">{name}</div></a>"#
            )
        };
        let html = [
            entry(
                "https://docs.google.com/document/d/1AbCdEfGhIjK/edit",
                "Notes",
            ),
            entry("https://docs.google.com/forms/d/1AbCdEfGhIjK/edit", "Poll"),
            entry("https://drive.google.com/file/d/2AbCdEfGhIjK/view", "a.png"),
        ]
        .concat();
        let server = MockServer::start().await;
        serves(&server, "/embeddedfolderview", 200, &html).await;
        let folder = "https://drive.google.com/drive/folders/folder1234";
        let found = files_of(&server, folder).await.unwrap();
        assert_eq!(names(&found), ["/Notes.docx", "/a.png"]);
    }

    #[tokio::test]
    async fn reads_the_download_button_of_mediafire() {
        let server = MockServer::start().await;
        let button = r#"<a id="downloadButton" class="x" href="https://download1.mediafire.com/k/C.+Valley+1.1.zip">"#;
        serves(&server, "/file/a/x/file", 200, button).await;
        // A page asked for without encryption has such a link.
        let other = r#"<a href="http://download2.mediafire.com/k/b.zip?a=1&amp;b=2">get</a>"#;
        serves(&server, "/file/b/x/file", 200, other).await;
        let odd = r#"<a id="downloadButton" href="https://download:nope/c.zip">"#;
        serves(&server, "/file/c/x/file", 200, odd).await;
        serves(&server, "/file/d/x/file", 200, "<p>removed</p>").await;
        // The local server is the proxy, so it answers for mediafire.com.
        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(server.uri()).unwrap())
            .build()
            .unwrap();
        let cancel = CancellationToken::new();
        let link = |id: &str| format!("http://www.mediafire.com/file/{id}/x/file");
        let found = resolve(&http, &link("a"), &cancel).await.unwrap();
        assert_eq!(found[0].name, "C. Valley 1.1.zip");
        assert!(found[0].guessed_name);
        assert_eq!(
            found[0].url,
            "https://download1.mediafire.com/k/C.+Valley+1.1.zip"
        );
        let found = resolve(&http, &link("b"), &cancel).await.unwrap();
        assert_eq!(
            found[0].url,
            "https://download2.mediafire.com/k/b.zip?a=1&b=2"
        );
        let found = resolve(&http, &link("c"), &cancel).await.unwrap();
        assert_eq!(found[0].name, "download");
        assert_eq!(
            resolve(&http, &link("d"), &cancel).await,
            Err(HostError::NotFound)
        );
        assert_eq!(
            resolve(&http, &link("e"), &cancel).await,
            Err(HostError::NotFound)
        );
    }

    #[tokio::test]
    async fn a_mega_link_goes_to_mega() {
        let server = MockServer::start().await;
        serves(&server, "/", 200, "[-9]").await;
        let key = "A".repeat(43);
        let link = format!("https://mega.nz/file/abc#{key}");
        assert_eq!(files_of(&server, &link).await, Err(HostError::NotFound));
        assert_eq!(listed(&server, &link).await, Err(HostError::NotFound));
    }
}
