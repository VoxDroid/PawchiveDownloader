//! Pawchive Downloader: an app for downloading from Pawchive, for Windows,
//! macOS, Linux and Android.

#[macro_use]
mod seam;

pub mod addons;
#[cfg(target_os = "android")]
pub mod android;
pub mod app;
pub mod bridge;
pub mod commands;
pub mod core;
pub mod gallery;
pub mod health;
pub mod hidden;
pub mod hosts;
pub mod index;
pub mod inside;
pub mod jobs;
pub mod library;
pub mod listing;
pub mod logs;
pub mod moving;
pub mod naming;
pub mod net;
pub mod organize;
pub mod pawchive;
pub mod pdf;
pub mod power;
pub mod settings;
pub mod store;
pub mod unpack;
pub mod updates;
pub mod watch;
pub mod window;
pub mod words;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tauri::{Manager, Runtime};

use crate::core::{Core, CoreOptions};

/// Portable mode: with a `data` folder (or a file named `portable`) next to
/// the program, everything is kept there instead of in the user's profile,
/// so the whole app can live on a USB stick. Desktop only.
#[cfg(desktop)]
pub fn portable_dir() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let image = std::env::var_os("APPIMAGE").zip(std::env::var_os("APPDIR"));
    portable_in(&beside(&exe, image)?)
}

/// The folder the user sees the program in. An AppImage runs from a folder of
/// its own making (`image`: its file, and that folder), a Mac app within itself.
#[cfg(desktop)]
fn beside(exe: &Path, image: Option<(std::ffi::OsString, std::ffi::OsString)>) -> Option<PathBuf> {
    // (Another AppImage can have started this program.)
    let image = image.filter(|(_, inside)| exe.starts_with(inside));
    let bundle = exe.ancestors().nth(3);
    let bundle = bundle.filter(|b| b.extension().is_some_and(|e| e == "app"));
    let program = image.map(|(file, _)| file.into());
    let program = program.unwrap_or_else(|| bundle.unwrap_or(exe).to_path_buf());
    program.parent().map(Path::to_path_buf)
}

/// Phones keep an app's files where the system says.
#[cfg(mobile)]
pub fn portable_dir() -> Option<std::path::PathBuf> {
    None
}

/// The data folder of a portable program in `dir`, if it is one.
#[cfg(desktop)]
fn portable_in(dir: &Path) -> Option<PathBuf> {
    let data = dir.join("data");
    (data.is_dir() || dir.join("portable").is_file()).then_some(data)
}

/// Started with `--minimized` (at login): the window stays in the tray.
fn started_minimized() -> bool {
    cfg!(desktop) && std::env::args().any(|a| a == "--minimized")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let minimized_arg = started_minimized();
    let portable = portable_dir();
    if let Some(dir) = &portable {
        let _ = std::fs::create_dir_all(dir);
        // The web view keeps its own data (window size, small preferences).
        #[cfg(windows)]
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", dir.join("webview"));
    }
    let builder = tauri::Builder::default();
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            second_launch(app, &argv);
        }))
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(
                    // The window has its own title bar: a frame saved by a
                    // version before that must not come back.
                    tauri_plugin_window_state::StateFlags::all()
                        & !tauri_plugin_window_state::StateFlags::VISIBLE
                        & !tauri_plugin_window_state::StateFlags::DECORATIONS,
                )
                .build(),
        );
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri::plugin::Builder::<_, ()>::new("stay-home")
                .on_navigation(|_, url| is_home(url))
                .build(),
        );
    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ))
        .on_window_event(app::on_window_event);
    #[cfg(target_os = "android")]
    let builder = builder
        .plugin(android::init())
        .manage(android::OpenedLinks::default());
    builder
        // The Library's images and videos (see gallery.rs).
        .register_asynchronous_uri_scheme_protocol("pdl-media", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(app::media_response(&app, &request).await);
            });
        })
        // Pictures and videos of the sites (see net/remote.rs).
        .register_asynchronous_uri_scheme_protocol("pdl-site", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(app::site_response(&app, &request).await);
            });
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            // Downloads go to the shared Download folder of the current
            // Android user (`/storage/emulated/<user>/Download/Pawchive`).
            #[cfg(target_os = "android")]
            if let Ok(home) = app.path().home_dir() {
                settings::set_download_root(home.join("Download"));
            }
            let (data_dir, log_dir) = folders(&handle, portable.as_deref())?;
            install_crash_reporter(log_dir.clone());
            let origin = test_origin(cfg!(debug_assertions));
            let local = handle.path().app_local_data_dir().ok();
            let addons = addons_folder(local, portable.as_deref(), &data_dir);
            let core = open_core(data_dir, &log_dir, addons, origin)
                .map_err(Box::<dyn std::error::Error>::from)?;
            wire(&handle, &core);
            {
                let core = Arc::clone(&core);
                tauri::async_runtime::spawn(async move { core.start() });
            }
            app::spawn_live_updates(handle.clone(), Arc::clone(&core));
            app::spawn_update_checks(handle.clone(), Arc::clone(&core), updates::TICK);
            #[cfg(target_os = "android")]
            {
                android::spawn_service_driver(handle.clone(), Arc::clone(&core));
                let h = handle.clone();
                tauri::async_runtime::spawn(async move {
                    if let Some(locale) = android::system_locale(&h).await {
                        app::set_system_locale(locale);
                    }
                });
            }
            #[cfg(desktop)]
            {
                app::build_tray(&handle, &core)?;
                if core.setup_pending() && !core.settings().side_menu {
                    if let Some(w) = handle.get_webview_window("main") {
                        window::start_small(&w);
                    }
                }
                if let Some(w) = handle.get_webview_window("main") {
                    let size = core.settings().text_size;
                    window::show_at(&w, size, size);
                }
                app::spawn_clipboard_watch(handle.clone(), Arc::clone(&core));
                // (A development build never touches the real entry.)
                if !cfg!(debug_assertions) {
                    app::sync_autostart(&handle, &core);
                }
                let start_hidden = minimized_arg || core.settings().start_minimized;
                // The interface shows the window after its first paint; this
                // is the fallback should that never happen, and should there
                // be no tray to wait in. (At sign-in a tray takes a moment.)
                let h = handle.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(4)).await;
                    let waits = app::waits_in_tray(start_hidden);
                    if let (false, Some(w)) = (waits, h.get_webview_window("main")) {
                        if !w.is_visible().unwrap_or(true) {
                            app::show_main(&h);
                        }
                    }
                });
            }
            #[cfg(mobile)]
            let _ = minimized_arg;
            Ok(())
        })
        .invoke_handler(handler())
        .build(tauri::generate_context!())
        .expect("error while building the app")
        .run(|app, event| match event {
            // A link shared to the app or opened with it (Android).
            #[cfg(target_os = "android")]
            tauri::RunEvent::Opened { urls } => {
                if let Some(links) = app.try_state::<android::OpenedLinks>() {
                    links.receive(app, &urls);
                }
            }
            other => {
                on_run_event(app, &other);
                // The coverage run of the real app: the process ends right
                // after this without the profile being written.
                #[cfg(coverage)]
                if matches!(other, tauri::RunEvent::Exit) {
                    write_profile();
                }
            }
        });
}

#[cfg(coverage)]
fn write_profile() {
    extern "C" {
        fn __llvm_profile_write_file() -> std::ffi::c_int;
    }
    // SAFETY: the profile runtime's own function, linked into instrumented
    // builds only; it takes nothing and writes the counters to their file.
    unsafe { __llvm_profile_write_file() };
}

/// Every command the interface calls.
fn handler<R: Runtime>() -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        commands::app_info,
        commands::get_settings,
        commands::update_settings,
        commands::reset_settings,
        commands::export_settings,
        commands::import_settings,
        commands::preview_templates,
        commands::check_proxy_url,
        commands::check_connection,
        commands::find_proxies,
        commands::parse_links,
        commands::get_post,
        commands::get_older_posts,
        commands::find_file_source,
        commands::get_creator,
        commands::get_linked_accounts,
        commands::search_creators,
        commands::queue_status,
        commands::library_stats,
        commands::check_library,
        commands::health_check,
        commands::health_status,
        commands::health_stop,
        commands::health_repair,
        commands::move_creators,
        commands::pdf_make,
        commands::pdf_status,
        commands::pdf_stop,
        commands::organize_find,
        commands::organize_scan,
        commands::organize_status,
        commands::organize_preview,
        commands::organize_cancel,
        commands::organize_apply,
        commands::organize_remember,
        commands::organize_undo,
        commands::repair_library,
        commands::set_watch_options,
        commands::export_backup,
        commands::bridge_status,
        commands::library_kept,
        commands::library_media,
        commands::thumbnails_size,
        commands::clear_thumbnails,
        commands::library_search,
        commands::library_found_in,
        commands::open_media,
        commands::check_media,
        commands::addons_list,
        commands::addon_get,
        commands::addon_pause,
        commands::addon_set_on,
        commands::addon_remove,
        commands::addon_work_pause,
        commands::ai_tags,
        commands::bridge_pair,
        commands::bridge_cancel_pairing,
        commands::bridge_revoke,
        commands::peek_backup,
        commands::import_backup,
        commands::set_when_done,
        commands::cancel_when_done,
        commands::get_creator_posts,
        commands::get_recent_posts,
        commands::post_marks,
        commands::create_job,
        commands::queue_links,
        commands::list_jobs,
        commands::job_items,
        commands::job_action,
        commands::jobs_action_all,
        commands::clear_finished,
        commands::retry_item,
        commands::list_link,
        commands::item_files,
        commands::skip_file,
        commands::retry_file,
        commands::unlock_item,
        commands::unpack_item,
        commands::stop_unpacking,
        commands::archive_passwords,
        commands::add_archive_password,
        commands::remove_archive_password,
        commands::unpack_find,
        commands::unpack_status,
        commands::unpack_start,
        commands::unpack_stop,
        commands::cancel_listing,
        commands::list_history,
        commands::remove_history,
        commands::clear_history,
        commands::redownload,
        commands::library_counts,
        commands::forget_known,
        commands::list_watch,
        commands::add_watch,
        commands::remove_watch,
        commands::set_watch_auto,
        commands::mark_watch_seen,
        commands::mark_watch_seen_all,
        commands::queue_watch_all,
        commands::check_watch_since,
        commands::check_watch,
        commands::queue_watch_new,
        commands::list_favorites,
        commands::add_favorite,
        commands::update_favorite,
        commands::remove_favorites,
        commands::queue_favorites,
        commands::export_favorites,
        commands::import_favorites,
        commands::list_hidden,
        commands::hide_creator,
        commands::show_creator,
        commands::get_logs,
        commands::clear_logs,
        commands::export_logs,
        commands::open_path,
        commands::reveal_path,
        commands::path_exists,
        commands::ensure_dir,
        commands::read_text_file,
        commands::write_text_file,
        commands::check_updates,
        commands::ack_crash,
        commands::take_opened_links,
        commands::finish_setup,
        commands::storage_access,
        commands::request_storage_access,
        commands::link_access,
        commands::open_link_settings,
        commands::open_notification_settings,
        commands::set_system_bars,
        commands::set_immersive,
        commands::copied_text,
        window::fit_window,
        ui_ready,
        quit_app,
    ]
}

/// Development builds can talk to a local test server instead of the sites;
/// release builds never do.
fn test_origin(development: bool) -> Option<String> {
    development
        .then(|| std::env::var("PAWCHIVE_TEST_ORIGIN").ok())
        .flatten()
}

/// Leaving, however it happens, stops the downloads in good order.
fn on_run_event<R: Runtime>(app: &tauri::AppHandle<R>, event: &tauri::RunEvent) {
    // A click on the Dock icon, or the app opened again: macOS asks the
    // running one for its window, which may be hidden in the menu bar.
    #[cfg(target_os = "macos")]
    if matches!(event, tauri::RunEvent::Reopen { .. }) {
        app::show_main(app);
    }
    if matches!(
        event,
        tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
    ) {
        if let Some(core) = app.try_state::<Arc<Core>>() {
            core.shutdown();
        }
    }
}

/// A second launch hands over to this one: the window comes up and site links
/// given to it open here.
#[cfg(desktop)]
fn second_launch<R: Runtime>(app: &tauri::AppHandle<R>, argv: &[String]) {
    app::show_main(app);
    let links = app::links_in_args(&argv[1.min(argv.len())..]);
    if !links.is_empty() {
        app::emit(app, "open-links", &links.join("\n"));
    }
}

/// Where the library and the logs go: next to the program in portable mode,
/// else where the system keeps an app's files.
fn folders<R: Runtime>(
    app: &tauri::AppHandle<R>,
    portable: Option<&Path>,
) -> tauri::Result<(PathBuf, PathBuf)> {
    Ok(match portable {
        Some(dir) => (dir.to_path_buf(), dir.join("logs")),
        None => {
            let data_dir = app.path().app_data_dir()?;
            let log_dir = log_folder(app.path().app_log_dir().ok(), &data_dir);
            (data_dir, log_dir)
        }
    })
}

/// Where add-ons go: with the program in portable mode, else in the folder
/// the system does not copy from computer to computer, as they are large.
fn addons_folder(local: Option<PathBuf>, portable: Option<&Path>, data_dir: &Path) -> PathBuf {
    let local = local.filter(|_| portable.is_none());
    local.as_deref().unwrap_or(data_dir).join("addons")
}

/// Where the system keeps logs, else a folder next to the library.
fn log_folder(system: Option<PathBuf>, data_dir: &Path) -> PathBuf {
    system.unwrap_or_else(|| data_dir.join("logs"))
}

fn open_core(
    data_dir: PathBuf,
    log_dir: &Path,
    addons_dir: PathBuf,
    origin: Option<String>,
) -> Result<Arc<Core>, String> {
    let real = origin.is_none();
    let core = Core::new(CoreOptions {
        data_dir,
        log_file: Some(core::log_file_in(log_dir)),
        origin_override: origin,
        in_memory: false,
        fast_timing: false,
    })?;
    core.addons.set_dir(addons_dir);
    core.addons.use_real_address(real);
    core.log.info(format!(
        "Pawchive Downloader {} started",
        env!("CARGO_PKG_VERSION")
    ));
    Ok(core)
}

/// Connects the core to the window: what it reports arrives there as events
/// and notifications, and the commands find it in the app's state.
fn wire<R: Runtime>(handle: &tauri::AppHandle<R>, core: &Arc<Core>) {
    let log = Arc::clone(&core.log);
    let emit_handle = handle.clone();
    log.set_sink(Arc::new(move |entry| app::emit(&emit_handle, "log", entry)));
    core.engine
        .set_hooks(Arc::new(app::AppHooks::new(handle.clone())));
    let watch_handle = handle.clone();
    core.watcher.set_on_change(Arc::new(move |count| {
        let checking = watch_handle
            .try_state::<Arc<Core>>()
            .map(|c| c.watcher.is_checking())
            .unwrap_or(false);
        app::emit(
            &watch_handle,
            "watch",
            &serde_json::json!({ "newCount": count, "checking": checking }),
        );
    }));
    let lists_handle = handle.clone();
    core.set_on_lists(Arc::new(move || app::emit(&lists_handle, "lists", &())));
    let queue_handle = handle.clone();
    core.set_on_queue(Arc::new(move |status| {
        app::emit(&queue_handle, "queue", &status);
    }));
    let addons_handle = handle.clone();
    let words_handle = handle.clone();
    core.addons.listen(
        move |list| app::emit(&addons_handle, "addons", &list),
        move || app::emit(&words_handle, "library-words", &()),
    );
    let quit_handle = handle.clone();
    core.set_on_quit(Arc::new(move || app::quit(&quit_handle)));
    let notify_handle = handle.clone();
    core.watcher.set_notify(Arc::new(move |count, names| {
        if let Some(core) = notify_handle.try_state::<Arc<Core>>() {
            let (title, body) = app::new_posts_text(&core, count, &names);
            app::notify_new_posts(&notify_handle, &title, &body);
        }
    }));
    #[cfg(desktop)]
    app::watch_notification_clicks(handle);
    // Tasks can be started from any thread (menus, commands), so the
    // engine gets the runtime up front.
    let tauri::async_runtime::RuntimeHandle::Tokio(runtime) = tauri::async_runtime::handle();
    core.engine.attach_runtime(runtime);
    handle.manage(Arc::clone(core));
}

/// Whether an address is a page of the app. Its window shows nothing else,
/// whatever is dropped on it or a page asks for.
fn is_home(url: &tauri::Url) -> bool {
    let local =
        |host: &str| host == "tauri.localhost" || cfg!(debug_assertions) && host == "localhost";
    match url.scheme() {
        "tauri" | "about" => true,
        "http" | "https" => url.host_str().is_some_and(local),
        _ => false,
    }
}

/// Writes a report for any panic to `crash-<time>.txt` in the log folder.
/// Background tasks survive panics (they are caught and reported as failed
/// downloads); the report is what lets a bug be found and fixed.
fn install_crash_reporter(dir: std::path::PathBuf) {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let now = chrono::Local::now();
        let text = format!(
            "Pawchive Downloader {} ({}, {} {})
{}

{}

{}
",
            env!("CARGO_PKG_VERSION"),
            updates::channel(),
            std::env::consts::OS,
            std::env::consts::ARCH,
            now.to_rfc3339(),
            info,
            std::backtrace::Backtrace::force_capture()
        );
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            // (To the millisecond: two tasks can fail at once.)
            dir.join(format!("crash-{}.txt", now.format("%Y%m%d-%H%M%S-%3f"))),
            text,
        );
        default_hook(info);
    }));
}

/// Called by the interface after its first paint: shows the window (unless
/// the app was started hidden in the tray).
#[tauri::command]
fn ui_ready<R: Runtime>(app: tauri::AppHandle<R>, window: tauri::WebviewWindow<R>) {
    let core = app.try_state::<Arc<Core>>();
    if !stays_hidden(started_minimized(), core.as_deref().map(|c| &**c)) {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Whether the app was started to wait in the tray.
fn stays_hidden(minimized_arg: bool, core: Option<&Core>) -> bool {
    minimized_arg || (cfg!(desktop) && core.is_some_and(|c| c.settings().start_minimized))
}

#[tauri::command]
fn quit_app<R: Runtime>(app: tauri::AppHandle<R>) {
    app::quit(&app);
}

/// What the shell's tests share: a mock app with the real command list, a
/// core on a temp folder and a mock server that stands in for the sites.
#[cfg(test)]
pub(crate) mod testing {
    use std::path::{Path, PathBuf};
    use std::sync::{mpsc, Arc};
    use std::time::{Duration, Instant};

    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};
    use tauri::test::{get_ipc_response, mock_builder, mock_context, noop_assets, MockRuntime};
    use tauri::Listener;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use crate::core::{self, Core, CoreOptions};
    use crate::store::Store;

    /// Held by tests that quit the app or replace the panic hook: both are
    /// shared by the whole process.
    pub static PROCESS: parking_lot::Mutex<()> = parking_lot::const_mutex(());

    pub fn block<F: std::future::Future>(f: F) -> F::Output {
        tauri::async_runtime::block_on(f)
    }

    /// Waits for something that happens in the background.
    pub fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < Duration::from_secs(30), "waiting: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A core on a temp folder whose requests to the sites all go to `origin`:
    /// no proxy, English, downloads into the temp folder.
    pub fn core_in(dir: &Path, origin: &str) -> Arc<Core> {
        let data = dir.join("data");
        {
            let store = Store::open(&data.join("library.db")).unwrap();
            let settings = json!({
                "proxy": { "mode": "none" },
                "language": "en",
                "downloadDir": dir.join("out"),
                "maxRetries": 1,
                "autoRetryMinutes": 0,
                "keepAwake": false,
                "minFreeSpaceMb": 0,
            });
            store.set("settings", &settings).unwrap();
        }
        Core::new(CoreOptions {
            data_dir: data,
            log_file: Some(core::log_file_in(&dir.join("logs"))),
            origin_override: Some(origin.into()),
            in_memory: false,
            fast_timing: true,
        })
        .unwrap()
    }

    /// A mock app that answers the commands the way the real one does.
    pub fn app() -> tauri::App<MockRuntime> {
        mock_builder()
            .invoke_handler(super::handler())
            .build(mock_context(noop_assets()))
            .unwrap()
    }

    pub fn window(app: &tauri::App<MockRuntime>) -> tauri::WebviewWindow<MockRuntime> {
        tauri::WebviewWindowBuilder::new(app, "main", Default::default())
            .build()
            .unwrap()
    }

    /// The payloads of an event, as they arrive.
    pub fn events(app: &tauri::App<MockRuntime>, name: &str) -> mpsc::Receiver<Value> {
        let (tx, rx) = mpsc::channel();
        app.listen_any(name, move |e| {
            let _ = tx.send(serde_json::from_str(e.payload()).unwrap());
        });
        rx
    }

    /// Calls a command from a window, as the page does.
    pub fn invoke(
        web: &tauri::WebviewWindow<MockRuntime>,
        cmd: &str,
        args: Value,
    ) -> Result<Value, Value> {
        let url = if cfg!(windows) {
            "http://tauri.localhost"
        } else {
            "tauri://localhost"
        };
        get_ipc_response(
            web,
            tauri::webview::InvokeRequest {
                cmd: cmd.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: url.parse().unwrap(),
                body: tauri::ipc::InvokeBody::Json(args),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            },
        )
        .map(|body| body.deserialize::<Value>().unwrap())
    }

    pub struct Rig {
        pub app: tauri::App<MockRuntime>,
        pub web: tauri::WebviewWindow<MockRuntime>,
        pub core: Arc<Core>,
        pub server: MockServer,
        pub dir: tempfile::TempDir,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.core.shutdown();
        }
    }

    pub fn rig() -> Rig {
        use tauri::Manager;
        let server = block(MockServer::start());
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), &server.uri());
        let app = app();
        app.manage(Arc::clone(&core));
        let web = window(&app);
        Rig {
            app,
            web,
            core,
            server,
            dir,
        }
    }

    impl Rig {
        /// Calls a command by name with the arguments the interface sends.
        pub fn invoke(&self, cmd: &str, args: Value) -> Result<Value, Value> {
            invoke(&self.web, cmd, args)
        }

        pub fn ok(&self, cmd: &str, args: Value) -> Value {
            self.invoke(cmd, args)
                .unwrap_or_else(|e| panic!("{cmd}: {e}"))
        }

        /// The message the interface gets when a command refuses.
        pub fn fail(&self, cmd: &str, args: Value) -> String {
            let error = self.invoke(cmd, args).expect_err(cmd);
            error.as_str().expect("a message").to_string()
        }

        pub fn out(&self) -> PathBuf {
            self.dir.path().join("out")
        }

        /// The mock site answers `at` with this JSON.
        pub fn serve(&self, at: &str, body: Value) {
            block(
                Mock::given(method("GET"))
                    .and(path(at))
                    .respond_with(ResponseTemplate::new(200).set_body_json(body))
                    .mount(&self.server),
            );
        }

        /// The mock site takes its time over `at`: what asks for it is
        /// still waiting when the test looks.
        pub fn slow(&self, at: &str) {
            block(
                Mock::given(method("GET"))
                    .and(path(at))
                    .respond_with(ResponseTemplate::new(404).set_delay(Duration::from_secs(20)))
                    .mount(&self.server),
            );
        }

        /// A post of creator 7 with one file the mock site can deliver.
        pub fn post(&self, id: &str) -> (Value, String) {
            let bytes = format!("file of post {id}").into_bytes();
            let hash = hex::encode(Sha256::digest(&bytes));
            let file = format!("/{}/{}/{hash}.bin", &hash[0..2], &hash[2..4]);
            block(
                Mock::given(method("GET"))
                    .and(path(format!("/data{file}")))
                    .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
                    .mount(&self.server),
            );
            let post = json!({
                "id": id,
                "user": "7",
                "service": "patreon",
                "title": format!("Post {id}"),
                "file": { "name": "a.bin", "path": file, "server": "https://n1.pawchive.pw" },
            });
            self.serve(&format!("/api/v1/patreon/user/7/post/{id}"), post.clone());
            (post, hash)
        }

        pub fn creator(&self) {
            self.serve(
                "/api/v1/patreon/user/7/profile",
                json!({ "id": "7", "name": "Aster Vale", "service": "patreon" }),
            );
        }

        /// Starts the engine, the watchlist timer and the guard.
        pub fn start(&self) {
            let core = Arc::clone(&self.core);
            block(async move { core.start() });
        }

        pub fn wait_for_job(&self, id: &str) {
            wait_until("the job to finish", || {
                self.core
                    .engine
                    .summaries()
                    .iter()
                    .any(|j| j.id == id && j.status.finished())
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use serde_json::json;

    #[test]
    fn the_window_shows_after_its_first_paint_unless_started_for_the_tray() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), "http://127.0.0.1:9");
        assert!(!stays_hidden(false, Some(&core)));
        assert!(!stays_hidden(false, None));
        assert!(stays_hidden(true, Some(&core)));
        let mut next = core.settings();
        next.start_minimized = true;
        core.apply_settings(next).unwrap();
        assert_eq!(stays_hidden(false, Some(&core)), cfg!(desktop));
        assert!(!started_minimized(), "no --minimized was passed");

        let rig = rig();
        assert_eq!(
            rig.invoke("ui_ready", json!({})),
            Ok(serde_json::Value::Null)
        );
    }

    #[test]
    fn quitting_from_the_window_stops_the_downloads() {
        let _one = PROCESS.lock();
        let rig = rig();
        // The mock runtime cannot leave the process: asking it to panics.
        let left = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            rig.invoke("quit_app", json!({}))
        }));
        assert!(left.is_err(), "the runtime was asked to exit");
        assert!(rig.core.cancel.is_cancelled());
    }

    #[test]
    fn leaving_stops_the_downloads_and_other_events_do_not() {
        let rig = rig();
        on_run_event(rig.app.handle(), &tauri::RunEvent::Ready);
        assert!(!rig.core.cancel.is_cancelled());
        on_run_event(rig.app.handle(), &tauri::RunEvent::Exit);
        assert!(rig.core.cancel.is_cancelled());
        // Before there is a core, leaving has nothing to stop.
        on_run_event(app().handle(), &tauri::RunEvent::Exit);
    }

    #[cfg(desktop)]
    #[test]
    fn a_second_launch_hands_its_site_links_over() {
        let app = app();
        let links = events(&app, "open-links");
        second_launch(app.handle(), &[]);
        second_launch(app.handle(), &["app".into(), "notes.txt".into()]);
        assert!(links.try_recv().is_err(), "nothing to open");
        second_launch(
            app.handle(),
            &[
                "app".into(),
                "--minimized".into(),
                "https://pawchive.pw/patreon/user/1".into(),
                "https://example.com/x".into(),
                "https://pawchive.pw/patreon/user/2".into(),
            ],
        );
        assert_eq!(
            links.try_recv().unwrap(),
            json!("https://pawchive.pw/patreon/user/1\nhttps://pawchive.pw/patreon/user/2")
        );
    }

    #[cfg(desktop)]
    #[test]
    fn a_data_folder_or_a_marker_next_to_the_program_makes_it_portable() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(portable_in(dir.path()), None);
        let folder = |exe: &str, image: Option<(&str, &str)>| {
            let image = image.map(|(file, inside)| (file.into(), inside.into()));
            beside(Path::new(exe), image).unwrap()
        };
        let stick = Path::new("/stick");
        assert_eq!(folder("/stick/pawchive", None), stick);
        // An AppImage, and a program that another one started.
        let image = Some(("/stick/Pawchive.AppImage", "/tmp/.mount_1"));
        assert_eq!(folder("/tmp/.mount_1/usr/bin/pawchive", image), stick);
        assert_eq!(folder("/usr/bin/pawchive", image), Path::new("/usr/bin"));
        // A Mac app is a folder.
        assert_eq!(folder("/stick/Pawchive.app/Contents/MacOS/p", None), stick);
        std::fs::write(dir.path().join("portable"), "").unwrap();
        assert_eq!(portable_in(dir.path()), Some(dir.path().join("data")));
        std::fs::remove_file(dir.path().join("portable")).unwrap();
        std::fs::create_dir(dir.path().join("data")).unwrap();
        assert_eq!(portable_in(dir.path()), Some(dir.path().join("data")));
    }

    #[test]
    fn files_go_next_to_a_portable_program_else_to_the_app_folders() {
        // Only paths are worked out here: nothing is read or created.
        let mut context = tauri::test::mock_context(tauri::test::noop_assets());
        context.config_mut().identifier = "test.pawchive.folders".into();
        let app = tauri::test::mock_builder().build(context).unwrap();
        let portable = Path::new("stick").join("data");
        let (data, logs) = folders(app.handle(), Some(&portable)).unwrap();
        assert_eq!((data, logs), (portable.clone(), portable.join("logs")));
        let (data, logs) = folders(app.handle(), None).unwrap();
        assert!(data.ends_with("test.pawchive.folders"), "{data:?}");
        assert!(
            logs.to_string_lossy().contains("test.pawchive.folders"),
            "{logs:?}"
        );
    }

    /// Without the core and without arguments, nothing that needs either
    /// runs: the page is told what is missing instead.
    #[test]
    fn a_command_without_what_it_needs_does_not_run() {
        let app = testing::app();
        let web = testing::window(&app);
        let list = include_str!("lib.rs")
            .split("tauri::generate_handler![")
            .nth(1)
            .and_then(|after| after.split(']').next())
            .unwrap();
        let ran: Vec<&str> = list
            .split(',')
            .filter_map(|line| line.trim().rsplit("::").next())
            // (Quitting needs nothing, and would end the process.)
            .filter(|name| !name.is_empty() && *name != "quit_app")
            .filter(|name| testing::invoke(&web, name, serde_json::json!({})).is_ok())
            .collect();
        // What the computer allows and what was shared to the app need
        // neither.
        let need_nothing = [
            "take_opened_links",
            "storage_access",
            "request_storage_access",
            "link_access",
            "copied_text",
            "ui_ready",
        ];
        assert_eq!(ran, need_nothing);
    }

    #[test]
    fn a_released_app_is_never_sent_to_another_server() {
        // (No test sets the variable: whatever it says, it is not read.)
        assert_eq!(test_origin(false), None);
        assert_eq!(
            test_origin(true),
            std::env::var("PAWCHIVE_TEST_ORIGIN").ok()
        );
    }

    #[test]
    fn add_ons_go_to_the_local_folder_and_with_a_portable_program() {
        let data = Path::new("data");
        let local = || Some(PathBuf::from("local"));
        let at = |folder: &str| Path::new(folder).join("addons");
        assert_eq!(addons_folder(local(), None, data), at("local"));
        assert_eq!(addons_folder(local(), Some(data), data), at("data"));
        assert_eq!(addons_folder(None, None, data), at("data"));
    }

    #[test]
    fn a_system_without_a_log_folder_logs_next_to_the_library() {
        let data = Path::new("data");
        assert_eq!(log_folder(None, data), data.join("logs"));
        assert_eq!(log_folder(Some("logs".into()), data), Path::new("logs"));
    }

    #[test]
    fn a_library_that_cannot_be_opened_stops_the_start() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        // A file where the library's folder belongs.
        std::fs::write(&data, "").unwrap();
        let logs = dir.path().join("logs");
        let addons = dir.path().join("addons");
        let error = open_core(data, &logs, addons, Some("http://127.0.0.1:9".into()))
            .err()
            .expect("no library, no start");
        assert!(!error.is_empty());
    }

    #[test]
    fn opening_the_core_writes_the_start_to_the_log() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        // A library that uses no proxy, so the system's is not looked up.
        store::Store::open(&data.join("library.db"))
            .unwrap()
            .set("settings", &json!({ "proxy": { "mode": "none" } }))
            .unwrap();
        let logs = dir.path().join("logs");
        let addons = dir.path().join("local/addons");
        let origin = Some("http://127.0.0.1:9".into());
        let core = open_core(data.clone(), &logs, addons, origin).unwrap();
        assert_eq!(core.data_dir, data);
        let text = std::fs::read_to_string(core::log_file_in(&logs)).unwrap();
        assert!(text.contains(concat!(
            "Pawchive Downloader ",
            env!("CARGO_PKG_VERSION"),
            " started"
        )));
    }

    #[test]
    fn what_the_core_reports_reaches_the_window() {
        let server = block(wiremock::MockServer::start());
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), &server.uri());
        let app = app();
        let logs = events(&app, "log");
        let queue = events(&app, "queue");
        let watch = events(&app, "watch");
        let lists = events(&app, "lists");
        wire(app.handle(), &core);
        assert!(app.try_state::<Arc<Core>>().is_some(), "for the commands");

        core.log.info("hello window");
        assert_eq!(logs.try_recv().unwrap()["message"], "hello window");
        core.set_when_done(power::WhenDone::Quit);
        assert_eq!(queue.try_recv().unwrap()["whenDone"], "quit");
        core.lists_changed();
        assert_eq!(lists.try_recv().unwrap(), serde_json::Value::Null);
        core.watcher.add("patreon", "7", None, "Aster").unwrap();
        assert_eq!(
            watch.try_recv().unwrap(),
            json!({ "newCount": 0, "checking": false })
        );

        // A first check takes what is there as known; the next one finds the
        // new post and says so.
        let page = |ids: &[&str]| {
            let posts: Vec<_> = ids
                .iter()
                .map(|id| json!({ "id": id, "user": "7", "service": "patreon", "title": id }))
                .collect();
            wiremock::Mock::given(wiremock::matchers::path("/api/v1/patreon/user/7/posts"))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(posts))
        };
        block(page(&["1"]).up_to_n_times(1).mount(&server));
        block(page(&["2", "1"]).mount(&server));
        let cancel = core.cancel.child_token();
        assert_eq!(block(core.watcher.check(None, &cancel)).found, 0);
        assert_eq!(block(core.watcher.check(None, &cancel)).found, 1);
        let counts: Vec<u64> = watch
            .try_iter()
            .map(|w| w["newCount"].as_u64().unwrap())
            .collect();
        assert_eq!(counts.last(), Some(&1));
        core.shutdown();
    }

    #[test]
    fn quit_when_done_quits_once_the_downloads_are_through() {
        let _one = PROCESS.lock();
        let server = block(wiremock::MockServer::start());
        let dir = tempfile::tempdir().unwrap();
        let core = core_in(dir.path(), &server.uri());
        let app = app();
        wire(app.handle(), &core);
        let started = Arc::clone(&core);
        block(async move { started.start() });
        core.set_when_done(power::WhenDone::Quit);
        // A post the site does not have: the job ends at once.
        core.engine.create(jobs::model::JobRequest::Refs {
            picks: Default::default(),
            title: None,
            creator: None,
            refs: vec![jobs::model::PostRef {
                service: "patreon".into(),
                creator_id: "7".into(),
                post_id: "404".into(),
            }],
            options: Default::default(),
        });
        wait_until("the app to quit", || core.cancel.is_cancelled());
    }

    #[test]
    fn the_window_shows_the_app_and_nothing_else() {
        let home = |url: &str| is_home(&url.parse().unwrap());
        for page in [
            "tauri://localhost/index.html",
            "http://tauri.localhost/#library",
            "https://tauri.localhost/",
            "about:blank",
        ] {
            assert!(home(page), "{page}");
        }
        for other in [
            "https://pawchive.pw/patreon/user/1",
            "http://tauri.localhost.example/",
            "file:///C:/a.html",
            "data:text/html,x",
        ] {
            assert!(!home(other), "{other}");
        }
    }

    #[test]
    fn a_crash_leaves_a_report_in_the_log_folder() {
        let _one = PROCESS.lock();
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        install_crash_reporter(logs.clone());
        let crashed = std::thread::spawn(|| panic!("the marker of this test")).join();
        // Back to the hook there was.
        drop(std::panic::take_hook());
        assert!(crashed.is_err());
        let report = std::fs::read_dir(&logs)
            .unwrap()
            .flatten()
            .filter(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.starts_with("crash-") && name.ends_with(".txt")
            })
            .map(|e| std::fs::read_to_string(e.path()).unwrap())
            .find(|text| text.contains("the marker of this test"))
            .expect("a crash report");
        assert!(report.starts_with(concat!(
            "Pawchive Downloader ",
            env!("CARGO_PKG_VERSION"),
            " ("
        )));
    }
}
