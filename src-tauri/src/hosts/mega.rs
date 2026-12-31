//! Mega share links. Files on Mega are encrypted (AES-128); the key is the
//! part of the link after `#`, which browsers never send to Mega. The app
//! reads file names and download addresses from Mega's public API, downloads
//! the encrypted bytes and decrypts them on this computer.

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use aes::cipher::{BlockDecrypt, BlockDecryptMut, BlockEncrypt, KeyInit, KeyIvInit, StreamCipher};
use aes::Aes128;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256, Sha512};
use tokio_util::sync::CancellationToken;

use super::{HostError, HostFile, Listing, MOST_FILES};

pub(super) const API: &str = "https://g.api.mega.co.nz/cs";

/// What a Mega link points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MegaLink {
    File {
        id: String,
        key: String,
    },
    Folder {
        id: String,
        key: String,
        /// The folder inside the share the link was made in.
        sub: Option<String>,
        file: Option<String>,
    },
    /// `#P!...`: the link and its key, locked with a password.
    Locked {
        data: String,
    },
}

/// Key and nonce to decrypt one file, and the file's MAC to check it with
/// (hex, so it can be saved with a job).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileKey {
    pub key: String,
    pub iv: String,
    /// The 8-byte "meta-MAC" that ends every Mega file key: what the
    /// decrypted file must hash to. Absent in keys saved by older versions.
    #[serde(default)]
    pub mac: Option<String>,
}

impl FileKey {
    fn new(key: [u8; 16], iv: [u8; 16], mac: [u8; 8]) -> Self {
        Self {
            key: hex::encode(key),
            iv: hex::encode(iv),
            mac: Some(hex::encode(mac)),
        }
    }
}

/// Reads `mega.nz/file/ID#KEY`, `mega.nz/folder/ID#KEY[/folder/SUB][/file/ID]`
/// and the old `#!ID!KEY` / `#F!ID!KEY` forms.
pub fn parse_link(link: &str) -> Option<MegaLink> {
    let url = url::Url::parse(link).ok()?;
    let fragment = url.fragment().unwrap_or("");
    let parts: Vec<&str> = url.path().split('/').filter(|p| !p.is_empty()).collect();
    if let Some(data) = fragment.strip_prefix("P!").filter(|d| !d.is_empty()) {
        return Some(MegaLink::Locked { data: data.into() });
    }
    match parts.as_slice() {
        ["file", id] if !fragment.is_empty() => {
            return Some(MegaLink::File {
                id: id.to_string(),
                key: fragment.to_string(),
            })
        }
        ["folder", id] if !fragment.is_empty() => {
            let mut pieces = fragment.split('/');
            let key = pieces.next().unwrap_or("").to_string();
            // Then pairs: which folder of the share, which file.
            let mut pieces = pieces.filter(|p| !p.is_empty());
            let (mut sub, mut file) = (None, None);
            while let (Some(kind), Some(handle)) = (pieces.next(), pieces.next()) {
                match kind {
                    "folder" => sub = Some(handle.to_string()),
                    "file" => file = Some(handle.to_string()),
                    _ => {}
                }
            }
            return Some(MegaLink::Folder {
                id: id.to_string(),
                key,
                sub,
                file,
            });
        }
        _ => {}
    }
    // Old style: #!id!key and #F!id!key.
    let mut old = fragment.split('!');
    match (old.next(), old.next(), old.next()) {
        (Some(""), Some(id), Some(key)) => Some(MegaLink::File {
            id: id.into(),
            key: key.into(),
        }),
        (Some("F"), Some(id), Some(key)) => Some(MegaLink::Folder {
            id: id.into(),
            key: key.into(),
            sub: None,
            file: None,
        }),
        _ => None,
    }
}

/// Whether the link opens with a password only.
pub fn is_locked(link: &str) -> bool {
    matches!(parse_link(link), Some(MegaLink::Locked { .. }))
}

fn b64(s: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD
        .decode(
            s.trim()
                .trim_end_matches('=')
                .replace('+', "-")
                .replace('/', "_"),
        )
        .ok()
}

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes
        .chunks(4)
        .map(|c| {
            let mut b = [0u8; 4];
            b[..c.len()].copy_from_slice(c);
            u32::from_be_bytes(b)
        })
        .collect()
}

fn bytes_of(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_be_bytes()).collect()
}

/// A 32-byte file key folds into the AES key and the CTR nonce; its last
/// eight bytes are the file's meta-MAC.
fn file_key(raw: &[u8]) -> Option<([u8; 16], [u8; 16], [u8; 8])> {
    if raw.len() != 32 {
        return None;
    }
    let mut key = [0u8; 16];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = raw[i] ^ raw[i + 16];
    }
    let mut iv = [0u8; 16];
    iv[..8].copy_from_slice(&raw[16..24]);
    let mut mac = [0u8; 8];
    mac.copy_from_slice(&raw[24..]);
    Some((key, iv, mac))
}

/// The keys a node in a shared folder carries: `handle:key` pairs separated
/// by `/`, one for each share the node is in (the owner's own, every shared
/// folder above it). Only the one of the shared folder the link opens can be
/// decrypted with the link's key; it comes first here, the others after it.
fn node_keys<'a>(k: &'a str, root: &str) -> Vec<&'a str> {
    let mut pairs: Vec<(&str, &str)> = k
        .split('/')
        .filter_map(|pair| pair.split_once(':'))
        .collect();
    pairs.sort_by_key(|(handle, _)| *handle != root);
    pairs.into_iter().map(|(_, key)| key).collect()
}

/// Node keys in a shared folder are encrypted with the folder key (AES-ECB).
fn decrypt_node_key(encrypted: &[u8], folder_key: &[u8; 16]) -> Vec<u8> {
    let cipher = Aes128::new(folder_key.into());
    let mut out = encrypted.to_vec();
    for block in out.as_chunks_mut::<16>().0 {
        cipher.decrypt_block(block.as_mut_slice().into());
    }
    out
}

/// File names are stored as `MEGA{"n":"name"}`, AES-CBC encrypted with a zero IV.
fn decrypt_name(attributes: &str, key: &[u8; 16]) -> Option<String> {
    let mut data = b64(attributes)?;
    // Data that is not whole blocks is refused here.
    let decryptor = cbc::Decryptor::<Aes128>::new(key.into(), &[0u8; 16].into());
    let plain = decryptor
        .decrypt_padded_mut::<aes::cipher::block_padding::NoPadding>(&mut data)
        .ok()?;
    let text = std::str::from_utf8(plain).ok()?.trim_end_matches('\0');
    let json = text.strip_prefix("MEGA")?;
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    value["n"].as_str().map(str::to_string)
}

/// How often the password of a locked link is hashed (Mega's own number).
const ROUNDS: u32 = 100_000;

/// HMAC with its key taken in once, for hashing many times over.
#[derive(Clone)]
struct Hmac<D> {
    inner: D,
    outer: D,
}

impl<D: Digest + Clone> Hmac<D> {
    fn new(key: &[u8], block: usize) -> Self {
        let mut pad = if key.len() > block {
            D::digest(key).to_vec()
        } else {
            key.to_vec()
        };
        pad.resize(block, 0);
        let with =
            |byte: u8| D::new().chain_update(pad.iter().map(|k| k ^ byte).collect::<Vec<_>>());
        Self {
            inner: with(0x36),
            outer: with(0x5c),
        }
    }

    fn of(&self, data: &[u8]) -> Vec<u8> {
        let inner = self.inner.clone().chain_update(data).finalize();
        self.outer.clone().chain_update(inner).finalize().to_vec()
    }
}

/// The 64 bytes PBKDF2-HMAC-SHA512 makes of a password: one block of it.
fn stretch(password: &[u8], salt: &[u8], rounds: u32) -> Vec<u8> {
    let hmac = Hmac::<Sha512>::new(password, 128);
    let mut last = hmac.of(&[salt, &1u32.to_be_bytes()].concat());
    let mut out = last.clone();
    for _ in 1..rounds {
        last = hmac.of(&last);
        for (o, l) in out.iter_mut().zip(&last) {
            *o ^= l;
        }
    }
    out
}

/// The ordinary link behind a locked one, when the password is right. It is
/// all worked out here: Mega is asked nothing, and the password goes nowhere.
///
/// The data is the version (1 byte), what it is (1 byte), its handle (6), a
/// salt (32), the locked key (16 for a folder, 32 for a file) and a MAC (32).
pub fn unlock(link: &str, password: &str) -> Option<String> {
    let MegaLink::Locked { data } = parse_link(link)? else {
        return None;
    };
    let bytes = b64(&data)?;
    let kind = match bytes.len() {
        88 => "folder",
        104 => "file",
        _ => return None,
    };
    let (body, mac) = bytes.split_at(bytes.len() - 32);
    let (handle, salt, locked) = (&body[2..8], &body[8..40], &body[40..]);
    let derived = stretch(password.as_bytes(), salt, ROUNDS);
    let (xor, mac_key) = derived.split_at(32);
    // (Links of Mega's first version have the two the other way round.)
    let made = |key: &[u8], data: &[u8]| Hmac::<Sha256>::new(key, 64).of(data);
    if made(mac_key, body) != mac && made(body, mac_key) != mac {
        return None;
    }
    let key: Vec<u8> = locked.iter().zip(xor).map(|(a, b)| a ^ b).collect();
    Some(format!(
        "https://mega.nz/{kind}/{}#{}",
        URL_SAFE_NO_PAD.encode(handle),
        URL_SAFE_NO_PAD.encode(key)
    ))
}

/// A locked link as Mega's own page makes it, in either version.
#[cfg(test)]
pub(crate) fn locked_link(folder: bool, password: &str, swapped: bool) -> (String, String) {
    let handle = [1u8, 2, 3, 4, 5, 6];
    let key: Vec<u8> = (0..if folder { 16 } else { 32 }).collect();
    let salt = [9u8; 32];
    let derived = stretch(password.as_bytes(), &salt, ROUNDS);
    let mut body = vec![if swapped { 1 } else { 2 }, u8::from(!folder)];
    body.extend(handle);
    body.extend(salt);
    body.extend(key.iter().zip(&derived).map(|(k, d)| k ^ d));
    let mac_key = &derived[32..];
    let mac = match swapped {
        true => Hmac::<Sha256>::new(&body, 64).of(mac_key),
        false => Hmac::<Sha256>::new(mac_key, 64).of(&body),
    };
    body.extend(mac);
    let kind = if folder { "folder" } else { "file" };
    let open = format!(
        "https://mega.nz/{kind}/{}#{}",
        URL_SAFE_NO_PAD.encode(handle),
        URL_SAFE_NO_PAD.encode(key)
    );
    let shut = format!("https://mega.nz/#P!{}", URL_SAFE_NO_PAD.encode(body));
    (shut, open)
}

/// A file of a shared folder whose download address is still to be asked for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    api: String,
    folder: String,
    handle: String,
}

#[cfg(test)]
impl Node {
    pub(crate) fn at(api: &str, folder: &str, handle: &str) -> Self {
        Self {
            api: api.into(),
            folder: folder.into(),
            handle: handle.into(),
        }
    }
}

/// Asks for the addresses of a folder's files, one after the other, and stops
/// asking when Mega does not answer several in a row.
#[derive(Default)]
pub struct Asker {
    unanswered: u32,
    lost: Option<HostError>,
}

impl Asker {
    pub async fn address(
        &mut self,
        http: &reqwest::Client,
        node: &Node,
        cancel: &CancellationToken,
    ) -> Result<String, HostError> {
        if let Some(said) = &self.lost {
            return Err(said.clone());
        }
        let Node {
            api,
            folder,
            handle,
        } = node;
        let answer = address(api, http, folder, handle, FIRST_PAUSE, cancel).await;
        match &answer {
            Ok(_) => self.unanswered = 0,
            Err(e) => {
                self.unanswered = if passing(e) { self.unanswered + 1 } else { 0 };
                if self.unanswered >= GIVE_UP_AFTER {
                    self.lost = Some(e.clone());
                }
            }
        }
        answer
    }
}

struct FolderFile {
    handle: String,
    name: String,
    size: Option<u64>,
    key: FileKey,
}

type FolderListing = (
    std::collections::HashMap<String, String>,
    std::collections::HashMap<String, String>,
    Vec<FolderFile>,
    Vec<String>,
);

/// Reads a shared folder's listing: folder names and parents (to rebuild
/// paths), the files with their names and keys, and the files no key could
/// open. A node's key is the one its name decrypts with: a wrong key
/// turns the name into noise, so it can never be taken by mistake.
fn read_folder(nodes: &[serde_json::Value], folder_key: &[u8; 16]) -> FolderListing {
    let handles: std::collections::HashSet<&str> =
        nodes.iter().filter_map(|n| n["h"].as_str()).collect();
    // The shared folder itself: the folder whose parent is not in the listing.
    let root = nodes
        .iter()
        .find(|n| n["t"].as_i64() == Some(1) && !handles.contains(n["p"].as_str().unwrap_or("")))
        .and_then(|n| n["h"].as_str())
        .unwrap_or("");
    let mut names = std::collections::HashMap::new();
    let mut parents = std::collections::HashMap::new();
    let mut files = Vec::new();
    let mut unreadable = Vec::new();
    for n in nodes {
        let handle = n["h"].as_str().unwrap_or_default().to_string();
        parents.insert(
            handle.clone(),
            n["p"].as_str().unwrap_or_default().to_string(),
        );
        let (Some(k), Some(at)) = (n["k"].as_str(), n["a"].as_str()) else {
            if n["t"].as_i64() == Some(0) {
                unreadable.push(handle);
            }
            continue;
        };
        let mut candidates = node_keys(k, root)
            .into_iter()
            .filter_map(b64)
            .map(|enc| decrypt_node_key(&enc, folder_key));
        match n["t"].as_i64() {
            Some(1) => {
                let found = candidates.find_map(|key| decrypt_name(at, key.first_chunk()?));
                if let Some(name) = found {
                    names.insert(handle, name);
                }
            }
            Some(0) => {
                let found = candidates.find_map(|key| {
                    let (aes_key, iv, mac) = file_key(&key)?;
                    Some((decrypt_name(at, &aes_key)?, FileKey::new(aes_key, iv, mac)))
                });
                match found {
                    Some((name, key)) => files.push(FolderFile {
                        handle,
                        name,
                        size: n["s"].as_u64(),
                        key,
                    }),
                    None => unreadable.push(handle),
                }
            }
            _ => {}
        }
    }
    (names, parents, files, unreadable)
}

async fn call(
    api: &str,
    http: &reqwest::Client,
    folder: Option<&str>,
    body: serde_json::Value,
    cancel: &CancellationToken,
) -> Result<serde_json::Value, HostError> {
    let seq: u32 = rand::random();
    let mut url = format!("{api}?id={seq}");
    if let Some(f) = folder {
        url.push_str("&n=");
        url.push_str(&crate::pawchive::urls::enc(f));
    }
    let request = http
        .post(url)
        .header("Content-Type", "application/json")
        .body(serde_json::Value::Array(vec![body]).to_string());
    let value = super::json(request, cancel).await?;
    // Errors come back as negative numbers, alone or in the array.
    let first = match &value {
        serde_json::Value::Array(items) => items.first().cloned().unwrap_or_default(),
        other => other.clone(),
    };
    if let Some(code) = first.as_i64() {
        return Err(refusal(code));
    }
    Ok(first)
}

/// Mega's word for "ask again in a moment".
const BUSY: &str = "Mega is busy, try later";

/// Mega's word for what it has closed or taken down.
pub const DENIED: &str = "access denied";

/// What one of Mega's error numbers means.
fn refusal(code: i64) -> HostError {
    match code {
        -9 | -2 => HostError::NotFound,
        -11 | -16 => HostError::Refused(DENIED.into()),
        -3 | -4 | -6 => HostError::Refused(BUSY.into()),
        other => HostError::Refused(format!("Mega error {other}")),
    }
}

/// Whether the same question may get an answer a moment later.
fn passing(error: &HostError) -> bool {
    match error {
        HostError::Network(_) => true,
        HostError::Refused(why) => why == BUSY || why.starts_with("HTTP "),
        _ => false,
    }
}

/// How often one file is asked about again while that lasts, the first pause
/// (each is twice the one before), and how many files in a row may stay
/// unanswered before the rest are not asked about at all.
const ASK_AGAIN: u32 = 3;
const FIRST_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 1000 });
const GIVE_UP_AFTER: u32 = 3;

/// The download address of one file of a shared folder.
async fn address(
    api: &str,
    http: &reqwest::Client,
    folder: &str,
    handle: &str,
    mut pause: Duration,
    cancel: &CancellationToken,
) -> Result<String, HostError> {
    let mut asked = 0;
    loop {
        let body = serde_json::json!({"a": "g", "g": 1, "n": handle});
        let answer = call(api, http, Some(folder), body, cancel)
            .await
            .and_then(|info| match info["g"].as_str() {
                Some(url) => Ok(url.to_string()),
                // (An error of this one file can come inside its answer.)
                None => Err(info["e"].as_i64().map_or(HostError::NotFound, refusal)),
            });
        match answer {
            Err(e) if passing(&e) && asked < ASK_AGAIN => {}
            other => return other,
        }
        tokio::select! {
            _ = tokio::time::sleep(pause) => {}
            _ = cancel.cancelled() => return Err(HostError::Cancelled),
        }
        pause *= 2;
        asked += 1;
    }
}

/// The listing with the address of every file, as tests look at it.
#[cfg(test)]
pub(super) async fn resolve_at(
    api: &str,
    http: &reqwest::Client,
    link: &str,
    cancel: &CancellationToken,
) -> Result<Vec<HostFile>, HostError> {
    let files = list_at(api, http, link, cancel).await?.files;
    addresses(http, files, cancel).await
}

/// Asks for the address of every file that needs one. One that cannot be had
/// is listed all the same, with why; when none can, that is the answer.
pub(super) async fn addresses(
    http: &reqwest::Client,
    mut files: Vec<HostFile>,
    cancel: &CancellationToken,
) -> Result<Vec<HostFile>, HostError> {
    let mut asker = Asker::default();
    let mut first_refusal = None;
    for file in &mut files {
        let Some(node) = &file.ask else { continue };
        match asker.address(http, node, cancel).await {
            Ok(url) => file.url = url,
            Err(HostError::Cancelled) => return Err(HostError::Cancelled),
            Err(e) => {
                first_refusal.get_or_insert_with(|| e.clone());
                file.refused = Some(e);
            }
        }
    }
    match first_refusal {
        Some(e) if files.iter().all(|f| f.refused.is_some()) => Err(e),
        _ => Ok(files),
    }
}

/// What a Mega link has, with the address of Mega's API given (tests use a
/// local server). A file of a shared folder comes without its address, which
/// is asked for when its turn comes (see `Asker`).
pub(super) async fn list_at(
    api: &str,
    http: &reqwest::Client,
    link: &str,
    cancel: &CancellationToken,
) -> Result<Listing, HostError> {
    match parse_link(link).ok_or(HostError::Unsupported)? {
        MegaLink::Locked { .. } => Err(HostError::Password),
        MegaLink::File { id, key } => {
            let raw = b64(&key).ok_or(HostError::Unsupported)?;
            let (aes_key, iv, mac) = file_key(&raw).ok_or(HostError::Unsupported)?;
            let info = call(
                api,
                http,
                None,
                serde_json::json!({"a": "g", "g": 1, "p": id}),
                cancel,
            )
            .await?;
            let url = info["g"].as_str().ok_or(HostError::NotFound)?.to_string();
            // The name only decrypts with the right key: when it does not,
            // the file would not either, so nothing is downloaded.
            let name = info["at"]
                .as_str()
                .and_then(|at| decrypt_name(at, &aes_key))
                .ok_or(HostError::WrongKey)?;
            Ok(Listing {
                title: None,
                files: vec![HostFile {
                    id,
                    name,
                    url,
                    size: info["s"].as_u64(),
                    mega: Some(FileKey::new(aes_key, iv, mac)),
                    ..HostFile::default()
                }],
                cut: false,
            })
        }
        MegaLink::Folder { id, key, sub, file } => {
            let folder_key: [u8; 16] = b64(&key)
                .and_then(|k| k.try_into().ok())
                .ok_or(HostError::Unsupported)?;
            let listing = call(
                api,
                http,
                Some(&id),
                serde_json::json!({"a": "f", "c": 1, "r": 1, "ca": 1}),
                cancel,
            )
            .await?;
            let nodes = listing["f"].as_array().cloned().unwrap_or_default();
            let (names, parents, files, unreadable) = read_folder(&nodes, &folder_key);
            if files.is_empty() && !unreadable.is_empty() {
                return Err(HostError::WrongKey);
            }
            let is_folder = |n: &serde_json::Value| n["t"].as_i64() == Some(1);
            if let Some(sub) = &sub {
                if !nodes.iter().any(|n| n["h"] == sub.as_str() && is_folder(n)) {
                    return Err(HostError::NotFound);
                }
            }
            // The shared folder's own name: that of a folder under no other.
            let title = names
                .iter()
                .find(|(handle, _)| !parents.get(*handle).is_some_and(|p| names.contains_key(p)))
                .map(|(_, name)| name.clone());
            let path_of = |handle: &str| {
                let mut parts = Vec::new();
                let mut current = parents.get(handle).cloned().unwrap_or_default();
                let mut guard = 0;
                while let Some(name) = names.get(&current) {
                    parts.push(name.clone());
                    current = parents.get(&current).cloned().unwrap_or_default();
                    guard += 1;
                    if guard > 32 {
                        break;
                    }
                }
                // The shared folder's own name is the top; keep what is below it.
                parts.pop();
                parts.reverse();
                parts.join("/")
            };
            // (A listing that goes round in circles ends, too.)
            let within = |handle: &str, folder: &String| {
                std::iter::successors(parents.get(handle), |p| parents.get(*p))
                    .take(32)
                    .any(|p| p == folder)
            };
            let asked_for = |handle: &str| {
                file.as_ref().is_none_or(|only| only == handle)
                    && sub.as_ref().is_none_or(|s| within(handle, s))
            };
            // One of those asked for that cannot be opened is missing too.
            let hidden = unreadable.iter().any(|handle| asked_for(handle));
            let mut asked = files.into_iter().filter(|f| asked_for(&f.handle));
            let files: Vec<HostFile> = asked
                .by_ref()
                .take(MOST_FILES)
                .map(|f| HostFile {
                    folder: path_of(&f.handle),
                    id: f.handle.clone(),
                    name: f.name,
                    size: f.size,
                    mega: Some(f.key),
                    ask: Some(Node {
                        api: api.to_string(),
                        folder: id.clone(),
                        handle: f.handle,
                    }),
                    ..HostFile::default()
                })
                .collect();
            Ok(Listing {
                title,
                cut: asked.next().is_some() || hidden,
                files,
            })
        }
    }
}

/// The chunks Mega computes a file's MAC over: 128 KiB, 256 KiB and so on
/// up to 1 MiB, then 1 MiB each.
fn mac_chunks(size: u64) -> impl Iterator<Item = u64> {
    let mut pos = 0u64;
    let mut step = 0x20000u64;
    std::iter::from_fn(move || {
        if pos >= size {
            return None;
        }
        let len = step.min(size - pos);
        pos += len;
        if step < 0x100000 {
            step += 0x20000;
        }
        Some(len)
    })
}

/// Why a Mega file could not be decrypted.
#[derive(Debug, thiserror::Error)]
pub enum DecryptError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("bad Mega key")]
    BadKey,
    /// The decrypted file does not match the MAC in its key: the download
    /// is damaged (or the key wrong). Nothing is kept.
    #[error("the file from Mega is damaged (its check does not match)")]
    Mismatch,
}

/// Decrypts a downloaded Mega file (AES-128-CTR) from `src` into `dest`,
/// checking it against the file's MAC on the way. The encrypted download is
/// left untouched, so an interrupted decryption is simply done again; on any
/// error `dest` is removed.
pub fn decrypt_file(src: &Path, dest: &Path, key: &FileKey) -> Result<(), DecryptError> {
    let hex16 = |s: &str| -> Result<[u8; 16], DecryptError> {
        hex::decode(s)
            .ok()
            .and_then(|v| v.try_into().ok())
            .ok_or(DecryptError::BadKey)
    };
    let k = hex16(&key.key)?;
    let iv = hex16(&key.iv)?;
    let expected: Option<[u8; 8]> = match &key.mac {
        Some(m) => Some(
            hex::decode(m)
                .ok()
                .and_then(|v| v.try_into().ok())
                .ok_or(DecryptError::BadKey)?,
        ),
        None => None,
    };
    let mut cipher = ctr::Ctr128BE::<Aes128>::new(&k.into(), &iv.into());
    let aes = Aes128::new(&k.into());
    // Each chunk's MAC starts from the nonce twice; the file's MAC chains
    // the chunk MACs (CBC with a zero IV).
    let mut chunk_iv = [0u8; 16];
    chunk_iv[..8].copy_from_slice(&iv[..8]);
    chunk_iv[8..].copy_from_slice(&iv[..8]);
    let mut file_mac = [0u8; 16];

    let mut input = std::io::BufReader::with_capacity(1 << 20, std::fs::File::open(src)?);
    let size = input.get_ref().metadata()?.len();
    let mut output = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(dest)?);
    let mut buf = vec![0u8; 0x100000];
    let mut run = || -> Result<(), DecryptError> {
        for len in mac_chunks(size) {
            let chunk = &mut buf[..len as usize];
            input.read_exact(chunk)?;
            cipher.apply_keystream(chunk);
            if expected.is_some() {
                let mut mac = chunk_iv;
                for block in chunk.chunks(16) {
                    for (m, b) in mac.iter_mut().zip(block) {
                        *m ^= b;
                    }
                    aes.encrypt_block((&mut mac).into());
                }
                for (f, m) in file_mac.iter_mut().zip(mac) {
                    *f ^= m;
                }
                aes.encrypt_block((&mut file_mac).into());
            }
            output.write_all(chunk)?;
        }
        output.flush()?;
        output.get_ref().sync_all()?;
        // An empty file has no MAC to compare.
        if let Some(expected) = expected.filter(|_| size > 0) {
            let w = words(&file_mac);
            if bytes_of(&[w[0] ^ w[1], w[2] ^ w[3]]) != expected {
                return Err(DecryptError::Mismatch);
            }
        }
        Ok(())
    };
    let result = run();
    if result.is_err() {
        drop(output);
        let _ = std::fs::remove_file(dest);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use aes::cipher::{BlockEncrypt, BlockEncryptMut};

    #[test]
    fn parses_new_and_old_links() {
        assert_eq!(
            parse_link("https://mega.nz/file/AbCd#KeY"),
            Some(MegaLink::File {
                id: "AbCd".into(),
                key: "KeY".into()
            })
        );
        assert_eq!(
            parse_link("https://mega.nz/folder/F1#FK/file/X9"),
            Some(MegaLink::Folder {
                id: "F1".into(),
                key: "FK".into(),
                sub: None,
                file: Some("X9".into())
            })
        );
        // The address Mega shows inside a folder of the share.
        for (after, sub, file) in [
            ("/folder/S1", Some("S1"), None),
            ("/folder/S1/", Some("S1"), None),
            ("/folder/S1/file/X9", Some("S1"), Some("X9")),
            ("/folder/S0/folder/S1/more/x/file", Some("S1"), None),
        ] {
            assert_eq!(
                parse_link(&format!("https://mega.nz/folder/F1#FK{after}")),
                Some(MegaLink::Folder {
                    id: "F1".into(),
                    key: "FK".into(),
                    sub: sub.map(str::to_string),
                    file: file.map(str::to_string),
                }),
                "{after}"
            );
        }
        assert_eq!(
            parse_link("https://mega.nz/#!AbCd!KeY"),
            Some(MegaLink::File {
                id: "AbCd".into(),
                key: "KeY".into()
            })
        );
        assert_eq!(
            parse_link("https://mega.co.nz/#F!F1!FK"),
            Some(MegaLink::Folder {
                id: "F1".into(),
                key: "FK".into(),
                sub: None,
                file: None
            })
        );
        assert_eq!(parse_link("https://mega.nz/file/AbCd"), None);
    }

    /// Encrypts like Mega does, so the decrypting side is checked against
    /// the real scheme rather than against itself.
    fn mega_name(name: &str, key: &[u8; 16]) -> String {
        let mut plain = format!("MEGA{{\"n\":\"{name}\"}}").into_bytes();
        while plain.len() % 16 != 0 {
            plain.push(0);
        }
        let len = plain.len();
        let enc = cbc::Encryptor::<Aes128>::new(key.into(), &[0u8; 16].into());
        let out = enc
            .encrypt_padded_mut::<aes::cipher::block_padding::NoPadding>(&mut plain, len)
            .unwrap()
            .to_vec();
        URL_SAFE_NO_PAD.encode(out)
    }

    #[test]
    fn derives_keys_and_reads_names() {
        let raw: Vec<u8> = (0u8..32).collect();
        let (key, iv, mac) = file_key(&raw).unwrap();
        assert_eq!(&mac[..], &raw[24..]);
        let a = words(&raw);
        assert_eq!(&key[..4], &(a[0] ^ a[4]).to_be_bytes());
        assert_eq!(&iv[..8], &raw[16..24]);
        assert_eq!(&iv[8..], &[0u8; 8]);
        assert_eq!(
            decrypt_name(&mega_name("Set 1.zip", &key), &key).as_deref(),
            Some("Set 1.zip")
        );
        assert_eq!(decrypt_name(&mega_name("x", &key), &[9u8; 16]), None);
        // Folder node keys come back with the folder key.
        let folder_key = [7u8; 16];
        let cipher = Aes128::new(&folder_key.into());
        let mut enc = raw.clone();
        for block in enc.as_chunks_mut::<16>().0 {
            cipher.encrypt_block(block.as_mut_slice().into());
        }
        assert_eq!(decrypt_node_key(&enc, &folder_key), raw);
    }

    /// Mega's MAC as its own clients compute it (mega.py): CBC-MAC of each
    /// chunk from the nonce, zero padded, chained with a zero IV. Written
    /// separately from `decrypt_file` so each checks the other.
    fn reference_mac(plain: &[u8], key: &[u8; 16], iv: &[u8; 16]) -> [u8; 8] {
        let mut chunks = Vec::new();
        let (mut p, mut s) = (0usize, 0x20000usize);
        while p + s < plain.len() {
            chunks.push((p, s));
            p += s;
            if s < 0x100000 {
                s += 0x20000;
            }
        }
        chunks.push((p, plain.len() - p));
        let mut chunk_iv = [0u8; 16];
        chunk_iv[..8].copy_from_slice(&iv[..8]);
        chunk_iv[8..].copy_from_slice(&iv[..8]);
        let mut macs = Vec::new();
        for (start, len) in chunks {
            let mut data = plain[start..start + len].to_vec();
            while !data.len().is_multiple_of(16) {
                data.push(0);
            }
            let n = data.len();
            let out = cbc::Encryptor::<Aes128>::new(key.into(), &chunk_iv.into())
                .encrypt_padded_mut::<aes::cipher::block_padding::NoPadding>(&mut data, n)
                .unwrap();
            macs.extend_from_slice(&out[n - 16..]);
        }
        let n = macs.len();
        let out = cbc::Encryptor::<Aes128>::new(key.into(), &[0u8; 16].into())
            .encrypt_padded_mut::<aes::cipher::block_padding::NoPadding>(&mut macs, n)
            .unwrap();
        let w = words(&out[n - 16..]);
        bytes_of(&[w[0] ^ w[1], w[2] ^ w[3]]).try_into().unwrap()
    }

    #[test]
    fn decrypts_into_a_new_file_and_checks_the_mac() {
        let dir = tempfile::tempdir().unwrap();
        let k = [3u8; 16];
        let iv = [5u8, 6, 7, 8, 9, 10, 11, 12, 0, 0, 0, 0, 0, 0, 0, 0];
        // Sizes around every chunk and block edge, up to several 1 MiB chunks.
        for size in [
            1usize, 15, 16, 17, 0x20000, 0x20001, 0x60000, 3_000_000, 5_242_881,
        ] {
            let plain: Vec<u8> = (0..size as u32).map(|i| (i % 251) as u8).collect();
            let mut enc = plain.clone();
            ctr::Ctr128BE::<Aes128>::new(&k.into(), &iv.into()).apply_keystream(&mut enc);
            let src = dir.path().join("f.part");
            let dest = dir.path().join("f.bin");
            std::fs::write(&src, &enc).unwrap();
            let key = FileKey::new(k, iv, reference_mac(&plain, &k, &iv));
            decrypt_file(&src, &dest, &key).unwrap();
            assert_eq!(std::fs::read(&dest).unwrap(), plain, "size {size}");
            // The encrypted download is left as it was.
            assert_eq!(std::fs::read(&src).unwrap(), enc);
            // One changed byte anywhere: refused, and nothing is kept.
            let mut damaged = enc.clone();
            damaged[size / 2] ^= 1;
            std::fs::write(&src, &damaged).unwrap();
            assert!(
                matches!(decrypt_file(&src, &dest, &key), Err(DecryptError::Mismatch)),
                "size {size}"
            );
            assert!(!dest.exists());
        }
        // Decrypting twice gives the same file (an interrupted run is redone).
        let plain = vec![7u8; 100_000];
        let mut enc = plain.clone();
        ctr::Ctr128BE::<Aes128>::new(&k.into(), &iv.into()).apply_keystream(&mut enc);
        let (src, dest) = (dir.path().join("g.part"), dir.path().join("g.bin"));
        std::fs::write(&src, &enc).unwrap();
        let key = FileKey::new(k, iv, reference_mac(&plain, &k, &iv));
        std::fs::write(&dest, b"half written by a run that was cut short").unwrap();
        decrypt_file(&src, &dest, &key).unwrap();
        decrypt_file(&src, &dest, &key).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), plain);
        // Keys saved by older versions have no MAC: decrypted without a check.
        let old = FileKey {
            mac: None,
            ..key.clone()
        };
        decrypt_file(&src, &dest, &old).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), plain);
        // An empty file decrypts to an empty file.
        std::fs::write(&src, b"").unwrap();
        decrypt_file(&src, &dest, &key).unwrap();
        assert!(std::fs::read(&dest).unwrap().is_empty());
    }

    /// Encrypts a node key with a folder key, as the owner's client does.
    fn wrap(key: &[u8], folder_key: &[u8; 16]) -> String {
        let cipher = Aes128::new(folder_key.into());
        let mut out = key.to_vec();
        for block in out.as_chunks_mut::<16>().0 {
            cipher.encrypt_block(block.as_mut_slice().into());
        }
        URL_SAFE_NO_PAD.encode(out)
    }

    #[test]
    fn takes_the_key_of_the_shared_folder_among_several() {
        // A folder shared inside other shared folders: every node carries a
        // key for each share, and the one this link opens is not first
        // (issue #27: the files came out named by their handle, scrambled).
        let folder_key = [7u8; 16];
        let other = [9u8; 16];
        let raw: Vec<u8> = (100u8..132).collect();
        let (aes_key, iv, mac) = file_key(&raw).unwrap();
        let sub_key = [4u8; 16];
        let root_key = [6u8; 16];
        let nodes = vec![
            serde_json::json!({"h": "ROOT", "p": "OUTER", "t": 1,
                "k": format!("USER:{}/OUTER:{}/ROOT:{}", wrap(&root_key, &other), wrap(&root_key, &other), wrap(&root_key, &folder_key)),
                "a": mega_name("Shared", &root_key)}),
            serde_json::json!({"h": "SUB", "p": "ROOT", "t": 1,
                "k": format!("USER:{}/ROOT:{}", wrap(&sub_key, &other), wrap(&sub_key, &folder_key)),
                "a": mega_name("Videos", &sub_key)}),
            serde_json::json!({"h": "FILE", "p": "SUB", "t": 0, "s": 936044983u64,
                "k": format!("USER:{}/OUTER:{}/ROOT:{}", wrap(&raw, &other), wrap(&raw, &other), wrap(&raw, &folder_key)),
                "a": mega_name("movie.mp4", &aes_key)}),
            // A file whose keys all belong to other shares: not readable.
            serde_json::json!({"h": "LOST", "p": "SUB", "t": 0, "s": 5u64,
                "k": format!("USER:{}", wrap(&raw, &other)),
                "a": mega_name("x.png", &aes_key)}),
        ];
        let (names, parents, files, unreadable) = read_folder(&nodes, &folder_key);
        assert_eq!(names.get("ROOT").map(String::as_str), Some("Shared"));
        assert_eq!(names.get("SUB").map(String::as_str), Some("Videos"));
        assert_eq!(parents.get("FILE").map(String::as_str), Some("SUB"));
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "movie.mp4");
        assert_eq!(files[0].size, Some(936044983));
        assert_eq!(files[0].key, FileKey::new(aes_key, iv, mac));
        assert_eq!(unreadable, ["LOST"]);
        // The shared folder's key is tried first, whatever its place.
        assert_eq!(node_keys("A:1/B:2/R:3", "R"), ["3", "1", "2"]);
        assert_eq!(node_keys("R:3", "R"), ["3"]);
        assert!(node_keys("", "R").is_empty());
    }

    use wiremock::matchers::{body_json, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn link_key(raw: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(raw)
    }

    fn client() -> reqwest::Client {
        reqwest::Client::builder().no_proxy().build().unwrap()
    }

    async fn files_of(server: &MockServer, link: &str) -> Result<Vec<HostFile>, HostError> {
        let cancel = CancellationToken::new();
        resolve_at(&server.uri(), &client(), link, &cancel).await
    }

    /// Mega's answer to one command.
    async fn answers(server: &MockServer, command: serde_json::Value, reply: serde_json::Value) {
        Mock::given(body_json(serde_json::json!([command])))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply))
            .mount(server)
            .await;
    }

    fn file_command(id: &str) -> serde_json::Value {
        serde_json::json!({"a": "g", "g": 1, "p": id})
    }

    #[tokio::test]
    async fn resolves_a_file_link() {
        let server = MockServer::start().await;
        let raw: Vec<u8> = (0u8..32).collect();
        let (aes_key, iv, mac) = file_key(&raw).unwrap();
        answers(
            &server,
            file_command("good"),
            serde_json::json!([{"g": "https://gfs.mega.nz/x", "s": 9,
                "at": mega_name("Set.zip", &aes_key)}]),
        )
        .await;
        answers(
            &server,
            file_command("otherkey"),
            serde_json::json!([{"g": "https://gfs.mega.nz/x", "at": mega_name("x", &[1; 16])}]),
        )
        .await;
        answers(
            &server,
            file_command("noname"),
            serde_json::json!([{"g": "https://gfs.mega.nz/x"}]),
        )
        .await;
        let link = |id: &str| format!("https://mega.nz/file/{id}#{}", link_key(&raw));
        let found = files_of(&server, &link("good")).await.unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Set.zip");
        assert_eq!(found[0].url, "https://gfs.mega.nz/x");
        assert_eq!(found[0].size, Some(9));
        assert_eq!(found[0].mega, Some(FileKey::new(aes_key, iv, mac)));
        for id in ["otherkey", "noname"] {
            assert_eq!(
                files_of(&server, &link(id)).await,
                Err(HostError::WrongKey),
                "{id}"
            );
        }
    }

    #[tokio::test]
    async fn says_what_mega_answered() {
        let refused = |text: &str| HostError::Refused(text.into());
        let denied = refused("access denied");
        let busy = refused("Mega is busy, try later");
        let key = link_key(&[0; 32]);
        for (reply, error) in [
            (serde_json::json!([-9]), HostError::NotFound),
            (serde_json::json!(-2), HostError::NotFound),
            (serde_json::json!([-11]), denied.clone()),
            (serde_json::json!([-16]), denied),
            // Over a limit: it passes.
            (serde_json::json!([-17]), refused("Mega error -17")),
            (serde_json::json!(-3), busy.clone()),
            (serde_json::json!([-4]), busy.clone()),
            (serde_json::json!([-6]), busy),
            (serde_json::json!([-15]), refused("Mega error -15")),
            // An answer without a download address.
            (serde_json::json!([]), HostError::NotFound),
        ] {
            let server = MockServer::start().await;
            answers(&server, file_command("id"), reply.clone()).await;
            let link = format!("https://mega.nz/file/id#{key}");
            assert_eq!(files_of(&server, &link).await, Err(error), "{reply}");
        }
    }

    #[tokio::test]
    async fn a_link_with_a_broken_key_asks_nothing() {
        let cancel = CancellationToken::new();
        let http = crate::net::http::blocked_client();
        for link in [
            "https://mega.nz/",
            "nonsense",
            "https://mega.nz/file/a#!!!",
            "https://mega.nz/file/a#AAAA",
            "https://mega.nz/folder/a#AAAA",
            "https://mega.nz/folder/a#!!!",
        ] {
            assert_eq!(
                list_at(API, &http, link, &cancel).await,
                Err(HostError::Unsupported),
                "{link}"
            );
        }
        assert_eq!(file_key(&[0; 16]), None);
    }

    #[test]
    fn a_name_that_is_not_one_is_refused() {
        let key = [3u8; 16];
        // Sealed with this key, but not text.
        let cipher = Aes128::new(&key.into());
        let mut block = [0xffu8; 16];
        cipher.encrypt_block((&mut block).into());
        let noise = URL_SAFE_NO_PAD.encode(block);
        // A name that breaks the form it is written in.
        let unquoted = mega_name("\"", &key);
        for attributes in ["!!!", "", "AAAA", &noise, &unquoted] {
            assert_eq!(decrypt_name(attributes, &key), None, "{attributes:?}");
        }
    }

    const FOLDER_KEY: [u8; 16] = [7; 16];

    fn folder_node(handle: &str, parent: &str, name: &str) -> serde_json::Value {
        let key = [4u8; 16];
        serde_json::json!({"h": handle, "p": parent, "t": 1,
            "k": format!("R:{}", wrap(&key, &FOLDER_KEY)), "a": mega_name(name, &key)})
    }

    fn file_node(handle: &str, parent: &str, name: &str) -> serde_json::Value {
        let raw: Vec<u8> = (0u8..32).collect();
        let (aes_key, _, _) = file_key(&raw).unwrap();
        serde_json::json!({"h": handle, "p": parent, "t": 0, "s": 3,
            "k": format!("R:{}", wrap(&raw, &FOLDER_KEY)), "a": mega_name(name, &aes_key)})
    }

    /// A shared folder with this listing; every file has an address except
    /// those whose handle starts with "no".
    async fn shared_folder(nodes: Vec<serde_json::Value>) -> MockServer {
        let server = MockServer::start().await;
        for n in &nodes {
            let handle = n["h"].as_str().unwrap();
            let reply = if handle.starts_with("no") {
                serde_json::json!([{}])
            } else {
                serde_json::json!([{"g": format!("https://gfs.mega.nz/{handle}")}])
            };
            Mock::given(query_param("n", "shared"))
                .and(body_json(
                    serde_json::json!([{"a": "g", "g": 1, "n": handle}]),
                ))
                .respond_with(ResponseTemplate::new(200).set_body_json(reply))
                .mount(&server)
                .await;
        }
        answers(
            &server,
            serde_json::json!({"a": "f", "c": 1, "r": 1, "ca": 1}),
            serde_json::json!([{"f": nodes}]),
        )
        .await;
        server
    }

    fn folder_link() -> String {
        format!("https://mega.nz/folder/shared#{}", link_key(&FOLDER_KEY))
    }

    fn paths(files: &[HostFile]) -> Vec<String> {
        files
            .iter()
            .map(|f| format!("{}|{}", f.folder, f.name))
            .collect()
    }

    #[tokio::test]
    async fn lists_a_shared_folder_with_its_paths() {
        let server = shared_folder(vec![
            folder_node("root", "outside", "Shared"),
            folder_node("sub", "root", "Sets"),
            folder_node("deep", "sub", "2024"),
            file_node("top", "root", "a.png"),
            file_node("low", "deep", "b.png"),
            file_node("nourl", "sub", "c.png"),
            // Entries without a key: a folder, and a file that cannot be read.
            serde_json::json!({"h": "bare", "p": "root", "t": 1}),
            serde_json::json!({"h": "noread", "p": "root", "t": 0}),
            // A folder named with another key, and a node of another kind.
            serde_json::json!({"h": "dim", "p": "root", "t": 1,
                "k": format!("R:{}", wrap(&[4; 16], &FOLDER_KEY)), "a": mega_name("x", &[5; 16])}),
            serde_json::json!({"h": "bin", "p": "root", "t": 3, "k": "R:AAAA", "a": "AAAA"}),
            // A folder whose key is too short to be one.
            serde_json::json!({"h": "cut", "p": "root", "t": 1, "k": "R:AAAA", "a": "AAAA"}),
        ])
        .await;
        let all = files_of(&server, &folder_link()).await.unwrap();
        assert_eq!(paths(&all), ["|a.png", "Sets/2024|b.png", "Sets|c.png"]);
        // No address: listed, with why, so that it is not forgotten.
        assert_eq!(all[2].refused, Some(HostError::NotFound));
        assert!(all[..2].iter().all(|f| f.refused.is_none()));
        assert_eq!(all[1].url, "https://gfs.mega.nz/low");
        assert_eq!(all[1].size, Some(3));
        assert!(all[1].mega.is_some());
        let one = files_of(&server, &format!("{}/file/low", folder_link()))
            .await
            .unwrap();
        assert_eq!(paths(&one), ["Sets/2024|b.png"]);
    }

    /// A file that does not open is missing from what was asked for, and the
    /// listing says so.
    #[tokio::test]
    async fn a_file_that_does_not_open_leaves_the_listing_cut() {
        let server = shared_folder(vec![
            folder_node("root", "outside", "Shared"),
            folder_node("sub", "root", "Sets"),
            file_node("top", "root", "a.png"),
            file_node("low", "sub", "b.png"),
            serde_json::json!({"h": "noread", "p": "root", "t": 0}),
        ])
        .await;
        let cancel = CancellationToken::new();
        // (A folder or a file of the share that leaves it out has all.)
        for (after, cut) in [("", true), ("/folder/sub", false), ("/file/top", false)] {
            let link = format!("{}{after}", folder_link());
            let found = list_at(&server.uri(), &client(), &link, &cancel).await;
            assert_eq!(found.unwrap().cut, cut, "{after}");
        }
    }

    #[tokio::test]
    async fn folders_that_contain_each_other_do_not_hang_the_listing() {
        let server = shared_folder(vec![
            folder_node("a", "b", "A"),
            folder_node("b", "a", "B"),
            file_node("f", "a", "f.png"),
        ])
        .await;
        let found = files_of(&server, &folder_link()).await.unwrap();
        assert_eq!(found[0].name, "f.png");
        assert!(found[0].folder.split('/').count() <= 33);
    }

    #[tokio::test]
    async fn a_folder_whose_files_do_not_open_means_a_wrong_key() {
        let locked = shared_folder(vec![
            folder_node("root", "outside", "Shared"),
            serde_json::json!({"h": "f", "p": "root", "t": 0, "k": "R:AAAA", "a": "AAAA"}),
        ])
        .await;
        assert_eq!(
            files_of(&locked, &folder_link()).await,
            Err(HostError::WrongKey)
        );
        let empty = shared_folder(vec![folder_node("root", "outside", "Shared")]).await;
        assert_eq!(files_of(&empty, &folder_link()).await, Ok(vec![]));
    }

    #[tokio::test]
    async fn a_refused_folder_or_file_is_an_error() {
        let server = MockServer::start().await;
        assert_eq!(
            files_of(&server, &folder_link()).await,
            Err(HostError::NotFound)
        );
        // The listing works, the file's address does not.
        answers(
            &server,
            serde_json::json!({"a": "f", "c": 1, "r": 1, "ca": 1}),
            serde_json::json!([{"f": [file_node("f", "root", "a.png")]}]),
        )
        .await;
        assert_eq!(
            files_of(&server, &folder_link()).await,
            Err(HostError::NotFound)
        );
    }

    #[tokio::test]
    async fn a_link_into_a_folder_of_the_share_takes_that_folder_only() {
        let server = shared_folder(vec![
            folder_node("root", "outside", "Shared"),
            folder_node("sub", "root", "Sets"),
            folder_node("deep", "sub", "2024"),
            folder_node("other", "root", "Other"),
            file_node("top", "root", "a.png"),
            file_node("mid", "sub", "b.png"),
            file_node("low", "deep", "c.png"),
            file_node("away", "other", "d.png"),
        ])
        .await;
        let of = |after: &str| format!("{}{after}", folder_link());
        let found = files_of(&server, &of("/folder/sub")).await.unwrap();
        assert_eq!(paths(&found), ["Sets|b.png", "Sets/2024|c.png"]);
        let one = files_of(&server, &of("/folder/sub/file/low")).await;
        assert_eq!(paths(&one.unwrap()), ["Sets/2024|c.png"]);
        // A folder that is not in the share, or is no folder.
        for gone in ["/folder/nowhere", "/folder/top"] {
            let found = files_of(&server, &of(gone)).await;
            assert_eq!(found, Err(HostError::NotFound), "{gone}");
        }
    }

    /// A shared folder of these files, all at the top. `replies` says what
    /// Mega answers for a file's address, one after the other, the last for
    /// good; a file without any gets its address.
    async fn folder_answering(
        files: &[&str],
        replies: &[(&str, &[ResponseTemplate])],
    ) -> MockServer {
        let server = MockServer::start().await;
        let asks = |handle: &str| {
            Mock::given(body_json(
                serde_json::json!([{"a": "g", "g": 1, "n": handle}]),
            ))
        };
        for (handle, list) in replies {
            for (i, reply) in list.iter().enumerate() {
                let mock = asks(handle).respond_with(reply.clone());
                let mock = match i + 1 < list.len() {
                    true => mock.up_to_n_times(1),
                    false => mock,
                };
                mock.with_priority(i as u8 + 1).mount(&server).await;
            }
        }
        for handle in files {
            let url = format!("https://gfs.mega.nz/{handle}");
            asks(handle)
                .respond_with(mega_says(serde_json::json!([{"g": url}])))
                .with_priority(200)
                .mount(&server)
                .await;
        }
        let nodes: Vec<_> = files.iter().map(|f| file_node(f, "root", f)).collect();
        answers(
            &server,
            serde_json::json!({"a": "f", "c": 1, "r": 1, "ca": 1}),
            serde_json::json!([{"f": nodes}]),
        )
        .await;
        server
    }

    fn mega_says(reply: serde_json::Value) -> ResponseTemplate {
        ResponseTemplate::new(200).set_body_json(reply)
    }

    /// How often the address of this file was asked for.
    async fn asked(server: &MockServer, handle: &str) -> usize {
        let body = serde_json::json!([{"a": "g", "g": 1, "n": handle}]).to_string();
        let requests = server.received_requests().await.unwrap();
        requests
            .iter()
            .filter(|r| r.body == body.as_bytes())
            .count()
    }

    fn outcomes(files: &[HostFile]) -> Vec<Option<HostError>> {
        files.iter().map(|f| f.refused.clone()).collect()
    }

    #[tokio::test]
    async fn one_file_mega_will_not_give_leaves_the_others() {
        let denied = HostError::Refused("access denied".into());
        let server = folder_answering(
            &["a", "taken", "inside", "b", "c"],
            &[
                ("taken", &[mega_says(serde_json::json!([-16]))]),
                ("inside", &[mega_says(serde_json::json!([{"e": -9}]))]),
                // Busy for a moment.
                (
                    "b",
                    &[
                        mega_says(serde_json::json!(-3)),
                        ResponseTemplate::new(500),
                        mega_says(serde_json::json!([{"g": "https://gfs.mega.nz/b"}])),
                    ],
                ),
            ],
        )
        .await;
        let found = files_of(&server, &folder_link()).await.unwrap();
        let none = |f: &HostFile| f.url.is_empty();
        assert_eq!(
            found.iter().map(none).collect::<Vec<_>>(),
            [false, true, true, false, false]
        );
        assert_eq!(
            outcomes(&found),
            [
                None,
                Some(denied.clone()),
                Some(HostError::NotFound),
                None,
                None
            ]
        );
        assert_eq!(found[3].url, "https://gfs.mega.nz/b");
        assert_eq!(
            (asked(&server, "taken").await, asked(&server, "b").await),
            (1, 3)
        );
        // Not one of them: that is the answer.
        let server = folder_answering(
            &["x", "y"],
            &[
                ("x", &[mega_says(serde_json::json!([-11]))]),
                ("y", &[mega_says(serde_json::json!([{}]))]),
            ],
        )
        .await;
        assert_eq!(files_of(&server, &folder_link()).await, Err(denied));
    }

    #[tokio::test]
    async fn a_mega_that_stays_busy_is_left_alone_for_now() {
        let busy = &[mega_says(serde_json::json!([-3]))][..];
        let server = folder_answering(
            &["a", "p", "q", "r", "s"],
            &[("p", busy), ("q", busy), ("r", busy)],
        )
        .await;
        let found = files_of(&server, &folder_link()).await.unwrap();
        let why = HostError::Refused(BUSY.into());
        let why = || Some(why.clone());
        assert_eq!(outcomes(&found), [None, why(), why(), why(), why()]);
        assert_eq!(
            (asked(&server, "p").await, asked(&server, "s").await),
            (4, 0)
        );
    }

    #[tokio::test]
    async fn waiting_for_mega_ends_when_cancelled() {
        let server =
            folder_answering(&["p"], &[("p", &[mega_says(serde_json::json!([-3]))])]).await;
        let soon = || {
            let cancel = CancellationToken::new();
            let other = cancel.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(200)).await;
                other.cancel();
            });
            cancel
        };
        // In the pause before asking again.
        let long = Duration::from_secs(60);
        let answer = address(&server.uri(), &client(), "shared", "p", long, &soon()).await;
        assert_eq!(answer, Err(HostError::Cancelled));
        // And while a file's address is being asked for.
        let slow = mega_says(serde_json::json!([])).set_delay(Duration::from_secs(60));
        let server = folder_answering(&["p"], &[("p", &[slow])]).await;
        let found = resolve_at(&server.uri(), &client(), &folder_link(), &soon()).await;
        assert_eq!(found, Err(HostError::Cancelled));
        for lost in [
            HostError::Network("gone".into()),
            HostError::Refused("HTTP 509".into()),
        ] {
            assert!(passing(&lost), "{lost:?}");
        }
    }

    /// A listing is all that is asked for until a file's turn comes, and a
    /// folder with more files than can be listed says so.
    #[tokio::test]
    async fn a_huge_folder_is_listed_up_to_the_most_and_says_it_was_cut() {
        let server = MockServer::start().await;
        let cancel = CancellationToken::new();
        for count in [MOST_FILES, MOST_FILES + 1] {
            server.reset().await;
            let mut nodes = vec![folder_node("root", "outside", "Big set")];
            nodes.extend((0..count).map(|i| file_node(&format!("f{i}"), "root", "a.png")));
            answers(
                &server,
                serde_json::json!({"a": "f", "c": 1, "r": 1, "ca": 1}),
                serde_json::json!([{"f": nodes}]),
            )
            .await;
            let found = list_at(&server.uri(), &client(), &folder_link(), &cancel)
                .await
                .unwrap();
            assert_eq!(found.files.len(), MOST_FILES);
            assert_eq!(found.cut, count > MOST_FILES);
            assert_eq!(found.title.as_deref(), Some("Big set"));
            assert_eq!(found.files[0].id, "f0");
            assert!(found.files[0].url.is_empty() && found.files[0].ask.is_some());
            assert_eq!(server.received_requests().await.unwrap().len(), 1);
        }
    }

    /// HMAC and PBKDF2 against numbers other programs give (RFC 4231 and the
    /// PBKDF2-HMAC-SHA512 of "password" and "salt").
    #[test]
    fn hashes_as_the_standards_say() {
        let mac = Hmac::<Sha256>::new(b"Jefe", 64).of(b"what do ya want for nothing?");
        assert_eq!(
            hex::encode(mac),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // A key longer than a block is hashed first.
        let mac = Hmac::<Sha256>::new(&[0xaa; 131], 64)
            .of(b"Test Using Larger Than Block-Size Key - Hash Key First");
        assert_eq!(
            hex::encode(mac),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
        assert_eq!(
            hex::encode(stretch(b"password", b"salt", 2)),
            "e1d9c16aa681708a45f5c7c4e215ceb66e011a2e9f0040713f18aefdb866d53c\
             f76cab2868a39b9f7840edce4fef5a82be67335c77a6068e04112754f27ccf4e"
        );
    }

    #[tokio::test]
    async fn a_locked_link_opens_with_its_password_only() {
        for (folder, swapped) in [(true, false), (false, true)] {
            let (shut, open) = super::locked_link(folder, "hunter2", swapped);
            assert!(matches!(parse_link(&shut), Some(MegaLink::Locked { .. })));
            assert_eq!(unlock(&shut, "hunter2"), Some(open.clone()));
            assert!(parse_link(&open).is_some());
            assert_eq!(unlock(&shut, "hunter3"), None);
            // Nothing is asked of Mega before it is opened.
            let http = crate::net::http::blocked_client();
            let listed = list_at(API, &http, &shut, &CancellationToken::new()).await;
            assert_eq!(listed, Err(HostError::Password));
        }
        for link in [
            "https://mega.nz/#P!AAAA",
            "https://mega.nz/#P!!!!",
            "https://mega.nz/file/a#key",
            "nonsense",
        ] {
            assert_eq!(unlock(link, "x"), None, "{link}");
        }
        assert_eq!(parse_link("https://mega.nz/#P!"), None);
    }

    /// An encrypted download of `size` bytes and the key that opens it.
    fn download(dir: &Path, size: usize) -> (std::path::PathBuf, FileKey) {
        let (k, iv) = ([3u8; 16], [5u8; 16]);
        let plain = vec![9u8; size];
        let mut enc = plain.clone();
        ctr::Ctr128BE::<Aes128>::new(&k.into(), &iv.into()).apply_keystream(&mut enc);
        let src = dir.join(format!("{size}.part"));
        std::fs::write(&src, enc).unwrap();
        (src, FileKey::new(k, iv, reference_mac(&plain, &k, &iv)))
    }

    #[test]
    fn a_broken_saved_key_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (src, good) = download(dir.path(), 10);
        let dest = dir.path().join("out");
        let bad = |change: fn(&mut FileKey)| {
            let mut key = good.clone();
            change(&mut key);
            key
        };
        for key in [
            bad(|k| k.key = "zz".into()),
            bad(|k| k.iv = "00".into()),
            bad(|k| k.mac = Some("x".into())),
            bad(|k| k.mac = Some("00".into())),
        ] {
            let result = decrypt_file(&src, &dest, &key);
            assert!(matches!(result, Err(DecryptError::BadKey)), "{key:?}");
            assert!(!dest.exists());
        }
    }

    #[test]
    fn a_missing_download_or_folder_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let (src, key) = download(dir.path(), 10);
        let dest = dir.path().join("out");
        let missing = dir.path().join("missing");
        let result = decrypt_file(&missing, &dest, &key);
        assert!(matches!(result, Err(DecryptError::Io(_))));
        assert!(!dest.exists());
        let result = decrypt_file(&src, &missing.join("out"), &key);
        assert!(matches!(result, Err(DecryptError::Io(_))));
    }

    /// The null device takes the bytes and cannot put them on a disk.
    #[cfg(windows)]
    #[test]
    fn a_result_that_cannot_be_saved_to_disk_is_not_reported_as_done() {
        let dir = tempfile::tempdir().unwrap();
        let (src, key) = download(dir.path(), 10);
        let result = decrypt_file(&src, Path::new("NUL"), &key);
        assert!(matches!(result, Err(DecryptError::Io(_))), "{result:?}");
    }

    /// Windows refuses to read or write a file another program has locked.
    #[cfg(windows)]
    #[test]
    fn a_file_that_cannot_be_read_or_written_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let locked = |path: &Path| {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .append(true)
                .create(true)
                .open(path)
                .unwrap();
            file.lock().unwrap();
            file
        };
        // The download cannot be read.
        let (src, key) = download(dir.path(), 10);
        let dest = dir.path().join("out");
        let held = locked(&src);
        let result = decrypt_file(&src, &dest, &key);
        assert!(matches!(result, Err(DecryptError::Io(_))), "{result:?}");
        assert!(!dest.exists());
        drop(held);
        // The result cannot be written: small (only written at the end) and
        // large (written on the way).
        for size in [10, 3_000_000] {
            let (src, key) = download(dir.path(), size);
            let held = locked(&dest);
            let result = decrypt_file(&src, &dest, &key);
            assert!(
                matches!(result, Err(DecryptError::Io(_))),
                "{size} {result:?}"
            );
            drop(held);
            assert!(!dest.exists());
        }
    }
}
