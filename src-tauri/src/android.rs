//! The Android side of the shell. The Kotlin half is `ShellPlugin` and
//! `DownloadService` in `gen/android/app/src/main/java/.../`:
//!
//! - access to shared storage ("All files access"), which the download
//!   engine needs because it writes with ordinary file paths;
//! - a foreground service with a progress notification while downloads run,
//!   so Android does not stop the app when it is in the background; it also
//!   holds the wake lock when "Keep awake" is on;
//! - opening downloaded files and folders in other apps;
//! - reading and writing the files the system's file picker hands out
//!   (`content://` addresses, not paths);
//! - the colors of the status and navigation bars, which follow the theme.
//!
//! Links shared to the app or opened with it arrive as `RunEvent::Opened`
//! (see `lib.rs`) and are queued in `OpenedLinks` until the interface asks.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Wry};

use crate::core::Core;
use crate::jobs::model::JobStatus;

const PLUGIN_PACKAGE: &str = "io.github.voxdroid.pawchivedownloader";
const PLUGIN_CLASS: &str = "ShellPlugin";

/// For the pictures, which are made far from any window.
static APP: std::sync::OnceLock<AppHandle> = std::sync::OnceLock::new();

/// The Kotlin plugin.
pub struct Shell(PluginHandle<Wry>);

pub fn init() -> TauriPlugin<Wry> {
    Builder::new("pdl-shell")
        .setup(|app, api| {
            let handle = api.register_android_plugin(PLUGIN_PACKAGE, PLUGIN_CLASS)?;
            app.manage(Shell(handle));
            let _ = APP.set(app.clone());
            Ok(())
        })
        .build()
}

/// Makes the thumbnail of a picture or video with Android's decoders, which
/// need a fraction of the memory the whole picture would (Pictures.kt).
pub async fn make_thumbnail(
    src: &std::path::Path,
    dest: &std::path::Path,
    side: u32,
) -> Result<(), String> {
    let app = APP.get().ok_or("The Android shell is not ready")?;
    let _: serde_json::Value = call(
        app,
        "thumbnail",
        serde_json::json!({ "path": src, "dest": dest, "side": side }),
    )
    .await?;
    Ok(())
}

/// The same of a video: a file, or that part of one (where it begins and how
/// long it is) when that is not empty.
pub async fn video_thumbnail(
    src: &std::path::Path,
    (offset, length): (u64, u64),
    dest: &std::path::Path,
    side: u32,
) -> Result<(), String> {
    let app = APP.get().ok_or("The Android shell is not ready")?;
    let args = serde_json::json!({
        "path": src, "dest": dest, "side": side, "video": true,
        "offset": offset, "length": length,
    });
    let _: serde_json::Value = call(app, "thumbnail", args).await?;
    Ok(())
}

/// A copy of a picture too big for a phone's web view, or none when the
/// picture itself will do.
pub async fn view_copy(src: &std::path::Path, hash: &str) -> Option<std::path::PathBuf> {
    #[derive(Deserialize)]
    struct Copy {
        path: Option<std::path::PathBuf>,
    }
    // One at a time: the picture on show, then the ones beside it.
    static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = TURN.lock().await;
    let args = serde_json::json!({ "path": src, "name": hash });
    call::<Copy>(APP.get()?, "viewCopy", args).await.ok()?.path
}

/// Tells Android of saved files, so that galleries and file pickers show
/// them. A few seconds' worth at a time.
pub fn tell_of(path: std::path::PathBuf) {
    static NEW: parking_lot::Mutex<Vec<std::path::PathBuf>> = parking_lot::const_mutex(Vec::new());
    let Some(app) = APP.get() else { return };
    let mut new = NEW.lock();
    new.push(path);
    if new.len() > 1 {
        return;
    }
    drop(new);
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let paths = std::mem::take(&mut *NEW.lock());
        let told: Result<serde_json::Value, String> =
            call(app, "scan", serde_json::json!({ "paths": paths })).await;
        if let (Err(e), Some(core)) = (told, app.try_state::<Arc<Core>>()) {
            core.log.warn("Android was not told of new files", Some(e));
        }
    });
}

fn shell(app: &AppHandle) -> Result<tauri::State<'_, Shell>, String> {
    app.try_state::<Shell>()
        .ok_or_else(|| "The Android shell is not ready".to_string())
}

async fn call<T: serde::de::DeserializeOwned>(
    app: &AppHandle,
    command: &str,
    payload: impl Serialize,
) -> Result<T, String> {
    shell(app)?
        .0
        .run_mobile_plugin_async(command, payload)
        .await
        .map_err(|e| e.to_string())
}

/// For calls from threads that may wait (never the main thread).
fn call_blocking<T: serde::de::DeserializeOwned>(
    app: &AppHandle,
    command: &str,
    payload: impl Serialize,
) -> Result<T, String> {
    shell(app)?
        .0
        .run_mobile_plugin(command, payload)
        .map_err(|e| e.to_string())
}

#[derive(Deserialize)]
struct Granted {
    granted: bool,
}

/// Whether the app may write to shared storage.
pub async fn storage_granted(app: &AppHandle) -> Result<bool, String> {
    Ok(call::<Granted>(app, "storageStatus", ()).await?.granted)
}

/// Asks for access to shared storage: Android's "All files access" screen
/// (Android 11 and later) or the storage permission (older versions).
/// Answers once the user is back.
pub async fn request_storage(app: &AppHandle) -> Result<bool, String> {
    Ok(call::<Granted>(app, "requestStorage", ()).await?.granted)
}

#[derive(Serialize)]
struct PathArgs<'a> {
    path: &'a str,
}

/// Opens a file in the app Android picks for its type.
pub async fn open_file(app: &AppHandle, path: &str) -> Result<(), String> {
    call::<serde_json::Value>(app, "openFile", PathArgs { path })
        .await
        .map(|_| ())
}

/// Opens a folder in the system's file manager.
pub async fn open_folder(app: &AppHandle, path: &str) -> Result<(), String> {
    call::<serde_json::Value>(app, "openFolder", PathArgs { path })
        .await
        .map(|_| ())
}

/// The "Open by default" settings of the app, where the site links can be
/// turned on (Android only offers unverified links there, since 12).
pub async fn open_link_settings(app: &AppHandle) -> Result<(), String> {
    call::<serde_json::Value>(app, "openLinkSettings", ())
        .await
        .map(|_| ())
}

/// Whether links of the supported sites open the app (always before
/// Android 12; since then once the user added at least one of the sites).
pub async fn links_granted(app: &AppHandle) -> Result<bool, String> {
    Ok(call::<Granted>(app, "linkStatus", ()).await?.granted)
}

/// The notification settings of the app.
pub async fn open_notification_settings(app: &AppHandle) -> Result<(), String> {
    call::<serde_json::Value>(app, "openNotificationSettings", ())
        .await
        .map(|_| ())
}

#[derive(Serialize)]
struct BarArgs<'a> {
    dark: bool,
    color: &'a str,
}

/// Colors the area behind the status and navigation bars like the page and
/// picks light or dark icons for them.
pub async fn set_system_bars(app: &AppHandle, dark: bool, color: &str) -> Result<(), String> {
    call::<serde_json::Value>(app, "setBars", BarArgs { dark, color })
        .await
        .map(|_| ())
}

/// Hides the status and navigation bars while a picture is on show.
pub async fn set_immersive(app: &AppHandle, on: bool) -> Result<(), String> {
    call::<serde_json::Value>(app, "setImmersive", serde_json::json!({ "on": on }))
        .await
        .map(|_| ())
}

/// The text that was copied last.
pub async fn clipboard(app: &AppHandle) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Copied {
        text: String,
    }
    Ok(call::<Copied>(app, "clipboard", ()).await?.text)
}

#[derive(Serialize)]
struct UriArgs<'a> {
    uri: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    /// How many bytes are read at most.
    most: u64,
}

#[derive(Deserialize)]
struct Text {
    text: String,
}

pub fn is_content_uri(path: &str) -> bool {
    path.starts_with("content://")
}

/// Reads a text file the file picker handed out. Called from command
/// threads (never the main thread).
pub fn read_uri(app: &AppHandle, uri: &str, most: u64) -> Result<String, String> {
    let args = UriArgs {
        uri,
        text: None,
        most,
    };
    call_blocking::<Text>(app, "readUri", args).map(|t| t.text)
}

/// Writes a text file to where the save dialog pointed.
pub fn write_uri(app: &AppHandle, uri: &str, text: &str) -> Result<(), String> {
    call_blocking::<serde_json::Value>(
        app,
        "writeUri",
        UriArgs {
            uri,
            text: Some(text),
            most: 0,
        },
    )
    .map(|_| ())
}

#[derive(Deserialize)]
struct Locale {
    locale: String,
}

/// The system language (`en-US`), for the native strings.
pub async fn system_locale(app: &AppHandle) -> Option<String> {
    call::<Locale>(app, "locale", ())
        .await
        .ok()
        .map(|l| l.locale)
}

/// What the download service shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ServiceState {
    active: bool,
    title: String,
    text: String,
    /// 0 to 100, or -1 while the total is not known yet.
    progress: i32,
    wake_lock: bool,
    /// The name of the notification channel, in the user's language.
    channel: String,
}

/// Keeps the download service in step with the queue: running with a
/// progress notification while anything downloads, stopped otherwise.
/// Downloads waiting for the download window or for disk space do not keep
/// it (Android limits how long such a service may run).
pub fn spawn_service_driver(app: AppHandle, core: Arc<Core>) {
    tauri::async_runtime::spawn(async move {
        let mut last: Option<ServiceState> = None;
        let mut sent_at = std::time::Instant::now();
        let mut tick = tokio::time::interval(Duration::from_millis(1000));
        loop {
            tick.tick().await;
            if core.cancel.is_cancelled() {
                break;
            }
            let state = service_state(&core);
            // Unchanged: sent again once a minute while active, which renews
            // the wake lock (it lapses after ten minutes by itself).
            let renew = state.active && sent_at.elapsed() >= Duration::from_secs(60);
            if last.as_ref() == Some(&state) && !renew {
                continue;
            }
            // Nothing to stop when it never ran.
            if last.is_none() && !state.active {
                last = Some(state);
                continue;
            }
            match call::<serde_json::Value>(&app, "updateService", &state).await {
                Ok(_) => {
                    last = Some(state);
                    sent_at = std::time::Instant::now();
                }
                Err(e) => core.log.debug(format!("Download service: {e}")),
            }
        }
    });
}

fn service_state(core: &Core) -> ServiceState {
    let words = crate::app::service_words(&crate::app::language(core));
    let (mut done, mut total, mut speed, mut running) = (0.0, 0.0, 0.0, 0u32);
    for j in core.engine.summaries().iter().filter(|j| {
        matches!(
            j.status,
            JobStatus::Running | JobStatus::Queued | JobStatus::Resolving
        )
    }) {
        running += 1;
        done += f64::from(j.stats.done + j.stats.failed + j.stats.skipped) + j.stats.partial;
        total += f64::from(j.stats.total);
        speed += j.speed;
    }
    let active = running > 0 && core.engine.hold().is_none();
    if !active {
        return ServiceState {
            active: false,
            title: String::new(),
            text: String::new(),
            progress: -1,
            wake_lock: false,
            channel: words.channel.to_string(),
        };
    }
    let progress = if total > 0.0 {
        ((done / total) * 100.0).clamp(0.0, 100.0) as i32
    } else {
        -1
    };
    let mut text = if progress >= 0 {
        format!("{progress}%")
    } else {
        String::new()
    };
    // Speed in coarse steps, so the notification is not rebuilt every second
    // for a change nobody can read.
    if speed >= 1024.0 {
        if !text.is_empty() {
            text.push_str(" · ");
        }
        text.push_str(&format!("{}/s", crate::app::human_bytes(speed)));
    }
    let title = if running > 1 {
        format!("{} ({running})", words.downloading)
    } else {
        words.downloading.to_string()
    };
    ServiceState {
        active: true,
        title,
        text,
        progress,
        wake_lock: core.awake.is_held(),
        channel: words.channel.to_string(),
    }
}

/// Links shared to the app or opened with it, kept until the interface asks
/// for them (they may arrive before it is listening).
#[derive(Default)]
pub struct OpenedLinks {
    inner: parking_lot::Mutex<(bool, Vec<String>)>,
}

impl OpenedLinks {
    /// Turns what Android handed over into site links: a shared text
    /// arrives as a `data:text/plain,` address, a link as itself.
    pub fn receive(&self, app: &AppHandle, urls: &[url::Url]) {
        let mut links = Vec::new();
        for url in urls {
            let text = if url.scheme() == "data" {
                let raw = url.as_str();
                let body = raw.split_once(',').map(|(_, b)| b).unwrap_or("");
                percent_encoding::percent_decode_str(body)
                    .decode_utf8_lossy()
                    .into_owned()
            } else {
                url.to_string()
            };
            links.extend(
                crate::pawchive::urls::extract_links(&text)
                    .into_iter()
                    .map(|(link, _)| link)
                    .chain(crate::hosts::share_links(&text))
                    .take(200),
            );
        }
        if links.is_empty() {
            return;
        }
        let mut inner = self.inner.lock();
        if inner.0 {
            crate::app::emit(app, "open-links", &links.join("\n"));
        } else {
            inner.1.extend(links);
        }
    }

    /// What arrived before the interface was listening; from now on links
    /// go straight to it as `open-links` events.
    pub fn take(&self) -> Vec<String> {
        let mut inner = self.inner.lock();
        inner.0 = true;
        std::mem::take(&mut inner.1)
    }
}
