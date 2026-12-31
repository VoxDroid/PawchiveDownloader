//! Moves bytes from Pawchive to disk. Transfers write to a `.part` file next to
//! the target and resume it with an HTTP Range request after a pause, a dropped
//! connection or a restart of the app. Finished files are checked against the
//! sha256 in their storage path before they get their real name.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use crate::net::http::{Route, ROUTE};
use crate::net::limiter::is_transient_status;
use crate::net::throttle::Throttle;
use crate::pawchive::client::{describe, PawchiveClient};
use crate::settings::ConflictAction;

use super::filter::Sizes;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum FetchError {
    #[error("cancelled")]
    Cancelled,
    /// The site asked us to slow down; does not count as an attempt.
    #[error("rate limited")]
    RateLimited(Duration),
    #[error("HTTP {0}")]
    Status(u16),
    #[error("{0}")]
    Network(String),
    #[error("{0}")]
    Disk(String),
    #[error("the file does not match its checksum")]
    Checksum,
    /// A bug in the app; never retried, always reported.
    #[error("{0}")]
    Internal(String),
    /// No connection at all (DNS, refused, unreachable): wait for the
    /// network without using up the item's attempts.
    #[error("no connection")]
    Offline,
    /// The server answered with a web page instead of the file (an error
    /// page, a login wall or a captive portal).
    #[error("got a web page instead of the file")]
    NotAFile,
    /// The site works but its media servers do not answer, so only
    /// thumbnails can be had for now.
    #[error("the site's media servers are not answering ({0})")]
    ServerDown(String),
    /// An archive was made, but some files could not be had. Those were tried
    /// as often as allowed already.
    #[error("{reason} (missing: {names})")]
    Incomplete { names: String, reason: String },
    /// The file is smaller or larger than the user wants: nothing was saved.
    #[error("the file's size is not wanted")]
    Size,
    /// A link that cannot work as it is (a Mega link with a wrong key):
    /// reported at once, never retried.
    #[error("{0}")]
    Unusable(String),
    /// An outside host will not give it now: said at once, and may be asked
    /// for again later.
    #[error("{0}")]
    Host(String),
    /// The server's name for the file is one the filters leave out.
    #[error("the file is left out by the filters")]
    Unwanted,
}

/// How long a site's media servers are skipped after they stop answering.
pub const MEDIA_DOWN_FOR: Duration = Duration::from_secs(5 * 60);

impl FetchError {
    /// Whether another attempt may succeed.
    pub fn retryable(&self) -> bool {
        match self {
            FetchError::Cancelled
            | FetchError::Disk(_)
            | FetchError::Internal(_)
            | FetchError::Unusable(_)
            | FetchError::Host(_)
            | FetchError::Unwanted
            | FetchError::Size
            | FetchError::Incomplete { .. }
            | FetchError::ServerDown(_) => false,
            FetchError::Status(s) => is_transient_status(*s),
            _ => true,
        }
    }

    /// Whether the full file is simply not on the server (thumbnail fallback).
    pub fn missing(&self) -> bool {
        matches!(
            self,
            FetchError::Status(403 | 404 | 410) | FetchError::ServerDown(_)
        )
    }
}

/// Whether a file of this name is wanted, asked once the server says it.
pub type NameWanted<'a> = Option<&'a (dyn Fn(&str) -> bool + Sync)>;

/// Live byte counters shared between a transfer and the engine.
#[derive(Debug, Default)]
pub struct Progress {
    pub bytes: AtomicU64,
    pub total: AtomicU64,
    /// Bytes of earlier pieces (archive entries already fetched).
    pub base: AtomicU64,
    /// All pieces are fetched and the archive is being written.
    pub building: std::sync::atomic::AtomicBool,
    /// An archive is being unpacked, and how far it is.
    pub unpacking: std::sync::atomic::AtomicBool,
    pub unpacked: AtomicU64,
    pub unpack_total: AtomicU64,
    /// It only waits for its turn to unpack: it takes no place then.
    pub queued: std::sync::atomic::AtomicBool,
    /// The user stopped the unpacking.
    pub stop_unpack: std::sync::atomic::AtomicBool,
}

impl Progress {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    /// (bytes, total) including earlier pieces.
    pub fn get(&self) -> (u64, u64) {
        let base = self.base.load(Ordering::Relaxed);
        (
            base + self.bytes.load(Ordering::Relaxed),
            base + self.total.load(Ordering::Relaxed),
        )
    }
}

pub fn part_path(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".part");
    target.with_file_name(name)
}

/// `name.ext`, `name (1).ext`, `name (2).ext`, ...
pub fn numbered(path: &Path, n: u32) -> PathBuf {
    if n == 0 {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = match path.extension() {
        Some(ext) => format!("{stem} ({n}).{}", ext.to_string_lossy()),
        None => format!("{stem} ({n})"),
    };
    path.with_file_name(name)
}

/// Decides which file an item writes to. `taken` reports paths another
/// transfer of this app already claimed. None means skip (it exists).
///
/// A part file that no transfer claims was left by this app when it closed
/// or was killed in the middle of a transfer, before the name was saved:
/// the file continues there rather than starting over under a new name
/// next to it.
pub fn choose_target(
    wanted: &Path,
    conflict: ConflictAction,
    taken: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let busy = |p: &Path| p.exists() || taken(p);
    if !busy(wanted) {
        return Some(wanted.to_path_buf());
    }
    match conflict {
        // Replacing a file on disk is fine, but never one another running
        // transfer of this app is writing: that would mix two files.
        ConflictAction::Overwrite if !taken(wanted) => Some(wanted.to_path_buf()),
        ConflictAction::Overwrite => (1..10_000).map(|n| numbered(wanted, n)).find(|p| !busy(p)),
        ConflictAction::Skip if wanted.exists() => None,
        ConflictAction::Skip | ConflictAction::Uniquify => {
            (1..10_000).map(|n| numbered(wanted, n)).find(|p| !busy(p))
        }
    }
}

pub async fn sha256_file(path: PathBuf) -> std::io::Result<String> {
    tokio::task::spawn_blocking(move || {
        seam!("hash", path.display());
        let mut file = std::fs::File::open(&path)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        Ok(hex::encode(hasher.finalize()))
    })
    .await
    .map_err(std::io::Error::other)?
}

/// Some drives only say here that they could not keep the bytes: then nothing
/// is replaced by them. Others cannot do this at all, which is no fault.
pub fn synced(result: std::io::Result<()>) -> std::io::Result<()> {
    use std::io::ErrorKind::{InvalidInput, PermissionDenied, Unsupported};
    // (Windows: ERROR_INVALID_FUNCTION and ERROR_NOT_SUPPORTED, which have no
    // kind of their own.)
    let cannot = |e: &std::io::Error| {
        matches!(e.kind(), InvalidInput | PermissionDenied | Unsupported)
            || cfg!(windows) && matches!(e.raw_os_error(), Some(1 | 50))
    };
    match result {
        Err(e) if !cannot(&e) => Err(e),
        _ => Ok(()),
    }
}

// On SMB a competing mkdir can become visible a moment after EEXIST.
// Retry only mkdir, never the download, and never accept a regular file.
async fn ensure_folder(dir: &Path) -> std::io::Result<()> {
    let result = tokio::fs::create_dir_all(dir).await;
    #[cfg(target_os = "macos")]
    if result
        .as_ref()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
    {
        for ms in [40, 120, 300] {
            tokio::time::sleep(Duration::from_millis(ms)).await;
            match tokio::fs::create_dir_all(dir).await {
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                other => return other,
            }
        }
    }
    result
}

#[cfg(all(test, target_os = "macos"))]
#[tokio::test]
async fn concurrent_mkdir_keeps_existing_files() {
    let tmp = tempfile::tempdir().unwrap();
    let post = tmp.path().join("かは\u{3099}ん/ケ\u{3099}ーム");
    let (a, b) = tokio::join!(ensure_folder(&post), ensure_folder(&post));
    a.unwrap();
    b.unwrap();
    let existing = post.join("original");
    std::fs::write(&existing, b"keep").unwrap();
    assert!(ensure_folder(&existing).await.is_err());
    assert_eq!(std::fs::read(existing).unwrap(), b"keep");
}

fn disk(e: std::io::Error) -> FetchError {
    FetchError::Disk(disk_words(&e))
}

/// What went wrong with a file, in the words the window knows.
pub fn disk_words(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied => "permission denied".into(),
        std::io::ErrorKind::StorageFull => "the disk is full".into(),
        _ => e.to_string(),
    }
}

fn content_range_start(value: &str) -> Option<u64> {
    // "bytes 100-199/200"
    let range = value.strip_prefix("bytes ")?;
    let start = range.find('-').map_or(range, |end| &range[..end]);
    start.trim().parse().ok()
}

fn content_range_total(value: &str) -> Option<u64> {
    let total = value.rsplit_once('/').map_or(value, |(_, total)| total);
    total.trim().parse().ok()
}

/// Whether the file on the server is newer than the part of it that is here:
/// going on would join two different files. The server's own clock counts, as
/// far back as the part was last written to. One that dates everything "just
/// now" says nothing.
fn changed_since(modified: Option<&str>, date: Option<&str>, idle: Duration) -> bool {
    let read = |text: Option<&str>| {
        let at = chrono::DateTime::parse_from_rfc2822(text?.trim()).ok()?;
        Some(at.timestamp())
    };
    let (Some(modified), Some(date)) = (read(modified), read(date)) else {
        return false;
    };
    let written = date.saturating_sub_unsigned(idle.as_secs());
    modified > written + 2 && modified < date - 30
}

pub struct Fetcher {
    pub client: Arc<PawchiveClient>,
    pub throttle: Arc<Throttle>,
}

impl Fetcher {
    /// Downloads `url` into `part`, resuming what is already there. Returns
    /// the file's size once complete.
    pub async fn fetch(
        &self,
        url: &str,
        part: &Path,
        // The file's real name, to tell an HTML file from an error page.
        name: &str,
        progress: &Progress,
        cancel: &CancellationToken,
    ) -> Result<u64, FetchError> {
        self.fetch_sized(url, part, name, None, progress, cancel)
            .await
    }

    /// Like `fetch`, for a file that is only wanted in certain sizes. What
    /// the server says of the size decides before anything is transferred.
    pub async fn fetch_sized(
        &self,
        url: &str,
        part: &Path,
        name: &str,
        sizes: Option<Sizes>,
        progress: &Progress,
        cancel: &CancellationToken,
    ) -> Result<u64, FetchError> {
        self.fetch_any(url, part, name, None, sizes, None, progress, cancel)
            .await
            .map(|(bytes, _)| bytes)
    }

    /// Like `fetch_sized`, for a file of an outside host, with extra request
    /// headers; also returns the file name the server offered
    /// (Content-Disposition), if any. No checksum tells there whether the file
    /// is another one by now, so its date does.
    #[allow(clippy::too_many_arguments)]
    pub async fn fetch_with(
        &self,
        url: &str,
        part: &Path,
        name: &str,
        headers: &[(String, String)],
        sizes: Option<Sizes>,
        wanted: NameWanted<'_>,
        progress: &Progress,
        cancel: &CancellationToken,
    ) -> Result<(u64, Option<String>), FetchError> {
        let headers = Some(headers);
        self.fetch_any(url, part, name, headers, sizes, wanted, progress, cancel)
            .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_any(
        &self,
        url: &str,
        part: &Path,
        name: &str,
        // Of an outside host.
        headers: Option<&[(String, String)]>,
        sizes: Option<Sizes>,
        wanted: NameWanted<'_>,
        progress: &Progress,
        cancel: &CancellationToken,
    ) -> Result<(u64, Option<String>), FetchError> {
        let result = self
            .fetch_if(url, part, name, headers, sizes, wanted, progress, cancel)
            .await
            // Not every server says it.
            .and_then(|(bytes, offered)| match sizes {
                Some(s) if bytes > 0 && !s.allow(bytes) => Err(FetchError::Size),
                _ => Ok((bytes, offered)),
            });
        if matches!(result, Err(FetchError::Size | FetchError::Unwanted)) {
            let _ = tokio::fs::remove_file(part).await;
            progress.total.store(0, Ordering::Relaxed);
            progress.bytes.store(0, Ordering::Relaxed);
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    async fn fetch_if(
        &self,
        url: &str,
        part: &Path,
        name: &str,
        outside: Option<&[(String, String)]>,
        sizes: Option<Sizes>,
        wanted: NameWanted<'_>,
        progress: &Progress,
        cancel: &CancellationToken,
    ) -> Result<(u64, Option<String>), FetchError> {
        if let Some(dir) = part.parent() {
            ensure_folder(dir).await.map_err(disk)?;
        }
        let here = tokio::fs::metadata(part).await.ok();
        let mut existing = here.as_ref().map_or(0, |m| m.len());
        // (Such a link refuses to go on in the middle: what is there is written
        // over.)
        if crate::pawchive::relay::starts_over(url) {
            existing = 0;
        }
        let idle = here
            .and_then(|m| m.modified().ok())
            .and_then(|at| at.elapsed().ok())
            .unwrap_or_default();
        let mut request = self
            .client
            .http()
            .get(self.client.target(url))
            .header("Accept", "*/*")
            // Byte ranges must refer to the file itself, never a compressed copy.
            .header("Accept-Encoding", "identity");
        if existing > 0 {
            request = request.header("Range", format!("bytes={existing}-"));
        }
        for (k, v) in outside.unwrap_or_default() {
            request = request.header(k.as_str(), v.as_str());
        }
        if let Some(site) = self.client.media_down(url) {
            return Err(FetchError::ServerDown(site));
        }
        if let Some(sizes) = sizes.filter(|_| existing == 0 && outside.is_none()) {
            match self.size_of(url, cancel).await? {
                Some(total) if !sizes.allow(total) => return Err(FetchError::Size),
                // (Called off meanwhile, the next step notices.)
                _ => drop(self.client.limiter.pace(url, cancel).await),
            }
        }
        // Which media server the site sends this request on to; one that is
        // down is not gone to at all. (A route of its own: where the size was
        // asked says nothing of where this one fails.)
        let route = Route::avoiding(self.client.down_sites());
        let answer = async {
            match ROUTE.scope(Arc::clone(&route), request.send()).await {
                Ok(response) => Ok(response),
                Err(e) if !e.is_connect() => Err(route
                    .stopped_before()
                    .map_or_else(|| FetchError::Network(describe(&e)), FetchError::ServerDown)),
                // The site answers but its media server does not: that server
                // is down, which waiting for the network will not fix.
                Err(e) if self.client.site_answers(url).await => {
                    let failed =
                        self.client
                            .media_server_failed(url, route.sent_to(), MEDIA_DOWN_FOR);
                    // (The site itself, which answers again: tried again.)
                    Err(failed
                        .map_or_else(|| FetchError::Network(describe(&e)), FetchError::ServerDown))
                }
                // Nor will it when one outside host is out of reach while the
                // sites are not.
                Err(e) if self.client.others_answer(url).await => {
                    Err(FetchError::Network(describe(&e)))
                }
                Err(_) => Err(FetchError::Offline),
            }
        };
        let response = tokio::select! {
            r = answer => r?,
            _ = cancel.cancelled() => return Err(FetchError::Cancelled),
        };
        let status = response.status().as_u16();
        let headers = response.headers().clone();
        let header = |name: &str| {
            headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string)
        };
        if let Some(cooldown) =
            self.client
                .limiter
                .note(url, status, header("retry-after").as_deref())
        {
            return Err(FetchError::RateLimited(cooldown));
        }
        // Media servers never send HTML for a file; when one does it is an
        // error page or a login wall, which must not be saved as the file.
        // (Read from its bytes: Google Drive writes the name in plain UTF-8,
        // which is no header text to `to_str`.)
        let offered = headers
            .get("content-disposition")
            .and_then(|v| crate::hosts::disposition_name(&String::from_utf8_lossy(v.as_bytes())));
        let html =
            header("content-type").is_some_and(|t| t.to_ascii_lowercase().starts_with("text/html"));
        let lower = name.to_ascii_lowercase();
        let wants_html = lower.ends_with(".html") || lower.ends_with(".htm");
        if html && !wants_html && (200..300).contains(&status) {
            return Err(FetchError::NotAFile);
        }
        let refused = |name: &String| wanted.is_some_and(|wanted| !wanted(name));
        if (200..300).contains(&status) && offered.as_ref().is_some_and(refused) {
            return Err(FetchError::Unwanted);
        }
        let mut append = false;
        // Of the whole file, where the answer is a piece of it.
        let mut whole = None;
        match status {
            206 => {
                let start = header("content-range")
                    .as_deref()
                    .and_then(content_range_start);
                let changed = outside.is_some()
                    && changed_since(
                        header("last-modified").as_deref(),
                        header("date").as_deref(),
                        idle,
                    );
                if start == Some(existing) && !changed {
                    append = true;
                    whole = header("content-range")
                        .as_deref()
                        .and_then(content_range_total);
                } else {
                    // The server sent a different piece than asked: start over.
                    return Err(self.restart(part).await);
                }
            }
            200 => existing = 0,
            416 => {
                let total = header("content-range")
                    .as_deref()
                    .and_then(content_range_total);
                if existing > 0 && total == Some(existing) {
                    progress.total.store(existing, Ordering::Relaxed);
                    progress.bytes.store(existing, Ordering::Relaxed);
                    return Ok((existing, offered));
                }
                return Err(self.restart(part).await);
            }
            s => return Err(FetchError::Status(s)),
        }
        let length = response.content_length();
        // (A server can send less than what is left: the next try goes on.)
        let total = whole
            .or(length.map(|l| l.saturating_add(existing)))
            .unwrap_or(0);
        // (An empty answer is a fault, not a small file.)
        if total > 0 && sizes.is_some_and(|s| !s.allow(total)) {
            return Err(FetchError::Size);
        }
        progress.total.store(total, Ordering::Relaxed);
        progress.bytes.store(existing, Ordering::Relaxed);

        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(part)
            .await
            .map_err(disk)?;
        let mut written = existing;
        let mut stream = response.bytes_stream();
        loop {
            let next = tokio::select! {
                chunk = stream.next() => chunk,
                _ = cancel.cancelled() => {
                    let _ = file.flush().await;
                    return Err(FetchError::Cancelled);
                }
            };
            let Some(chunk) = next else { break };
            let chunk = match chunk {
                Ok(c) => c,
                Err(e) => {
                    let _ = file.flush().await;
                    return Err(FetchError::Network(describe(&e)));
                }
            };
            file.write_all(&chunk).await.map_err(disk)?;
            written += chunk.len() as u64;
            progress.bytes.store(written, Ordering::Relaxed);
            tokio::select! {
                _ = self.throttle.consume(chunk.len()) => {},
                _ = cancel.cancelled() => {
                    let _ = file.flush().await;
                    return Err(FetchError::Cancelled);
                }
            }
        }
        file.flush().await.map_err(disk)?;
        synced(file.sync_all().await).map_err(disk)?;
        drop(file);
        if total > 0 && written < total {
            // Keep the part: the next attempt resumes from here.
            return Err(FetchError::Network("connection dropped".into()));
        }
        progress.total.store(written, Ordering::Relaxed);
        Ok((written, offered))
    }

    /// How large a file is, asked for with its first byte. Megabytes of it would
    /// be on their way before the answer to a request for all of it can be
    /// refused. None where the server does not say: then the download tells.
    async fn size_of(
        &self,
        url: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<u64>, FetchError> {
        let request = self
            .client
            .http()
            .get(self.client.target(url))
            .header("Accept", "*/*")
            .header("Accept-Encoding", "identity")
            .header("Range", "bytes=0-0");
        let route = Route::avoiding(self.client.down_sites());
        let answer = tokio::select! {
            r = ROUTE.scope(route, request.send()) => r,
            _ = cancel.cancelled() => return Err(FetchError::Cancelled),
        };
        let Ok(answer) = answer else {
            return Ok(None);
        };
        let header = |name: &str| answer.headers().get(name).and_then(|v| v.to_str().ok());
        let status = answer.status().as_u16();
        let limiter = &self.client.limiter;
        if let Some(cooldown) = limiter.note(url, status, header("retry-after")) {
            return Err(FetchError::RateLimited(cooldown));
        }
        let range = header("content-range").filter(|_| status == 206);
        Ok(range.and_then(content_range_total))
    }

    /// Drops what is there; the error makes the next try start over.
    async fn restart(&self, part: &Path) -> FetchError {
        let _ = tokio::fs::remove_file(part).await;
        FetchError::Network("resume refused, starting over".into())
    }
}

/// Checks a finished part file against the expected sha256.
pub async fn verify(part: &Path, expected: Option<&str>) -> Result<(), FetchError> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let actual = sha256_file(part.to_path_buf()).await.map_err(disk)?;
    if actual.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        let _ = tokio::fs::remove_file(part).await;
        Err(FetchError::Checksum)
    }
}

/// Sets when a file was last changed. Best effort: some drives keep no dates,
/// and the file is as good without.
pub fn set_date(path: &Path, at_ms: i64) -> std::io::Result<()> {
    // (A site can send a year no system has.)
    if at_ms > crate::store::LAST_TIME {
        return Ok(());
    }
    let since = Duration::from_millis(u64::try_from(at_ms).unwrap_or(0));
    let file = std::fs::File::options().write(true).open(path)?;
    file.set_modified(std::time::UNIX_EPOCH + since)
}

/// Gives a finished part file its real name.
pub async fn finish(part: &Path, target: &Path) -> Result<(), FetchError> {
    tokio::fs::rename(part, target).await.map_err(disk)
}

/// Writes a small text file in one go (via a part file, so it is never half written).
pub async fn write_text(target: &Path, text: &str) -> Result<u64, FetchError> {
    // (An empty path has no parent; making "" does nothing.)
    let dir = target.parent().unwrap_or(Path::new(""));
    ensure_folder(dir).await.map_err(disk)?;
    let part = part_path(target);
    tokio::fs::write(&part, text.as_bytes())
        .await
        .map_err(disk)?;
    finish(&part, target).await?;
    Ok(text.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_conflicting_names() {
        assert_eq!(
            numbered(Path::new("/a/b.png"), 2),
            PathBuf::from("/a/b (2).png")
        );
        assert_eq!(numbered(Path::new("/a/b"), 1), PathBuf::from("/a/b (1)"));
        assert_eq!(
            part_path(Path::new("/a/b.png")),
            PathBuf::from("/a/b.png.part")
        );
    }

    #[test]
    fn chooses_targets() {
        let dir = tempfile::tempdir().unwrap();
        let wanted = dir.path().join("x.txt");
        assert_eq!(
            choose_target(&wanted, ConflictAction::Skip, |_| false),
            Some(wanted.clone())
        );
        // Another file of the same download wants the name: Skip numbers it
        // rather than losing it; only a file already on disk is skipped.
        let other = wanted.clone();
        assert_eq!(
            choose_target(&wanted, ConflictAction::Skip, move |p| p == other),
            Some(dir.path().join("x (1).txt"))
        );
        std::fs::write(&wanted, "1").unwrap();
        assert_eq!(
            choose_target(&wanted, ConflictAction::Skip, |_| false),
            None
        );
        assert_eq!(
            choose_target(&wanted, ConflictAction::Overwrite, |_| false),
            Some(wanted.clone())
        );
        let first = dir.path().join("x (1).txt");
        assert_eq!(
            choose_target(&wanted, ConflictAction::Uniquify, |_| false),
            Some(first.clone())
        );
        let taken = first.clone();
        assert_eq!(
            choose_target(&wanted, ConflictAction::Uniquify, move |p| p == taken),
            Some(dir.path().join("x (2).txt"))
        );
    }

    #[test]
    fn a_left_over_part_file_is_continued() {
        let dir = tempfile::tempdir().unwrap();
        let wanted = dir.path().join("01_a.jpg");
        std::fs::write(part_path(&wanted), "half").unwrap();
        for conflict in [
            ConflictAction::Skip,
            ConflictAction::Uniquify,
            ConflictAction::Overwrite,
        ] {
            assert_eq!(
                choose_target(&wanted, conflict, |_| false),
                Some(wanted.clone())
            );
        }
        // Unless a running transfer is writing it.
        let busy = wanted.clone();
        assert_eq!(
            choose_target(&wanted, ConflictAction::Uniquify, move |p| p == busy),
            Some(dir.path().join("01_a (1).jpg"))
        );
    }

    #[test]
    fn classifies_errors() {
        assert!(FetchError::Status(503).retryable());
        assert!(!FetchError::Status(404).retryable());
        assert!(FetchError::Status(404).missing());
        assert!(FetchError::Network("x".into()).retryable());
        assert!(!FetchError::Disk("x".into()).retryable());
        assert!(FetchError::Checksum.retryable());
        assert_eq!(content_range_start("bytes 100-199/200"), Some(100));
        assert_eq!(content_range_total("bytes */200"), Some(200));
    }

    #[test]
    fn a_date_beyond_every_calendar_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        std::fs::write(&path, b"x").unwrap();
        let at = || path.metadata().unwrap().modified().unwrap();
        let before = at();
        set_date(&path, i64::MAX).unwrap();
        assert_eq!(at(), before);
        set_date(&path, 1_000).unwrap();
        assert_eq!(at(), std::time::UNIX_EPOCH + Duration::from_secs(1));
    }

    #[tokio::test]
    async fn an_unreachable_server_is_offline_not_a_failure() {
        let client = PawchiveClient::new(
            reqwest::Client::new(),
            crate::net::limiter::SiteLimiter::new(5, Duration::ZERO),
        );
        let fetcher = Fetcher {
            client: Arc::new(client),
            throttle: Arc::new(Throttle::new(0)),
        };
        let dir = tempfile::tempdir().unwrap();
        let result = fetcher
            .fetch(
                "http://127.0.0.1:9/file.bin",
                &dir.path().join("f.part"),
                "file.bin",
                &Progress::default(),
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(result, Err(FetchError::Offline));
        assert!(FetchError::Offline.retryable());
        assert!(FetchError::NotAFile.retryable());
        assert!(!FetchError::Internal("x".into()).retryable());
    }

    #[tokio::test]
    async fn hashes_and_writes_files() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("sub/t.txt");
        assert_eq!(write_text(&target, "abc").await.unwrap(), 3);
        let hash = sha256_file(target.clone()).await.unwrap();
        assert_eq!(
            hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(verify(&target, Some(&hash.to_uppercase())).await.is_ok());
        assert_eq!(verify(&target, Some("00")).await, Err(FetchError::Checksum));
        assert!(!target.exists());
    }

    fn fetcher(speed: u64) -> Fetcher {
        Fetcher {
            client: Arc::new(PawchiveClient::new(
                reqwest::Client::new(),
                crate::net::limiter::SiteLimiter::new(5, Duration::ZERO),
            )),
            throttle: Arc::new(Throttle::new(speed)),
        }
    }

    async fn get(f: &Fetcher, url: &str, part: &Path) -> Result<u64, FetchError> {
        f.fetch(
            url,
            part,
            "file.bin",
            &Progress::default(),
            &CancellationToken::new(),
        )
        .await
    }

    async fn answering(response: wiremock::ResponseTemplate) -> wiremock::MockServer {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(response)
            .mount(&server)
            .await;
        server
    }

    /// A server that sends these bytes and then closes, or holds the
    /// connection open.
    async fn raw_server(answer: &'static str, hold: bool) -> String {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file.bin", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = [0u8; 4096];
                let _ = socket.read(&mut request).await;
                let _ = socket.write_all(answer.as_bytes()).await;
                if hold {
                    held.push(socket);
                }
            }
        });
        url
    }

    #[tokio::test]
    async fn a_size_not_wanted_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("a.part");
        let progress = Progress::default();
        let cancel = CancellationToken::new();
        let f = fetcher(0);
        let sizes = |min, max| Some(Sizes { min, max });
        // The server says the size, or it is only known at the end.
        let said = answering(wiremock::ResponseTemplate::new(200).set_body_bytes(vec![7; 9])).await;
        let unsaid = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nninebytes";
        let unsaid = raw_server(unsaid, false).await;
        for url in [said.uri(), unsaid] {
            for wrong in [sizes(10, 99), sizes(0, 8)] {
                std::fs::write(&part, b"").unwrap();
                let result = f
                    .fetch_sized(&url, &part, "a.bin", wrong, &progress, &cancel)
                    .await;
                assert_eq!(result, Err(FetchError::Size));
                assert!(!part.exists());
                assert_eq!(progress.get(), (0, 0));
            }
            for right in [sizes(9, 9), None] {
                let result = f
                    .fetch_sized(&url, &part, "a.bin", right, &progress, &cancel)
                    .await;
                assert_eq!(result, Ok(9));
                std::fs::remove_file(&part).unwrap();
            }
        }
        // Nothing at all is a fault of the server, for the checksum to find.
        let empty = answering(wiremock::ResponseTemplate::new(200)).await;
        let result = f
            .fetch_sized(
                &empty.uri(),
                &part,
                "a.bin",
                sizes(5, 0),
                &progress,
                &cancel,
            )
            .await;
        assert_eq!(result, Ok(0));
        assert!(!FetchError::Size.retryable() && !FetchError::Size.missing());
    }

    /// Refused after a look at one byte: nobody asks for the file itself.
    #[tokio::test]
    async fn a_file_of_a_size_not_wanted_is_not_asked_for() {
        use wiremock::{matchers::header, Mock, ResponseTemplate};
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("a.part");
        let progress = Progress::default();
        let server = wiremock::MockServer::start().await;
        let first = ResponseTemplate::new(206)
            .insert_header("content-range", "bytes 0-0/9")
            .set_body_bytes(vec![7]);
        Mock::given(header("range", "bytes=0-0"))
            .respond_with(first)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(wiremock::matchers::any())
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![7; 9]))
            .mount(&server)
            .await;
        let f = fetcher(0);
        let url = server.uri();
        let ask = |max, cancel: CancellationToken| {
            let (f, url, part, progress) = (&f, &url, &part, &progress);
            async move {
                let sizes = Some(Sizes { min: 0, max });
                f.fetch_sized(url, part, "a.bin", sizes, progress, &cancel)
                    .await
            }
        };
        let asked = || async { server.received_requests().await.unwrap().len() };
        assert_eq!(ask(8, Default::default()).await, Err(FetchError::Size));
        assert_eq!(asked().await, 1);
        assert_eq!(ask(9, Default::default()).await, Ok(9));
        assert_eq!(asked().await, 3);
        std::fs::remove_file(&part).unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(ask(9, cancel).await, Err(FetchError::Cancelled));

        // The site asks for a pause, or is not there.
        let busy = answering(ResponseTemplate::new(429)).await.uri();
        for (url, limited) in [(&busy[..], true), ("http://127.0.0.1:9/x", false)] {
            let sizes = Some(Sizes { min: 0, max: 9 });
            let cancel = CancellationToken::new();
            let result = f.fetch_sized(url, &part, "a.bin", sizes, &progress, &cancel);
            let told = matches!(result.await, Err(FetchError::RateLimited(_)));
            assert_eq!(told, limited);
        }
    }

    #[tokio::test]
    async fn a_resume_the_server_answers_wrongly_starts_over() {
        use wiremock::ResponseTemplate;
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("f.part");
        let refused = Err(FetchError::Network("resume refused, starting over".into()));
        for response in [
            // Another piece than asked.
            ResponseTemplate::new(206).insert_header("content-range", "bytes 0-9/20"),
            // Past the end of a file of another length, or of unknown length.
            ResponseTemplate::new(416).insert_header("content-range", "bytes */20"),
            ResponseTemplate::new(416),
        ] {
            std::fs::write(&part, b"12345").unwrap();
            let server = answering(response).await;
            assert_eq!(get(&fetcher(0), &server.uri(), &part).await, refused);
            assert!(!part.exists());
        }
        // Past the end of exactly what is there: the part is the whole file.
        std::fs::write(&part, b"12345").unwrap();
        let server = answering(
            ResponseTemplate::new(416)
                .insert_header("content-range", "bytes */5")
                .insert_header("content-disposition", "attachment; filename=\"real.zip\""),
        )
        .await;
        let progress = Progress::default();
        let done = fetcher(0)
            .fetch_with(
                &server.uri(),
                &part,
                "file.bin",
                &[],
                None,
                None,
                &progress,
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(done, Ok((5, Some("real.zip".into()))));
        assert_eq!(progress.get(), (5, 5));
        assert_eq!(std::fs::read(&part).unwrap(), b"12345");
    }

    /// A server may send less than was asked for: the rest comes with the next
    /// try, and the file is not taken for whole.
    #[tokio::test]
    async fn a_piece_of_a_file_is_not_the_file() {
        use wiremock::ResponseTemplate;
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("f.part");
        std::fs::write(&part, b"12345").unwrap();
        let piece = ResponseTemplate::new(206).insert_header("content-range", "bytes 5-7/10");
        let server = answering(piece.set_body_bytes("678")).await;
        let dropped = Err(FetchError::Network("connection dropped".into()));
        assert_eq!(get(&fetcher(0), &server.uri(), &part).await, dropped);
        assert_eq!(std::fs::read(&part).unwrap(), b"12345678");
    }

    /// Outside files have no checksum: one that was replaced since is not put
    /// together from both.
    #[tokio::test]
    async fn a_file_replaced_meanwhile_starts_over() {
        use wiremock::ResponseTemplate;
        let day = Duration::from_secs(86_400);
        let on = |d: u32| format!("Fri, {d} Dec 2026 12:00:00 GMT");
        let (modified, date) = (Some(on(18)), Some(on(25)));
        let changed = |idle| changed_since(modified.as_deref(), date.as_deref(), idle);
        assert!(changed(day * 8));
        assert!(!changed(day * 6));
        // Dated "now", or not at all, or without the server's clock.
        assert!(!changed_since(date.as_deref(), date.as_deref(), day));
        assert!(!changed_since(None, date.as_deref(), day));
        assert!(!changed_since(modified.as_deref(), Some("today"), day));

        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("f.part");
        std::fs::write(&part, b"12345").unwrap();
        let old = std::time::SystemTime::now() - day * 8;
        let file = std::fs::File::options().write(true).open(&part).unwrap();
        file.set_modified(old).unwrap();
        drop(file);
        let rest = ResponseTemplate::new(206)
            .insert_header("content-range", "bytes 5-9/10")
            .insert_header("last-modified", on(18).as_str())
            .insert_header("date", on(25).as_str());
        let server = answering(rest.set_body_bytes("67890")).await;
        let (progress, cancel) = (Progress::default(), CancellationToken::new());
        let got = fetcher(0)
            .fetch_with(
                &server.uri(),
                &part,
                "f",
                &[],
                None,
                None,
                &progress,
                &cancel,
            )
            .await;
        let refused = Err(FetchError::Network("resume refused, starting over".into()));
        assert_eq!(got, refused);
        assert!(!part.exists());
    }

    /// A file whose name only the server says is left out before it is
    /// transferred, and leaves nothing behind.
    #[tokio::test]
    async fn a_name_that_is_not_wanted_is_not_downloaded() {
        let server = answering(
            wiremock::ResponseTemplate::new(200)
                .insert_header("content-disposition", "attachment; filename=\"layers.psd\"")
                .set_body_bytes(b"abc".to_vec()),
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("f.part");
        let no_psd = |name: &str| !name.ends_with(".psd");
        let (progress, cancel) = (Progress::default(), CancellationToken::new());
        let done = fetcher(0)
            .fetch_with(
                &server.uri(),
                &part,
                "file-1",
                &[],
                None,
                Some(&no_psd),
                &progress,
                &cancel,
            )
            .await;
        assert_eq!(done, Err(FetchError::Unwanted));
        assert!(!part.exists());
    }

    #[tokio::test]
    async fn refusals_and_error_pages_are_not_saved() {
        use wiremock::ResponseTemplate;
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("f.part");
        let server = answering(ResponseTemplate::new(404)).await;
        assert_eq!(
            get(&fetcher(0), &server.uri(), &part).await,
            Err(FetchError::Status(404))
        );
        let server = answering(ResponseTemplate::new(429).insert_header("retry-after", "7")).await;
        let limited = get(&fetcher(0), &server.uri(), &part).await;
        assert!(
            matches!(limited, Err(FetchError::RateLimited(d)) if d >= Duration::from_secs(7)),
            "{limited:?}"
        );
        let page =
            ResponseTemplate::new(200).set_body_raw("<p>log in</p>", "text/html; charset=utf-8");
        let server = answering(page).await;
        assert_eq!(
            get(&fetcher(0), &server.uri(), &part).await,
            Err(FetchError::NotAFile)
        );
        assert!(!part.exists());
        // A file that is meant to be a web page is one.
        for name in ["a.HTML", "a.htm"] {
            let done = fetcher(0)
                .fetch(
                    &server.uri(),
                    &part,
                    name,
                    &Progress::default(),
                    &CancellationToken::new(),
                )
                .await;
            assert_eq!(done, Ok(13), "{name}");
            assert_eq!(std::fs::read(&part).unwrap(), b"<p>log in</p>");
            std::fs::remove_file(&part).unwrap();
        }
    }

    #[tokio::test]
    async fn a_resume_appends_and_sends_the_extra_headers() {
        use wiremock::matchers::{header, method};
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(method("GET"))
            .and(header("range", "bytes=3-"))
            .and(header("cookie", "k=v"))
            .respond_with(
                wiremock::ResponseTemplate::new(206)
                    .insert_header("content-range", "bytes 3-5/6")
                    .set_body_bytes(b"def".to_vec()),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("sub/f.part");
        std::fs::create_dir_all(part.parent().unwrap()).unwrap();
        std::fs::write(&part, b"abc").unwrap();
        let progress = Progress::default();
        let headers = [("Cookie".to_string(), "k=v".to_string())];
        let done = fetcher(0)
            .fetch_with(
                &server.uri(),
                &part,
                "f.bin",
                &headers,
                None,
                None,
                &progress,
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(done, Ok((6, None)));
        assert_eq!(std::fs::read(&part).unwrap(), b"abcdef");
        assert_eq!(progress.get(), (6, 6));
    }

    #[tokio::test]
    async fn a_name_written_in_plain_utf8_is_read() {
        let name = "セット é.zip";
        let value = format!("attachment; filename=\"{name}\"");
        let value = reqwest::header::HeaderValue::from_bytes(value.as_bytes()).unwrap();
        let server = answering(
            wiremock::ResponseTemplate::new(200)
                .insert_header("content-disposition", value)
                .set_body_bytes(b"abc".to_vec()),
        )
        .await;
        let dir = tempfile::tempdir().unwrap();
        let done = fetcher(0)
            .fetch_with(
                &server.uri(),
                &dir.path().join("f.part"),
                "file-1",
                &[],
                None,
                None,
                &Progress::default(),
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(done, Ok((3, Some(name.to_string()))));
    }

    #[tokio::test]
    async fn a_media_server_that_stops_answering_is_skipped_for_a_while() {
        let f = fetcher(0);
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("f.part");
        let url = "http://127.0.0.1:9/file.bin";
        // The site answered before, but not now: the connection is lost.
        f.client.note_site_ok(url);
        assert_eq!(get(&f, url, &part).await, Err(FetchError::Offline));
        assert_eq!(f.client.media_down(url), None);
        // The site itself answers, so it is the media server.
        let site = wiremock::MockServer::start().await;
        f.client.note_site_ok(&site.uri());
        let error = FetchError::ServerDown("127.0.0.1:9".into());
        assert!(!error.retryable() && error.missing());
        let down = Err(error);
        assert_eq!(get(&f, url, &part).await, down);
        assert_eq!(f.client.media_down(url).as_deref(), Some("127.0.0.1:9"));
        // The next file does not even try.
        assert_eq!(get(&f, url, &part).await, down);
        assert!(!FetchError::Unusable("x".into()).retryable());
        assert!(!FetchError::Cancelled.retryable());
    }

    /// Kemono and Coomer send a file's request on to one of their media
    /// servers. One that is dead takes its own files with it, not the site's.
    #[tokio::test]
    async fn a_dead_server_behind_a_redirect_does_not_block_the_site() {
        use wiremock::matchers::path;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let (site, live, other) = (
            MockServer::start().await,
            MockServer::start().await,
            MockServer::start().await,
        );
        // Nothing listens on the dead one.
        let dead = "http://127.0.0.1:1";
        for (at, to) in [
            ("/dead", format!("{dead}/f.bin")),
            ("/live", format!("{}/f.bin", live.uri())),
            ("/other", format!("{}/f.bin", other.uri())),
        ] {
            Mock::given(path(at))
                .respond_with(ResponseTemplate::new(302).insert_header("Location", to.as_str()))
                .mount(&site)
                .await;
        }
        Mock::given(path("/f.bin"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"abc".to_vec()))
            .mount(&live)
            .await;
        // (The app's own client: it is the one that tells where it was sent.)
        let proxy = crate::net::http::ProxySettings {
            mode: crate::net::http::ProxyMode::None,
            ..Default::default()
        };
        let mut f = fetcher(0);
        f.client = Arc::new(PawchiveClient::new(
            crate::net::http::build_client(&proxy).unwrap(),
            crate::net::limiter::SiteLimiter::new(5, Duration::ZERO),
        ));
        f.client.note_site_ok(&site.uri());
        let dir = tempfile::tempdir().unwrap();
        let part = |name: &str| dir.path().join(name);
        let url = |at: &str| format!("{}{at}", site.uri());
        let down = Err(FetchError::ServerDown("127.0.0.1:1".into()));
        assert_eq!(get(&f, &url("/dead"), &part("a")).await, down);
        assert_eq!(f.client.down_sites(), ["127.0.0.1:1"]);
        assert_eq!(get(&f, &url("/live"), &part("b")).await, Ok(3));
        assert_eq!(get(&f, &url("/dead"), &part("c")).await, down);
        // A server known to be down is not gone to at all, also when the size
        // is asked for first.
        f.client.mark_media_down(&other.uri(), MEDIA_DOWN_FOR);
        let skipped = Err(FetchError::ServerDown(crate::pawchive::client::host_key(
            &other.uri(),
        )));
        assert_eq!(get(&f, &url("/other"), &part("d")).await, skipped);
        let sizes = Some(Sizes { min: 0, max: 5 });
        let asked = f
            .fetch_sized(
                &url("/other"),
                &part("e"),
                "file.bin",
                sizes,
                &Progress::default(),
                &CancellationToken::new(),
            )
            .await;
        assert_eq!(asked, skipped);
        assert!(other.received_requests().await.unwrap().is_empty());
        // The site itself refusing once while it answers: tried again, and
        // never skipped. (Its plain server refuses the https handshake.)
        let secure = url("/live").replacen("http:", "https:", 1);
        let failed = get(&f, &secure, &part("g")).await;
        assert!(matches!(failed, Err(FetchError::Network(_))), "{failed:?}");
        assert_eq!(f.client.media_down(&secure), None);
    }

    /// The size is asked first and leads to a media server; the download then
    /// cannot reach the site at all. That server did nothing wrong.
    #[tokio::test]
    async fn a_failed_download_is_not_blamed_on_where_the_size_was_asked() {
        use std::io::{Read, Write};
        let node = answering(
            wiremock::ResponseTemplate::new(206)
                .insert_header("content-range", "bytes 0-0/3")
                .set_body_bytes(b"a".to_vec()),
        )
        .await;
        let other = answering(wiremock::ResponseTemplate::new(200)).await;
        // Sends one request on to the server, then takes no more.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f.bin", listener.local_addr().unwrap());
        let to = format!("{}/f.bin", node.uri());
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            drop(listener);
            let mut request = Vec::new();
            let mut part = [0u8; 1024];
            while !request.ends_with(b"\r\n\r\n") {
                let read = socket.read(&mut part).unwrap();
                request.extend_from_slice(&part[..read]);
            }
            let answer = format!(
                "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            socket.write_all(answer.as_bytes()).unwrap();
        });
        let proxy = crate::net::http::ProxySettings {
            mode: crate::net::http::ProxyMode::None,
            ..Default::default()
        };
        let mut f = fetcher(0);
        f.client = Arc::new(PawchiveClient::new(
            crate::net::http::build_client(&proxy).unwrap(),
            crate::net::limiter::SiteLimiter::new(5, Duration::ZERO),
        ));
        // The site answered before, and does again.
        f.client.note_site_ok(&other.uri());
        let dir = tempfile::tempdir().unwrap();
        let failed = f
            .fetch_sized(
                &url,
                &dir.path().join("f.part"),
                "f.bin",
                Some(Sizes { min: 0, max: 5 }),
                &Progress::default(),
                &CancellationToken::new(),
            )
            .await;
        let asked = crate::pawchive::client::host_key(&url);
        assert_eq!(failed, Err(FetchError::ServerDown(asked.clone())));
        assert_eq!(f.client.down_sites(), [asked]);
        assert_eq!(node.received_requests().await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_connection_that_breaks_keeps_what_arrived() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("f.part");
        // No answer at all.
        let url = raw_server("", false).await;
        let lost = get(&fetcher(0), &url, &part).await;
        assert!(matches!(lost, Err(FetchError::Network(_))), "{lost:?}");
        assert!(!part.exists());
        // Closed part way through.
        let url = raw_server("HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabcde", false).await;
        let cut = get(&fetcher(0), &url, &part).await;
        assert!(matches!(cut, Err(FetchError::Network(_))), "{cut:?}");
        assert_eq!(std::fs::read(&part).unwrap(), b"abcde");
    }

    #[tokio::test]
    async fn cancelling_stops_a_transfer_and_keeps_the_part() {
        let dir = tempfile::tempdir().unwrap();
        let url = raw_server("HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabcde", true).await;
        // Unlimited speed: waiting for more bytes. One byte a second:
        // waiting for the speed limit.
        for speed in [0, 1] {
            let part = dir.path().join(format!("{speed}.part"));
            let f = fetcher(speed);
            let progress = Progress::default();
            let cancel = CancellationToken::new();
            let stop = async {
                tokio::time::timeout(Duration::from_secs(20), async {
                    while progress.bytes.load(Ordering::Relaxed) < 5 {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                })
                .await
                .expect("the bytes arrive");
                cancel.cancel();
            };
            let (done, ()) =
                tokio::join!(f.fetch(&url, &part, "file.bin", &progress, &cancel), stop);
            assert_eq!(done, Err(FetchError::Cancelled));
            assert_eq!(std::fs::read(&part).unwrap(), b"abcde");
            // Cancelled before the server answers.
            let again = f.fetch(&url, &part, "file.bin", &progress, &cancel).await;
            assert_eq!(again, Err(FetchError::Cancelled));
            assert_eq!(std::fs::read(&part).unwrap(), b"abcde");
        }
    }

    #[tokio::test]
    async fn disk_trouble_is_reported_and_nothing_is_replaced() {
        use std::io::{Error, ErrorKind};
        assert_eq!(
            disk(Error::from(ErrorKind::PermissionDenied)),
            FetchError::Disk("permission denied".into())
        );
        assert_eq!(
            disk(Error::from(ErrorKind::StorageFull)),
            FetchError::Disk("the disk is full".into())
        );
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mine");
        std::fs::write(&file, b"mine").unwrap();
        let folder = dir.path().join("folder");
        std::fs::create_dir_all(folder.join("inside")).unwrap();
        let server = answering(wiremock::ResponseTemplate::new(200).set_body_bytes(vec![1])).await;
        let f = fetcher(0);
        for part in [file.join("x.part"), folder.clone()] {
            let failed = get(&f, &server.uri(), &part).await;
            assert!(matches!(failed, Err(FetchError::Disk(_))), "{failed:?}");
        }
        let is_disk = |r: Result<u64, FetchError>| matches!(r, Err(FetchError::Disk(_)));
        assert!(is_disk(write_text(&file.join("x.txt"), "a").await));
        assert!(is_disk(write_text(&file.join("sub/x.txt"), "a").await));
        assert!(is_disk(write_text(&folder, "a").await));
        assert!(matches!(
            verify(&dir.path().join("gone"), Some("00")).await,
            Err(FetchError::Disk(_))
        ));
        assert_eq!(verify(&dir.path().join("gone"), None).await, Ok(()));
        std::fs::create_dir(dir.path().join("t.txt.part")).unwrap();
        assert!(is_disk(write_text(&dir.path().join("t.txt"), "a").await));
        assert!(!dir.path().join("t.txt").exists());
        assert_eq!(std::fs::read(&file).unwrap(), b"mine");
        assert!(folder.join("inside").is_dir());
    }

    #[test]
    fn a_name_another_transfer_holds_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let wanted = dir.path().join("x.txt");
        let held = wanted.clone();
        assert_eq!(
            choose_target(&wanted, ConflictAction::Overwrite, move |p| p == held),
            Some(dir.path().join("x (1).txt"))
        );
    }

    /// Keeps every other handle from reading or writing a file until dropped,
    /// though it can still be opened.
    #[cfg(windows)]
    fn locked(path: &Path) -> std::fs::File {
        use std::os::windows::io::AsRawHandle;
        #[link(name = "kernel32")]
        extern "system" {
            fn LockFile(
                file: *mut std::ffi::c_void,
                offset_low: u32,
                offset_high: u32,
                length_low: u32,
                length_high: u32,
            ) -> i32;
        }
        let file = std::fs::File::options()
            .read(true)
            .write(true)
            .open(path)
            .unwrap();
        // SAFETY: the handle is open for as long as the call.
        let done = unsafe { LockFile(file.as_raw_handle().cast(), 0, 0, u32::MAX, 0) };
        assert_ne!(done, 0, "{}", std::io::Error::last_os_error());
        file
    }

    #[test]
    fn ranges_that_are_none_give_no_numbers() {
        assert_eq!(content_range_start("items 1-2/3"), None);
        assert_eq!(content_range_start("bytes */200"), None);
        assert_eq!(content_range_start("bytes 7"), Some(7));
        assert_eq!(content_range_total("bytes 0-1/*"), None);
        assert_eq!(content_range_total("12"), Some(12));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_part_file_that_cannot_be_read_or_written_is_a_disk_error() {
        let dir = tempfile::tempdir().unwrap();
        let part = dir.path().join("f.part");
        std::fs::write(&part, b"abc").unwrap();
        let lock = locked(&part);
        assert!(sha256_file(part.clone()).await.is_err());
        // More than is written at once, and less.
        for more in [8 << 20, 3] {
            let answer = wiremock::ResponseTemplate::new(206)
                .insert_header(
                    "content-range",
                    format!("bytes 3-{}/{}", more + 2, more + 3).as_str(),
                )
                .set_body_bytes(vec![b'd'; more]);
            let server = answering(answer).await;
            let got = get(&fetcher(0), &server.uri(), &part).await;
            assert!(matches!(got, Err(FetchError::Disk(_))), "{more}: {got:?}");
        }
        drop(lock);
        // What was there is kept for another try.
        assert_eq!(std::fs::read(&part).unwrap(), b"abc");
    }

    #[tokio::test]
    async fn a_part_file_with_no_name_is_an_error() {
        let server =
            answering(wiremock::ResponseTemplate::new(200).set_body_bytes(b"x".to_vec())).await;
        let got = get(&fetcher(0), &server.uri(), Path::new("")).await;
        assert!(matches!(got, Err(FetchError::Disk(_))), "{got:?}");
    }

    #[tokio::test]
    async fn a_fault_while_hashing_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        std::fs::write(&file, "x").unwrap();
        let _fault = crate::seam::testing::at("hash", file.display(), |_| panic!("broke"));
        let error = sha256_file(file).await.unwrap_err();
        assert!(error.to_string().contains("panicked"), "{error}");
    }
}
