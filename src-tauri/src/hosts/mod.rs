//! Downloads from the file hosts creators share links to: Mega, Google Drive,
//! Dropbox, Pixeldrain, GoFile, MediaFire and plain file links.
//!
//! `resolve` turns a share link into the files behind it (a folder link
//! gives many); each comes with a direct URL, and Mega files with the key to
//! decrypt them, which never leaves this computer.

pub mod mega;

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::pawchive::client::describe;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Host {
    Mega,
    Drive,
    Dropbox,
    Pixeldrain,
    Gofile,
    Mediafire,
    /// A link straight to a file (catbox and similar).
    Direct,
}

impl Host {
    pub fn name(self) -> &'static str {
        match self {
            Host::Mega => "Mega",
            Host::Drive => "Google Drive",
            Host::Dropbox => "Dropbox",
            Host::Pixeldrain => "Pixeldrain",
            Host::Gofile => "GoFile",
            Host::Mediafire => "MediaFire",
            Host::Direct => "Direct",
        }
    }
}

/// One file behind a share link.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostFile {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub size: Option<u64>,
    /// Sub-folder inside a shared folder ("" at the top).
    #[serde(default)]
    pub folder: String,
    /// Extra request headers (GoFile needs its token as a cookie).
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    /// Mega's file key and nonce, to decrypt the download.
    #[serde(default)]
    pub mega: Option<mega::FileKey>,
    /// The name is only guessed from the link: the name the server gives
    /// with the file (Content-Disposition) is used when there is one.
    #[serde(default)]
    pub guessed_name: bool,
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
    /// A folder with a password the post does not give: trying again cannot
    /// help either.
    #[error("the folder needs a password that the post does not give")]
    Locked,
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

static FILE_EXT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\.(zip|rar|7z|png|jpe?g|gif|webp|mp4|webm|mkv|mov|mp3|wav|flac|pdf|psd|clip|txt)$",
    )
    .unwrap()
});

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
    if in_domain("gofile.io") {
        return gofile_code(&url).map(|_| Host::Gofile);
    }
    if in_domain("mediafire.com") && (path.contains("/file/") || path.contains("/view/")) {
        return Some(Host::Mediafire);
    }
    if in_domain("catbox.moe") || FILE_EXT_RE.is_match(path) {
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

fn gofile_code(url: &Url) -> Option<String> {
    let parts: Vec<&str> = url.path().split('/').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        ["d", code, ..] => Some(code.to_string()),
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

async fn text(
    request: reqwest::RequestBuilder,
    cancel: &CancellationToken,
) -> Result<String, HostError> {
    let response = send(request, cancel).await?;
    tokio::select! {
        r = response.text() => r.map_err(|e| HostError::Network(describe(&e))),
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
    gofile_api: &'a str,
    mega_api: &'a str,
}

const ORIGINS: Origins<'static> = Origins {
    pixeldrain: "https://pixeldrain.com",
    drive: "https://drive.google.com",
    gofile_api: "https://api.gofile.io",
    mega_api: mega::API,
};

/// The files behind a share link.
pub async fn resolve(
    http: &reqwest::Client,
    link: &str,
    passwords: &[String],
    cancel: &CancellationToken,
) -> Result<Vec<HostFile>, HostError> {
    resolve_at(&ORIGINS, http, link, passwords, cancel).await
}

async fn resolve_at(
    at: &Origins<'_>,
    http: &reqwest::Client,
    link: &str,
    passwords: &[String],
    cancel: &CancellationToken,
) -> Result<Vec<HostFile>, HostError> {
    let url = Url::parse(link).map_err(|_| HostError::Unsupported)?;
    let host = detect(link).ok_or(HostError::Unsupported)?;
    match host {
        Host::Mega => mega::resolve_at(at.mega_api, http, link, cancel).await,
        Host::Drive => drive(at, http, &url, cancel).await,
        Host::Dropbox => Ok(vec![dropbox(&url)]),
        Host::Pixeldrain => pixeldrain(at, http, &url, cancel).await,
        Host::Gofile => gofile(at, http, &url, passwords, cancel).await,
        Host::Mediafire => mediafire(http, &url, cancel).await,
        Host::Direct => Ok(vec![HostFile {
            name: last_segment(&url),
            url: link.to_string(),
            size: None,
            folder: String::new(),
            headers: vec![],
            mega: None,
            guessed_name: false,
        }]),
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
        name,
        url: direct.to_string(),
        size: None,
        folder: String::new(),
        headers: vec![],
        mega: None,
        guessed_name: is_folder,
    }
}

async fn pixeldrain(
    at: &Origins<'_>,
    http: &reqwest::Client,
    url: &Url,
    cancel: &CancellationToken,
) -> Result<Vec<HostFile>, HostError> {
    let (is_list, id) = pixeldrain_id(url).ok_or(HostError::Unsupported)?;
    let file = |id: &str, name: &str, size: Option<u64>| HostFile {
        name: name.to_string(),
        url: format!("https://pixeldrain.com/api/file/{id}?download"),
        size,
        folder: String::new(),
        headers: vec![],
        mega: None,
        guessed_name: false,
    };
    if is_list {
        let v = json(http.get(format!("{}/api/list/{id}", at.pixeldrain)), cancel).await?;
        let files = v["files"].as_array().cloned().unwrap_or_default();
        return Ok(files
            .iter()
            .filter_map(|f| {
                let id = f["id"].as_str()?;
                Some(file(
                    id,
                    f["name"].as_str().unwrap_or(id),
                    f["size"].as_u64(),
                ))
            })
            .collect());
    }
    let info = json(
        http.get(format!("{}/api/file/{id}/info", at.pixeldrain)),
        cancel,
    )
    .await?;
    Ok(vec![file(
        &id,
        info["name"].as_str().unwrap_or(&id),
        info["size"].as_u64(),
    )])
}

/// A share with more files than this is cut there.
const MOST_FILES: usize = 2000;

async fn drive(
    at: &Origins<'_>,
    http: &reqwest::Client,
    url: &Url,
    cancel: &CancellationToken,
) -> Result<Vec<HostFile>, HostError> {
    if let Some(id) = drive_file_id(url) {
        return Ok(vec![drive_file(&id, None, "")]);
    }
    if let Some((export, _)) = google_doc(url.as_str()) {
        let mut doc = drive_file("", None, "");
        doc.url = export;
        return Ok(vec![doc]);
    }
    let folder = drive_folder_id(url).ok_or(HostError::Unsupported)?;
    let mut out = Vec::new();
    let mut queue = vec![(folder, String::new(), 0u8)];
    while let Some((id, path, depth)) = queue.pop() {
        let html = text(
            http.get(format!("{}/embeddedfolderview?id={id}", at.drive)),
            cancel,
        )
        .await?;
        for entry in drive_folder_entries(&html) {
            match entry {
                DriveEntry::File { id, name } => out.push(drive_file(&id, Some(name), &path)),
                DriveEntry::Doc { url, name } => {
                    let mut doc = drive_file("", Some(name), &path);
                    doc.url = url;
                    out.push(doc);
                }
                DriveEntry::Folder { id, name } if depth < 4 => {
                    let sub = if path.is_empty() {
                        name
                    } else {
                        format!("{path}/{name}")
                    };
                    queue.push((id, sub, depth + 1));
                }
                DriveEntry::Folder { .. } => {}
            }
            if out.len() >= MOST_FILES {
                return Ok(out);
            }
        }
    }
    Ok(out)
}

fn drive_file(id: &str, name: Option<String>, folder: &str) -> HostFile {
    HostFile {
        // Named from the server's answer when the listing did not say.
        name: name.unwrap_or_default(),
        // confirm=t skips the "cannot scan for viruses" page of large files.
        url: format!(
            "https://drive.usercontent.google.com/download?id={id}&export=download&confirm=t"
        ),
        size: None,
        folder: folder.to_string(),
        headers: vec![],
        mega: None,
        guessed_name: false,
    }
}

#[derive(Debug, PartialEq)]
enum DriveEntry {
    File { id: String, name: String },
    Doc { url: String, name: String },
    Folder { id: String, name: String },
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
            match (c.get(2).map(|kind| kind.as_str()), id) {
                (Some("file/d"), Some(id)) => Some(DriveEntry::File { id, name }),
                (Some(_), Some(id)) => Some(DriveEntry::Folder { id, name }),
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

/// What GoFile's own page works out for its requests (its `wt.obf.js`), a new
/// one every four hours. It is made of the browser's name, so the request must
/// come with the same one.
fn gofile_page_token(browser: &str, account: &str, now: u64) -> String {
    const SALT: &str = "5d4f7g8sd45fsd";
    let period = now / 14_400;
    let parts = format!("{browser}::{GOFILE_LANGUAGE}::{account}::{period}::{SALT}");
    hex::encode(Sha256::digest(parts))
}

const GOFILE_LANGUAGE: &str = "en-US";
/// Each is a question to GoFile; a post seldom gives more than one.
const MOST_PASSWORDS: usize = 5;

/// One page of a folder. `Locked` when it wants a password, or another one.
async fn gofile_page(
    at: &Origins<'_>,
    http: &reqwest::Client,
    account: &str,
    (id, page): (&str, u32),
    password: Option<&String>,
    cancel: &CancellationToken,
) -> Result<serde_json::Value, HostError> {
    let browser = crate::net::http::user_agent();
    let now = std::time::UNIX_EPOCH
        .elapsed()
        .unwrap_or_default()
        .as_secs();
    let mut request = http
        .get(format!("{}/contents/{id}", at.gofile_api))
        .query(&[("page", page), ("pageSize", 1000), ("sortDirection", 1)])
        .query(&[("sortField", "name")])
        .bearer_auth(account)
        .header("Origin", "https://gofile.io")
        .header("Referer", "https://gofile.io/")
        .header("X-BL", GOFILE_LANGUAGE)
        .header("X-Website-Token", gofile_page_token(&browser, account, now))
        .header(reqwest::header::USER_AGENT, browser);
    if let Some(password) = password {
        request = request.query(&[("password", hex::encode(Sha256::digest(password)))]);
    }
    let v = json(request, cancel).await?;
    match v["status"].as_str() {
        Some("ok") => {}
        Some("error-notFound") => return Err(HostError::NotFound),
        Some(s) if s.starts_with("error-password") => return Err(HostError::Locked),
        Some(other) => return Err(HostError::Refused(other.to_string())),
        None => return Err(HostError::Refused("unexpected answer".into())),
    }
    if v["data"]["canAccess"] != false {
        return Ok(v);
    }
    match v["data"]["passwordStatus"].as_str() {
        Some("passwordRequired" | "passwordWrong") => Err(HostError::Locked),
        _ => Err(HostError::NotFound),
    }
}

async fn gofile(
    at: &Origins<'_>,
    http: &reqwest::Client,
    url: &Url,
    passwords: &[String],
    cancel: &CancellationToken,
) -> Result<Vec<HostFile>, HostError> {
    let code = gofile_code(url).ok_or(HostError::Unsupported)?;
    // A guest account, as the website itself makes for every visitor.
    let account = json(http.post(format!("{}/accounts", at.gofile_api)), cancel).await?;
    let token = account["data"]["token"]
        .as_str()
        .ok_or_else(|| HostError::Refused("no guest account".into()))?
        .to_string();
    let mut out = Vec::new();
    // The one that opened a folder is likely the one of the folders in it.
    let mut key: Option<&String> = None;
    let mut queue = vec![(code, String::new(), 0u8)];
    while let Some((id, path, depth)) = queue.pop() {
        let mut page = 1;
        loop {
            let ask = |key| gofile_page(at, http, &token, (&id, page), key, cancel);
            let mut answer = ask(key).await;
            for password in passwords.iter().take(MOST_PASSWORDS) {
                if answer != Err(HostError::Locked) {
                    break;
                }
                key = Some(password);
                answer = ask(key).await;
            }
            let v = answer?;
            let data = &v["data"];
            if data["type"] == "file" {
                children_push(&mut out, data, &path, &token);
            }
            for child in data["children"]
                .as_object()
                .into_iter()
                .flat_map(|c| c.values())
            {
                match (child["type"].as_str(), child["id"].as_str()) {
                    (Some("file"), _) => children_push(&mut out, child, &path, &token),
                    (Some("folder"), Some(id)) if depth < 4 => {
                        let name = child["name"].as_str().unwrap_or("folder");
                        let sub = if path.is_empty() {
                            name.to_string()
                        } else {
                            format!("{path}/{name}")
                        };
                        queue.push((id.to_string(), sub, depth + 1));
                    }
                    _ => {}
                }
            }
            if out.len() >= MOST_FILES {
                return Ok(out);
            }
            let empty = data["children"].as_object().is_none_or(|c| c.is_empty());
            if empty || v["metadata"]["hasNextPage"] != true {
                break;
            }
            page += 1;
        }
    }
    Ok(out)
}

fn children_push(out: &mut Vec<HostFile>, f: &serde_json::Value, path: &str, token: &str) {
    if let Some(link) = f["link"].as_str() {
        out.push(HostFile {
            name: f["name"].as_str().unwrap_or("file").to_string(),
            url: link.to_string(),
            size: f["size"].as_u64(),
            folder: path.to_string(),
            headers: vec![("Cookie".into(), format!("accountToken={token}"))],
            mega: None,
            guessed_name: false,
        });
    }
}

async fn mediafire(
    http: &reqwest::Client,
    url: &Url,
    cancel: &CancellationToken,
) -> Result<Vec<HostFile>, HostError> {
    let html = text(http.get(url.as_str()), cancel).await?;
    static BUTTON_RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?s)id="downloadButton"[^>]*href="(https://download[^"]+)""#).unwrap()
    });
    static BUTTON_RE2: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"href="(https://download\d*\.mediafire\.com/[^"]+)""#).unwrap()
    });
    let link = BUTTON_RE
        .captures(&html)
        .or_else(|| BUTTON_RE2.captures(&html))
        .map(|c| html_unescape(&c[1]))
        .ok_or(HostError::NotFound)?;
    // The download address writes spaces as '+' ("C.+Valley+1.1.zip"): a
    // guess only, the name MediaFire gives with the file comes first.
    let name = Url::parse(&link)
        .map(|u| last_segment(&u).replace('+', " "))
        .unwrap_or_else(|_| "download".into());
    Ok(vec![HostFile {
        name,
        url: link,
        size: None,
        folder: String::new(),
        headers: vec![],
        mega: None,
        guessed_name: true,
    }])
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(detect("https://gofile.io/d/AbC123"), Some(Host::Gofile));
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
                    id: "1FileIdAAAA".into(),
                    name: "a & b.png".into()
                },
                DriveEntry::Folder {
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

    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Every host's API played by one local server.
    fn local(base: &str) -> Origins<'_> {
        Origins {
            pixeldrain: base,
            drive: base,
            gofile_api: base,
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

    async fn files_of(server: &MockServer, link: &str) -> Result<Vec<HostFile>, HostError> {
        let cancel = CancellationToken::new();
        resolve_at(&local(&server.uri()), &client(), link, &[], &cancel).await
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
            ("https://www.gofile.io/d/abc", Host::Gofile, "GoFile"),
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
            "https://gofile.io/premium",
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
        let found = resolve(&http, "https://files.catbox.moe/my%20set.zip", &[], &cancel)
            .await
            .unwrap();
        assert_eq!(found[0].name, "my set.zip");
        assert_eq!(found[0].url, "https://files.catbox.moe/my%20set.zip");
        let bare = resolve(&http, "https://catbox.moe", &[], &cancel)
            .await
            .unwrap();
        assert_eq!(bare[0].name, "download");
        let shared = resolve(&http, "https://www.dropbox.com/sh/x/y?raw=1", &[], &cancel)
            .await
            .unwrap();
        assert_eq!(shared[0].url, "https://www.dropbox.com/sh/x/y?dl=1");
        assert_eq!(shared[0].name, "y.zip");
        for link in ["https://twitter.com/x", "nonsense"] {
            assert_eq!(
                resolve(&http, link, &[], &cancel).await,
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
        assert_eq!(
            gofile(&ORIGINS, &http, &url, &[], &cancel).await,
            unsupported
        );
    }

    #[test]
    fn reads_names_the_server_cannot_spell() {
        assert_eq!(
            disposition_name("attachment; filename*=UTF-8''%FF%FE"),
            None
        );
        assert_eq!(disposition_name("inline"), None);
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
            r#"{"files":[{"id":"f1","name":"1.png","size":3},{"name":"no id"},{"id":"f2"}]}"#,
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
        let none = files_of(&server, "https://pixeldrain.com/l/none").await;
        assert_eq!(none, Ok(vec![]));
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
    async fn walks_a_drive_folder_to_a_limited_depth() {
        let server = MockServer::start().await;
        // Folders inside folders, six deep, a file in each.
        for i in 0..6 {
            let body = entry("file/d", &format!("file{i}"), &format!("{i}.png"))
                + &entry(
                    "drive/folders",
                    &format!("folder000{}", i + 1),
                    &format!("d{}", i + 1),
                );
            drive_folder(&server, &format!("folder000{i}"), body).await;
        }
        let found = files_of(&server, "https://drive.google.com/drive/folders/folder0000")
            .await
            .unwrap();
        assert_eq!(
            names(&found),
            [
                "/0.png",
                "d1/1.png",
                "d1/d2/2.png",
                "d1/d2/d3/3.png",
                "d1/d2/d3/d4/4.png"
            ]
        );
        assert!(found[0].url.contains("download?id=file0&"));
    }

    #[tokio::test]
    async fn a_huge_drive_folder_stops_at_two_thousand_files() {
        let server = MockServer::start().await;
        let body: String = (0..2001)
            .map(|i| entry("file/d", &format!("f{i}"), "x.png"))
            .collect();
        drive_folder(&server, "folder0000", body).await;
        let link = "https://drive.google.com/drive/folders/folder0000";
        assert_eq!(files_of(&server, link).await.unwrap().len(), 2000);
        // A single file is not looked up at all.
        let one = files_of(&server, "https://drive.google.com/file/d/1AbCdEfGhIjK")
            .await
            .unwrap();
        assert_eq!(one[0].name, "");
        assert_eq!(server.received_requests().await.unwrap().len(), 1);
        let gone = "https://drive.google.com/drive/folders/folder9999";
        assert_eq!(files_of(&server, gone).await, Err(HostError::NotFound));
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

    /// GoFile's guest account.
    async fn gofile_site() -> MockServer {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/accounts"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"data":{"token":"tk"}}"#))
            .mount(&server)
            .await;
        server
    }

    /// Answers like GoFile: only to what comes as from its own page.
    async fn gofile_folder(server: &MockServer, id: &str, page: &str, body: serde_json::Value) {
        let browser = crate::net::http::user_agent();
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
        for at in [now, now + 5] {
            let token = gofile_page_token(&browser, "tk", at);
            Mock::given(path(format!("/contents/{id}")))
                .and(query_param("page", page))
                .and(header("authorization", "Bearer tk"))
                .and(header("x-website-token", token.as_str()))
                .and(header("user-agent", browser.as_str()))
                .respond_with(ResponseTemplate::new(200).set_body_json(body.clone()))
                .mount(server)
                .await;
        }
    }

    #[test]
    fn works_out_the_token_of_gofiles_page() {
        let token = |now| gofile_page_token("Mozilla/5.0", "tk", now);
        // (Worked out once with another program.)
        assert_eq!(
            token(14_400 * 3),
            "cee9dd8da88302f6178c18562caadae2eae76920c71f67dffc57c15b5408ae75"
        );
        assert_eq!(token(14_400 * 3), token(14_400 * 4 - 1));
        assert_ne!(token(14_400 * 3), token(14_400 * 4));
    }

    #[tokio::test]
    async fn walks_a_gofile_folder_with_the_guest_token() {
        let server = gofile_site().await;
        let folder =
            |id: &str, name: &str| serde_json::json!({"type": "folder", "id": id, "name": name});
        gofile_folder(
            &server,
            "top",
            "1",
            serde_json::json!({"status": "ok", "metadata": {"hasNextPage": true},
                "data": {"type": "folder", "canAccess": true, "children": {
                "1": {"type": "file", "name": "a.zip", "size": 4, "link": "https://s1.gofile.io/a"},
                "2": {"type": "file", "link": "https://s1.gofile.io/b"},
                "3": {"type": "file", "name": "no link"},
                "5": {"type": "folder", "name": "no id"},
                "6": {"type": "something"},
            }}}),
        )
        .await;
        gofile_folder(
            &server,
            "top",
            "2",
            serde_json::json!({"status": "ok", "data": {"children": {"4": folder("sub", "Sub")}}}),
        )
        .await;
        // Folders without a name, inside each other past the limit.
        for (id, next) in [("sub", "l2"), ("l2", "l3"), ("l3", "l4"), ("l4", "l5")] {
            gofile_folder(
                &server,
                id,
                "1",
                serde_json::json!({"status": "ok", "data": {"children": {
                    "f": {"type": "file", "name": id, "link": "https://s1.gofile.io/x"},
                    "d": {"type": "folder", "id": next},
                }}}),
            )
            .await;
        }
        let found = files_of(&server, "https://gofile.io/d/top").await.unwrap();
        assert_eq!(
            names(&found),
            [
                "/a.zip",
                "/file",
                "Sub/folder/folder/folder/l4",
                "Sub/folder/folder/l3",
                "Sub/folder/l2",
                "Sub/sub",
            ]
        );
        let a = found.iter().find(|f| f.name == "a.zip").unwrap();
        assert_eq!(a.size, Some(4));
        assert_eq!(a.url, "https://s1.gofile.io/a");
        assert_eq!(a.headers, [("Cookie".into(), "accountToken=tk".into())]);
    }

    #[tokio::test]
    async fn a_gofile_folder_without_an_end_is_cut() {
        let server = gofile_site().await;
        let child =
            serde_json::json!({"type": "file", "name": "a", "link": "https://x.gofile.io/a"});
        let children: serde_json::Map<_, _> = (0..MOST_FILES)
            .map(|n| (n.to_string(), child.clone()))
            .collect();
        let body = serde_json::json!({"status": "ok", "metadata": {"hasNextPage": true},
            "data": {"children": children}});
        gofile_folder(&server, "top", "1", body).await;
        let found = files_of(&server, "https://gofile.io/d/top").await.unwrap();
        assert_eq!(found.len(), MOST_FILES);
    }

    #[tokio::test]
    async fn opens_a_gofile_folder_with_a_password_of_the_post() {
        let server = gofile_site().await;
        let open = |children: serde_json::Value| {
            serde_json::json!({"status": "ok",
                "data": {"canAccess": true, "passwordStatus": "passwordOk", "children": children}})
        };
        let with = |id: &str, body| {
            Mock::given(path(format!("/contents/{id}")))
                .and(query_param("password", hex::encode(Sha256::digest("meow"))))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .with_priority(1)
        };
        let file = |name: &str| serde_json::json!({"type": "file", "name": name, "link": "https://x.gofile.io/a"});
        let sub = serde_json::json!({"type": "folder", "id": "in", "name": "In"});
        with(
            "top",
            open(serde_json::json!({"1": file("a.zip"), "2": sub})),
        )
        .mount(&server)
        .await;
        with("in", open(serde_json::json!({"1": file("b.zip")})))
            .expect(1)
            .mount(&server)
            .await;
        let shut = |status: &str| {
            serde_json::json!({"status": "ok",
                "data": {"canAccess": false, "passwordStatus": status}})
        };
        gofile_folder(&server, "top", "1", shut("passwordRequired")).await;
        let cancel = CancellationToken::new();
        let base = server.uri();
        let link = "https://gofile.io/d/top";
        let try_with = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|w| w.to_string()).collect();
            let (base, cancel) = (base.clone(), cancel.clone());
            async move { resolve_at(&local(&base), &client(), link, &words, &cancel).await }
        };
        let found = try_with(&["wrong", "meow", "other"]).await.unwrap();
        assert_eq!(names(&found), ["/a.zip", "In/b.zip"]);
        assert_eq!(try_with(&[]).await, Err(HostError::Locked));
        assert_eq!(try_with(&["wrong"]).await, Err(HostError::Locked));
        // Not one question after another for a post full of them.
        let many = ["1", "2", "3", "4", "5", "meow"];
        assert_eq!(try_with(&many).await, Err(HostError::Locked));
    }

    #[tokio::test]
    async fn gofile_shares_of_one_file_and_refusals() {
        let server = gofile_site().await;
        gofile_folder(
            &server,
            "single",
            "1",
            serde_json::json!({"status": "ok", "data":
                {"type": "file", "name": "v.mp4", "link": "https://s1.gofile.io/v"}}),
        )
        .await;
        for (id, answer, error) in [
            (
                "gone",
                serde_json::json!({"status": "error-notFound"}),
                HostError::NotFound,
            ),
            (
                "locked",
                serde_json::json!({"status": "error-passwordRequired"}),
                HostError::Locked,
            ),
            (
                "private",
                serde_json::json!({"status": "ok", "data": {"canAccess": false}}),
                HostError::NotFound,
            ),
            (
                "busy",
                serde_json::json!({"status": "error-rateLimit"}),
                HostError::Refused("error-rateLimit".into()),
            ),
            (
                "odd",
                serde_json::json!({}),
                HostError::Refused("unexpected answer".into()),
            ),
        ] {
            gofile_folder(&server, id, "1", answer).await;
            let link = format!("https://gofile.io/d/{id}");
            assert_eq!(files_of(&server, &link).await, Err(error), "{id}");
        }
        let single = files_of(&server, "https://gofile.io/d/single")
            .await
            .unwrap();
        assert_eq!(names(&single), ["/v.mp4"]);
        let unknown = files_of(&server, "https://gofile.io/d/unknown").await;
        assert_eq!(unknown, Err(HostError::NotFound));
    }

    #[tokio::test]
    async fn gofile_without_a_guest_account_is_an_error() {
        let server = MockServer::start().await;
        let link = "https://gofile.io/d/top";
        assert_eq!(files_of(&server, link).await, Err(HostError::NotFound));
        serves(&server, "/accounts", 200, r#"{"status":"error"}"#).await;
        assert_eq!(
            files_of(&server, link).await,
            Err(HostError::Refused("no guest account".into()))
        );
    }

    #[tokio::test]
    async fn reads_the_download_button_of_mediafire() {
        let server = MockServer::start().await;
        let button = r#"<a id="downloadButton" class="x" href="https://download1.mediafire.com/k/C.+Valley+1.1.zip">"#;
        serves(&server, "/file/a/x/file", 200, button).await;
        let other = r#"<a href="https://download2.mediafire.com/k/b.zip?a=1&amp;b=2">get</a>"#;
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
        let found = resolve(&http, &link("a"), &[], &cancel).await.unwrap();
        assert_eq!(found[0].name, "C. Valley 1.1.zip");
        assert!(found[0].guessed_name);
        assert_eq!(
            found[0].url,
            "https://download1.mediafire.com/k/C.+Valley+1.1.zip"
        );
        let found = resolve(&http, &link("b"), &[], &cancel).await.unwrap();
        assert_eq!(
            found[0].url,
            "https://download2.mediafire.com/k/b.zip?a=1&b=2"
        );
        let found = resolve(&http, &link("c"), &[], &cancel).await.unwrap();
        assert_eq!(found[0].name, "download");
        assert_eq!(
            resolve(&http, &link("d"), &[], &cancel).await,
            Err(HostError::NotFound)
        );
        assert_eq!(
            resolve(&http, &link("e"), &[], &cancel).await,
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
    }
}
