//! Get: fetches an add-on's file, going on where a part of it is here already,
//! checks it against the list and puts it in place. A Get that fails stays
//! failed until it is pressed again.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::Mutex;
use tokio_util::sync::CancellationToken;

use super::list::{address, Addon};
use super::{read_json, write_json, Addons, Of, Why, RECEIPT};
use crate::jobs::filter::Sizes;
use crate::jobs::transfer::{self, FetchError, Fetcher, Progress};
use crate::net::limiter::{RateLimitPolicy, SiteLimiter};
use crate::pawchive::client::PawchiveClient;

/// Room left free on the drive on top of the file, at least.
const RESERVE: u64 = 200 * 1024 * 1024;
/// Tries in a row that brought nothing before it gives up: with no connection
/// (about two minutes of them), with one that fails, and when told to wait.
const OFFLINE_TRIES: u32 = 8;
const NETWORK_TRIES: u32 = 5;
const RATE_TRIES: u32 = 8;
/// How often a running transfer is reported.
const TICK: Duration = Duration::from_millis(250);

/// One press of Get while it runs.
pub(super) struct Run {
    /// Cancelled by Pause, Remove and leaving the app.
    pub cancel: CancellationToken,
    /// The request being made: cut when the connection settings change.
    attempt: Mutex<CancellationToken>,
    pub progress: Arc<Progress>,
    pub offline: AtomicBool,
}

impl Run {
    pub fn new(cancel: CancellationToken) -> Arc<Self> {
        Arc::new(Self {
            attempt: Mutex::new(cancel.child_token()),
            cancel,
            progress: Progress::new(),
            offline: AtomicBool::new(false),
        })
    }

    pub fn cut(&self) {
        self.attempt.lock().cancel();
    }

    fn next_attempt(&self) -> CancellationToken {
        let token = self.cancel.child_token();
        *self.attempt.lock() = token.clone();
        token
    }
}

/// Why a Get did not end well.
#[derive(Debug, PartialEq)]
pub(super) enum Stop {
    /// Paused, removed or the app is closing.
    Cancelled,
    Failed(Why),
}

/// "Full" only when the system says so: anything else that stops a file from
/// being written is not helped by freeing space.
fn disk_why(words: &str) -> Why {
    if words == "the disk is full" {
        Why::Full
    } else {
        Why::CannotWrite
    }
}

fn io_stop(error: std::io::Error) -> Stop {
    Stop::Failed(disk_why(&transfer::disk_words(&error)))
}

fn length(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

/// Whether the file at `path` is the listed one.
async fn is_it(path: &Path, addon: &Addon) -> bool {
    length(path) == addon.size
        && transfer::sha256_file(path.to_path_buf())
            .await
            .is_ok_and(|hash| hash == addon.sha256)
}

/// Fetches what is missing of the add-on and notes it as installed.
pub(super) async fn fetch(addons: &Addons, addon: &Addon, run: &Run) -> Result<(), Stop> {
    let home = addons.home();
    let folder = home.join(addon.version.to_string());
    let target = folder.join(addon.file);
    std::fs::create_dir_all(&folder).map_err(io_stop)?;
    if !is_it(&target, addon).await {
        // (One that is not right only takes up room.)
        let _ = std::fs::remove_file(&target);
        if !take_over(&home, &target, addon).await {
            download(addons, addon, run, &target).await?;
        }
    }
    write_json(&home.join(RECEIPT), &Of::from(addon)).map_err(io_stop)?;
    drop_others(&home, &addon.version.to_string());
    Ok(())
}

/// A version before this one may have had the very same file: moved over, not
/// fetched again.
async fn take_over(home: &Path, target: &Path, addon: &Addon) -> bool {
    for entry in std::fs::read_dir(home).into_iter().flatten().flatten() {
        let old = entry.path().join(addon.file);
        if old != target && is_it(&old, addon).await {
            return std::fs::rename(old, target).is_ok();
        }
    }
    false
}

/// Deletes the folders of other versions.
fn drop_others(home: &Path, keep: &str) {
    for entry in std::fs::read_dir(home).into_iter().flatten().flatten() {
        if entry.file_name() != keep && entry.path().is_dir() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// How long to wait after the `n`th try in a row that brought nothing.
fn pause(n: u32, fast: bool) -> Duration {
    if fast {
        Duration::from_millis(5)
    } else {
        Duration::from_secs(2u64.pow(n.min(5)).min(30))
    }
}

async fn download(addons: &Addons, addon: &Addon, run: &Run, target: &Path) -> Result<(), Stop> {
    let part = transfer::part_path(target);
    let reserve = u64::from(addons.settings.read().min_free_space_mb) * 1024 * 1024;
    let need = addon.size.saturating_sub(length(&part)) + reserve.max(RESERVE);
    if addons.free_space(target).is_some_and(|free| free < need) {
        return Err(Stop::Failed(Why::Full));
    }
    let url = address(addon, addons.origin.as_deref(), addons.real());
    let sizes = Sizes {
        min: addon.size,
        max: addon.size,
    };
    // A file that did not arrive intact is fetched once more, no oftener.
    let mut wrong = false;
    let (mut offline, mut broken, mut limited) = (0, 0, 0);
    // As far as the file ever got: only going past that counts as progress,
    // so a server that makes it start over cannot keep it at it for ever.
    let mut best = length(&part);
    loop {
        // The token first: a change of connection after this cuts the request.
        let attempt = run.next_attempt();
        let fetcher = addons.fetcher();
        let before = length(&part);
        let result = {
            let request = fetcher.fetch_sized(
                &url,
                &part,
                addon.file,
                Some(sizes),
                &run.progress,
                &attempt,
            );
            tokio::pin!(request);
            let mut tick = tokio::time::interval(TICK);
            loop {
                tokio::select! {
                    result = &mut request => break result,
                    _ = tick.tick() => {
                        if run.progress.bytes.load(Ordering::Relaxed) > before {
                            run.offline.store(false, Ordering::Relaxed);
                        }
                        addons.changed();
                    }
                }
            }
        };
        // (A line that drops now and then still gets there.)
        if length(&part) >= best + (addon.size / 100).clamp(1, 1 << 20) {
            best = length(&part);
            (offline, broken, limited) = (0, 0, 0);
        }
        run.offline
            .store(result == Err(FetchError::Offline), Ordering::Relaxed);
        let network = Stop::Failed(Why::Network);
        let mismatch = Stop::Failed(Why::Checksum);
        let wait = match result {
            Ok(_) => match transfer::verify(&part, Some(addon.sha256)).await {
                Ok(()) => {
                    return transfer::finish(&part, target)
                        .await
                        .map_err(|e| Stop::Failed(disk_why(&e.to_string())));
                }
                Err(FetchError::Checksum) if wrong => return Err(mismatch),
                Err(FetchError::Checksum) => {
                    (wrong, best) = (true, 0);
                    Duration::ZERO
                }
                Err(e) => return Err(Stop::Failed(disk_why(&e.to_string()))),
            },
            // Another size than the list's (the part is gone by now).
            Err(FetchError::Size) if wrong => return Err(mismatch),
            Err(FetchError::Size) => {
                wrong = true;
                Duration::ZERO
            }
            // Cut for new connection settings, unless it was called off.
            Err(FetchError::Cancelled) => Duration::ZERO,
            Err(FetchError::Disk(words)) => return Err(Stop::Failed(disk_why(&words))),
            Err(FetchError::Status(401 | 403 | 404 | 410 | 451)) => {
                return Err(Stop::Failed(Why::Gone))
            }
            // A sign-in page of a network, most likely.
            Err(FetchError::NotAFile) => return Err(network),
            Err(FetchError::RateLimited(wait)) => {
                limited += 1;
                if limited > RATE_TRIES {
                    return Err(network);
                }
                wait
            }
            Err(FetchError::Offline) => {
                offline += 1;
                if offline >= OFFLINE_TRIES {
                    return Err(network);
                }
                seam!("offline", part.display());
                pause(offline, addons.fast)
            }
            Err(_) => {
                broken += 1;
                if broken >= NETWORK_TRIES {
                    return Err(network);
                }
                pause(broken, addons.fast)
            }
        };
        addons.changed();
        tokio::select! {
            biased;
            _ = run.cancel.cancelled() => return Err(Stop::Cancelled),
            // New connection settings are tried at once, and afresh.
            _ = attempt.cancelled() => (offline, broken, limited) = (0, 0, 0),
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

impl Addons {
    /// The app's own connection (proxy, Tor, user agent) with a limiter of its
    /// own: what goes wrong here never counts against a site.
    fn fetcher(&self) -> Fetcher {
        let limiter = if self.fast {
            let policy = RateLimitPolicy {
                min_cooldown: Duration::from_millis(5),
                max_cooldown: Duration::from_millis(20),
                backoff_base: Duration::from_millis(5),
                backoff_cap: Duration::from_millis(20),
                resume_spread: Duration::ZERO,
            };
            SiteLimiter::with_policy(1, Duration::ZERO, policy)
        } else {
            SiteLimiter::new(1, Duration::ZERO)
        };
        Fetcher {
            client: Arc::new(PawchiveClient::new(self.client.http(), limiter)),
            throttle: Arc::clone(&self.throttle),
        }
    }

    /// An add-on's receipt: what was installed.
    pub(super) fn receipt(&self) -> Option<Of> {
        read_json(&self.home().join(RECEIPT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_full_disk_is_called_full() {
        let full = std::io::Error::from(std::io::ErrorKind::StorageFull);
        assert_eq!(io_stop(full), Stop::Failed(Why::Full));
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(io_stop(denied), Stop::Failed(Why::CannotWrite));
        assert_eq!(disk_why("something else"), Why::CannotWrite);
    }

    #[test]
    fn the_pauses_grow_and_stop_growing() {
        let secs = |n| pause(n, false).as_secs();
        assert_eq!([1, 2, 3, 4, 5, 9].map(secs), [2, 4, 8, 16, 30, 30]);
        assert!(pause(9, true) < Duration::from_secs(1));
    }
}
