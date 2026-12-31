//! The commands the interface calls. Every one returns plain data or a short
//! error message the UI can show.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Runtime, State};
use tokio_util::sync::CancellationToken;
#[cfg(not(target_os = "android"))]
use {tauri::Manager, tauri_plugin_opener::Opener};

use crate::addons::AddonInfo;
use crate::core::Core;
use crate::hidden::{self, Hidden};
use crate::hosts::share_links;
use crate::inside::Media;
use crate::jobs::engine::{now_ms, JobAction};
use crate::jobs::model::{
    CreatorInfo, ItemView, JobOptions, JobOverrides, JobRequest, JobSummary, PostRef,
    SharedFileView,
};
use crate::logs::LogEntry;
use crate::naming::template::{
    build_archive_path, build_file_path, validate_template, NameContext,
};
use crate::net::connection::{self, FoundProxy, Report};
use crate::net::http::{user_agent, validate_proxy_url, ProxyMode, ProxySettings, Route, ROUTE};
use crate::net::system_proxy;
use crate::pawchive::client::{interactive, ApiError, PostsPage};
use crate::pawchive::directory::{search_in, Query};
use crate::pawchive::types::{Creator, Older, Post};
use crate::pawchive::urls::{
    all_links, extract_links, parse_page_url, split_service, PageRef, Site,
};
use crate::settings::{self, Settings};
use crate::store::carry::{LeftOut, LibraryRows};
use crate::store::records::{
    creator_key, watch_key, Favorite, FavoriteKind, HistoryEntry, WatchEntry,
};
use crate::store::Counts;
use crate::updates::{self, UpdateInfo};
use crate::watch::{CheckReport, Since};

pub type Core_ = Arc<Core>;
type R<T> = Result<T, String>;

fn api(e: ApiError) -> String {
    match e {
        ApiError::Status { status: 404, .. } => "not-found".into(),
        other => other.to_string(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    version: String,
    platform: String,
    arch: String,
    data_dir: String,
    log_file: Option<String>,
    user_agent: String,
    args: Vec<String>,
    /// "official" for Ko-fi builds, "source" for builds made from the code.
    channel: &'static str,
    /// A crash report from a previous run that has not been shown yet.
    last_crash: Option<String>,
    /// Data is kept next to the program (portable mode).
    portable: bool,
    /// A fresh install: the setup screen comes first.
    setup_pending: bool,
    /// Where an unreadable library was moved when the app started.
    damaged_library: Option<String>,
    /// Keeping awake, sleep and shut down can work on this system.
    power_control: bool,
}

#[tauri::command(async)]
pub fn app_info(core: State<'_, Core_>) -> AppInfo {
    AppInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        platform: std::env::consts::OS.into(),
        arch: std::env::consts::ARCH.into(),
        data_dir: core.data_dir.to_string_lossy().into_owned(),
        portable: crate::portable_dir().is_some(),
        setup_pending: core.setup_pending(),
        damaged_library: core
            .damaged_library
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned()),
        log_file: core
            .log
            .file_path()
            .map(|p| p.to_string_lossy().into_owned()),
        user_agent: user_agent(),
        args: start_links(cfg!(mobile), std::env::args()),
        channel: crate::updates::channel(),
        last_crash: unseen_crash(&core),
        power_control: crate::power::has_power_control(),
    }
}

/// The links a start was given. Android starts apps without arguments of
/// their own.
fn start_links(mobile: bool, args: impl Iterator<Item = String>) -> Vec<String> {
    if mobile {
        Vec::new()
    } else {
        links_in(args)
    }
}

/// What the app was started with, without its name and switches.
fn links_in(args: impl Iterator<Item = String>) -> Vec<String> {
    args.skip(1).filter(|a| !a.starts_with("--")).collect()
}

/// The newest crash report written after the last one the user saw.
fn unseen_crash(core: &Core) -> Option<String> {
    let dir = core.log.file_path()?.parent()?.to_path_buf();
    let seen: i64 = core.store.get("crash.seen").unwrap_or(0);
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            name.starts_with("crash-") && name.ends_with(".txt")
        })
        .filter_map(|e| {
            let modified = e.metadata().ok()?.modified().ok()?;
            let ms = modified
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_millis() as i64;
            (ms > seen).then(|| (ms, e.path()))
        })
        .max_by_key(|(ms, _)| *ms)
        .map(|(_, p)| p.to_string_lossy().into_owned())
}

#[tauri::command(async)]
pub fn ack_crash(core: State<'_, Core_>) -> R<()> {
    core.store.set("crash.seen", &now_ms())
}

/// The system's opener, which the real app always has. Not `app.opener()`,
/// which panics without the plugin (tests).
#[cfg(not(target_os = "android"))]
fn opener<Rt: Runtime>(app: &AppHandle<Rt>) -> R<State<'_, Opener<Rt>>> {
    app.try_state::<Opener<Rt>>()
        .ok_or_else(|| "not-supported".to_string())
}

/// The Android shell talks to the app's own runtime; the commands are generic
/// only so that tests can call them with another one.
#[cfg(target_os = "android")]
fn shell_app<Rt: Runtime>(app: &AppHandle<Rt>) -> R<&AppHandle> {
    (app as &dyn std::any::Any)
        .downcast_ref()
        .ok_or_else(|| "not-supported".to_string())
}

// ------------------------------------------------------------------ settings

#[tauri::command(async)]
pub fn get_settings(core: State<'_, Core_>) -> Settings {
    core.settings()
}

#[tauri::command(async)]
pub fn update_settings<Rt: Runtime>(
    app: AppHandle<Rt>,
    core: State<'_, Core_>,
    patch: Value,
) -> R<Settings> {
    let _edit = core.settings_edit.lock();
    let previous = core.settings();
    let next = settings::merge(&previous, &patch);
    // A new download folder must take files now, not fail at the first
    // download (the pickers check too; this covers every caller).
    if next.download_dir != previous.download_dir {
        check_folder(&next.download_dir)?;
    }
    let next = core.apply_settings(next)?;
    crate::app::settings_changed(&app, &previous, &next);
    Ok(next)
}

#[tauri::command(async)]
pub fn reset_settings<Rt: Runtime>(app: AppHandle<Rt>, core: State<'_, Core_>) -> R<Settings> {
    let _edit = core.settings_edit.lock();
    let previous = core.settings();
    // Keep the things a reset would be annoying to lose, and Tor or the
    // proxy: without it the next request would go out directly.
    let next = Settings {
        download_dir: previous.download_dir.clone(),
        proxy: previous.proxy.clone(),
        onboarded: true,
        ..Settings::default()
    };
    let next = core.apply_settings(next)?;
    crate::app::settings_changed(&app, &previous, &next);
    Ok(next)
}

#[tauri::command(async)]
pub fn export_settings<Rt: Runtime>(
    app: AppHandle<Rt>,
    core: State<'_, Core_>,
    path: String,
) -> R<()> {
    let text = serde_json::to_string_pretty(&core.settings()).map_err(|e| e.to_string())?;
    write_to(&app, &path, text.as_bytes())
}

/// Tor or a proxy set here stays when settings come from a file: without it the
/// next request would go out directly, without a word. Nor does a file switch
/// the system's proxy off.
fn keep_proxy(next: &mut Settings, current: &Settings) {
    if current.proxy != Default::default() || next.proxy.mode == ProxyMode::None {
        next.proxy.clone_from(&current.proxy);
    }
}

#[tauri::command(async)]
pub fn import_settings<Rt: Runtime>(
    app: AppHandle<Rt>,
    core: State<'_, Core_>,
    path: String,
) -> R<Settings> {
    let text = read_text(&app, &path, MAX_TEXT_FILE)?;
    let value: Value = serde_json::from_str(&text).map_err(|_| "invalid-file".to_string())?;
    let _edit = core.settings_edit.lock();
    let current = core.settings();
    let mut next = settings::merge(&current, &value);
    keep_usable_folder(&mut next, &current);
    keep_proxy(&mut next, &current);
    let next = core.apply_settings(next)?;
    crate::app::settings_changed(&app, &current, &next);
    Ok(next)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplatePreview {
    file: String,
    archive: String,
    folder_error: Option<&'static str>,
    file_error: Option<&'static str>,
    archive_error: Option<&'static str>,
}

/// Shows what the templates produce for a sample post.
#[tauri::command(async)]
pub fn preview_templates(
    folder: String,
    file: String,
    archive: String,
    sample: Option<NameContext>,
) -> TemplatePreview {
    let ctx = sample.unwrap_or_else(|| NameContext {
        service: "patreon".into(),
        creator_id: "12345".into(),
        creator_name: "Aster Vale".into(),
        post_id: "987654".into(),
        post_title: "Spring Sketchbook".into(),
        published: Some("2026-04-12T09:30:00".into()),
        added: Some("2026-04-13T10:00:00".into()),
        index: 3,
        count: 12,
        file_name: "forest-morning.png".into(),
        ext: "png".into(),
        hash: Some("64bb0f5c2a91e4d7b3a8c6f1e2d9b7a4c5e8f3d1b6a9c2e7f4d8b1a3c6e9f2d5".into()),
        role: "attachment".into(),
        now_ms: Some(now_ms()),
    });
    TemplatePreview {
        file: build_file_path(&folder, &file, &ctx),
        archive: build_archive_path(&folder, &archive, &ctx),
        folder_error: validate_template(&folder, "folder"),
        file_error: validate_template(&file, "file"),
        archive_error: validate_template(&archive, "file"),
    }
}

#[tauri::command(async)]
pub fn check_proxy_url(url: String) -> Option<String> {
    validate_proxy_url(&url).err()
}

/// Whether the sites can be reached, with the saved proxy settings or with
/// others the user is thinking of using. Runs only when asked for.
#[tauri::command]
pub async fn check_connection(
    core: State<'_, Arc<Core>>,
    proxy: Option<ProxySettings>,
) -> Result<Report, String> {
    // The system's proxy may have changed since the app started; what is
    // checked is what the app uses from then on.
    if proxy.is_none() {
        core.refresh_connection();
    }
    let proxy = proxy.unwrap_or_else(|| core.settings().proxy);
    let sites = Site::ALL.map(|s| (s.id(), s.origin()));
    Ok(Report {
        sites: connection::check(&proxy, &sites).await,
        script: script_in_use(proxy.mode),
    })
}

/// Whether the choice is left to a setup script of this computer.
fn script_in_use(mode: ProxyMode) -> bool {
    mode == ProxyMode::System && system_proxy::uses_script()
}

/// The proxies running on this computer. Runs only when asked for.
#[tauri::command]
pub async fn find_proxies(core: State<'_, Arc<Core>>) -> Result<Vec<FoundProxy>, String> {
    let target = format!("{}:443", Site::Pawchive.host());
    let open = matches!(
        core.settings().proxy.mode,
        ProxyMode::System | ProxyMode::None
    );
    Ok(connection::find_local(open.then_some(target.as_str())).await)
}

// ------------------------------------------------------------------- browse

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedLink {
    url: String,
    #[serde(rename = "ref")]
    page: PageRef,
}

#[tauri::command(async)]
pub fn parse_links(text: String) -> Vec<ParsedLink> {
    let shares = share_links(&text).into_iter();
    let mut links: Vec<ParsedLink> = all_links(&text)
        .into_iter()
        .map(|(url, page)| ParsedLink { url, page })
        .chain(shares.map(|url| ParsedLink {
            url,
            page: PageRef::Share,
        }))
        .collect();
    // (What leads nowhere comes last: it is only told.)
    links.sort_by_key(|l| l.page == PageRef::Other);
    if links.iter().all(|l| l.page == PageRef::Other) {
        let page = parse_page_url(&text);
        if page != PageRef::Other {
            links.push(ParsedLink {
                url: text.trim().into(),
                page,
            });
        }
    }
    links
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PostView {
    post: Post,
    creator: Option<Creator>,
    /// Hashes of this post's files already downloaded.
    known: Vec<String>,
    favorite: bool,
    /// Whether the site can have older versions of it.
    may_have_older: bool,
    /// The outside links the app can download from.
    downloadable: Vec<String>,
}

#[tauri::command]
pub async fn get_post(
    core: State<'_, Core_>,
    service: String,
    creator_id: String,
    post_id: String,
) -> R<PostView> {
    let cancel = CancellationToken::new();
    let (post, creator) = interactive(async {
        let post = core
            .client
            .get_post(&service, &creator_id, &post_id, &cancel)
            .await?;
        let creator = core
            .client
            .get_creator(&service, &creator_id, &cancel)
            .await
            .ok();
        Ok((post, creator))
    })
    .await
    .map_err(api)?;
    let hashes: Vec<String> = post.files.iter().filter_map(|f| f.hash.clone()).collect();
    let known = core.store.known_hashes(&hashes).into_iter().collect();
    let favorite = core
        .store
        .list_favorites()
        .iter()
        .any(|f| f.key == format!("p:{service}:{creator_id}:{post_id}"));
    let _ = core.store.mark_seen(
        &format!("{}:{}:{}", post.service, post.creator_id, post.id),
        now_ms(),
    );
    let links = post.links.iter();
    let downloadable = links.filter(|l| crate::hosts::detect(l).is_some());
    Ok(PostView {
        downloadable: downloadable.cloned().collect(),
        may_have_older: post.may_have_older(),
        post,
        creator,
        known,
        favorite,
    })
}

/// An older version of a post.
#[derive(Serialize)]
pub struct OlderPost {
    id: String,
    post: Post,
    /// Hashes of its files that were downloaded before.
    known: Vec<String>,
}

#[tauri::command]
pub async fn get_older_posts(
    core: State<'_, Core_>,
    service: String,
    creator_id: String,
    post_id: String,
) -> R<Vec<OlderPost>> {
    let cancel = CancellationToken::new();
    let older = interactive(
        core.client
            .get_older(&service, &creator_id, &post_id, &cancel),
    )
    .await
    .map_err(api)?;
    let with_known = older.into_iter().map(|Older { id, post }| {
        let hashes: Vec<String> = post.files.iter().filter_map(|f| f.hash.clone()).collect();
        let known = core.store.known_hashes(&hashes).into_iter().collect();
        OlderPost { id, post, known }
    });
    Ok(with_known.collect())
}

/// Where a file on this computer comes from.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSource {
    /// The app downloaded this very file.
    saved: Option<SavedFile>,
    /// The site that knows it, and its posts that have it.
    site: Option<Site>,
    posts: Vec<PostWithFile>,
    /// Sites that did not answer, so nothing is known about them.
    silent: Vec<Site>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedFile {
    #[serde(flatten)]
    post: PostRef,
    path: String,
    /// Whether it is still there.
    there: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PostWithFile {
    post: Post,
    creator_name: Option<String>,
}

/// A path with the separators of this system.
fn shown(path: &str) -> String {
    let path: PathBuf = Path::new(path).components().collect();
    path.to_string_lossy().into_owned()
}

/// Creators asked for by name at most, for a file that is in many posts.
const NAMES_ASKED: usize = 5;

/// Finds the posts that have a file, by its SHA-256. The window works that out
/// itself, so neither the file nor its name goes anywhere. The sites are asked
/// one after another, until one knows it.
#[tauri::command]
pub async fn find_file_source(core: State<'_, Core_>, hash: String) -> R<FileSource> {
    let hash = hash.to_ascii_lowercase();
    if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("bad-hash".into());
    }
    let mut found = FileSource {
        saved: core.store.file_record(&hash).and_then(|(post, path, _)| {
            Some(SavedFile {
                post: PostRef::from_key(&post)?,
                there: Path::new(&path).is_file(),
                // (With the separators of this system.)
                path: shown(&path),
            })
        }),
        ..Default::default()
    };
    let cancel = CancellationToken::new();
    interactive(async {
        for site in Site::ALL {
            let posts = core.client.get_posts_with_file(site, &hash, &cancel).await;
            let Ok(posts) = posts else {
                found.silent.push(site);
                continue;
            };
            if posts.is_empty() {
                continue;
            }
            found.site = Some(site);
            let mut names: HashMap<(String, String), Option<String>> = HashMap::new();
            for post in posts {
                let key = (post.service.clone(), post.creator_id.clone());
                if !names.contains_key(&key) && names.len() < NAMES_ASKED {
                    let creator = core.client.get_creator(&key.0, &key.1, &cancel).await;
                    names.insert(key.clone(), creator.ok().map(|c| c.name));
                }
                found.posts.push(PostWithFile {
                    creator_name: names.get(&key).cloned().flatten(),
                    post,
                });
            }
            break;
        }
    })
    .await;
    Ok(found)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatorView {
    creator: Creator,
    /// Followed, or with a tag: that tag is.
    watched: bool,
    favorite: bool,
}

#[tauri::command]
pub async fn get_creator(
    core: State<'_, Core_>,
    service: String,
    creator_id: String,
    tag: Option<String>,
) -> R<CreatorView> {
    let cancel = CancellationToken::new();
    let creator = interactive(core.client.get_creator(&service, &creator_id, &cancel))
        .await
        .map_err(api)?;
    // (A link has the id of a Discord channel, the watchlist its name.)
    let channel = creator
        .channels
        .iter()
        .find(|c| Some(&c.id) == tag.as_ref());
    let tag = channel.map(|c| c.name.clone()).or(tag);
    let key = watch_key(&service, &creator_id, tag.as_deref());
    let watched = core.store.list_watch().iter().any(|w| w.key == key);
    let key = creator_key(&service, &creator_id, tag.as_deref());
    let favorite = core.store.list_favorites().iter().any(|f| f.key == key);
    Ok(CreatorView {
        creator,
        watched,
        favorite,
    })
}

/// Other accounts of the same creator.
#[tauri::command]
pub async fn get_linked_accounts(
    core: State<'_, Core_>,
    service: String,
    creator_id: String,
) -> R<Vec<Creator>> {
    let cancel = CancellationToken::new();
    interactive(core.client.get_linked(&service, &creator_id, &cancel))
        .await
        .map_err(api)
}

/// Searches every creator of a site, or of all, by name, id or public id.
/// The first search of the day fetches the lists. Hidden creators are left
/// out.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn search_creators(
    core: State<'_, Core_>,
    query: String,
    service: Option<String>,
    sort: Option<crate::pawchive::directory::Sort>,
    limit: Option<u32>,
    offset: Option<u32>,
    refresh: Option<bool>,
    site: Option<Site>,
    all: Option<bool>,
    ready: Option<bool>,
) -> R<crate::pawchive::directory::SearchResult> {
    let cancel = CancellationToken::new();
    let sites = match all.unwrap_or(false) {
        true => Site::ALL.to_vec(),
        false => vec![site.unwrap_or_default()],
    };
    let (core, cancel, now) = (&core, &cancel, now_ms());
    let refresh = refresh.unwrap_or(false);
    let (mut lists, mut failed, mut error) = (Vec::new(), Vec::new(), None);
    let mut pending = Vec::new();
    // Only what is there already: the page shows it while the rest is fetched.
    if ready.unwrap_or(false) {
        for site in sites {
            let directory = core.directory(site);
            let failure = directory.failure(now);
            if directory.load_disk() {
                lists.push(directory.as_ref());
            } else if let Some(e) = failure {
                failed.push(site);
                error.get_or_insert(e);
            }
            if directory.due(now) {
                pending.push(site);
            }
        }
    } else {
        let loads = sites.into_iter().map(|site| async move {
            let directory = core.directory(site);
            let loaded = directory.ensure(&core.client, now, refresh, cancel).await;
            (site, loaded)
        });
        for (site, loaded) in interactive(join_all(loads)).await {
            match loaded {
                Ok(()) => lists.push(core.directory(site).as_ref()),
                Err(e) => {
                    failed.push(site);
                    error.get_or_insert(e);
                }
            }
        }
    }
    // One site that is down does not hide the creators of the others.
    if let (true, Some(e)) = (lists.is_empty() && pending.is_empty(), error) {
        return Err(api(e));
    }
    let query: String = query.chars().take(200).collect();
    let hidden = hidden::keys(&core.store);
    let mut result = search_in(
        &lists,
        &Query {
            query: &query,
            service: service.as_deref().filter(|s| !s.is_empty()),
            sort: sort.unwrap_or_default(),
            offset: offset.unwrap_or(0) as usize,
            limit: limit.unwrap_or(60) as usize,
            hidden: &hidden,
        },
    );
    result.failed = failed;
    result.pending = pending;
    Ok(result)
}

#[tauri::command(async)]
pub fn list_hidden(core: State<'_, Core_>) -> Vec<Hidden> {
    hidden::list(&core.store)
}

#[tauri::command(async)]
pub fn hide_creator(
    core: State<'_, Core_>,
    service: String,
    creator_id: String,
    name: String,
) -> R<()> {
    let creator = Hidden {
        service,
        creator_id,
        name,
        at: now_ms(),
    };
    hidden::hide(&core.store, &[creator]).map(drop)
}

#[tauri::command(async)]
pub fn show_creator(core: State<'_, Core_>, service: String, creator_id: String) -> R<()> {
    hidden::show(&core.store, &service, &creator_id)
}

#[tauri::command(async)]
pub fn library_stats(core: State<'_, Core_>) -> crate::library::Stats {
    crate::library::stats(
        &core.store.list_history(),
        &core.store.list_known_files(),
        now_ms(),
    )
}

/// The Library as it was listed the last time, without looking at the disk:
/// there at once, to be corrected by `library_media`.
#[tauri::command(async)]
pub fn library_kept(core: State<'_, Core_>) -> Option<crate::gallery::Gallery> {
    let mut gallery = core.listing.kept()?;
    let mut index = core.media_index.write();
    for (id, media) in std::mem::take(&mut gallery.found) {
        index.entry(id).or_insert(media);
    }
    Some(gallery)
}

/// The Library: downloaded images and videos that are still on disk,
/// grouped by post and creator. After downloads (`jobs`) only the folders
/// they saved in are looked at again. None when it is as the page has it
/// (`have` is the revision of that one).
#[tauri::command]
pub async fn library_media<Rt: Runtime>(
    app: AppHandle<Rt>,
    core: State<'_, Core_>,
    jobs: Option<Vec<String>>,
    have: Option<String>,
) -> R<Option<crate::gallery::Gallery>> {
    let saved = jobs.and_then(|jobs| saved_in(&core, &jobs));
    let store = core.inner().clone();
    let mut gallery = tauri::async_runtime::spawn_blocking(move || {
        let folder = store.settings().download_dir;
        let gallery = store.listing.now(&store.store, &folder, saved);
        crate::listing::prune_thumbnails(&store.data_dir.join("thumbs"), &gallery);
        gallery
    })
    .await
    .map_err(|e| e.to_string())?;
    *core.media_index.write() = std::mem::take(&mut gallery.found).into_iter().collect();
    core.addons.kick();
    // Thumbnails the page will ask for, made ahead in the background.
    let images = gallery
        .posts
        .iter()
        .flat_map(|p| &p.files)
        .filter(|f| f.kind == crate::gallery::MediaKind::Image)
        .map(|f| {
            let inside = f.archive.as_ref();
            let media = inside.and_then(|_| core.media_index.read().get(&f.hash).cloned());
            (
                f.hash.clone(),
                media.unwrap_or_else(|| Media::file(&f.path)),
            )
        })
        .collect();
    crate::app::warm_thumbnails(Arc::clone(&core), images);
    crate::app::learn_words(app, Arc::clone(&core), std::mem::take(&mut gallery.texts));
    Ok((have.as_ref() != Some(&gallery.revision)).then_some(gallery))
}

/// The folders these downloads saved files in; None when one of them is not
/// in the queue any more, and all has to be looked at.
fn saved_in(core: &Core, jobs: &[String]) -> Option<Vec<PathBuf>> {
    let mut folders = std::collections::BTreeSet::new();
    for job in jobs {
        let items = core.engine.items(job);
        if items.is_empty() {
            return None;
        }
        let files = items.into_iter().filter_map(|item| item.target);
        folders.extend(files.filter_map(|file| Path::new(&file).parent().map(Path::to_path_buf)));
    }
    Some(folders.into_iter().collect())
}

/// The room the Library's thumbnails take.
#[tauri::command(async)]
pub fn thumbnails_size(core: State<'_, Core_>) -> u64 {
    crate::listing::thumbnails_size(&core.data_dir.join("thumbs"))
}

#[tauri::command(async)]
pub fn clear_thumbnails(core: State<'_, Core_>) {
    crate::listing::clear_thumbnails(&core.data_dir.join("thumbs"));
}

/// What was made from the record of downloaded files goes with it: the
/// listing, the thumbnails and the saved pictures of creators.
fn forget_listing(core: &Core) {
    core.listing.forget();
    crate::listing::clear_thumbnails(&core.data_dir.join("thumbs"));
    let _ = std::fs::remove_dir_all(core.data_dir.join("avatars"));
}

/// The posts of the Library that have the words of a question in their texts,
/// titles or tags: for each word, which.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WordHits {
    words: Vec<String>,
    posts: Vec<std::collections::HashSet<String>>,
}

/// `tags` are, for some of the words, the computer's tags they name: a post
/// with such a picture has the word too.
#[tauri::command(async)]
pub fn library_search(
    core: State<'_, Core_>,
    query: String,
    tags: Option<HashMap<String, Vec<String>>>,
) -> WordHits {
    let words = crate::words::asked(&query);
    let tags: HashMap<String, Vec<String>> = tags
        .unwrap_or_default()
        .into_iter()
        .map(|(word, ids)| (crate::words::fold(&word), ids))
        .collect();
    let posts = words.iter().map(|w| {
        let mut posts = core.store.index.with_word(w);
        if let Some(ids) = tags.get(w) {
            posts.extend(core.addons.posts_with(ids));
        }
        posts
    });
    WordHits {
        posts: posts.collect(),
        words,
    }
}

/// Where in a post the words were found.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FoundIn {
    tags: Vec<String>,
    text: Option<String>,
    /// The computer's tags asked for that the post has.
    seen: Vec<String>,
}

/// For posts that are shown: their tags and the line of their text with the
/// words of a question.
#[tauri::command(async)]
pub fn library_found_in(
    core: State<'_, Core_>,
    query: String,
    posts: Vec<String>,
    tags: Option<Vec<String>>,
) -> HashMap<String, FoundIn> {
    let words = crate::words::asked(&query);
    let posts: Vec<String> = posts.into_iter().take(200).collect();
    let mut seen = core.addons.of_posts(&posts, &tags.unwrap_or_default());
    let look = |post: String| {
        let mut found = FoundIn {
            seen: seen.remove(&post).unwrap_or_default(),
            ..Default::default()
        };
        for (tags, body) in core.store.index.of_post(&post) {
            for tag in tags {
                let folded = crate::words::fold(&tag);
                if words.iter().any(|w| folded.contains(w)) && !found.tags.contains(&tag) {
                    found.tags.push(tag);
                }
            }
            found.text = found.text.or_else(|| crate::words::around(&body, &words));
        }
        (post, found)
    };
    posts.into_iter().map(look).collect()
}

/// Opens a downloaded image or video in the program the system uses for
/// it. Only files the library recorded, and only images and videos.
#[tauri::command]
pub async fn open_media<Rt: Runtime>(
    app: AppHandle<Rt>,
    core: State<'_, Core_>,
    hash: String,
) -> R<()> {
    let hash = hash.to_ascii_lowercase();
    if !crate::gallery::is_hash(&hash) {
        return Err("missing".into());
    }
    let media = core.media_of(&hash).ok_or("missing")?;
    // (One in an archive: the archive is opened.)
    let path = media.path.clone();
    if crate::gallery::kind_of(media.name()).is_none() || !path.is_file() {
        return Err("missing".into());
    }
    #[cfg(target_os = "android")]
    return crate::android::open_file(shell_app(&app)?, &path.to_string_lossy()).await;
    #[cfg(not(target_os = "android"))]
    opener(&app)?
        .open_path(path.to_string_lossy(), None::<&str>)
        .map_err(|e| e.to_string())
}

// ------------------------------------------------------------- organize

use crate::organize::{CreatorRef, Found, Organizer, Preview, Status as OrganizeStatus};

/// The creators the files in a folder (the download folder by default)
/// point to.
#[tauri::command]
pub async fn organize_find(core: State<'_, Core_>, source: Option<String>) -> R<Found> {
    Organizer::find(&core, source).await
}

/// Starts reading the folder and the creators' posts; the status follows it.
#[tauri::command]
pub async fn organize_scan(
    core: State<'_, Core_>,
    source: Option<String>,
    creators: Vec<CreatorRef>,
) -> R<()> {
    let work = Organizer::start_scan(&core, source, creators)?;
    tauri::async_runtime::spawn(work);
    Ok(())
}

#[tauri::command(async)]
pub fn organize_status(core: State<'_, Core_>) -> OrganizeStatus {
    core.organizer.status(&core.data_dir)
}

#[tauri::command(async)]
pub fn organize_preview(core: State<'_, Core_>) -> Option<Preview> {
    core.organizer.preview()
}

#[tauri::command(async)]
pub fn organize_cancel(core: State<'_, Core_>) {
    core.organizer.cancel();
}

/// Moves the files as the last scan planned.
#[tauri::command]
pub async fn organize_apply(core: State<'_, Core_>) -> R<()> {
    let work = Organizer::start_apply(&core)?;
    tauri::async_runtime::spawn(work);
    Ok(())
}

/// Remembers the files the last scan recognised, where they are.
#[tauri::command]
pub async fn organize_remember(core: State<'_, Core_>) -> R<()> {
    let work = Organizer::start_remember(&core)?;
    tauri::async_runtime::spawn(work);
    Ok(())
}

/// Moves the files of the last run back.
#[tauri::command]
pub async fn organize_undo(core: State<'_, Core_>) -> R<()> {
    let work = Organizer::start_undo(&core)?;
    tauri::async_runtime::spawn(work);
    Ok(())
}

/// Looks for downloaded files that were deleted or moved since.
#[tauri::command]
pub async fn check_library(core: State<'_, Core_>) -> R<crate::library::LibraryCheck> {
    let known = core.store.list_known_files();
    let ours = crate::library::download_folders(&core.store, &core.settings().download_dir);
    tauri::async_runtime::spawn_blocking(move || {
        seam!(
            "library-check",
            known.iter().map(|k| &*k.path).collect::<String>()
        );
        crate::library::check(&known, &ours)
    })
    .await
    .map_err(|e| e.to_string())
}

/// Forgets the missing files and, when asked, downloads their posts again
/// (only the missing files are fetched; the rest are still known).
#[tauri::command(async)]
pub fn repair_library(
    core: State<'_, Core_>,
    posts: Vec<crate::library::MissingPost>,
    redownload: bool,
) -> R<Option<String>> {
    // (A drive can be back since the check: what is there again is kept.)
    let asked = !posts.is_empty();
    let mut posts = crate::library::still_missing(&core.store, posts);
    if asked && posts.is_empty() {
        return Err("files-back".into());
    }
    if redownload {
        // Only what can be queued is forgotten for it.
        posts.retain(|p| PostRef::from_key(&p.post).is_some());
    }
    let again = crate::library::again(&core.store, &posts);
    let jobs = again.jobs("Missing files");
    // Before anything is forgotten: with a drive away, or access taken away,
    // nothing could be saved, and the records must stay.
    if redownload {
        for job in &jobs {
            check_folder(&folder_of(&core, job.options()))?;
        }
    }
    crate::library::forget(&core.store, &posts)?;
    core.log.info(format!(
        "Forgot {} missing files in {} posts",
        posts.iter().map(|p| p.hashes.len()).sum::<usize>(),
        posts.len()
    ));
    if !redownload {
        return Ok(None);
    }
    let ids = jobs.into_iter().map(|job| core.engine.create(job));
    Ok(ids.collect::<Vec<_>>().into_iter().next())
}

/// Starts reading every saved file; the status follows it. Nothing happens
/// while it runs already.
#[tauri::command]
pub async fn health_check(core: State<'_, Core_>) -> R<()> {
    if core.health.begin() {
        let core = Arc::clone(&core);
        tauri::async_runtime::spawn_blocking(move || {
            core.health.run(core.store.list_saved_files());
        });
    }
    Ok(())
}

#[tauri::command(async)]
pub fn health_status(core: State<'_, Core_>) -> crate::health::Status {
    core.health.status()
}

#[tauri::command(async)]
pub fn health_stop(core: State<'_, Core_>) {
    core.health.stop();
}

/// Which followed creators and favorites another site has too; with `apply`
/// they are moved there.
#[tauri::command]
pub async fn move_creators(
    core: State<'_, Core_>,
    from: Site,
    to: Site,
    apply: bool,
) -> R<crate::moving::Moved> {
    let cancel = CancellationToken::new();
    let directory = core.directory(to);
    // (Pressed by someone: a site that failed a while ago is asked again.)
    directory.forget_failure();
    interactive(directory.ensure(&core.client, now_ms(), false, &cancel))
        .await
        .map_err(api)?;
    let moved = crate::moving::creators(&core.store, &core.watcher, directory, (from, to), apply)?;
    if apply {
        core.log.info(format!(
            "Moved {} creators from {} to {}",
            moved.ready.len(),
            from.name(),
            to.name()
        ));
    }
    Ok(moved)
}

/// Sets the damaged files aside and downloads their posts again.
#[tauri::command(async)]
pub fn health_repair(core: State<'_, Core_>) -> R<crate::health::Repair> {
    check_folder(&core.settings().download_dir)?;
    let done = core.health.repair(&core.store);
    core.log.info(format!(
        "Set {} damaged files aside to download them again, left {}",
        done.again, done.left
    ));
    for job in done.jobs.clone() {
        core.engine.create(job);
    }
    Ok(done)
}

/// Starts making PDFs of saved pictures; the status follows it. Says the
/// folder they are saved in.
#[tauri::command]
pub async fn pdf_make(core: State<'_, Core_>, request: crate::pdf::Request) -> R<String> {
    let chosen = request.folder.as_ref().map(PathBuf::from);
    let folder = chosen
        .filter(|f| f.is_absolute())
        .unwrap_or_else(|| Path::new(&core.settings().download_dir).join("PDF"));
    let name = folder.to_string_lossy().into_owned();
    check_folder(&name)?;
    if !core.pdf.begin(&request, &folder) {
        return Err("busy".into());
    }
    let core = Arc::clone(&core);
    tauri::async_runtime::spawn_blocking(move || {
        core.pdf.run(&request, |id| core.media_of(id));
        let status = core.pdf.status();
        #[cfg(target_os = "android")]
        for file in &status.made {
            crate::android::tell_of(file.path.clone().into());
        }
        core.log.info(format!(
            "Made {} PDF files, left {} pictures out",
            status.made_count, status.left_out
        ));
    });
    Ok(name)
}

#[tauri::command(async)]
pub fn pdf_status(core: State<'_, Core_>) -> crate::pdf::Status {
    core.pdf.status()
}

#[tauri::command(async)]
pub fn pdf_stop(core: State<'_, Core_>) {
    core.pdf.stop();
}

#[tauri::command(async)]
pub fn set_watch_options(
    core: State<'_, Core_>,
    key: String,
    options: crate::store::records::WatchOptions,
) -> R<()> {
    let options = crate::store::records::WatchOptions {
        download_dir: options.download_dir.filter(|d| Path::new(d).is_absolute()),
        mode: options.mode,
        filter: options.filter.map(|f| f.cleaned()),
        categories: options.categories.filter(|c| !c.is_empty()),
    };
    core.watcher.update(|entries| {
        if let Some(e) = entries.iter_mut().find(|e| e.key == key) {
            e.options = options;
        }
    })
}

/// Everything worth keeping when moving to another computer.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Backup<'a> {
    app: String,
    version: String,
    created_at: i64,
    settings: Value,
    #[serde(default)]
    watch: Vec<WatchEntry>,
    #[serde(default)]
    favorites: Vec<Favorite>,
    #[serde(default)]
    history: Vec<HistoryEntry>,
    /// Creators hidden from the lists.
    #[serde(default)]
    hidden: Vec<Hidden>,
    /// What was downloaded. Written row by row after the rest (see
    /// `export_backup`); older versions pass over it.
    #[serde(borrow, default, skip_serializing)]
    library: Option<LibraryRows<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreReport {
    watch: u32,
    favorites: u32,
    history: u32,
    /// Downloaded files the backup names, and those of them found under the
    /// download folder.
    files: u32,
    found: u32,
    /// Posts that count as downloaded now.
    posts: u32,
}

#[tauri::command(async)]
pub fn export_backup<Rt: Runtime>(
    app: AppHandle<Rt>,
    core: State<'_, Core_>,
    path: String,
) -> R<LeftOut> {
    let backup = Backup {
        app: "Pawchive Downloader".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        created_at: now_ms(),
        settings: serde_json::to_value(core.settings()).map_err(|e| e.to_string())?,
        watch: core.store.list_watch(),
        favorites: core.store.list_favorites(),
        history: core.store.list_history(),
        hidden: hidden::list(&core.store),
        library: None,
    };
    // (Nothing in it could fail to be written down.)
    let mut out = serde_json::to_vec(&backup).unwrap();
    out.pop();
    check_export(&path)?;
    // (In memory first: a slow stick must not hold up the downloads.)
    out.extend_from_slice(b",\"library\":");
    let dir = core.settings().download_dir;
    let left = core.store.write_library(&dir, &mut out);
    let left = left.map_err(|e| e.to_string())?;
    out.push(b'}');
    write_to(&app, &path, &out)?;
    Ok(left)
}

/// A file that is a backup of this app, read whole.
fn read_backup<Rt: Runtime>(app: &AppHandle<Rt>, path: &str) -> R<String> {
    read_file(app, path, MAX_BACKUP)
}

fn parse_backup(text: &str) -> R<Backup<'_>> {
    serde_json::from_str(text).map_err(|_| "not-a-backup".to_string())
}

/// What a backup holds, to ask before it is restored. Nothing is changed.
#[tauri::command(async)]
pub fn peek_backup<Rt: Runtime>(app: AppHandle<Rt>, path: String) -> R<RestoreReport> {
    let text = read_backup(&app, &path)?;
    let backup = parse_backup(&text)?;
    Ok(RestoreReport {
        watch: backup.watch.len() as u32,
        favorites: backup.favorites.len() as u32,
        history: backup.history.len() as u32,
        files: backup.library.map_or(0, |l| l.named() as u32),
        found: 0,
        posts: 0,
    })
}

/// Restores a backup on top of what is here: settings are replaced, the
/// watchlist, favorites, history and the record of downloads gain what they
/// do not have yet.
#[tauri::command(async)]
pub fn import_backup<Rt: Runtime>(
    app: AppHandle<Rt>,
    core: State<'_, Core_>,
    path: String,
) -> R<RestoreReport> {
    let text = read_backup(&app, &path)?;
    let backup = parse_backup(&text)?;
    let (previous, next) = {
        let _edit = core.settings_edit.lock();
        let current = core.settings();
        let mut next = settings::merge(&current, &backup.settings);
        // The folder of the other computer, only where there is one like it
        // here, and not when the files were copied into the present one.
        let (theirs, ours) = (
            Path::new(&next.download_dir),
            Path::new(&current.download_dir),
        );
        let more_here = |l: &LibraryRows| l.found_under(ours) > l.found_under(theirs);
        if !theirs.is_dir() || backup.library.as_ref().is_some_and(more_here) {
            next.download_dir.clone_from(&current.download_dir);
        }
        keep_usable_folder(&mut next, &current);
        keep_proxy(&mut next, &current);
        let next = core.apply_settings(next)?;
        (current, next)
    };
    crate::app::settings_changed(&app, &previous, &next);
    let mut report = RestoreReport {
        watch: 0,
        favorites: 0,
        history: 0,
        files: 0,
        found: 0,
        posts: 0,
    };
    core.watcher.update(|entries| {
        for mut w in backup.watch {
            if w.options
                .download_dir
                .as_deref()
                .is_some_and(|d| !settings::usable_download_dir(d))
            {
                w.options.download_dir = None;
            }
            if !entries.iter().any(|e| e.key == w.key) {
                // Put on the list now: a stop that waited in the browser
                // since before the restore does not take it off again.
                w.added_at = now_ms();
                entries.push(w);
                report.watch += 1;
            }
        }
    })?;
    let mut have: std::collections::HashSet<String> = core
        .store
        .list_favorites()
        .into_iter()
        .map(|f| f.key)
        .collect();
    for f in backup.favorites {
        if have.insert(f.key.clone()) {
            core.store.put_favorite(&f)?;
            report.favorites += 1;
        }
    }
    let mut have: std::collections::HashSet<String> = core
        .store
        .list_history()
        .into_iter()
        .map(|h| h.id)
        .collect();
    for mut h in backup.history {
        // (A folder of another computer, maybe.)
        let folder = h.asked.download_dir.as_deref();
        if folder.is_some_and(|d| !settings::usable_download_dir(d)) {
            h.asked.download_dir = None;
        }
        if have.insert(h.id.clone()) {
            core.store.add_history(&h)?;
            report.history += 1;
        }
    }
    hidden::hide(&core.store, &backup.hidden)?;
    // (Under the folder in use now, with the backup's settings taken.)
    if let Some(library) = &backup.library {
        let dir = core.settings().download_dir;
        let done = core.store.restore_library(library, Path::new(&dir))?;
        (report.files, report.found, report.posts) = (done.files, done.found, done.posts);
    }
    core.log.info(format!(
        "Restored a backup: {} watched creators, {} favorites, {} downloads, {} of {} files found",
        report.watch, report.favorites, report.history, report.found, report.files
    ));
    Ok(report)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCheck {
    reachable: bool,
    host: String,
}

/// Whether the media server behind a file URL answers, with one tiny
/// request (the first byte). Asked before a download starts, so a dead
/// server can be pointed out while there is still a choice to make.
#[tauri::command]
pub async fn check_media(core: State<'_, Core_>, url: String) -> R<MediaCheck> {
    let host = crate::pawchive::client::host_key(&url);
    if let Some(down) = core.client.media_down(&url) {
        return Ok(MediaCheck {
            reachable: false,
            host: down,
        });
    }
    let request = core
        .client
        .http()
        .get(core.client.target(&url))
        .header("Range", "bytes=0-0")
        .timeout(std::time::Duration::from_secs(10));
    // Which media server the site sends it on to, as in the download.
    let route = Route::avoiding(core.client.down_sites());
    match ROUTE.scope(Arc::clone(&route), request.send()).await {
        Err(e) if e.is_connect() || e.is_timeout() || route.stopped_before().is_some() => {
            // (Not when it is the connection that is lost.)
            if route.stopped_before().is_none() && core.client.site_answers(&url).await {
                let how_long = crate::jobs::transfer::MEDIA_DOWN_FOR;
                core.client
                    .media_server_failed(&url, route.sent_to(), how_long);
            }
            let sent_to = route.sent_to();
            let host = sent_to.map_or(host, |to| crate::pawchive::client::host_key(to.as_str()));
            Ok(MediaCheck {
                reachable: false,
                host,
            })
        }
        // Anything else (an answer of any kind) means the server is up.
        _ => Ok(MediaCheck {
            reachable: true,
            host,
        }),
    }
}

#[tauri::command(async)]
pub fn bridge_status(core: State<'_, Core_>) -> crate::bridge::BridgeStatus {
    core.bridge.status(&core)
}

/// Shows a pairing code for two minutes.
#[tauri::command(async)]
pub fn bridge_pair(core: State<'_, Core_>) -> crate::bridge::BridgeStatus {
    core.bridge.start_pairing();
    core.bridge.status(&core)
}

/// Hides the pairing code before it runs out.
#[tauri::command(async)]
pub fn bridge_cancel_pairing(core: State<'_, Core_>) -> crate::bridge::BridgeStatus {
    core.bridge.cancel_pairing();
    core.bridge.status(&core)
}

#[tauri::command(async)]
pub fn bridge_revoke(core: State<'_, Core_>, id: String) -> R<crate::bridge::BridgeStatus> {
    crate::bridge::Bridge::revoke(&core, &id)?;
    Ok(core.bridge.status(&core))
}

#[tauri::command(async)]
pub fn queue_status(core: State<'_, Core_>) -> crate::core::QueueStatus {
    core.queue_status()
}

/// What happens once every download has finished: nothing, quit, sleep or
/// shut down. Applies to this session only.
#[tauri::command(async)]
pub fn set_when_done(core: State<'_, Core_>, action: crate::power::WhenDone) {
    core.set_when_done(possible(action, crate::power::CAN_POWER_OFF));
}

/// Phones cannot be put to sleep or shut down by an app.
fn possible(action: crate::power::WhenDone, can_power_off: bool) -> crate::power::WhenDone {
    use crate::power::WhenDone;
    match action {
        WhenDone::Sleep | WhenDone::Shutdown if !can_power_off => WhenDone::Nothing,
        other => other,
    }
}

#[tauri::command(async)]
pub fn cancel_when_done(core: State<'_, Core_>) {
    core.cancel_when_done();
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PostPage {
    posts: Vec<Post>,
    /// Ids of posts already downloaded completely.
    downloaded: Vec<String>,
    /// Ids of posts opened before.
    seen: Vec<String>,
    /// The site sent a whole page: there may be more after it. Some of its
    /// posts may have been left out as unreadable, so the count of `posts`
    /// does not tell.
    full: bool,
    /// How many posts there are in all, where the site says it.
    total: Option<u64>,
    /// The names of the creators (`service:id`) of posts by several, as far
    /// as they are known.
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    names: HashMap<String, String>,
}

fn post_page(core: &Core, page: PostsPage) -> PostPage {
    let (full, total) = (page.full(), page.total);
    let posts = page.posts;
    let keys: Vec<String> = posts
        .iter()
        .map(|p| format!("{}:{}:{}", p.service, p.creator_id, p.id))
        .collect();
    let known = core.store.known_posts(&keys);
    let seen_keys = core.store.seen_posts(&keys);
    let key = |p: &Post| format!("{}:{}:{}", p.service, p.creator_id, p.id);
    let downloaded = posts
        .iter()
        .filter(|p| known.contains(&key(p)))
        .map(|p| p.id.clone())
        .collect();
    let seen = posts
        .iter()
        .filter(|p| seen_keys.contains(&key(p)))
        .map(|p| p.id.clone())
        .collect();
    PostPage {
        posts,
        downloaded,
        seen,
        full,
        total,
        names: HashMap::new(),
    }
}

/// What the library knows about posts and files a page shows already.
#[derive(Serialize)]
pub struct Marks {
    /// Keys (`service:creator:post`) of the posts downloaded completely.
    downloaded: Vec<String>,
    /// Keys of the posts opened before.
    seen: Vec<String>,
    /// Hashes of the files downloaded and still there.
    known: Vec<String>,
}

/// The marks as they are now, without asking a site for the posts again.
#[tauri::command]
pub async fn post_marks(
    core: State<'_, Core_>,
    keys: Vec<String>,
    hashes: Vec<String>,
) -> R<Marks> {
    Ok(Marks {
        downloaded: core.store.known_posts(&keys).into_iter().collect(),
        seen: core.store.seen_posts(&keys).into_iter().collect(),
        known: core.store.known_hashes(&hashes).into_iter().collect(),
    })
}

#[tauri::command]
pub async fn get_creator_posts(
    core: State<'_, Core_>,
    service: String,
    creator_id: String,
    offset: u32,
    query: Option<String>,
    tag: Option<String>,
) -> R<PostPage> {
    let cancel = CancellationToken::new();
    let posts = interactive(core.client.get_creator_page(
        &service,
        &creator_id,
        offset,
        query.as_deref().filter(|q| !q.is_empty()),
        tag.as_deref().filter(|t| !t.is_empty()),
        &cancel,
    ))
    .await
    .map_err(api)?;
    Ok(post_page(&core, posts))
}

#[tauri::command]
pub async fn get_recent_posts(
    core: State<'_, Core_>,
    offset: u32,
    query: Option<String>,
    site: Option<Site>,
) -> R<PostPage> {
    let cancel = CancellationToken::new();
    let site = site.unwrap_or_default();
    let posts = interactive(core.client.get_recent_posts(
        site,
        offset,
        query.as_deref().filter(|q| !q.is_empty()),
        &cancel,
    ))
    .await
    .map_err(api)?;
    let mut page = post_page(&core, posts);
    let by = |p: &Post| format!("{}:{}", p.service, p.creator_id);
    let wanted = page.posts.iter().map(by).collect();
    let store = core.inner().clone();
    page.names =
        tauri::async_runtime::spawn_blocking(move || store.directory(site).names_of(&wanted))
            .await
            .unwrap_or_default();
    Ok(page)
}

// --------------------------------------------------------------------- jobs

/// Makes sure a download folder exists and can be written, so a bad folder
/// fails once with a clear message instead of once per file. On Android a
/// refusal means the app has no access to shared storage yet, unless the
/// shared Download folder can be written: then only this folder is closed
/// to apps (`Android/data`, `/storage` itself).
/// Settings from a file (a backup from another computer, say) keep the
/// download folder in use when theirs cannot take files here.
fn keep_usable_folder(next: &mut Settings, current: &Settings) {
    if next.download_dir != current.download_dir && check_folder(&next.download_dir).is_err() {
        next.download_dir = current.download_dir.clone();
    }
}

fn check_folder(dir: &str) -> R<()> {
    let path = Path::new(dir);
    let android = cfg!(target_os = "android");
    let fail = |e| folder_error(e, android, shared_storage_writable);
    std::fs::create_dir_all(path).map_err(fail)?;
    let probe = path.join(format!(".pawchive-write-test-{}", std::process::id()));
    std::fs::write(&probe, b"").map_err(fail)?;
    let _ = std::fs::remove_file(probe);
    Ok(())
}

/// Why a folder cannot take files. `android` and `shared` (whether the shared
/// Download folder can be written) tell a missing permission apart from a
/// closed folder.
fn folder_error(e: std::io::Error, android: bool, shared: impl Fn() -> bool) -> String {
    if android && e.kind() == std::io::ErrorKind::PermissionDenied && !shared() {
        "storage-access".to_string()
    } else {
        format!("folder-unwritable: {e}")
    }
}

/// Whether a file can be written in the system's download folder.
fn shared_storage_writable() -> bool {
    writable_in(crate::settings::download_root())
}

/// Whether a file can be written in `root`, when there is one.
fn writable_in(root: Option<PathBuf>) -> bool {
    let Some(root) = root else {
        return false;
    };
    let probe = root.join(format!(".pawchive-write-test-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(probe);
    ok
}

/// The folder a request will save to.
fn folder_of(core: &Core, options: &JobOverrides) -> String {
    options
        .download_dir
        .clone()
        .filter(|d| Path::new(d).is_absolute())
        .unwrap_or_else(|| core.settings().download_dir)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedJob {
    job_id: String,
    /// The same download was already queued; nothing new was added.
    duplicate: bool,
}

#[tauri::command(async)]
pub fn create_job(core: State<'_, Core_>, request: JobRequest) -> R<CreatedJob> {
    check_folder(&folder_of(&core, request.options()))?;
    let (job_id, duplicate) = core.engine.create_checked(request);
    Ok(CreatedJob { job_id, duplicate })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BatchResult {
    url: String,
    job_id: Option<String>,
    error: Option<String>,
    /// Already in the queue; nothing new was added for this link.
    duplicate: bool,
}

/// Queues every Pawchive link in a block of text: posts of the same creator
/// become one job, each creator link its own job.
#[tauri::command(async)]
pub fn queue_links(
    core: State<'_, Core_>,
    text: String,
    options: Option<JobOverrides>,
) -> R<Vec<BatchResult>> {
    let options = options.unwrap_or_default();
    check_folder(&folder_of(&core, &options))?;
    let mut results = Vec::new();
    // The links of each job.
    let mut wanted: Vec<(Vec<String>, JobRequest)> = Vec::new();
    let mut posts: Vec<(String, PostRef)> = Vec::new();
    for (url, page) in extract_links(&text) {
        match page {
            PageRef::Post {
                service,
                creator_id,
                post_id,
            } => posts.push((
                url,
                PostRef {
                    service,
                    creator_id,
                    post_id,
                },
            )),
            PageRef::Creator {
                service,
                creator_id,
                query,
                tag,
                ..
            } => {
                let request = JobRequest::Creator {
                    service,
                    creator_id,
                    query,
                    tag,
                    post_ids: None,
                    since: None,
                    until: None,
                    options: options.clone(),
                };
                wanted.push((vec![url], request));
            }
            _ => results.push(BatchResult {
                url,
                job_id: None,
                error: Some("unsupported".into()),
                duplicate: false,
            }),
        }
    }
    let mut groups: Vec<(String, Vec<(String, PostRef)>)> = Vec::new();
    for (url, r) in posts {
        let key = format!("{}:{}", r.service, r.creator_id);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push((url, r)),
            None => groups.push((key, vec![(url, r)])),
        }
    }
    for (_, list) in groups {
        let (urls, refs) = list.into_iter().unzip();
        let request = JobRequest::Refs {
            picks: Default::default(),
            title: None,
            creator: None,
            refs,
            options: options.clone(),
        };
        wanted.push((urls, request));
    }
    // A share on an outside host is a download of its own.
    for url in share_links(&text) {
        let request = JobRequest::Link {
            url: url.clone(),
            title: None,
            options: options.clone(),
        };
        wanted.push((vec![url], request));
    }
    let (urls, requests): (Vec<_>, Vec<_>) = wanted.into_iter().unzip();
    let made = core.engine.create_all(requests);
    for (urls, (id, duplicate)) in urls.into_iter().zip(made) {
        results.extend(urls.into_iter().map(|url| BatchResult {
            url,
            job_id: Some(id.clone()),
            error: None,
            duplicate,
        }));
    }
    Ok(results)
}

#[tauri::command(async)]
pub fn list_jobs(core: State<'_, Core_>) -> Vec<JobSummary> {
    core.engine.summaries()
}

#[tauri::command(async)]
pub fn job_items(core: State<'_, Core_>, job_id: String) -> Vec<ItemView> {
    core.engine.items(&job_id)
}

#[tauri::command(async)]
pub fn job_action(core: State<'_, Core_>, job_id: String, action: JobAction) {
    core.engine.act(&job_id, action);
}

#[tauri::command(async)]
pub fn jobs_action_all(core: State<'_, Core_>, action: JobAction) {
    core.engine.act_all(action);
}

#[tauri::command(async)]
pub fn clear_finished(core: State<'_, Core_>) {
    core.engine.clear_finished();
}

#[tauri::command(async)]
pub fn retry_item(core: State<'_, Core_>, job_id: String, item_id: String) {
    core.engine.retry_item(&job_id, &item_id);
}

// ------------------------------------------------------------- shared links

/// A file behind a shared link, to pick from.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkFile {
    id: String,
    /// With its folders; empty when the host only says it with the file.
    name: String,
    size: Option<u64>,
    /// Whether the file filters of the settings let it through.
    wanted: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkListing {
    host: &'static str,
    title: Option<String>,
    files: Vec<LinkFile>,
    /// It has more than could be listed.
    cut: bool,
    /// A Dropbox folder comes as one ZIP: its files cannot be listed.
    zipped: bool,
    /// What a locked link gave when it was opened: the link with its key.
    opened: Option<String>,
}

/// What is behind a shared link, without downloading any of it. A locked
/// link is opened with the typed password, or one of the post's; the password
/// is used here and not kept.
#[tauri::command]
pub async fn list_link(
    core: State<'_, Core_>,
    url: String,
    password: Option<String>,
    passwords: Vec<String>,
    id: u64,
) -> R<LinkListing> {
    let host = crate::hosts::detect(&url).ok_or("unsupported")?;
    let listings = &core.engine.listings;
    // (Closing the picker ends this one.)
    let cancel = listings.start(id);
    let opened = if crate::hosts::mega::is_locked(&url) {
        let typed = password.is_some();
        let locked = url.clone();
        let written = password.clone();
        // (Deliberately slow to work out.)
        let open = tokio::task::spawn_blocking(move || {
            let mut tries = password.iter().chain(&passwords);
            tries.find_map(|p| crate::hosts::mega::unlock(&locked, p))
        });
        let open = open.await.ok().flatten();
        let why = if typed {
            "password-wrong"
        } else {
            "password-needed"
        };
        let open = open.ok_or(why)?;
        // (Its archives may be locked with it, too.)
        if let Some(password) = written {
            core.engine.remember_link_password(&open, &password);
        }
        Some(open)
    } else {
        None
    };
    let link = opened.as_deref().unwrap_or(&url);
    let listing = match listings.kept(link) {
        Some(listing) => listing,
        None => {
            let http = core.client.http();
            let listed = crate::hosts::list(&http, link, &cancel).await;
            let listed = listed.map_err(why_not_listed)?;
            listings.keep(link, &listed);
            listed
        }
    };
    let options = JobOptions::from_settings(&core.settings(), &JobOverrides::default());
    Ok(link_listing(host, listing, &options, opened))
}

/// The picker was closed: what it was listing stops.
#[tauri::command(async)]
pub fn cancel_listing(core: State<'_, Core_>, id: u64) {
    core.engine.listings.cancel(id);
}

/// Why a share could not be listed, in the words the window knows.
fn why_not_listed(error: crate::hosts::HostError) -> String {
    match error {
        crate::hosts::HostError::NotFound => "link-gone".into(),
        other => other.to_string(),
    }
}

/// What a share has, with what the file filters would take ticked.
fn link_listing(
    host: crate::hosts::Host,
    listing: crate::hosts::Listing,
    options: &JobOptions,
    opened: Option<String>,
) -> LinkListing {
    let matcher = options.filter.matcher();
    let sizes = options.filter.sizes();
    let dropbox = host == crate::hosts::Host::Dropbox;
    let zipped = dropbox && listing.files.iter().any(|f| f.guessed_name);
    let files = listing.files.into_iter().map(|f| {
        let named = !f.name.is_empty() && !zipped;
        let fits = sizes.zip(f.size).is_none_or(|(s, bytes)| s.allow(bytes));
        let wanted = fits && (!named || matcher.accepts_name(&f.name, &options.categories));
        let name = if f.folder.is_empty() || f.name.is_empty() {
            f.name
        } else {
            format!("{}/{}", f.folder, f.name)
        };
        LinkFile {
            id: f.id,
            name,
            size: f.size,
            wanted,
        }
    });
    LinkListing {
        host: host.name(),
        title: listing.title,
        files: files.collect(),
        cut: listing.cut,
        zipped,
        opened,
    }
}

#[tauri::command(async)]
pub fn item_files(core: State<'_, Core_>, job_id: String, item_id: String) -> Vec<SharedFileView> {
    core.engine.item_files(&job_id, &item_id)
}

#[tauri::command(async)]
pub fn skip_file(core: State<'_, Core_>, job_id: String, item_id: String, file_id: String) {
    core.engine.skip_file(&job_id, &item_id, &file_id);
}

#[tauri::command(async)]
pub fn retry_file(core: State<'_, Core_>, job_id: String, item_id: String, file_id: String) {
    core.engine.retry_file(&job_id, &item_id, &file_id);
}

#[tauri::command(async)]
pub fn unlock_item(
    core: State<'_, Core_>,
    job_id: String,
    item_id: String,
    password: String,
) -> R<()> {
    core.engine.unlock_item(&job_id, &item_id, &password)
}

// ------------------------------------------------------------------ archives

/// Unpacks again what is left packed of a download: with the typed password,
/// which `remember` keeps when it fits, or with those that are known.
#[tauri::command(async)]
pub fn unpack_item(
    core: State<'_, Core_>,
    job_id: String,
    item_id: String,
    password: Option<String>,
    remember: bool,
) -> R<()> {
    // (Files that are being moved must stay where they are.)
    if core.organizer.moving() {
        return Err("organizing".into());
    }
    core.engine
        .unpack_again(&job_id, &item_id, password, remember)
}

#[tauri::command(async)]
pub fn stop_unpacking(core: State<'_, Core_>, job_id: String, item_id: String) {
    core.engine.stop_unpacking(&job_id, &item_id);
}

/// The passwords the user keeps for archives, to see and remove them.
#[tauri::command(async)]
pub fn archive_passwords(core: State<'_, Core_>) -> Vec<String> {
    core.engine.saved_passwords()
}

#[tauri::command(async)]
pub fn add_archive_password(core: State<'_, Core_>, password: String) -> R<()> {
    core.engine.add_password(&password)
}

#[tauri::command(async)]
pub fn remove_archive_password(core: State<'_, Core_>, password: String) -> R<()> {
    core.engine.remove_password(&password)
}

/// Looks for archives in these folders and among these files; the status
/// follows. Without any, in the download folder.
#[tauri::command]
pub async fn unpack_find(core: State<'_, Core_>, paths: Vec<String>) -> R<()> {
    let mut paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    if paths.is_empty() {
        paths.push(core.settings().download_dir.into());
    }
    if !paths.iter().any(|p| p.exists()) {
        return Err("folder-missing".into());
    }
    if !core.unpack.begin_look() {
        return Err("unpack-busy".into());
    }
    let core = Arc::clone(&core);
    tauri::async_runtime::spawn_blocking(move || core.unpack.look(&paths));
    Ok(())
}

#[tauri::command(async)]
pub fn unpack_status(core: State<'_, Core_>) -> crate::unpack::Status {
    core.unpack.status()
}

#[tauri::command]
pub async fn unpack_start(
    core: State<'_, Core_>,
    ids: Vec<u32>,
    password: Option<String>,
    remember: bool,
    recycle: bool,
) -> R<()> {
    // (Files that are being moved must stay where they are.)
    if core.organizer.moving() {
        return Err("organizing".into());
    }
    if !core.unpack.begin(&ids) {
        return Err("unpack-busy".into());
    }
    let core = Arc::clone(&core);
    tauri::async_runtime::spawn_blocking(move || {
        core.unpack.run(&core, password, remember, recycle);
    });
    Ok(())
}

#[tauri::command(async)]
pub fn unpack_stop(core: State<'_, Core_>) {
    core.unpack.stop();
}

// ------------------------------------------------------------------ history

#[tauri::command(async)]
pub fn list_history(core: State<'_, Core_>) -> Vec<HistoryEntry> {
    core.store.list_history()
}

#[tauri::command(async)]
pub fn remove_history(core: State<'_, Core_>, ids: Vec<String>) -> R<()> {
    core.store.remove_history(&ids)
}

#[tauri::command(async)]
pub fn clear_history(core: State<'_, Core_>, also_known_files: bool) -> R<()> {
    let cleared = core.store.clear_history(also_known_files);
    // Only now: a round of tagging that starts here lists what is left.
    if also_known_files {
        forget_listing(&core);
        core.addons.forget_places();
    }
    cleared
}

#[tauri::command(async)]
pub fn redownload(core: State<'_, Core_>, id: String) -> R<String> {
    let entry = core.store.get_history(&id).ok_or("not-found")?;
    check_folder(&folder_of(&core, &entry.asked))?;
    if entry.refs.is_empty() {
        // A shared link downloaded by itself is asked for as one again.
        let link = entry.asked.only_links.as_ref().and_then(|l| l.first());
        let url = link.ok_or("nothing-to-download")?.clone();
        return Ok(core.engine.create(JobRequest::Link {
            url,
            title: Some(entry.title),
            options: JobOverrides {
                skip_downloaded: Some(false),
                ..entry.asked
            },
        }));
    }
    Ok(core.engine.create(JobRequest::Refs {
        title: Some(entry.title),
        creator: entry.creator,
        refs: entry.refs,
        // The same files again, not all the posts have.
        picks: entry.picks,
        options: JobOverrides {
            mode: Some(entry.mode),
            skip_downloaded: Some(false),
            ..entry.asked
        },
    }))
}

#[tauri::command(async)]
pub fn library_counts(core: State<'_, Core_>) -> Counts {
    core.store.counts()
}

#[tauri::command(async)]
pub fn forget_known(core: State<'_, Core_>) -> R<()> {
    let forgotten = core.store.forget_known();
    forget_listing(&core);
    core.addons.forget_places();
    forgotten
}

// ------------------------------------------------------------------ add-ons

#[tauri::command(async)]
pub fn addons_list(core: State<'_, Core_>) -> Vec<AddonInfo> {
    core.addons.list()
}

/// Get, and also Resume, repair and update.
#[tauri::command(async)]
pub fn addon_get(core: State<'_, Core_>, id: String) -> R<()> {
    core.addons.get(&id)
}

#[tauri::command(async)]
pub fn addon_pause(core: State<'_, Core_>, id: String) -> R<()> {
    core.addons.pause(&id)
}

#[tauri::command(async)]
pub fn addon_set_on(core: State<'_, Core_>, id: String, on: bool) -> R<()> {
    core.addons.set_on(&id, on)
}

/// Remove, and also Stop.
#[tauri::command]
pub async fn addon_remove(core: State<'_, Core_>, id: String) -> R<()> {
    core.addons.remove(&id).await
}

#[tauri::command(async)]
pub fn addon_work_pause(core: State<'_, Core_>, id: String, paused: bool) -> R<()> {
    core.addons.work_pause(&id, paused)
}

/// The computer's tags of Library files, by their ids.
#[tauri::command(async)]
pub fn ai_tags(core: State<'_, Core_>, ids: Vec<String>) -> HashMap<String, Vec<String>> {
    core.addons.of_files(&ids)
}

// ---------------------------------------------------------------- watchlist

#[tauri::command(async)]
pub fn list_watch(core: State<'_, Core_>) -> Vec<WatchEntry> {
    let mut entries = core.watcher.list();
    // Nothing on a page shows them, and hundreds of creators have megabytes.
    for entry in &mut entries {
        entry.seen_ids = Vec::new();
    }
    entries
}

#[tauri::command(async)]
pub fn add_watch(
    core: State<'_, Core_>,
    service: String,
    creator_id: String,
    tag: Option<String>,
    name: String,
) -> R<bool> {
    core.watcher
        .add(&service, &creator_id, tag.as_deref(), &name)
}

#[tauri::command(async)]
pub fn remove_watch(core: State<'_, Core_>, keys: Vec<String>) -> R<()> {
    core.watcher.remove(&keys)
}

#[tauri::command(async)]
pub fn set_watch_auto(core: State<'_, Core_>, key: String, on: bool) -> R<()> {
    core.watcher.update(|entries| {
        if let Some(e) = entries.iter_mut().find(|e| e.key == key) {
            e.auto_download = on;
        }
    })
}

#[tauri::command(async)]
pub fn mark_watch_seen(
    core: State<'_, Core_>,
    key: Option<String>,
    ids: Option<Vec<String>>,
) -> R<()> {
    core.watcher.update(|entries| {
        for e in entries
            .iter_mut()
            .filter(|e| key.as_ref().is_none_or(|k| *k == e.key))
        {
            e.mark_seen(ids.as_deref());
        }
    })
}

/// Marks these posts of several creators as seen: by creator, the ids shown.
#[tauri::command(async)]
pub fn mark_watch_seen_all(core: State<'_, Core_>, seen: BTreeMap<String, Vec<String>>) -> R<()> {
    core.watcher.mark_all_seen(&seen)
}

/// Queues the new posts of several creators: by creator, the ids shown. Says
/// how many posts went in.
#[tauri::command(async)]
pub fn queue_watch_all(core: State<'_, Core_>, seen: BTreeMap<String, Vec<String>>) -> R<u32> {
    check_folder(&core.settings().download_dir)?;
    core.watcher.queue_all(&seen)
}

/// Takes a creator's posts from a day on as new again.
#[tauri::command]
pub async fn check_watch_since(core: State<'_, Core_>, key: String, day: String) -> R<Since> {
    let cancel = core.cancel.child_token();
    core.watcher.since(&key, &day, &cancel).await
}

#[tauri::command]
pub async fn check_watch(core: State<'_, Core_>, keys: Option<Vec<String>>) -> R<CheckReport> {
    let cancel = core.cancel.child_token();
    Ok(core.watcher.check(keys, &cancel).await)
}

/// Queues the new posts of one watched creator (or the given ones).
#[tauri::command(async)]
pub fn queue_watch_new(
    core: State<'_, Core_>,
    key: String,
    ids: Option<Vec<String>>,
) -> R<Option<String>> {
    check_folder(&core.settings().download_dir)?;
    let picked = ids.is_some();
    // The posts are taken off the new ones in the same step they are read,
    // so two clicks, two windows or an automatic download queue them once.
    let (entry, ids) = core
        .watcher
        .update(|entries| {
            let e = entries.iter_mut().find(|e| e.key == key)?;
            let new: Vec<String> = e.new_posts.iter().map(|p| p.id.clone()).collect();
            let ids: Vec<String> = match ids {
                Some(asked) => asked.into_iter().filter(|id| new.contains(id)).collect(),
                None => new,
            };
            e.mark_seen(Some(&ids));
            Some((e.clone(), ids))
        })?
        .ok_or("not-found")?;
    Ok(core.watcher.queue(&entry, ids, picked))
}

// ---------------------------------------------------------------- favorites

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteInput {
    service: String,
    creator_id: String,
    post_id: Option<String>,
    /// Of a creator: only the posts with this tag.
    tag: Option<String>,
    title: String,
    creator_name: Option<String>,
}

#[tauri::command(async)]
pub fn list_favorites(core: State<'_, Core_>) -> Vec<Favorite> {
    core.store.list_favorites()
}

#[tauri::command(async)]
pub fn add_favorite(core: State<'_, Core_>, input: FavoriteInput) -> R<Favorite> {
    let fav = match &input.post_id {
        Some(post_id) => Favorite::post(
            &input.service,
            &input.creator_id,
            post_id,
            &input.title,
            input.creator_name.as_deref(),
            now_ms(),
        ),
        None => Favorite::creator(&input.service, &input.creator_id, &input.title, now_ms())
            .tagged(input.tag.as_deref()),
    };
    // Added once, also when two clicks arrive together.
    core.store.add_favorite(&fav)
}

#[tauri::command(async)]
pub fn update_favorite(core: State<'_, Core_>, key: String, title: String, note: String) -> R<()> {
    core.store
        .edit_favorite(&key, |fav| {
            fav.title = title.trim().chars().take(300).collect();
            fav.note = note.chars().take(2000).collect();
        })?
        .ok_or("not-found")?;
    Ok(())
}

#[tauri::command(async)]
pub fn remove_favorites(core: State<'_, Core_>, keys: Vec<String>) -> R<()> {
    core.store.remove_favorites(&keys)
}

#[tauri::command(async)]
pub fn queue_favorites(core: State<'_, Core_>, keys: Vec<String>) -> R<Vec<String>> {
    check_folder(&core.settings().download_dir)?;
    let favorites = core.store.list_favorites();
    let mut jobs = Vec::new();
    for fav in favorites.into_iter().filter(|f| keys.contains(&f.key)) {
        let id = match (&fav.kind, &fav.post_id) {
            (FavoriteKind::Post, Some(post_id)) => core.engine.create(JobRequest::Refs {
                picks: Default::default(),
                title: Some(fav.title.clone()),
                creator: fav.creator_name.clone().map(|name| CreatorInfo {
                    service: fav.service.clone(),
                    id: fav.creator_id.clone(),
                    name,
                }),
                refs: vec![PostRef {
                    service: fav.service.clone(),
                    creator_id: fav.creator_id.clone(),
                    post_id: post_id.clone(),
                }],
                options: JobOverrides::default(),
            }),
            _ => core.engine.create(JobRequest::Creator {
                service: fav.service.clone(),
                creator_id: fav.creator_id.clone(),
                query: None,
                tag: fav.tag.clone(),
                post_ids: None,
                since: None,
                until: None,
                options: JobOverrides::default(),
            }),
        };
        let at = now_ms();
        core.store
            .edit_favorite(&fav.key, |f| f.last_downloaded_at = Some(at))?;
        jobs.push(id);
    }
    Ok(jobs)
}

/// What starts the line with the note of the favorite above it. Other readers
/// of such a list pass over it: it holds no link.
const NOTE_LINE: &str = "#note\t";

/// A note on one line, and back.
fn escape_note(note: &str) -> String {
    note.replace('\\', "\\\\")
        .replace('\r', "")
        .replace('\n', "\\n")
        .replace('\t', "\\t")
}

fn unescape_note(line: &str) -> String {
    let mut chars = line.chars();
    let mut note = String::new();
    while let Some(c) = chars.next() {
        note.push(match c {
            '\\' => match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                other => other.unwrap_or('\\'),
            },
            c => c,
        });
    }
    note
}

/// One link per line, with the title after a tab (KemonoDownloader's format),
/// and under it the note, if there is one.
#[tauri::command(async)]
pub fn export_favorites<Rt: Runtime>(
    app: AppHandle<Rt>,
    core: State<'_, Core_>,
    path: String,
) -> R<u32> {
    let favorites = core.store.list_favorites();
    let text: String = favorites
        .iter()
        .map(|f| {
            let title = f.title.replace(['\t', '\n'], " ");
            let mut lines = format!("{}\t{title}\n", f.url());
            if !f.note.is_empty() {
                lines = format!("{lines}{NOTE_LINE}{}\n", escape_note(&f.note));
            }
            lines
        })
        .collect();
    write_to(&app, &path, text.as_bytes())?;
    Ok(favorites.len() as u32)
}

#[tauri::command]
pub async fn import_favorites<Rt: Runtime>(
    app: AppHandle<Rt>,
    core: State<'_, Core_>,
    path: String,
) -> R<u32> {
    let text = read_text(&app, &path, MAX_TEXT_FILE)?;
    // Also the ones added from this file: a link listed twice counts once.
    let mut existing: std::collections::HashSet<String> = core
        .store
        .list_favorites()
        .into_iter()
        .map(|f| f.key)
        .collect();
    let mut found: Vec<Favorite> = Vec::new();
    // The one a note that follows is of.
    let mut last = None;
    for line in text.lines() {
        if let Some(note) = line.strip_prefix(NOTE_LINE) {
            if let Some(at) = last.take() {
                let fav: &mut Favorite = &mut found[at];
                fav.note = unescape_note(note).chars().take(2000).collect();
            }
            continue;
        }
        last = None;
        let (link, title) = line.split_once('\t').unwrap_or((line, ""));
        let title = title.trim();
        let fav = match parse_page_url(link) {
            PageRef::Post {
                service,
                creator_id,
                post_id,
            } => Favorite::post(&service, &creator_id, &post_id, title, None, now_ms()),
            PageRef::Creator {
                service,
                creator_id,
                tag,
                ..
            } => Favorite::creator(&service, &creator_id, title, now_ms()).tagged(tag.as_deref()),
            _ => continue,
        };
        if !existing.insert(fav.key.clone()) {
            continue;
        }
        last = Some(found.len());
        found.push(fav);
    }
    // Saved first, with what the file says: a site that is slow or down must
    // not hold the import back, or lose it when the app is closed.
    let mut unnamed = Vec::new();
    for fav in &mut found {
        if untitled(fav) || fav.kind == FavoriteKind::Post {
            unnamed.push(fav.key.clone());
        }
        if fav.kind == FavoriteKind::Post {
            if fav.title.is_empty() {
                fav.title = fav.post_id.clone().unwrap_or_default();
            }
        } else if untitled(fav) {
            fav.title = fav.creator_id.clone();
            fav.creator_name = Some(fav.title.clone());
        }
    }
    let added = core.store.add_favorites(&found);
    let added = added.map_err(|e| e.to_string())? as u32;
    found.retain(|f| unnamed.contains(&f.key));
    tauri::async_runtime::spawn(name_favorites(Arc::clone(&core), found));
    Ok(added)
}

/// A creator favorite without a name of its own: nothing, or only the number.
fn untitled(f: &Favorite) -> bool {
    let number = match &f.tag {
        Some(tag) => format!("{} #{tag}", f.creator_id),
        None => f.creator_id.clone(),
    };
    f.kind == FavoriteKind::Creator
        && (f.title.is_empty() || f.title == f.creator_id || f.title == number)
}

/// Gives imported favorites the creators' names, from the sites' creator
/// lists (one request a site at most, none when the list is here).
async fn name_favorites(core: Arc<Core>, favorites: Vec<Favorite>) {
    let person = |f: &Favorite| format!("{}:{}", f.service, f.creator_id);
    let wanted: HashSet<String> = favorites.iter().map(person).collect();
    let mut names = HashMap::new();
    let cancel = core.cancel.child_token();
    for site in Site::ALL {
        let asked = wanted.iter().any(|key| {
            let service = key.split(':').next().unwrap_or_default();
            split_service(service).0 == site
        });
        if !asked {
            continue;
        }
        let directory = core.directory(site);
        // (Without the list the numbers stand in.)
        let _ = interactive(directory.ensure(&core.client, now_ms(), false, &cancel)).await;
        names.extend(directory.names_of(&wanted));
    }
    for fav in &favorites {
        let Some(name) = names.get(&person(fav)).filter(|n| !n.trim().is_empty()) else {
            continue;
        };
        // As it is stored by now: one removed stays removed, and a name typed
        // meanwhile stays.
        let _ = core.store.edit_favorite(&fav.key, |stored| {
            if stored.kind == FavoriteKind::Creator {
                if stored.title != fav.title {
                    return;
                }
                stored.title = name.clone();
            }
            stored.creator_name = Some(name.clone());
        });
    }
    core.lists_changed();
}

// --------------------------------------------------------------------- logs

#[tauri::command(async)]
pub fn get_logs(core: State<'_, Core_>) -> Vec<LogEntry> {
    core.log.entries()
}

#[tauri::command(async)]
pub fn clear_logs(core: State<'_, Core_>) {
    core.log.clear();
}

#[tauri::command(async)]
pub fn export_logs<Rt: Runtime>(app: AppHandle<Rt>, core: State<'_, Core_>, path: String) -> R<()> {
    write_to(&app, &path, core.log.export_text().as_bytes())
}

// -------------------------------------------------------------------- files

#[tauri::command]
pub async fn open_path<Rt: Runtime>(app: AppHandle<Rt>, path: String) -> R<()> {
    let p = PathBuf::from(&path);
    if !p.exists() {
        return Err("missing".into());
    }
    // Only folders: opening a file would run it, and the interface never
    // needs that (files are shown in their folder instead).
    if !p.is_dir() {
        return Err("not-a-folder".into());
    }
    open_folder(&app, &path).await
}

/// A folder in the system's file manager.
async fn open_folder<Rt: Runtime>(app: &AppHandle<Rt>, path: &str) -> R<()> {
    #[cfg(target_os = "android")]
    return crate::android::open_folder(shell_app(app)?, path).await;
    #[cfg(not(target_os = "android"))]
    open_in_manager(app, path)
}

#[cfg(not(target_os = "android"))]
fn open_in_manager<Rt: Runtime>(app: &AppHandle<Rt>, path: &str) -> R<()> {
    opener(app)?
        .open_path(path, None::<&str>)
        .map_err(|e| e.to_string())
}

/// Shows a file in the file manager; falls back to the nearest folder that
/// still exists when it was moved or deleted. Android's file managers
/// cannot point at a file, so there its folder opens.
#[tauri::command]
pub async fn reveal_path<Rt: Runtime>(app: AppHandle<Rt>, path: String) -> R<bool> {
    let p = PathBuf::from(&path);
    // The app's own files on Android (a crash report) are out of reach of
    // any file manager: a text file opens by itself instead.
    #[cfg(target_os = "android")]
    if p.is_file() && !crate::settings::in_shared_storage(&path) {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if !(name.starts_with("crash-") && name.ends_with(".txt")) {
            return Err("not-in-storage".into());
        }
        crate::android::open_file(shell_app(&app)?, &path).await?;
        return Ok(true);
    }
    #[cfg(target_os = "android")]
    {
        let dir = nearest_folder(&p).ok_or("missing")?.to_string_lossy();
        open_folder(&app, &dir).await?;
        Ok(p.exists())
    }
    #[cfg(not(target_os = "android"))]
    show_or_open(
        &p,
        |file| {
            opener(&app)?
                .reveal_item_in_dir(file)
                .map_err(|e| e.to_string())
        },
        |folder| open_in_manager(&app, &folder.to_string_lossy()),
    )
}

/// Shows what is at `path` with `show`, else opens the closest folder still
/// there with `open`. Says whether the path is there.
#[cfg(not(target_os = "android"))]
fn show_or_open(
    path: &Path,
    show: impl FnOnce(&Path) -> R<()>,
    open: impl FnOnce(&Path) -> R<()>,
) -> R<bool> {
    if path.exists() {
        return show(path).map(|()| true);
    }
    open(nearest_folder(path).ok_or("missing")?)?;
    Ok(path.exists())
}

/// The path itself when it is a folder, else the closest one above it.
fn nearest_folder(path: &Path) -> Option<&Path> {
    path.ancestors().find(|d| d.is_dir())
}

#[tauri::command(async)]
pub fn path_exists(path: String) -> bool {
    Path::new(&path).exists()
}

#[tauri::command(async)]
pub fn ensure_dir(path: String) -> R<()> {
    // Also writable: a folder typed on Android may exist and still be
    // closed to apps.
    check_folder(&path)
}

#[tauri::command(async)]
pub fn write_text_file<Rt: Runtime>(app: AppHandle<Rt>, path: String, text: String) -> R<()> {
    check_export(&path)?;
    write_to(&app, &path, text.as_bytes())
}

/// Exports only: never anything that could be run. A `content://` address
/// comes from Android's save dialog, which named the file.
fn check_export(path: &str) -> R<()> {
    if !is_content_uri(path) {
        has_extension(path, &["csv", "json", "txt", "log"])?;
    }
    Ok(())
}

fn has_extension(path: &str, allowed: &[&str]) -> R<()> {
    let ext = Path::new(path)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if allowed.contains(&ext.as_str()) {
        Ok(())
    } else {
        Err("file-type".into())
    }
}

#[tauri::command(async)]
pub fn read_text_file<Rt: Runtime>(app: AppHandle<Rt>, path: String) -> R<String> {
    read_file(&app, &path, MAX_TEXT_FILE)
}

fn read_file<Rt: Runtime>(app: &AppHandle<Rt>, path: &str, most: u64) -> R<String> {
    if !is_content_uri(path) {
        has_extension(path, &["txt", "csv", "md", "html", "htm", "json", "log"])?;
    }
    read_text(app, path, most)
}

/// A text file on disk, refused when bigger than `most` bytes (as Android's
/// reading of picked files is), so a wrong file picked cannot fill memory.
fn read_local_text(path: &str, most: u64) -> R<String> {
    // Codes the window puts in words; anything else as the system says it.
    let reason = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::InvalidData => "not-text".to_string(),
        _ => e.to_string(),
    };
    let meta = std::fs::metadata(path).map_err(reason)?;
    if meta.len() > most {
        return Err("too-large".into());
    }
    std::fs::read_to_string(path).map_err(reason)
}

/// Text files read for imports are at most this big.
const MAX_TEXT_FILE: u64 = 8 * 1024 * 1024;
/// The app's own backups may be larger: a long history has every post in it.
const MAX_BACKUP: u64 = 1024 * 1024 * 1024;

/// A `content://` address from Android's file picker instead of a path.
fn is_content_uri(path: &str) -> bool {
    content_uri_on(cfg!(target_os = "android"), path)
}

fn content_uri_on(android: bool, path: &str) -> bool {
    android && path.starts_with("content://")
}

/// Writes an export to a path, or on Android to where the save dialog
/// pointed.
fn write_to<Rt: Runtime>(app: &AppHandle<Rt>, path: &str, bytes: &[u8]) -> R<()> {
    #[cfg(target_os = "android")]
    if is_content_uri(path) {
        let text = String::from_utf8_lossy(bytes);
        return crate::android::write_uri(shell_app(app)?, path, &text);
    }
    let _ = app;
    // Beside it first: a full disk leaves an older file of that name alone.
    let part = format!("{path}.part");
    std::fs::write(&part, bytes)
        .and_then(|()| std::fs::rename(&part, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&part);
            e.to_string()
        })
}

/// A text file without the byte order mark Windows editors put in front
/// (Notepad saves one): JSON would not parse and the first line of a list
/// would not match.
fn read_text<Rt: Runtime>(app: &AppHandle<Rt>, path: &str, most: u64) -> R<String> {
    #[cfg(target_os = "android")]
    let text = if is_content_uri(path) {
        crate::android::read_uri(shell_app(app)?, path, most)?
    } else {
        read_local_text(path, most)?
    };
    #[cfg(not(target_os = "android"))]
    let text = {
        let _ = app;
        read_local_text(path, most)?
    };
    Ok(match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_string(),
        None => text,
    })
}

// ---------------------------------------------------------------- platform

/// Links shared to the app or opened with it before the interface was
/// listening; after this call they come as `open-links` events (Android).
#[tauri::command(async)]
pub fn take_opened_links<Rt: Runtime>(app: AppHandle<Rt>) -> Vec<String> {
    #[cfg(target_os = "android")]
    if let Some(links) = tauri::Manager::try_state::<crate::android::OpenedLinks>(&app) {
        return links.take();
    }
    let _ = app;
    Vec::new()
}

/// The first-run setup screen was finished.
#[tauri::command(async)]
pub fn finish_setup(core: State<'_, Core_>) -> R<()> {
    core.finish_setup()
}

/// Whether downloads may be written to shared storage (always on desktop).
#[tauri::command]
pub async fn storage_access<Rt: Runtime>(app: AppHandle<Rt>) -> R<bool> {
    #[cfg(target_os = "android")]
    let granted = crate::android::storage_granted(shell_app(&app)?).await?;
    #[cfg(not(target_os = "android"))]
    let granted = true;
    storage_answered(&app, granted);
    Ok(granted)
}

/// Asks Android for access to shared storage; true once it is granted.
#[tauri::command]
pub async fn request_storage_access<Rt: Runtime>(app: AppHandle<Rt>) -> R<bool> {
    #[cfg(target_os = "android")]
    let granted = crate::android::request_storage(shell_app(&app)?).await?;
    #[cfg(not(target_os = "android"))]
    let granted = true;
    storage_answered(&app, granted);
    Ok(granted)
}

/// The core keeps what it was last: files refused while access was missing go
/// back in the queue once it is there.
fn storage_answered<Rt: Runtime>(app: &AppHandle<Rt>, granted: bool) {
    if let Some(core) = tauri::Manager::try_state::<Core_>(app) {
        core.storage_seen(granted);
    }
}

/// Whether links of the supported sites open the app (always on desktop,
/// where the links are not handled).
#[tauri::command]
pub async fn link_access<Rt: Runtime>(app: AppHandle<Rt>) -> R<bool> {
    #[cfg(target_os = "android")]
    return crate::android::links_granted(shell_app(&app)?).await;
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(true)
    }
}

/// Android's "Open by default" page of the app, where the site links can be
/// sent to the app.
#[tauri::command]
pub async fn open_link_settings<Rt: Runtime>(app: AppHandle<Rt>) -> R<()> {
    #[cfg(target_os = "android")]
    return crate::android::open_link_settings(shell_app(&app)?).await;
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("not-supported".into())
    }
}

/// Android's notification settings of the app, for when the permission
/// prompt was declined too often to be shown again.
#[tauri::command]
pub async fn open_notification_settings<Rt: Runtime>(app: AppHandle<Rt>) -> R<()> {
    #[cfg(target_os = "android")]
    return crate::android::open_notification_settings(shell_app(&app)?).await;
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("not-supported".into())
    }
}

/// The color behind Android's status and navigation bars, and whether their
/// icons should be light (on a dark theme). Nothing elsewhere.
#[tauri::command]
pub async fn set_system_bars<Rt: Runtime>(app: AppHandle<Rt>, dark: bool, color: String) -> R<()> {
    let valid = color.len() == 7
        && color.starts_with('#')
        && color[1..].chars().all(|c| c.is_ascii_hexdigit());
    if !valid {
        return Err("invalid-color".into());
    }
    #[cfg(target_os = "android")]
    return crate::android::set_system_bars(shell_app(&app)?, dark, &color).await;
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, dark);
        Ok(())
    }
}

/// Android: the text copied last. Elsewhere the page reads it itself.
#[tauri::command]
pub async fn copied_text<Rt: Runtime>(app: AppHandle<Rt>) -> R<String> {
    #[cfg(target_os = "android")]
    return crate::android::clipboard(shell_app(&app)?).await;
    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Ok(String::new())
    }
}

/// Android: a picture has the whole screen, without the system's bars.
#[tauri::command]
pub async fn set_immersive<Rt: Runtime>(app: AppHandle<Rt>, on: bool) -> R<()> {
    #[cfg(target_os = "android")]
    return crate::android::set_immersive(shell_app(&app)?, on).await;
    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, on);
        Ok(())
    }
}

// ------------------------------------------------------------------ updates

#[tauri::command]
pub async fn check_updates<Rt: Runtime>(
    app: AppHandle<Rt>,
    core: State<'_, Core_>,
) -> R<UpdateInfo> {
    let info = updates::check(&core.client.http()).await;
    core.looked.note(&info);
    crate::app::tell_update(&app, &core, &info);
    Ok(info)
}

/// Every command by the name and with the argument names the interface sends
/// (src/lib/api.ts), on a mock app with a real core and a mock site.
#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    use serde_json::{json, Value};
    use wiremock::matchers::path;
    use wiremock::{Mock, ResponseTemplate};

    use super::*;
    use crate::jobs::engine::Hold;
    use crate::testing::*;

    fn text(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    /// A folder that cannot be made: there is a file in its way.
    fn blocked_folder(rig: &Rig) -> String {
        let file = rig.dir.path().join("a-file");
        std::fs::write(&file, "x").unwrap();
        text(&file.join("folder"))
    }

    fn refs(ids: &[&str]) -> Value {
        let refs: Vec<Value> = ids
            .iter()
            .map(|id| json!({ "service": "patreon", "creatorId": "7", "postId": id }))
            .collect();
        json!({ "request": { "kind": "refs", "refs": refs } })
    }

    fn creator_args() -> Value {
        json!({ "service": "patreon", "creatorId": "7" })
    }

    fn short_post(id: &str) -> Value {
        json!({ "id": id, "user": "7", "service": "patreon", "title": format!("P{id}") })
    }

    fn len(value: &Value) -> usize {
        value.as_array().expect("a list").len()
    }

    #[test]
    fn app_info_tells_about_the_app_and_an_unseen_crash() {
        let rig = rig();
        let info = rig.ok("app_info", json!({}));
        assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(info["platform"], std::env::consts::OS);
        assert_eq!(info["arch"], std::env::consts::ARCH);
        assert_eq!(info["dataDir"], text(&rig.core.data_dir));
        assert_eq!(info["channel"], "source");
        assert_eq!(info["portable"], false);
        assert_eq!(info["setupPending"], false);
        assert_eq!(info["damagedLibrary"], Value::Null);
        assert_eq!(info["lastCrash"], Value::Null);
        assert!(info["userAgent"].as_str().is_some_and(|a| !a.is_empty()));
        assert!(info["args"].is_array());
        let log = Path::new(info["logFile"].as_str().unwrap());
        assert!(log.is_file());

        // The newest crash report counts, until it has been seen.
        let logs = log.parent().unwrap();
        for (name, age) in [("crash-old.txt", 600), ("crash-new.txt", 60)] {
            let file = std::fs::File::create(logs.join(name)).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs(age))
                .unwrap();
        }
        std::fs::write(logs.join("crash-note.log"), "").unwrap();
        let last = rig.ok("app_info", json!({}))["lastCrash"].clone();
        assert_eq!(last, text(&logs.join("crash-new.txt")));
        rig.ok("ack_crash", json!({}));
        assert_eq!(rig.ok("app_info", json!({}))["lastCrash"], Value::Null);

        rig.core.store.set("setupPending", &true).unwrap();
        assert_eq!(rig.ok("app_info", json!({}))["setupPending"], true);
        rig.ok("finish_setup", json!({}));
        assert_eq!(rig.ok("app_info", json!({}))["setupPending"], false);
    }

    #[test]
    fn app_info_says_where_a_damaged_library_went() {
        use tauri::Manager;
        let mut rig = rig();
        let data = rig.dir.path().join("damaged");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("library.db"), "not a database ".repeat(400)).unwrap();
        let core = Core::new(crate::core::CoreOptions {
            data_dir: data,
            log_file: None,
            origin_override: Some(rig.server.uri()),
            in_memory: false,
            fast_timing: true,
        })
        .unwrap();
        rig.app = app();
        rig.app.manage(Arc::clone(&core));
        rig.web = window(&rig.app);
        let info = rig.ok("app_info", json!({}));
        let aside = info["damagedLibrary"].as_str().unwrap();
        assert!(aside.contains("library.db.damaged-"));
        assert!(Path::new(aside).exists());
        assert_eq!(info["logFile"], Value::Null);
        assert_eq!(info["lastCrash"], Value::Null);
        assert_eq!(info["setupPending"], true);
    }

    #[test]
    fn settings_are_read_changed_and_announced() {
        let rig = rig();
        let announced = events(&rig.app, "settings");
        assert_eq!(rig.ok("get_settings", json!({}))["theme"], "midnight");
        let next = rig.ok(
            "update_settings",
            json!({ "patch": { "theme": "plum", "language": "de", "launchAtLogin": true } }),
        );
        assert_eq!(next["theme"], "plum");
        assert_eq!(announced.try_recv().unwrap(), next);
        assert_eq!(rig.core.settings().language, "de");
        assert!(rig.core.settings().launch_at_login);

        // A folder that cannot take files is refused and nothing changes.
        let error = rig.fail(
            "update_settings",
            json!({ "patch": { "downloadDir": blocked_folder(&rig), "theme": "mint" } }),
        );
        assert!(error.starts_with("folder-unwritable: "), "{error}");
        assert_eq!(rig.core.settings().theme, "plum");
        assert!(announced.try_recv().is_err());
        let other = text(&rig.dir.path().join("other"));
        rig.ok(
            "update_settings",
            json!({ "patch": { "downloadDir": &other } }),
        );
        assert!(Path::new(&other).is_dir());

        // A reset keeps the folder, and Tor or the proxy, and does not ask to
        // set up again.
        let tor = json!({ "mode": "tor", "url": "" });
        rig.ok("update_settings", json!({ "patch": { "proxy": tor } }));
        let reset = rig.ok("reset_settings", json!({}));
        assert_eq!(reset["proxy"], tor);
        assert_eq!(reset["theme"], "midnight");
        assert_eq!(reset["downloadDir"], other);
        assert_eq!(reset["onboarded"], true);
        assert_eq!(announced.try_iter().last().unwrap(), reset);
    }

    /// Outside the library, the system keeps the entry for starting at
    /// sign-in and the tray keeps its words: every change of settings, however
    /// it comes, moves them along.
    #[cfg(desktop)]
    #[test]
    fn a_reset_and_a_restore_take_the_system_along() {
        let rig = rig();
        let said = Arc::new(parking_lot::Mutex::new(Vec::new()));
        let heard = |name: &'static str| {
            let (said, mine) = (Arc::clone(&said), rig.dir.path().display());
            crate::seam::testing::at(name, mine, move |line| {
                let what = line.rsplit(' ').next().unwrap();
                said.lock().push(format!("{name} {what}"));
            })
        };
        let _heard = (heard("autostart"), heard("tray"));
        let told = || std::mem::take(&mut *said.lock());

        let file = text(&rig.dir.path().join("backup.json"));
        let patch = json!({ "launchAtLogin": true, "language": "de" });
        rig.ok("update_settings", json!({ "patch": patch }));
        assert_eq!(told(), ["autostart true", "tray de"]);
        rig.ok("export_backup", json!({ "path": &file }));

        rig.ok("reset_settings", json!({}));
        assert_eq!(told(), ["autostart false", "tray auto"]);
        rig.ok("import_backup", json!({ "path": &file }));
        assert_eq!(told(), ["autostart true", "tray de"]);
        // Nothing to move: nothing is touched.
        rig.ok("import_backup", json!({ "path": &file }));
        assert_eq!(told(), [""; 0]);

        // The window shows its content larger along with the setting.
        rig.ok("update_settings", json!({ "patch": { "textSize": 150 } }));
        assert_eq!(rig.core.settings().text_size, 150);
        rig.ok("reset_settings", json!({}));
        assert_eq!(rig.core.settings().text_size, 100);
        rig.ok("import_backup", json!({ "path": &file }));
        let _ = told();

        let settings = text(&rig.dir.path().join("settings.json"));
        std::fs::write(&settings, r#"{ "launchAtLogin": false }"#).unwrap();
        rig.ok("import_settings", json!({ "path": settings }));
        assert_eq!(told(), ["autostart false"]);
    }

    #[test]
    fn settings_travel_through_a_file() {
        let rig = rig();
        let file = text(&rig.dir.path().join("settings.json"));
        rig.ok("update_settings", json!({ "patch": { "theme": "forest" } }));
        rig.ok("export_settings", json!({ "path": &file }));
        let mut saved: Value = serde_json::from_str(&read(Path::new(&file))).unwrap();
        assert_eq!(saved["theme"], "forest");

        // From another computer: its folder cannot be used here.
        rig.ok("update_settings", json!({ "patch": { "theme": "mint" } }));
        saved["downloadDir"] = json!(blocked_folder(&rig));
        std::fs::write(&file, saved.to_string()).unwrap();
        let announced = events(&rig.app, "settings");
        let next = rig.ok("import_settings", json!({ "path": &file }));
        assert_eq!(next["theme"], "forest");
        assert_eq!(next["downloadDir"], text(&rig.out()));
        assert_eq!(announced.try_recv().unwrap(), next);

        std::fs::write(&file, "not json").unwrap();
        assert_eq!(
            rig.fail("import_settings", json!({ "path": &file })),
            "invalid-file"
        );
        rig.fail("import_settings", json!({ "path": "no-such.json" }));
    }

    /// A file can set a proxy where there is none, never take one away.
    #[test]
    fn no_file_weakens_the_proxy_or_tor() {
        let rig = rig();
        let file = text(&rig.dir.path().join("settings.json"));
        let import = |proxy: Value| {
            std::fs::write(&file, json!({ "proxy": proxy }).to_string()).unwrap();
            rig.ok("import_settings", json!({ "path": &file }))["proxy"].clone()
        };
        let set = |mode: &str| {
            let patch = json!({ "proxy": { "mode": mode, "url": "" } });
            rig.ok("update_settings", json!({ "patch": patch }));
        };
        set("tor");
        for mode in ["system", "none", "custom"] {
            assert_eq!(import(json!({ "mode": mode }))["mode"], "tor", "{mode}");
        }
        // The system's proxy is one, too.
        set("system");
        assert_eq!(import(json!({ "mode": "none" }))["mode"], "system");
        assert_eq!(import(json!({ "mode": "tor" }))["mode"], "tor");
    }

    #[test]
    fn templates_and_addresses_are_checked_as_typed() {
        let rig = rig();
        let preview = rig.ok(
            "preview_templates",
            json!({ "folder": "{creator}", "file": "{index}_{name}", "archive": "{title}" }),
        );
        assert!(preview["file"].as_str().unwrap().contains("Aster Vale"));
        assert!(preview["file"].as_str().unwrap().contains("forest-morning"));
        assert!(preview["archive"].as_str().unwrap().ends_with(".zip"));
        assert_eq!(preview["folderError"], Value::Null);
        assert_eq!(preview["fileError"], Value::Null);
        let bad = rig.ok(
            "preview_templates",
            json!({ "folder": "../x", "file": "{nope}", "archive": "" }),
        );
        assert!(bad["folderError"].is_string());
        assert!(bad["fileError"].is_string());
        assert!(bad["archiveError"].is_string());

        assert_eq!(
            rig.ok("check_proxy_url", json!({ "url": "socks5h://127.0.0.1:9" })),
            Value::Null
        );
        assert_eq!(
            rig.ok("check_proxy_url", json!({ "url": "ftp://host" })),
            "scheme"
        );

        let links = rig.ok(
            "parse_links",
            json!({ "text": "a https://pawchive.pw/patreon/user/1 b https://pawchive.pw/patreon/user/2/post/3" }),
        );
        assert_eq!(len(&links), 2);
        assert_eq!(links[1]["url"], "https://pawchive.pw/patreon/user/2/post/3");
        assert_eq!(links[1]["ref"]["kind"], "post");
        // Typed without the https in front.
        let typed = rig.ok(
            "parse_links",
            json!({ "text": " pawchive.pw/patreon/user/1 " }),
        );
        assert_eq!(typed[0]["url"], "pawchive.pw/patreon/user/1");
        assert_eq!(typed[0]["ref"]["kind"], "creator");
        // With a port, as a browser never writes it.
        let port = "https://pawchive.pw:443/patreon/user/1";
        let odd = rig.ok("parse_links", json!({ "text": port }));
        assert_eq!(odd[0]["url"], port);
        assert_eq!(odd[0]["ref"]["kind"], "creator");
        assert_eq!(len(&rig.ok("parse_links", json!({ "text": "hello" }))), 0);
        // What leads nowhere is told, after the others.
        let some = "https://pawchive.pw/x https://pawchive.pw/patreon/user/1 https://pawchive.pw/x";
        let some = rig.ok("parse_links", json!({ "text": some }));
        assert_eq!(len(&some), 2);
        assert_eq!(some[1]["ref"]["kind"], "other");
    }

    #[test]
    fn a_file_leads_to_the_posts_it_is_in() {
        let rig = rig();
        let hash = "ab".repeat(32);
        let find = |hash: &str| rig.ok("find_file_source", json!({ "hash": hash }));
        assert_eq!(
            rig.fail("find_file_source", json!({ "hash": "../creators" })),
            "bad-hash"
        );
        assert_eq!(
            rig.fail("find_file_source", json!({ "hash": "z".repeat(64) })),
            "bad-hash"
        );
        // Downloaded before, and gone from the sites: the library knows.
        let mine = rig.dir.path().join("mine.png");
        std::fs::write(&mine, "x").unwrap();
        rig.core
            .store
            .record_file(&hash, "patreon:7:3", &text(&mine), 1)
            .unwrap();
        let found = find(&hash.to_uppercase());
        assert_eq!(found["saved"]["postId"], "3");
        assert_eq!(found["saved"]["there"], true);
        assert_eq!(found["site"], Value::Null);
        assert_eq!(len(&found["posts"]) + len(&found["silent"]), 0);

        // In posts of more creators than are asked for by name, and one entry
        // that is no post.
        let mut posts: Vec<Value> = (1..=7)
            .map(|n| json!({ "id": format!("{n}"), "user": format!("{n}"), "service": "patreon" }))
            .collect();
        posts.push(json!({ "id": "8", "user": "1", "service": "patreon" }));
        posts.push(json!({ "id": "../x", "user": "1", "service": "patreon" }));
        rig.serve(
            &format!("/api/v1/search_hash/{hash}"),
            json!({ "hash": hash, "posts": posts, "discord_posts": [] }),
        );
        for id in 1..=6 {
            rig.serve(
                &format!("/api/v1/patreon/user/{id}/profile"),
                json!({ "id": id.to_string(), "name": format!("N{id}"), "service": "patreon" }),
            );
        }
        let found = find(&hash);
        assert_eq!(found["site"], "pawchive");
        let names: Vec<&Value> = found["posts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| &p["creatorName"])
            .collect();
        assert_eq!(names[..5], ["N1", "N2", "N3", "N4", "N5"]);
        assert_eq!(names[5..], [&Value::Null, &Value::Null, &json!("N1")]);
    }

    #[test]
    fn a_site_that_does_not_answer_is_named_and_the_next_one_asked() {
        let rig = rig();
        let hash = "cd".repeat(32);
        let at = format!("/api/v1/search_hash/{hash}");
        // Pawchive refuses, Kemono does not know it, Coomer does.
        for (times, answer) in [
            (1, ResponseTemplate::new(403)),
            (1, ResponseTemplate::new(200).set_body_json(Value::Null)),
            (
                9,
                ResponseTemplate::new(200).set_body_json(
                    json!({ "posts": [{ "id": "1", "user": "7", "service": "onlyfans" }] }),
                ),
            ),
        ] {
            let mock = Mock::given(path(at.as_str())).respond_with(answer);
            block(mock.up_to_n_times(times).mount(&rig.server));
        }
        // (A file saved for nobody knows which post.)
        rig.core.store.record_file(&hash, "odd", "x", 1).unwrap();
        let found = rig.ok("find_file_source", json!({ "hash": hash }));
        assert_eq!(found["silent"], json!(["pawchive"]));
        assert_eq!(found["site"], "coomer");
        assert_eq!(found["posts"][0]["post"]["service"], "onlyfans@coomer");
        assert_eq!(found["posts"][0]["creatorName"], Value::Null);
        assert_eq!(found["saved"], Value::Null);
    }

    #[test]
    fn a_connection_check_goes_through_the_proxy_asked_about() {
        let rig = rig();
        let problems = |report: Value| -> Vec<String> {
            assert_eq!(report["script"], false);
            report["sites"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| s["problem"].as_str().unwrap().to_string())
                .collect()
        };
        // Nothing listens there, and no other test is ever given that port.
        let dead = json!({ "mode": "custom", "url": "http://127.0.0.1:1" });
        let report = rig.ok("check_connection", json!({ "proxy": dead }));
        assert_eq!(problems(report), ["proxy"; 3]);
        // A server that will not open tunnels: the sites stay out of reach.
        let refusing = json!({ "mode": "custom", "url": rig.server.uri() });
        let report = rig.ok("check_connection", json!({ "proxy": refusing }));
        assert_eq!(problems(report), ["connect"; 3]);
        // Without one, the saved settings are what is checked.
        rig.ok("update_settings", json!({ "patch": { "proxy": dead } }));
        let report = rig.ok("check_connection", json!({ "proxy": null }));
        assert_eq!(problems(report), ["proxy"; 3]);
    }

    #[test]
    fn looking_for_proxies_stays_on_this_computer_when_one_is_chosen() {
        use std::io::{Read, Write};
        let rig = rig();
        // With a proxy of one's own, only SOCKS proxies are looked for: they
        // are recognised without connecting anywhere.
        rig.ok(
            "update_settings",
            json!({ "patch": { "proxy": { "mode": "custom", "url": rig.server.uri() } } }),
        );
        // A stand-in SOCKS proxy on one of the usual ports that is free.
        let fake = [20170, 10809, 10808, 2080, 1086]
            .into_iter()
            .find_map(|port| std::net::TcpListener::bind(("127.0.0.1", port)).ok());
        let port = fake.as_ref().map(|f| f.local_addr().unwrap().port());
        if let Some(listener) = fake {
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    let mut greeting = [0u8; 3];
                    if stream.read_exact(&mut greeting).is_ok() {
                        let _ = stream.write_all(&[5, 0]);
                    }
                }
            });
        }
        let found = rig.ok("find_proxies", json!({}));
        for proxy in found.as_array().unwrap() {
            let url = proxy["url"].as_str().unwrap();
            assert!(url.starts_with("socks5h://127.0.0.1:"), "{url}");
        }
        if let Some(port) = port {
            assert!(found.as_array().unwrap().iter().any(|p| p["port"] == port));
        }
    }

    #[test]
    fn the_older_versions_of_a_post_come_with_what_the_library_knows() {
        let rig = rig();
        let (mut post, hash) = rig.post("1");
        let args = json!({ "service": "patreon", "creatorId": "7", "postId": "1" });
        // The site has none, then one with a file that was saved.
        assert_eq!(rig.ok("get_older_posts", args.clone()), json!([]));
        assert_eq!(rig.ok("get_post", args.clone())["mayHaveOlder"], true);
        post["revision_id"] = json!(77);
        post["title"] = json!("Before");
        rig.serve("/api/v1/patreon/user/7/post/1/revisions", json!([post]));
        let saved = rig.dir.path().join("saved.bin");
        std::fs::write(&saved, "x").unwrap();
        rig.core
            .store
            .record_file(&hash, "patreon:7:1", &text(&saved), 1)
            .unwrap();
        let older = rig.ok("get_older_posts", args);
        assert_eq!(older[0]["id"], "77");
        assert_eq!(older[0]["post"]["title"], "Before");
        assert_eq!(older[0]["known"], json!([hash]));
        rig.serve(
            "/api/v1/patreon/user/7/post/2/revisions",
            json!({ "no": "list" }),
        );
        let other = json!({ "service": "patreon", "creatorId": "7", "postId": "2" });
        assert!(rig.invoke("get_older_posts", other).is_err());
    }

    #[test]
    fn a_post_and_its_creator_come_with_what_the_library_knows() {
        let rig = rig();
        rig.creator();
        let (_, hash) = rig.post("1");
        let args = json!({ "service": "patreon", "creatorId": "7", "postId": "1" });
        let view = rig.ok("get_post", args.clone());
        assert_eq!(view["post"]["title"], "Post 1");
        assert_eq!(view["creator"]["name"], "Aster Vale");
        assert_eq!(view["known"], json!([]));
        assert_eq!(view["favorite"], false);
        assert!(!rig
            .core
            .store
            .seen_posts(&["patreon:7:1".into()])
            .is_empty());

        let saved = rig.dir.path().join("saved.bin");
        std::fs::write(&saved, "x").unwrap();
        rig.core
            .store
            .record_file(&hash, "patreon:7:1", &text(&saved), 1)
            .unwrap();
        rig.ok(
            "add_favorite",
            json!({ "input": { "service": "patreon", "creatorId": "7", "postId": "1", "title": "T" } }),
        );
        let view = rig.ok("get_post", args);
        assert_eq!(view["known"], json!([hash]));
        assert_eq!(view["favorite"], true);

        let creator = rig.ok("get_creator", creator_args());
        assert_eq!(creator["watched"], false);
        assert_eq!(creator["favorite"], false);
        rig.ok(
            "add_watch",
            json!({ "service": "patreon", "creatorId": "7", "name": "Aster" }),
        );
        rig.ok(
            "add_favorite",
            json!({ "input": { "service": "patreon", "creatorId": "7", "title": "Aster" } }),
        );
        let creator = rig.ok("get_creator", creator_args());
        assert_eq!(creator["creator"]["name"], "Aster Vale");
        assert_eq!(creator["watched"], true);
        assert_eq!(creator["favorite"], true);
        // A tag is followed on its own.
        let mut tag = creator_args();
        tag["tag"] = json!("Art");
        assert_eq!(rig.ok("get_creator", tag.clone())["watched"], false);
        let mut add = tag.clone();
        add["name"] = json!("Aster");
        assert_eq!(rig.ok("add_watch", add), true);
        assert_eq!(rig.ok("get_creator", tag)["watched"], true);

        // A Discord server is followed by its channels, which links name by
        // their ids.
        let info = json!({ "name": "Den", "channels": [
            { "id": "11", "name": "art", "post_count": 1 },
        ]});
        rig.serve("/api/v1/discord/server/9", info);
        let mut server = json!({ "service": "discord@kemono", "creatorId": "9", "name": "Den" });
        assert_eq!(rig.ok("add_watch", server.clone()), false);
        server["tag"] = json!("art");
        assert_eq!(rig.ok("add_watch", server.clone()), true);
        server["tag"] = json!("11");
        let view = rig.ok("get_creator", server);
        assert_eq!(view["watched"], true);
        assert_eq!(view["creator"]["channels"][0]["name"], "art");

        rig.serve(
            "/api/v1/patreon/user/7/links",
            json!([{ "id": "9", "service": "fanbox", "name": "Aster F" }]),
        );
        let linked = rig.ok("get_linked_accounts", creator_args());
        assert_eq!(linked[0]["name"], "Aster F");

        // What is not there is told apart from what went wrong.
        let gone = json!({ "service": "patreon", "creatorId": "7", "postId": "404" });
        assert_eq!(rig.fail("get_post", gone), "not-found");
        let nobody = json!({ "service": "patreon", "creatorId": "8" });
        assert_eq!(rig.fail("get_creator", nobody), "not-found");
        rig.serve("/api/v1/patreon/user/8/links", json!("no list"));
        let error = rig.fail(
            "get_linked_accounts",
            json!({ "service": "patreon", "creatorId": "8" }),
        );
        assert_ne!(error, "not-found");
    }

    #[test]
    fn marks_are_told_again_for_what_a_page_shows() {
        let rig = rig();
        let saved = rig.dir.path().join("saved.bin");
        std::fs::write(&saved, "x").unwrap();
        let store = &rig.core.store;
        let args = json!({
            "keys": ["patreon:7:1", "patreon:7:2", "patreon:7:3"],
            "hashes": ["h1", "h2"],
        });
        let none = json!({ "downloaded": [], "seen": [], "known": [] });
        assert_eq!(rig.ok("post_marks", args.clone()), none);

        store.record_post("patreon:7:1", "P1", 1).unwrap();
        store.mark_seen("patreon:7:2", 1).unwrap();
        store
            .record_file("h1", "patreon:7:1", &text(&saved), 1)
            .unwrap();
        assert_eq!(
            rig.ok("post_marks", args.clone()),
            json!({ "downloaded": ["patreon:7:1"], "seen": ["patreon:7:2"], "known": ["h1"] })
        );
        // A file that is gone from the disk is not marked any more.
        std::fs::remove_file(&saved).unwrap();
        assert_eq!(rig.ok("post_marks", args)["known"], json!([]));
    }

    #[test]
    fn listings_mark_what_was_downloaded_and_opened() {
        let rig = rig();
        let posts = json!([short_post("1"), short_post("2"), short_post("3")]);
        rig.serve("/api/v1/patreon/user/7/posts", posts.clone());
        rig.serve("/api/v1/posts", json!({ "posts": posts }));
        rig.core.store.record_post("patreon:7:1", "P1", 1).unwrap();
        rig.core.store.mark_seen("patreon:7:2", 1).unwrap();

        let page = rig.ok(
            "get_creator_posts",
            json!({ "service": "patreon", "creatorId": "7", "offset": 0, "query": "", "tag": "" }),
        );
        assert_eq!(len(&page["posts"]), 3);
        assert_eq!(page["downloaded"], json!(["1"]));
        assert_eq!(page["seen"], json!(["2"]));
        assert_eq!(page["full"], false);
        let page = rig.ok(
            "get_recent_posts",
            json!({ "offset": 0, "query": "cat", "site": "pawchive" }),
        );
        assert_eq!(len(&page["posts"]), 3);
        assert_eq!(page["downloaded"], json!(["1"]));

        let asked: Vec<String> = block(rig.server.received_requests())
            .unwrap()
            .iter()
            .map(|r| r.url.query().unwrap_or_default().to_string())
            .collect();
        assert_eq!(asked, ["o=0", "o=0&q=cat"], "no empty search");

        let none = json!({ "service": "patreon", "creatorId": "8", "offset": 0, "query": null });
        assert_eq!(rig.fail("get_creator_posts", none), "not-found");
        block(rig.server.reset());
        let args = json!({ "offset": 50, "query": null, "site": "kemono" });
        assert_eq!(rig.fail("get_recent_posts", args), "not-found");
    }

    #[test]
    fn followed_creators_move_to_a_site_that_has_them() {
        let rig = rig();
        let creators = [
            ("1", "patreon"),
            ("2", "fanbox"),
            ("3", "patreon"),
            ("5", "fanbox"),
        ];
        let creators =
            creators.map(|(id, service)| json!({ "id": id, "name": "x", "service": service }));
        rig.serve("/api/v1/creators", json!(creators));
        let watch = |service: &str, id: &str, tag: Option<&str>, name: &str| {
            let args = json!({ "service": service, "creatorId": id, "tag": tag, "name": name });
            assert_eq!(rig.ok("add_watch", args), true);
        };
        let star = |service: &str, id: &str, post: Option<&str>, title: &str| {
            let input =
                json!({ "service": service, "creatorId": id, "postId": post, "title": title });
            rig.ok("add_favorite", json!({ "input": input }));
        };
        watch("patreon@kemono", "1", None, "Aster");
        watch("patreon@kemono", "1", Some("Art"), "Aster");
        watch("patreon", "1", None, "Aster");
        // (The other site has this number for somebody else.)
        watch("fanbox@kemono", "3", None, "Birch");
        watch("patreon@coomer", "3", None, "Cedar");
        watch("fanbox@kemono", "2", None, "Dune");
        watch("fanbox", "2", None, "Dune");
        star("fanbox@kemono", "5", None, "Elm");
        star("patreon@kemono", "1", None, "Aster");
        star("patreon", "1", None, "Aster");
        star("patreon@kemono", "1", Some("9"), "A post");
        rig.core
            .watcher
            .update(|entries| {
                let entry = &mut entries[1];
                entry.auto_download = true;
                entry.seen_ids = vec!["51".into(), "50".into()];
                entry.new_posts = serde_json::from_value(
                    json!([{ "id": "51", "title": "New", "published": null, "files": 1 }]),
                )
                .unwrap();
                entry.last_checked_at = Some(5);
                entries[3].error = Some("down".into());
            })
            .unwrap();
        rig.ok(
            "update_favorite",
            json!({ "key": "c:fanbox@kemono:5", "title": "Elm", "note": "nice" }),
        );

        let store = &rig.core.store;
        for id in [
            "patreon@kemono:1:51",
            "patreon@kemono:1:50",
            "patreon@kemono:11:5",
        ] {
            store.record_post(id, "T", 1).unwrap();
            store.mark_seen(id, 1).unwrap();
        }
        let go = |apply: bool| {
            rig.ok(
                "move_creators",
                json!({ "from": "kemono", "to": "pawchive", "apply": apply }),
            )
        };
        let expected =
            json!({ "ready": ["Elm", "Aster"], "already": ["Dune"], "missing": ["Birch"] });
        let keys = |list: Value| -> Vec<String> {
            let of = |v: &Value| v["key"].as_str().unwrap().to_string();
            let mut keys: Vec<String> = list.as_array().unwrap().iter().map(of).collect();
            keys.sort();
            keys
        };
        let before = keys(rig.ok("list_watch", json!({})));
        assert_eq!(go(false), expected);
        assert_eq!(keys(rig.ok("list_watch", json!({}))), before, "only looked");
        assert_eq!(go(true), expected);
        assert_eq!(
            keys(rig.ok("list_watch", json!({}))),
            [
                "fanbox:2",
                "fanbox@kemono:2",
                "fanbox@kemono:3",
                "patreon:1",
                "patreon:1?art",
                "patreon@coomer:3",
                "patreon@kemono:1",
            ]
        );
        let moved = &rig.ok("list_watch", json!({}))[1];
        assert_eq!(
            (&moved["service"], &moved["autoDownload"]),
            (&json!("patreon"), &json!(true))
        );
        // (The pages have no use for what was seen.)
        assert_eq!(moved["seenIds"], json!([]));
        let seen = &rig.core.store.list_watch()[1].seen_ids;
        assert_eq!(seen, &["51", "50"]);
        assert_eq!(moved["newPosts"][0]["id"], "51");
        assert_eq!(moved["lastCheckedAt"], 5);
        let favorites = rig.ok("list_favorites", json!({}));
        assert_eq!(
            keys(favorites.clone()),
            [
                "c:fanbox:5",
                "c:patreon:1",
                "c:patreon@kemono:1",
                "p:patreon@kemono:1:9"
            ]
        );
        let elm = favorites
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "c:fanbox:5");
        assert_eq!(elm.unwrap()["note"], "nice");
        // Posts downloaded and opened there are known here.
        let posts = [
            "patreon:1:51",
            "patreon:1:50",
            "patreon:11:5",
            "patreon@kemono:1:51",
        ];
        let posts = posts.map(String::from);
        assert_eq!(store.known_posts(&posts).len(), 3);
        assert_eq!(store.seen_posts(&posts).len(), 3);
        // What is on both lists stays, and is only named.
        assert_eq!(go(true)["ready"], json!([]));

        block(rig.server.reset());
        let back = json!({ "from": "pawchive", "to": "kemono", "apply": false });
        assert_eq!(rig.fail("move_creators", back.clone()), "not-found");
        // Pressed again, the site is asked again.
        rig.serve(
            "/api/v1/creators",
            json!([{ "id": "5", "name": "A", "service": "patreon" }]),
        );
        rig.ok("move_creators", back);
    }

    /// A full disk, say, in the middle of it: the move can be done again, and
    /// at no point is anybody lost.
    #[test]
    fn a_move_that_breaks_off_loses_nobody() {
        let rig = rig();
        rig.serve(
            "/api/v1/creators",
            json!([{ "id": "1", "name": "Aster", "service": "patreon" }]),
        );
        rig.core
            .store
            .record_post("patreon@kemono:1:5", "T", 1)
            .unwrap();
        let args = json!({ "service": "patreon@kemono", "creatorId": "1", "name": "Aster" });
        rig.ok("add_watch", args);
        let watcher = &rig.core.watcher;
        watcher.update(|entries| entries[0].added_at = 1).unwrap();
        let waited = Some(now_ms() - 1);
        let star = json!({ "service": "patreon@kemono", "creatorId": "1", "title": "Aster" });
        rig.ok("add_favorite", json!({ "input": star }));
        let library = rusqlite::Connection::open(rig.core.data_dir.join("library.db")).unwrap();
        let go = json!({ "from": "kemono", "to": "pawchive", "apply": true });
        let steps = [
            ("INSERT", "posts", 1, 1),
            ("INSERT", "watch", 1, 1),
            ("INSERT", "favorites", 1, 1),
            // (Both the old and the new one, rather than none.)
            ("DELETE", "favorites", 1, 2),
        ];
        for (what, table, watched, starred) in steps {
            let trigger = format!(
                "CREATE TRIGGER no BEFORE {what} ON {table}
                 BEGIN SELECT RAISE(ABORT, 'full'); END"
            );
            library.execute_batch(&trigger).unwrap();
            let error = rig.fail("move_creators", go.clone());
            assert!(error.contains("full"), "{table}: {error}");
            assert_eq!(len(&rig.ok("list_watch", json!({}))), watched);
            assert_eq!(len(&rig.ok("list_favorites", json!({}))), starred);
            library.execute_batch("DROP TRIGGER no").unwrap();
        }
        rig.ok("move_creators", go);
        assert_eq!(rig.ok("list_watch", json!({}))[0]["key"], "patreon:1");
        // Neither a stop nor a watch that waited in the browser since before
        // undoes the move.
        assert_eq!(watcher.set_aside("patreon:1", waited), Ok(false));
        let old = watcher.add_chosen("patreon@kemono", "1", None, "Aster", waited);
        assert_eq!(old, Ok(false));
        assert_eq!(len(&rig.ok("list_watch", json!({}))), 1);
    }

    #[test]
    fn creators_are_found_in_the_site_list() {
        let rig = rig();
        rig.serve(
            "/api/v1/creators",
            json!([
                { "id": "1", "name": "Aster Vale", "service": "patreon", "favorited": 5 },
                { "id": "2", "name": "Aster Bloom", "service": "fanbox", "favorited": 50 },
                { "id": "3", "name": "Cedar", "service": "patreon", "favorited": 1 },
            ]),
        );
        let search = |service: Value, limit: Value| {
            rig.ok(
                "search_creators",
                json!({ "query": "aster", "service": service, "sort": "favorited",
                    "limit": limit, "refresh": null, "site": null }),
            )
        };
        let all = search(json!(""), Value::Null);
        assert_eq!(all["total"], 2);
        assert_eq!(all["size"], 3);
        assert_eq!(all["creators"][0]["name"], "Aster Bloom");
        let one = search(Value::Null, json!(1));
        assert_eq!((len(&one["creators"]), one["total"].as_u64()), (1, Some(2)));
        let patreon = search(json!("patreon"), Value::Null);
        assert_eq!(patreon["creators"][0]["name"], "Aster Vale");
        assert_eq!(patreon["total"], 1);

        // A refresh that fails keeps the list there is.
        block(rig.server.reset());
        let again = rig.ok(
            "search_creators",
            json!({ "query": "cedar", "refresh": true }),
        );
        assert_eq!(again["creators"][0]["name"], "Cedar");
        // With no list at all the failure is reported.
        assert_eq!(
            rig.fail("search_creators", json!({ "query": "a", "site": "kemono" })),
            "not-found"
        );
        // All sites: the ones without a list are named, the rest searched.
        let all = rig.ok("search_creators", json!({ "query": "aster", "all": true }));
        assert_eq!(all["total"], 2);
        assert_eq!(all["failed"], json!(["kemono", "coomer"]));
        // What is there is given at once, and no site is asked: a failed one
        // is not asked again for a while, whoever searches.
        let asked = || block(rig.server.received_requests()).unwrap().len();
        let before = asked();
        let ready = json!({ "query": "aster", "all": true, "ready": true });
        let here = rig.ok("search_creators", ready.clone());
        assert_eq!(
            (here["total"].as_u64(), len(&here["pending"])),
            (Some(2), 0)
        );
        assert_eq!(here["failed"], json!(["kemono", "coomer"]));
        rig.ok("search_creators", json!({ "query": "aster", "all": true }));
        assert_eq!(asked(), before);
        for site in [Site::Pawchive, Site::Kemono, Site::Coomer] {
            rig.core.directory(site).forget_failure();
        }
        let here = rig.ok("search_creators", ready);
        assert_eq!(here["pending"], json!(["kemono", "coomer"]));
        assert_eq!((here["total"].as_u64(), asked()), (Some(2), before));
        rig.serve(
            "/api/v1/creators",
            json!([{ "id": "9", "name": "Aster Roe", "service": "onlyfans", "favorited": 7 }]),
        );
        let all = rig.ok(
            "search_creators",
            json!({ "query": "aster", "all": true, "sort": "favorited", "limit": 2 }),
        );
        assert_eq!((all["total"].as_u64(), len(&all["failed"])), (Some(4), 0));
        assert_eq!(all["size"], 5);
        let names = |found: &Value| -> Vec<String> {
            let found = found["creators"].as_array().unwrap().iter();
            found
                .map(|c| c["service"].as_str().unwrap().into())
                .collect()
        };
        assert_eq!(names(&all), ["fanbox", "onlyfans@kemono"]);
        let next = rig.ok(
            "search_creators",
            json!({ "query": "aster", "all": true, "sort": "favorited", "limit": 2, "offset": 2 }),
        );
        assert_eq!(names(&next), ["onlyfans@coomer", "patreon"]);

        // A hidden creator is in no result, and comes back when shown again.
        let hidden = json!({ "service": "fanbox", "creatorId": "2", "name": "Aster Bloom" });
        rig.ok("hide_creator", hidden);
        assert_eq!(rig.ok("list_hidden", json!({}))[0]["name"], "Aster Bloom");
        let found = rig.ok("search_creators", json!({ "query": "aster" }));
        assert_eq!(
            (found["total"].as_u64(), names(&found)),
            (Some(1), vec!["patreon".into()])
        );
        rig.ok(
            "show_creator",
            json!({ "service": "fanbox", "creatorId": "2" }),
        );
        let found = rig.ok("search_creators", json!({ "query": "aster" }));
        assert_eq!(found["total"], 2);
    }

    /// A star on a tag is of that tag only, and notes and names go along with
    /// an exported list.
    #[test]
    fn a_favorite_keeps_its_tag_and_note() {
        let rig = rig();
        let creator =
            |id: &str| json!({ "id": id, "user": id, "name": "Aster", "service": "patreon" });
        rig.serve("/api/v1/patreon/user/7/profile", creator("7"));
        let star = |tag: Option<&str>| {
            let input =
                json!({ "service": "patreon", "creatorId": "7", "tag": tag, "title": "Aster" });
            rig.ok("add_favorite", json!({ "input": input }))
        };
        assert_eq!(star(Some("Fan Art"))["key"], "c:patreon:7?fan art");
        let view = |tag: Option<&str>| {
            let args = json!({ "service": "patreon", "creatorId": "7", "tag": tag });
            rig.ok("get_creator", args)["favorite"].clone()
        };
        assert_eq!(
            (view(Some("fan art")), view(None)),
            (json!(true), json!(false))
        );
        star(None);
        let note = "one\ttwo\r\nthree \\n";
        rig.ok(
            "update_favorite",
            json!({ "key": "c:patreon:7?fan art", "title": "Aster", "note": note }),
        );
        let file = rig.dir.path().join("favorites.txt");
        rig.ok("export_favorites", json!({ "path": text(&file) }));
        let written = read(&file);
        let line = "https://pawchive.pw/patreon/user/7?tag=Fan%20Art\tAster\n\
                    #note\tone\\ttwo\\nthree \\\\n\n";
        assert!(written.contains(line), "{written}");

        // Another computer: the same favorites, with tag and note.
        let new = self::rig();
        std::fs::write(new.dir.path().join("list.txt"), &written).unwrap();
        let list = text(&new.dir.path().join("list.txt"));
        assert_eq!(new.ok("import_favorites", json!({ "path": list })), 2);
        let tagged = new.core.store.list_favorites();
        let tagged = tagged.iter().find(|f| f.tag.is_some()).unwrap();
        assert_eq!(tagged.tag.as_deref(), Some("Fan Art"));
        assert_eq!(tagged.note, "one\ttwo\nthree \\n");
        // A note under a favorite that is there already changes nothing.
        assert_eq!(new.ok("import_favorites", json!({ "path": list })), 0);

        // Downloading it takes the posts of the tag.
        rig.slow("/api/v1/patreon/user/7/posts");
        let jobs = rig.ok(
            "queue_favorites",
            json!({ "keys": ["c:patreon:7?fan art"] }),
        );
        assert_eq!(len(&jobs), 1);
        wait_until("the tag's posts", || {
            let asked = block(rig.server.received_requests()).unwrap();
            asked
                .iter()
                .any(|r| r.url.query().is_some_and(|q| q.contains("tag=Fan%20Art")))
        });
    }

    /// The favorites are there as soon as they are imported, however long the
    /// site takes; its names are filled in afterwards, and only where nothing
    /// was done in the meantime.
    #[test]
    fn imported_favorites_are_saved_before_their_names_are_asked_for() {
        let rig = rig();
        let creators = json!([
            { "id": "7", "name": "Aster Vale", "service": "patreon" },
            { "id": "8", "name": "Birch", "service": "patreon" },
            { "id": "9", "name": "Cedar", "service": "patreon" },
        ]);
        let answer = wiremock::ResponseTemplate::new(200)
            .set_body_json(creators)
            .set_delay(std::time::Duration::from_secs(5));
        block(
            wiremock::Mock::given(wiremock::matchers::path("/api/v1/creators"))
                .respond_with(answer)
                .mount(&rig.server),
        );
        let named = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let told = Arc::clone(&named);
        rig.core.set_on_lists(Arc::new(move || {
            told.store(true, std::sync::atomic::Ordering::Relaxed)
        }));
        let file = rig.dir.path().join("list.txt");
        let lines = [7, 8, 9].map(|id| format!("https://pawchive.pw/patreon/user/{id}"));
        std::fs::write(&file, lines.join("\n")).unwrap();
        assert_eq!(
            rig.ok("import_favorites", json!({ "path": text(&file) })),
            3
        );
        let titles = || {
            let all = rig.core.store.list_favorites();
            let mut titles: Vec<String> = all.into_iter().map(|f| f.title).collect();
            titles.sort();
            titles
        };
        assert_eq!(titles(), ["7", "8", "9"]);
        rig.ok(
            "update_favorite",
            json!({ "key": "c:patreon:8", "title": "Mine", "note": "" }),
        );
        rig.ok("remove_favorites", json!({ "keys": ["c:patreon:9"] }));
        wait_until("the names", || {
            named.load(std::sync::atomic::Ordering::Relaxed)
        });
        assert_eq!(titles(), ["Aster Vale", "Mine"]);
    }

    /// A list of bare links gets the creators' names from the site's list.
    #[test]
    fn imported_links_get_the_names_of_their_creators() {
        let rig = rig();
        rig.serve(
            "/api/v1/creators",
            json!([{ "id": "7", "name": "Aster Vale", "service": "patreon" }]),
        );
        let file = rig.dir.path().join("list.txt");
        let lines = [
            "https://pawchive.pw/patreon/user/7",
            "https://pawchive.pw/patreon/user/7?tag=art\t7 #art",
            "https://pawchive.pw/patreon/user/7/post/1",
            "https://pawchive.pw/patreon/user/8\t8",
            "https://pawchive.pw/patreon/user/7/post/2\tMine",
        ];
        std::fs::write(&file, lines.join("\n")).unwrap();
        let named_now = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let told = Arc::clone(&named_now);
        rig.core.set_on_lists(Arc::new(move || {
            told.store(true, std::sync::atomic::Ordering::Relaxed)
        }));
        assert_eq!(
            rig.ok("import_favorites", json!({ "path": text(&file) })),
            5
        );
        wait_until("the names", || {
            named_now.load(std::sync::atomic::Ordering::Relaxed)
        });
        let mut found: Vec<(String, Option<String>)> = rig
            .core
            .store
            .list_favorites()
            .into_iter()
            .map(|f| (f.title, f.creator_name))
            .collect();
        found.sort();
        let named = |title: &str, name: Option<&str>| (title.into(), name.map(String::from));
        let vale = Some("Aster Vale");
        assert_eq!(
            found,
            [
                named("1", vale),
                named("8", Some("8")),
                named("Aster Vale", vale),
                named("Aster Vale", vale),
                named("Mine", vale),
            ]
        );
    }

    /// The watchlist's buttons for everything new, and posts from a day on.
    #[test]
    fn new_posts_are_taken_or_left_all_together() {
        let rig = rig();
        for id in ["7", "8"] {
            let args = json!({ "service": "patreon", "creatorId": id, "name": "Aster" });
            rig.ok("add_watch", args);
        }
        let watcher = &rig.core.watcher;
        let new = |id: &str| crate::store::records::NewPost {
            id: id.into(),
            title: id.into(),
            published: None,
            files: 1,
        };
        watcher
            .update(|entries| {
                entries[0].new_posts = vec![new("1"), new("2")];
                entries[1].new_posts = vec![new("3"), new("4")];
            })
            .unwrap();
        let left = || -> Vec<String> {
            let entries = watcher.list().into_iter();
            entries.flat_map(|e| e.new_posts).map(|p| p.id).collect()
        };
        // Only what was shown goes: "4" was found meanwhile.
        let seen = json!({ "seen": { "patreon:7": ["2"], "patreon:8": ["3"], "no:1": ["9"] } });
        rig.ok("mark_watch_seen_all", seen);
        assert_eq!(left(), ["1", "4"]);
        watcher
            .update(|entries| entries[0].new_posts.push(new("5")))
            .unwrap();
        let seen = json!({ "seen": { "patreon:7": ["1", "gone"], "patreon:8": ["4"] } });
        assert_eq!(rig.ok("queue_watch_all", seen.clone()), 2);
        assert_eq!(left(), ["5"]);
        assert_eq!(len(&rig.ok("list_jobs", json!({}))), 2);
        assert_eq!(rig.ok("queue_watch_all", seen.clone()), 0);
        let good = rig.core.settings().download_dir;
        rig.core.settings.write().download_dir = blocked_folder(&rig);
        assert!(!rig.fail("queue_watch_all", seen).is_empty());
        rig.core.settings.write().download_dir = good;

        let since = json!({ "key": "nobody", "day": "2026-11-02" });
        assert_eq!(rig.fail("check_watch_since", since), "not-found");
        let dated = |id: &str, day: &str| {
            json!({ "id": id, "user": "7", "service": "patreon", "title": id,
                "published": format!("{day}T10:00:00") })
        };
        rig.serve(
            "/api/v1/patreon/user/7/posts",
            json!([
                dated("30", "2026-11-03"),
                dated("20", "2026-11-02"),
                dated("10", "2026-11-01")
            ]),
        );
        let since = json!({ "key": "patreon:7", "day": "2026-11-02" });
        let found = rig.ok("check_watch_since", since.clone());
        assert_eq!(found, json!({ "found": 2, "more": false }));
        assert_eq!(left(), ["30", "20", "5"]);
        let found = rig.ok("check_watch_since", since);
        assert_eq!(found["found"], 0);
        let broken = json!({ "key": "patreon:8", "day": "2026-11-02" });
        assert_eq!(rig.fail("check_watch_since", broken), "not-found");
    }

    #[test]
    fn jobs_are_queued_once_and_can_be_steered() {
        let rig = rig();
        rig.slow("/api/v1/patreon/user/7/post/1");
        let first = rig.ok("create_job", refs(&["1"]));
        assert_eq!(first["duplicate"], false);
        let again = rig.ok("create_job", refs(&["1"]));
        assert_eq!(again["duplicate"], true);
        assert_eq!(again["jobId"], first["jobId"]);
        let id = first["jobId"].as_str().unwrap();
        let status = || rig.ok("list_jobs", json!({}))[0]["status"].clone();
        assert_eq!(status(), "resolving");
        rig.ok("job_action", json!({ "jobId": id, "action": "pause" }));
        assert_eq!(status(), "paused");
        rig.ok("jobs_action_all", json!({ "action": "resume" }));
        assert_eq!(status(), "resolving");
        rig.ok("job_action", json!({ "jobId": id, "action": "cancel" }));
        assert_eq!(status(), "cancelled");
        rig.ok("clear_finished", json!({}));
        assert_eq!(len(&rig.ok("list_jobs", json!({}))), 0);

        let mut request = refs(&["2"]);
        request["request"]["options"] = json!({ "downloadDir": blocked_folder(&rig) });
        assert!(rig
            .fail("create_job", request)
            .starts_with("folder-unwritable: "));
        assert_eq!(len(&rig.ok("list_jobs", json!({}))), 0);
    }

    #[test]
    fn a_failed_file_can_be_retried_on_its_own() {
        let rig = rig();
        rig.creator();
        let (post, _) = rig.post("1");
        let file = format!("/data{}", post["file"]["path"].as_str().unwrap());
        // The file is missing on the server for now.
        block(
            Mock::given(path(file.as_str()))
                .respond_with(ResponseTemplate::new(404))
                .with_priority(1)
                .up_to_n_times(1)
                .mount(&rig.server),
        );
        rig.start();
        let id = rig.ok("create_job", refs(&["1"]))["jobId"]
            .as_str()
            .unwrap()
            .to_string();
        rig.wait_for_job(&id);
        let failed = || {
            rig.ok("job_items", json!({ "jobId": &id }))
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["status"] == "failed")
                .cloned()
        };
        let item = failed().expect("the file failed");
        rig.ok("retry_item", json!({ "jobId": &id, "itemId": item["id"] }));
        wait_until("the retry", || {
            rig.ok("job_items", json!({ "jobId": &id }))
                .as_array()
                .unwrap()
                .iter()
                .all(|i| i["status"] == "done")
        });
    }

    #[test]
    fn a_finished_download_is_in_the_history_until_removed() {
        let rig = rig();
        rig.creator();
        rig.post("1");
        rig.start();
        let id = rig.ok("create_job", refs(&["1"]))["jobId"]
            .as_str()
            .unwrap()
            .to_string();
        rig.wait_for_job(&id);
        assert!(rig
            .ok("job_items", json!({ "jobId": &id }))
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["status"] == "done"));
        wait_until("the history", || {
            len(&rig.ok("list_history", json!({}))) == 1
        });
        let entry = rig.ok("list_history", json!({}))[0]["id"].clone();
        assert!(rig.ok("library_counts", json!({}))["files"].as_u64() > Some(0));
        let stats = rig.ok("library_stats", json!({}));
        assert_eq!(stats["downloads"], 1);
        assert_eq!(stats["posts"], 1);

        // Again, also what was downloaded before.
        let again = rig.ok("redownload", json!({ "id": entry }));
        rig.wait_for_job(again.as_str().unwrap());
        // But only what was asked for then: these files of the post, so.
        let post = rig.ok(
            "get_post",
            json!({ "service": "patreon", "creatorId": "7", "postId": "1" }),
        )["post"]
            .clone();
        let picked = json!({ "request": {
            "kind": "posts",
            "posts": [{ "post": post, "fileIndexes": [] }],
            "options": { "saveContent": "txt", "saveMetadata": true },
        }});
        let labels = |id: &Value| {
            let items = rig.ok("job_items", json!({ "jobId": id }));
            let items = items.as_array().unwrap().iter();
            items.map(|i| i["label"].to_string()).collect::<Vec<_>>()
        };
        let first = rig.ok("create_job", picked)["jobId"].clone();
        rig.wait_for_job(first.as_str().unwrap());
        let texts = [r#""post.json""#];
        assert_eq!(labels(&first), texts);
        let entry =
            json!({ "id": rig.core.store.get_history(first.as_str().unwrap()).unwrap().id });
        let again = rig.ok("redownload", entry);
        rig.wait_for_job(again.as_str().unwrap());
        assert_eq!(labels(&again), texts);
        assert_eq!(rig.fail("redownload", json!({ "id": "nope" })), "not-found");
        let mut empty = rig.core.store.list_history()[0].clone();
        empty.id = "empty".into();
        empty.refs.clear();
        rig.core.store.add_history(&empty).unwrap();
        assert_eq!(
            rig.fail("redownload", json!({ "id": "empty" })),
            "nothing-to-download"
        );

        rig.ok("remove_history", json!({ "ids": ["empty"] }));
        assert!(rig.core.store.get_history("empty").is_none());
        rig.ok("clear_history", json!({ "alsoKnownFiles": false }));
        assert_eq!(len(&rig.ok("list_history", json!({}))), 0);
        assert!(rig.ok("library_counts", json!({}))["files"].as_u64() > Some(0));
        rig.ok("forget_known", json!({}));
        assert_eq!(rig.ok("library_counts", json!({}))["files"], 0);
    }

    #[test]
    fn download_again_keeps_the_filters_and_the_folder() {
        let rig = rig();
        rig.creator();
        rig.start();
        let file = |name: &str| {
            let bytes = format!("file {name}").into_bytes();
            let hash = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(&bytes));
            let at = format!("/{}/{}/{hash}.bin", &hash[0..2], &hash[2..4]);
            block(
                Mock::given(path(format!("/data{at}")))
                    .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes))
                    .mount(&rig.server),
            );
            json!({ "name": name, "path": at, "server": "https://n1.pawchive.pw" })
        };
        let post = json!({ "id": "1", "user": "7", "service": "patreon", "title": "T",
            "file": file("kept.png"), "attachments": [file("unwanted.psd")] });
        rig.serve("/api/v1/patreon/user/7/post/1", post);
        let chosen = rig.dir.path().join("chosen");
        let mut asked = refs(&["1"]);
        asked["request"]["options"] = json!({
            "downloadDir": text(&chosen),
            "filter": { "skipExtensions": ["psd"] },
        });
        let first = rig.ok("create_job", asked)["jobId"].clone();
        rig.wait_for_job(first.as_str().unwrap());
        let saved = |under: &Path| {
            let mut found = Vec::new();
            let mut folders = vec![under.to_path_buf()];
            while let Some(folder) = folders.pop() {
                for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
                    if entry.path().is_dir() {
                        folders.push(entry.path());
                    } else {
                        let name = entry.file_name().to_string_lossy().into_owned();
                        found.push(name);
                    }
                }
            }
            found.sort();
            found
        };
        let names = saved(&chosen);
        assert_eq!(names.len(), 1, "{names:?}");
        assert!(names[0].ends_with("kept.png"), "{names:?}");
        wait_until("the history", || {
            len(&rig.ok("list_history", json!({}))) == 1
        });

        std::fs::remove_dir_all(&chosen).unwrap();
        let again = rig.ok("redownload", json!({ "id": first }));
        rig.wait_for_job(again.as_str().unwrap());
        assert_eq!(saved(&chosen), names);
        assert_eq!(saved(&rig.out()), Vec::<String>::new());
    }

    #[test]
    fn pasted_links_become_jobs_by_creator() {
        let rig = rig();
        // Slow enough that the jobs are still waiting when pasted again.
        block(
            Mock::given(wiremock::matchers::any())
                .respond_with(ResponseTemplate::new(404).set_delay(Duration::from_secs(20)))
                .mount(&rig.server),
        );
        let text_of_links = "https://pawchive.pw/patreon/user/7/post/1
            https://pawchive.pw/patreon/user/8/post/5
            https://pawchive.pw/patreon/user/7/post/2
            https://pawchive.pw/patreon/user/9
            https://pawchive.pw/posts";
        let results = rig.ok(
            "queue_links",
            json!({ "text": text_of_links, "options": null }),
        );
        let of = |end: &str| {
            results
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["url"].as_str().unwrap().ends_with(end))
                .unwrap_or_else(|| panic!("{end} in {results}"))
                .clone()
        };
        assert_eq!(len(&results), 5);
        assert_eq!(of("7/post/1")["jobId"], of("7/post/2")["jobId"]);
        assert_ne!(of("7/post/1")["jobId"], of("8/post/5")["jobId"]);
        assert!(of("user/9")["jobId"].is_string());
        assert_eq!(of("/posts")["error"], "unsupported");
        assert_eq!(of("/posts")["jobId"], Value::Null);
        assert_eq!(len(&rig.ok("list_jobs", json!({}))), 3);

        let again = rig.ok("queue_links", json!({ "text": text_of_links }));
        assert!(again
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["error"].is_null())
            .all(|r| r["duplicate"] == true));
        let error = rig.fail(
            "queue_links",
            json!({ "text": text_of_links, "options": { "downloadDir": blocked_folder(&rig) } }),
        );
        assert!(error.starts_with("folder-unwritable: "));
    }

    /// A shared link: seen as one, listed, queued, its files read and changed,
    /// and asked for again from the history.
    #[test]
    fn a_shared_link_is_listed_downloaded_and_asked_for_again() {
        let rig = rig();
        rig.start();
        block(
            Mock::given(path("/pack.zip"))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(b"zipped".to_vec()))
                .mount(&rig.server),
        );
        let url = format!("{}/pack.zip", rig.server.uri());
        let listed = rig.ok("list_link", json!({ "url": url, "passwords": [], "id": 1 }));
        assert_eq!(listed["host"], "Direct");
        assert_eq!(listed["files"][0]["name"], "pack.zip");
        assert_eq!(listed["files"][0]["wanted"], true);
        assert_eq!(listed["opened"], Value::Null);
        // The filters of the settings say what is ticked.
        rig.ok(
            "update_settings",
            json!({ "patch": { "filter": { "skipExtensions": ["zip"] } } }),
        );
        let listed = rig.ok("list_link", json!({ "url": url, "passwords": [], "id": 2 }));
        assert_eq!(listed["files"][0]["wanted"], false);
        // Kept a moment for the picker opened again and for the download; a
        // listing at work ends when its picker is closed.
        assert!(rig.core.engine.listings.kept(&url).is_some());
        let at_work = rig.core.engine.listings.start(3);
        rig.ok("cancel_listing", json!({ "id": 3 }));
        assert!(at_work.is_cancelled());
        rig.ok("update_settings", json!({ "patch": { "filter": {} } }));
        let none = json!({ "url": "https://gofile.io/d/x", "passwords": [], "id": 1 });
        assert_eq!(rig.fail("list_link", none), "unsupported");
        // A key that opens nothing: said before anything is asked for.
        let broken = json!({ "url": "https://mega.nz/file/a#AAAA", "passwords": [], "id": 1 });
        assert_eq!(rig.fail("list_link", broken), "the link is not supported");

        // A locked link asks for its password before anything is asked for.
        let (shut, _) = crate::hosts::mega::locked_link(false, "hunter2", false);
        let asked = json!({ "url": shut, "passwords": ["nope"], "id": 1 });
        assert_eq!(rig.fail("list_link", asked), "password-needed");
        let typed = json!({ "url": shut, "password": "nope", "passwords": [], "id": 1 });
        assert_eq!(rig.fail("list_link", typed), "password-wrong");
        // The right one is tried on the archives of the link, too.
        let (shut, open) = crate::hosts::mega::locked_link(false, "hunter2", false);
        let listing = crate::hosts::Listing::default();
        rig.core.engine.listings.keep(&open, &listing);
        let right = json!({ "url": shut, "password": "hunter2", "passwords": [], "id": 1 });
        assert_eq!(rig.ok("list_link", right)["opened"], open.as_str());

        let made = rig.ok(
            "create_job",
            json!({ "request": { "kind": "link", "url": url, "title": "Set" } }),
        );
        let id = made["jobId"].as_str().unwrap().to_string();
        rig.wait_for_job(&id);
        let items = rig.ok("job_items", json!({ "jobId": id }));
        assert_eq!(items[0]["kind"], "link");
        assert_eq!(items[0]["link"], url.as_str());
        assert_eq!(items[0]["files"]["done"], 1);
        let args = json!({ "jobId": id, "itemId": "link" });
        let files = rig.ok("item_files", args.clone());
        assert_eq!(files[0]["state"], "done");
        assert_eq!(files[0]["skipped"], false);
        // (A direct file is not called by its address, which can hold a key.)
        assert_ne!(files[0]["id"], url.as_str());
        let one = json!({ "jobId": id, "itemId": "link", "fileId": files[0]["id"] });
        rig.ok("skip_file", one.clone());
        assert_eq!(rig.ok("item_files", args.clone())[0]["skipped"], true);
        rig.ok("retry_file", one);
        rig.wait_for_job(&id);
        assert_eq!(rig.ok("item_files", args)[0]["skipped"], false);
        let unlock = json!({ "jobId": id, "itemId": "link", "password": "x" });
        assert_eq!(rig.fail("unlock_item", unlock), "password-wrong");

        wait_until("the history", || !rig.core.store.list_history().is_empty());
        let entry = rig.core.store.list_history()[0].id.clone();
        let again = rig.ok("redownload", json!({ "id": entry }));
        rig.wait_for_job(again.as_str().unwrap());
        let jobs = rig.ok("list_jobs", json!({}));
        assert_eq!(jobs[1]["browseUrl"], url.as_str());
    }

    /// What the window is told of a share: names with their folders, and
    /// what the filters would take.
    #[test]
    fn a_listing_says_what_the_filters_would_take() {
        use crate::hosts::{Host, HostError, HostFile, Listing};
        let file = |name: &str, folder: &str, size: Option<u64>| HostFile {
            id: name.into(),
            name: name.into(),
            folder: folder.into(),
            size,
            guessed_name: name.ends_with(".zip"),
            ..HostFile::default()
        };
        let mut settings = Settings::default();
        settings.filter.skip_extensions = vec!["psd".into(), "zip".into()];
        settings.filter.max_size_kb = 1;
        let options = JobOptions::from_settings(&settings, &JobOverrides::default());
        let files = vec![
            file("a.png", "Sets", Some(10)),
            file("b.psd", "", Some(10)),
            file("c.png", "", Some(5000)),
            file("", "Sets", None),
        ];
        let listing = Listing {
            title: Some("T".into()),
            files,
            cut: true,
        };
        let told = link_listing(Host::Mega, listing, &options, None);
        let told = serde_json::to_value(told).unwrap();
        let of = |n: usize| {
            let f = &told["files"][n];
            (f["name"].clone(), f["wanted"].clone())
        };
        assert_eq!(of(0), (json!("Sets/a.png"), json!(true)));
        assert_eq!(of(1), (json!("b.psd"), json!(false)));
        assert_eq!(of(2), (json!("c.png"), json!(false)));
        assert_eq!(of(3), (json!(""), json!(true)));
        assert_eq!(
            (&told["host"], &told["cut"], &told["zipped"]),
            (&json!("Mega"), &json!(true), &json!(false))
        );
        // A Dropbox folder is one ZIP, which the kinds say nothing of.
        let listing = Listing {
            files: vec![file("folder.zip", "", None)],
            ..Listing::default()
        };
        let told = link_listing(Host::Dropbox, listing, &options, None);
        assert!(told.zipped && told.files[0].wanted);
        assert_eq!(why_not_listed(HostError::NotFound), "link-gone");
        assert_eq!(
            why_not_listed(HostError::Private),
            "Google Drive did not show the folder: it is private or empty"
        );
    }

    /// Shared links pasted as text are known and queued like the sites' own.
    #[test]
    fn pasted_shared_links_are_queued() {
        let rig = rig();
        rig.creator();
        rig.serve(
            "/api/v1/patreon/user/7/post/1",
            json!({ "post": { "id": "1", "user": "7", "service": "patreon", "title": "T",
                "content": "<a href=\"https://mega.nz/file/a#k\">m</a> https://gofile.io/d/a" } }),
        );
        let args = json!({ "service": "patreon", "creatorId": "7", "postId": "1" });
        let view = rig.ok("get_post", args);
        assert_eq!(view["downloadable"], json!(["https://mega.nz/file/a#k"]));
        // Nothing is fetched: only the queue is looked at.
        rig.core.engine.set_hold(Some(Hold::Organizing));
        let text = "see https://nothing.invalid/pack.zip and https://pawchive.pw/patreon/user/9";
        let links = rig.ok("parse_links", json!({ "text": text }));
        assert_eq!(links[0]["ref"]["kind"], "creator");
        assert_eq!(links[1]["ref"]["kind"], "share");
        assert_eq!(links[1]["url"], "https://nothing.invalid/pack.zip");
        let results = rig.ok(
            "queue_links",
            json!({ "text": "https://nothing.invalid/pack.zip" }),
        );
        assert_eq!(len(&results), 1);
        assert_eq!(results[0]["error"], Value::Null);
        let jobs = rig.ok("list_jobs", json!({}));
        assert_eq!(jobs[0]["subtitle"], "Direct");
    }

    #[test]
    fn the_watchlist_finds_and_queues_new_posts_once() {
        let rig = rig();
        let add = json!({ "service": "patreon", "creatorId": "7", "name": "Aster" });
        assert_eq!(rig.ok("add_watch", add.clone()), true);
        assert_eq!(rig.ok("add_watch", add), false);
        let entry = || rig.ok("list_watch", json!({}))[0].clone();
        let new_ids = || -> Vec<String> {
            entry()["newPosts"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["id"].as_str().unwrap().to_string())
                .collect()
        };

        rig.ok("set_watch_auto", json!({ "key": "patreon:7", "on": true }));
        assert_eq!(entry()["autoDownload"], true);
        rig.ok("set_watch_auto", json!({ "key": "patreon:7", "on": false }));
        rig.ok("set_watch_auto", json!({ "key": "nobody", "on": true }));
        assert_eq!(entry()["autoDownload"], false);

        let folder = text(&rig.dir.path().join("aster"));
        let options = |dir: &str| {
            rig.ok(
                "set_watch_options",
                json!({ "key": "patreon:7", "options": { "downloadDir": dir, "mode": "zip" } }),
            );
            entry()["options"].clone()
        };
        assert_eq!(options(&folder)["downloadDir"], folder);
        let relative = options("relative/folder");
        assert_eq!(relative["downloadDir"], Value::Null);
        assert_eq!(relative["mode"], "zip");
        rig.ok(
            "set_watch_options",
            json!({ "key": "nobody", "options": {} }),
        );
        assert_eq!(entry()["options"]["mode"], "zip");
        rig.ok(
            "set_watch_options",
            json!({ "key": "patreon:7", "options": { "mode": "zip", "filter": { "keywords": [" art ", ""] } } }),
        );
        assert_eq!(entry()["options"]["filter"]["keywords"], json!(["art"]));
        let kinds = |categories: Value| {
            let options = json!({ "categories": categories });
            rig.ok(
                "set_watch_options",
                json!({ "key": "patreon:7", "options": options }),
            );
            entry()["options"]["categories"].clone()
        };
        assert_eq!(kinds(json!(["video"])), json!(["video"]));
        // None chosen is as in Settings.
        assert_eq!(kinds(json!([])), Value::Null);
        rig.ok(
            "set_watch_options",
            json!({ "key": "patreon:7", "options": { "mode": "zip" } }),
        );

        // The first check takes what is there as known.
        let page = |ids: &[&str]| {
            let posts: Vec<Value> = ids.iter().map(|id| short_post(id)).collect();
            Mock::given(path("/api/v1/patreon/user/7/posts"))
                .respond_with(ResponseTemplate::new(200).set_body_json(posts))
        };
        block(page(&["1"]).up_to_n_times(1).mount(&rig.server));
        block(page(&["4", "3", "2", "1"]).mount(&rig.server));
        let report = rig.ok("check_watch", json!({ "keys": null }));
        assert_eq!(
            (report["checked"].as_u64(), report["found"].as_u64()),
            (Some(1), Some(0))
        );
        let report = rig.ok("check_watch", json!({ "keys": ["patreon:7"] }));
        assert_eq!(report["found"], 3);
        assert_eq!(new_ids(), ["4", "3", "2"]);

        // Only what is new is queued, and only once.
        let queued = rig.ok(
            "queue_watch_new",
            json!({ "key": "patreon:7", "ids": ["3", "99"] }),
        );
        assert!(queued.is_string());
        assert_eq!(new_ids(), ["4", "2"]);
        assert_eq!(rig.ok("list_jobs", json!({}))[0]["title"], "Aster (1 new)");
        rig.ok(
            "mark_watch_seen",
            json!({ "key": "patreon:7", "ids": ["4"] }),
        );
        assert_eq!(new_ids(), ["2"]);
        rig.ok("mark_watch_seen", json!({ "key": "nobody", "ids": null }));
        assert_eq!(new_ids(), ["2"]);
        let rest = rig.ok(
            "queue_watch_new",
            json!({ "key": "patreon:7", "ids": null }),
        );
        assert!(rest.is_string());
        let none = rig.ok(
            "queue_watch_new",
            json!({ "key": "patreon:7", "ids": null }),
        );
        assert_eq!(none, Value::Null);
        assert_eq!(
            rig.fail("queue_watch_new", json!({ "key": "nobody", "ids": null })),
            "not-found"
        );
        rig.ok("mark_watch_seen", json!({ "key": null, "ids": null }));
        rig.ok("remove_watch", json!({ "keys": ["patreon:7"] }));
        assert_eq!(len(&rig.ok("list_watch", json!({}))), 0);
    }

    #[test]
    fn favorites_are_kept_edited_and_downloaded() {
        let rig = rig();
        let post = json!({ "input": { "service": "patreon", "creatorId": "7", "postId": "1",
            "title": "Spring", "creatorName": "Aster Vale" } });
        let creator = json!({ "input": { "service": "patreon", "creatorId": "7",
            "title": "Aster Vale" } });
        let added = rig.ok("add_favorite", post.clone());
        assert_eq!(added["key"], "p:patreon:7:1");
        assert_eq!(rig.ok("add_favorite", post)["addedAt"], added["addedAt"]);
        assert_eq!(rig.ok("add_favorite", creator)["kind"], "creator");
        assert_eq!(len(&rig.ok("list_favorites", json!({}))), 2);

        rig.ok(
            "update_favorite",
            json!({ "key": "p:patreon:7:1", "title": "  Spring\tbook  ", "note": "n".repeat(2500) }),
        );
        let stored = rig
            .core
            .store
            .list_favorites()
            .into_iter()
            .find(|f| f.key == "p:patreon:7:1")
            .unwrap();
        assert_eq!(stored.title, "Spring\tbook");
        assert_eq!(stored.note.len(), 2000);
        assert_eq!(
            rig.fail(
                "update_favorite",
                json!({ "key": "p:x:1:1", "title": "", "note": "" })
            ),
            "not-found"
        );

        // Links with their titles, a tab in a title made harmless.
        let file = rig.dir.path().join("favorites.txt");
        let count = rig.ok("export_favorites", json!({ "path": text(&file) }));
        assert_eq!(count, 2);
        let written = read(&file);
        assert!(written.contains("https://pawchive.pw/patreon/user/7/post/1\tSpring book\n"));
        assert!(written.contains("https://pawchive.pw/patreon/user/7\tAster Vale\n"));

        let jobs = rig.ok(
            "queue_favorites",
            json!({ "keys": ["p:patreon:7:1", "c:patreon:7", "nope"] }),
        );
        assert_eq!(len(&jobs), 2);
        assert_eq!(len(&rig.ok("list_jobs", json!({}))), 2);
        assert!(rig
            .core
            .store
            .list_favorites()
            .iter()
            .all(|f| f.last_downloaded_at.is_some()));

        rig.ok("remove_favorites", json!({ "keys": ["c:patreon:7"] }));
        assert_eq!(len(&rig.ok("list_favorites", json!({}))), 1);
    }

    #[test]
    fn favorites_are_imported_from_a_list_of_links() {
        let rig = rig();
        let file = rig.dir.path().join("list.txt");
        std::fs::write(
            &file,
            "\u{feff}https://pawchive.pw/patreon/user/7/post/1\t Spring \r\n\
             https://pawchive.pw/patreon/user/7/post/2\r\n\
             https://pawchive.pw/patreon/user/7\tAster\r\n\
             https://pawchive.pw/patreon/user/8\r\n\
             https://pawchive.pw/patreon/user/7\tAgain\r\n\
             not a link\r\n",
        )
        .unwrap();
        assert_eq!(
            rig.ok("import_favorites", json!({ "path": text(&file) })),
            4
        );
        let mut titles: Vec<String> = rig
            .core
            .store
            .list_favorites()
            .into_iter()
            .map(|f| f.title)
            .collect();
        titles.sort();
        assert_eq!(titles, ["2", "8", "Aster", "Spring"]);
        assert_eq!(
            rig.ok("import_favorites", json!({ "path": text(&file) })),
            0
        );
    }

    #[test]
    fn a_backup_restores_what_is_missing() {
        let old = rig();
        old.ok("update_settings", json!({ "patch": { "theme": "plum" } }));
        old.ok(
            "add_watch",
            json!({ "service": "patreon", "creatorId": "7", "name": "Aster" }),
        );
        old.ok(
            "add_favorite",
            json!({ "input": { "service": "patreon", "creatorId": "7", "title": "Aster" } }),
        );
        let entry: crate::store::records::HistoryEntry =
            crate::store::records::HistoryEntry::sample("h1", 5);
        old.core.store.add_history(&entry).unwrap();
        let hidden = json!({ "service": "patreon", "creatorId": "9", "name": "Birch" });
        old.ok("hide_creator", hidden);
        // A long history makes a backup larger than other text files may be.
        let mut long = crate::store::records::HistoryEntry::sample("h2", 4);
        long.errors = vec!["x".repeat(MAX_TEXT_FILE as usize)];
        long.asked.download_dir = Some("no/folder/of/this/computer".into());
        old.core.store.add_history(&long).unwrap();
        let file = old.dir.path().join("backup.json");
        old.ok("export_backup", json!({ "path": text(&file) }));

        // What is in it, asked before it is restored: nothing changes.
        let inside = old.ok("peek_backup", json!({ "path": text(&file) }));
        assert_eq!(
            (&inside["watch"], &inside["favorites"], &inside["history"]),
            (&json!(1), &json!(1), &json!(2))
        );
        assert_eq!(inside["files"], 0);

        let new = rig();
        // Folders of the other computer that cannot be used here.
        let mut backup: Value = serde_json::from_str(&read(&file)).unwrap();
        assert_eq!(backup["app"], "Pawchive Downloader");
        backup["settings"]["downloadDir"] = json!(blocked_folder(&new));
        let proxy = json!({ "mode": "custom", "url": "http://127.0.0.1:8123" });
        backup["settings"]["proxy"] = proxy.clone();
        backup["watch"][0]["options"]["downloadDir"] = json!(text(&new.dir.path().join("a-file")));
        backup["watch"][0]["addedAt"] = json!(1);
        // An entry that is in it twice counts once.
        for list in ["favorites", "history"] {
            let first = backup[list][0].clone();
            backup[list].as_array_mut().unwrap().push(first);
        }
        std::fs::write(&file, backup.to_string()).unwrap();

        // (The test rig itself connects directly.)
        new.core.settings.write().proxy = Default::default();
        let announced = events(&new.app, "settings");
        let waited = Some(now_ms() - 1);
        let report = new.ok("import_backup", json!({ "path": text(&file) }));
        let counted = |watch: u32, favorites: u32, history: u32| {
            json!({ "watch": watch, "favorites": favorites, "history": history,
                    "files": 0, "found": 0, "posts": 0 })
        };
        assert_eq!(report, counted(1, 1, 2));
        assert_eq!(announced.try_recv().unwrap()["theme"], "plum");
        assert_eq!(new.core.settings().download_dir, text(&new.out()));
        assert_eq!(new.core.watcher.list()[0].options.download_dir, None);
        // A stop that waited in the browser since before the restore.
        let stopped = new.core.watcher.set_aside("patreon:7", waited);
        assert_eq!(stopped, Ok(false));
        assert_eq!(new.core.store.list_favorites()[0].title, "Aster");
        assert_eq!(crate::hidden::list(&new.core.store)[0].name, "Birch");
        // A list of the hidden that cannot be read is not written over.
        let broken = rig();
        broken.core.store.set("creators.hidden", &0).unwrap();
        broken.ok("list_hidden", json!({}));
        assert!(broken
            .invoke("import_backup", json!({ "path": text(&file) }))
            .is_err());
        let history = new.core.store.list_history();
        assert_eq!(history[0].id, "h1");
        assert_eq!(history[1].asked.download_dir, None);
        assert!(new.core.log.entries().iter().any(|e| e
            .message
            .starts_with("Restored a backup: 1 watched creators")));

        // The proxy of the file is taken over once, not in place of one that
        // is set here.
        let proxy_now = || serde_json::to_value(&new.core.settings().proxy).unwrap();
        assert_eq!(proxy_now(), proxy);
        backup["settings"]["proxy"] = json!({ "mode": "none", "url": "" });
        // (As a version before 2.6.0 wrote it: with no record of downloads.)
        backup.as_object_mut().unwrap().remove("library");
        std::fs::write(&file, backup.to_string()).unwrap();
        let again = new.ok("import_backup", json!({ "path": text(&file) }));
        assert_eq!(proxy_now(), proxy);
        assert_eq!(again, counted(0, 0, 0));
        // Nor did the backup before name any record of downloads.
        let older = new.ok("peek_backup", json!({ "path": text(&file) }));
        assert_eq!(older["files"], 0);
        std::fs::write(&file, "{}").unwrap();
        assert_eq!(
            new.fail("import_backup", json!({ "path": text(&file) })),
            "not-a-backup"
        );
        assert_eq!(
            new.fail("peek_backup", json!({ "path": text(&file) })),
            "not-a-backup"
        );
        new.fail("peek_backup", json!({ "path": "backup.exe" }));
        new.fail("import_backup", json!({ "path": "backup.exe" }));
    }

    /// The folder of the other computer is taken only where there is one, and
    /// not when the files were copied into the present one.
    #[test]
    fn a_backup_looks_for_the_files_where_they_are() {
        let rig = rig();
        let put = |folder: &Path, name: &str| {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join(name), "x").unwrap();
        };
        let theirs = rig.dir.path().join("theirs");
        let file = rig.dir.path().join("backup.json");
        let restore = || {
            let backup = json!({
                "app": "Pawchive Downloader", "version": "2.6.0", "createdAt": 1,
                "settings": { "downloadDir": text(&theirs) },
                "library": { "files": [
                    ["1.png", "h1", "patreon:7:1", 1, 1], ["2.png", "h2", "patreon:7:1", 1, 1],
                ] },
            });
            std::fs::write(&file, backup.to_string()).unwrap();
            let report = rig.ok("import_backup", json!({ "path": text(&file) }));
            (report["found"].clone(), rig.core.settings().download_dir)
        };
        put(&rig.out(), "1.png");
        // There is no such folder here: none is made.
        assert_eq!(restore(), (json!(1), text(&rig.out())));
        assert!(!theirs.exists());
        // An empty one, with the files in the present one.
        std::fs::create_dir_all(&theirs).unwrap();
        assert_eq!(restore(), (json!(1), text(&rig.out())));
        // They are there.
        put(&theirs, "1.png");
        put(&theirs, "2.png");
        assert_eq!(restore(), (json!(2), text(&theirs)));
    }

    #[test]
    fn a_backup_carries_what_was_downloaded() {
        let old = rig();
        let file = old.out().join("Aster").join("1.png");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "x").unwrap();
        let store = &old.core.store;
        store
            .record_file("h", "patreon:7:1", &text(&file), 1)
            .unwrap();
        let elsewhere = old.dir.path().join("else.png");
        std::fs::write(&elsewhere, "x").unwrap();
        store
            .record_file("g", "patreon:7:2", &text(&elsewhere), 1)
            .unwrap();
        store.record_post("patreon:7:1", "P1", 1).unwrap();
        store.mark_seen("patreon:7:1", 1).unwrap();
        let backup = old.dir.path().join("backup.json");
        assert_eq!(
            old.ok("export_backup", json!({ "path": text(&backup) })),
            json!({ "outside": 1, "gone": 0 })
        );
        assert_eq!(
            old.fail("export_backup", json!({ "path": "backup.exe" })),
            "file-type"
        );
        let nowhere = old.dir.path().join("none").join("b.json");
        old.fail("export_backup", json!({ "path": text(&nowhere) }));
        let mut read: Value = serde_json::from_str(&read(&backup)).unwrap();
        assert_eq!(read["library"]["files"][0][0], "Aster/1.png");

        // Copied to the other computer's download folder.
        let new = rig();
        read["settings"]["downloadDir"] = json!(blocked_folder(&new));
        std::fs::write(&backup, read.to_string()).unwrap();
        let there = new.out().join("Aster").join("1.png");
        std::fs::create_dir_all(there.parent().unwrap()).unwrap();
        std::fs::write(&there, "x").unwrap();
        let report = new.ok("import_backup", json!({ "path": text(&backup) }));
        assert_eq!(
            (&report["files"], &report["found"], &report["posts"]),
            (&json!(1), &json!(1), &json!(1)),
            "{report}"
        );
        assert_eq!(new.core.store.path_of("h"), Some(text(&there)));
        assert!(new
            .core
            .log
            .entries()
            .iter()
            .any(|e| e.message.ends_with("1 of 1 files found")));

        // A library that takes or gives nothing is an error, and no half
        // backup is left.
        let full = rig();
        full.core.store.refuse("files");
        std::fs::create_dir_all(full.out().join("Aster")).unwrap();
        std::fs::write(full.out().join("Aster").join("1.png"), "x").unwrap();
        refused(&full, "import_backup", json!({ "path": text(&backup) }));
        old.core.store.break_reads("seen", true);
        let other = old.dir.path().join("other.json");
        old.fail("export_backup", json!({ "path": text(&other) }));
        assert!(!other.exists());
        assert!(!old.dir.path().join("other.json.part").exists());
    }

    #[test]
    fn the_log_can_be_read_saved_and_emptied() {
        let rig = rig();
        rig.core.log.info("something happened");
        let logs = rig.ok("get_logs", json!({}));
        assert!(logs
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["message"] == "something happened" && e["level"] == "info"));
        let file = rig.dir.path().join("log.txt");
        rig.ok("export_logs", json!({ "path": text(&file) }));
        assert!(read(&file).contains("[INFO] something happened"));
        rig.ok("clear_logs", json!({}));
        assert_eq!(len(&rig.ok("get_logs", json!({}))), 0);
    }

    #[test]
    fn text_files_are_only_read_and_written_as_text() {
        let rig = rig();
        let at = |name: &str| text(&rig.dir.path().join(name));
        for name in ["a.exe", "a.bat", "a"] {
            let args = json!({ "path": at(name), "text": "x" });
            assert_eq!(rig.fail("write_text_file", args), "file-type");
            assert!(!Path::new(&at(name)).exists());
        }
        rig.ok(
            "write_text_file",
            json!({ "path": at("a.CSV"), "text": "\u{feff}a,b" }),
        );
        assert_eq!(
            rig.ok("read_text_file", json!({ "path": at("a.CSV") })),
            "a,b"
        );
        assert_eq!(
            rig.fail("read_text_file", json!({ "path": at("a.key") })),
            "file-type"
        );
        std::fs::write(at("b.txt"), [0xff, 0xfe, 0x00]).unwrap();
        assert_eq!(
            rig.fail("read_text_file", json!({ "path": at("b.txt") })),
            "not-text"
        );
        let big = std::fs::File::create(at("big.txt")).unwrap();
        big.set_len(MAX_TEXT_FILE + 1).unwrap();
        assert_eq!(
            rig.fail("read_text_file", json!({ "path": at("big.txt") })),
            "too-large"
        );
        rig.fail("read_text_file", json!({ "path": at("missing.txt") }));
        rig.fail(
            "write_text_file",
            json!({ "path": at("no/such/folder.txt"), "text": "x" }),
        );
    }

    /// (Only Windows lets a test hold a file so that nothing can take its
    /// place.)
    #[cfg(windows)]
    #[test]
    fn an_export_that_fails_leaves_the_older_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let rig = rig();
        let file = rig.dir.path().join("list.txt");
        std::fs::write(&file, "the older one").unwrap();
        // Others may read and write it, but not rename over it.
        let held = std::fs::File::options()
            .read(true)
            .share_mode(3)
            .open(&file)
            .unwrap();
        let args = json!({ "path": text(&file), "text": "the newer one" });
        rig.fail("write_text_file", args);
        drop(held);
        assert_eq!(read(&file), "the older one");
        assert!(!rig.dir.path().join("list.txt.part").exists());
    }

    /// No opener is there in tests, so "not-supported" means the path passed
    /// every check and would have been handed to the system.
    #[test]
    fn only_folders_are_opened_and_missing_files_reveal_their_folder() {
        let rig = rig();
        let folder = rig.dir.path().join("downloads");
        let file = folder.join("a.png");
        assert_eq!(
            rig.fail("open_path", json!({ "path": text(&folder) })),
            "missing"
        );
        rig.ok("ensure_dir", json!({ "path": text(&folder) }));
        assert!(folder.is_dir());
        std::fs::write(&file, "x").unwrap();
        assert_eq!(rig.ok("path_exists", json!({ "path": text(&file) })), true);
        assert_eq!(
            rig.fail("open_path", json!({ "path": text(&file) })),
            "not-a-folder"
        );
        assert_eq!(
            rig.fail("open_path", json!({ "path": text(&folder) })),
            "not-supported"
        );
        assert_eq!(
            rig.fail("reveal_path", json!({ "path": text(&file) })),
            "not-supported"
        );
        let moved = folder.join("gone").join("b.png");
        assert_eq!(
            rig.ok("path_exists", json!({ "path": text(&moved) })),
            false
        );
        for path in [text(&moved), text(&folder.join("b.png"))] {
            assert_eq!(
                rig.fail("reveal_path", json!({ "path": path })),
                "not-supported"
            );
        }
        assert_eq!(
            rig.fail("reveal_path", json!({ "path": "no-such-folder/a.png" })),
            "missing"
        );
        let error = rig.fail("ensure_dir", json!({ "path": blocked_folder(&rig) }));
        assert!(error.starts_with("folder-unwritable: "));
    }

    #[cfg(not(target_os = "android"))]
    #[test]
    fn a_file_is_shown_and_a_moved_one_opens_the_closest_folder() {
        use std::cell::RefCell;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.png");
        std::fs::write(&file, "x").unwrap();
        let asked = RefCell::new(Vec::new());
        let show = |p: &Path| {
            asked.borrow_mut().push(("show", p.to_path_buf()));
            Ok(())
        };
        let open = |p: &Path| {
            asked.borrow_mut().push(("open", p.to_path_buf()));
            Ok(())
        };
        assert_eq!(show_or_open(&file, show, open), Ok(true));
        let moved = dir.path().join("gone").join("b.png");
        assert_eq!(show_or_open(&moved, show, open), Ok(false));
        let folder = dir.path().to_path_buf();
        assert_eq!(*asked.borrow(), [("show", file), ("open", folder)]);
        // What the system refuses is said.
        let refuse = |_: &Path| Err("refused".to_string());
        assert_eq!(
            show_or_open(&moved, refuse, refuse),
            Err("refused".to_string())
        );
    }

    #[test]
    fn what_phones_cannot_do_is_left_out() {
        use crate::power::WhenDone;
        for action in [WhenDone::Sleep, WhenDone::Shutdown] {
            assert_eq!(possible(action, false), WhenDone::Nothing);
            assert_eq!(possible(action, true), action);
        }
        assert_eq!(possible(WhenDone::Quit, false), WhenDone::Quit);
        let args = || {
            ["app", "--minimized", "https://pawchive.pw/patreon/user/1"]
                .into_iter()
                .map(String::from)
        };
        assert_eq!(start_links(true, args()), Vec::<String>::new());
        assert_eq!(
            start_links(false, args()),
            ["https://pawchive.pw/patreon/user/1"]
        );
        assert!(content_uri_on(true, "content://documents/1"));
        assert!(!content_uri_on(true, "/sdcard/a.txt"));
        assert!(!content_uri_on(false, "content://documents/1"));
    }

    #[test]
    fn a_folder_android_refuses_asks_for_access_only_when_access_is_missing() {
        use std::io::{Error, ErrorKind};
        let denied = || Error::from(ErrorKind::PermissionDenied);
        assert_eq!(folder_error(denied(), true, || false), "storage-access");
        // The shared folder takes files: only this one is closed to apps.
        for (android, shared, kind) in [
            (true, true, ErrorKind::PermissionDenied),
            (false, false, ErrorKind::PermissionDenied),
            (true, false, ErrorKind::NotFound),
        ] {
            let error = folder_error(Error::from(kind), android, || shared);
            assert!(error.starts_with("folder-unwritable: "), "{error}");
        }
    }

    #[test]
    fn android_only_questions_have_quiet_answers_elsewhere() {
        let rig = rig();
        assert_eq!(rig.ok("take_opened_links", json!({})), json!([]));
        assert_eq!(rig.ok("storage_access", json!({})), true);
        assert_eq!(rig.ok("request_storage_access", json!({})), true);
        assert_eq!(rig.ok("link_access", json!({})), true);
        assert_eq!(rig.fail("open_link_settings", json!({})), "not-supported");
        assert_eq!(
            rig.fail("open_notification_settings", json!({})),
            "not-supported"
        );
        rig.ok(
            "set_system_bars",
            json!({ "dark": true, "color": "#0c0E13" }),
        );
        rig.ok("set_immersive", json!({ "on": true }));
        assert_eq!(rig.ok("copied_text", json!({})), json!(""));
        for color in ["red", "#12345", "#12345g", "1234567"] {
            let args = json!({ "dark": false, "color": color });
            assert_eq!(rig.fail("set_system_bars", args), "invalid-color");
        }
        assert!(writable_in(Some(rig.dir.path().to_path_buf())));
        assert!(!writable_in(Some(rig.dir.path().join("missing"))));
        assert!(!writable_in(None));
        assert!(!shared_storage_writable(), "no shared folder on computers");
    }

    #[test]
    fn what_the_app_is_started_with_is_told_from_its_switches() {
        let args = [
            "app.exe",
            "--minimized",
            "https://pawchive.pw/patreon/user/1",
        ];
        assert_eq!(links_in(args.map(String::from).into_iter()), [args[2]]);
    }

    /// A server that takes the request and never answers.
    #[test]
    fn a_media_server_that_never_answers_counts_as_dead() {
        let rig = rig();
        rig.slow("/slow.jpg");
        let url = format!("{}/slow.jpg", rig.server.uri());
        let check = rig.ok("check_media", json!({ "url": url }));
        assert_eq!(check["reachable"], false);
    }

    #[test]
    fn a_dead_media_server_is_pointed_out() {
        let rig = rig();
        let up = format!("{}/x.jpg", rig.server.uri());
        let check = rig.ok("check_media", json!({ "url": up }));
        assert_eq!(check["reachable"], true, "any answer counts");
        // Nothing listens there, and no other test is ever given that port.
        let down = "http://127.0.0.1:1/x.jpg";
        let expected = json!({ "reachable": false, "host": "127.0.0.1:1" });
        assert_eq!(rig.ok("check_media", json!({ "url": down })), expected);
        assert!(rig.core.client.media_down(down).is_none());
        // The site itself answers: remembered, and shown with the queue.
        rig.core.client.note_site_ok(&up);
        assert_eq!(rig.ok("check_media", json!({ "url": down })), expected);
        assert_eq!(rig.ok("check_media", json!({ "url": down })), expected);
        assert!(rig.core.client.media_down(down).is_some());
    }

    /// Kemono and Coomer send a file's request on to one of their media
    /// servers: the dead one is that server, never the site.
    #[test]
    fn a_dead_server_behind_a_redirect_is_named_not_the_site() {
        let rig = rig();
        let away = wiremock::ResponseTemplate::new(302)
            .insert_header("Location", "http://127.0.0.1:1/x.jpg");
        tauri::async_runtime::block_on(
            wiremock::Mock::given(wiremock::matchers::path("/away.jpg"))
                .respond_with(away)
                .mount(&rig.server),
        );
        let url = format!("{}/away.jpg", rig.server.uri());
        rig.core.client.note_site_ok(&url);
        let expected = json!({ "reachable": false, "host": "127.0.0.1:1" });
        // Once by trying it, then by what is remembered.
        for _ in 0..2 {
            assert_eq!(rig.ok("check_media", json!({ "url": url })), expected);
        }
        assert_eq!(rig.core.client.down_sites(), ["127.0.0.1:1"]);
    }

    #[test]
    fn the_browser_extension_is_paired_and_removed_from_settings() {
        let rig = rig();
        let status = rig.ok("bridge_status", json!({}));
        assert_eq!(status["running"], false);
        assert_eq!(status["code"], Value::Null);
        let pairing = rig.ok("bridge_pair", json!({}));
        let code = pairing["code"].as_str().unwrap();
        assert_eq!(code.len(), 6);
        assert!(code.bytes().all(|b| b.is_ascii_digit()));
        assert!(pairing["codeExpiresAt"].as_i64() > Some(now_ms()));
        let cancelled = rig.ok("bridge_cancel_pairing", json!({}));
        assert_eq!(cancelled["code"], Value::Null);

        rig.core
            .store
            .set(
                "bridge.pairings",
                &json!([{ "id": "a", "name": "Firefox", "createdAt": 1, "tokenHash": "00" }]),
            )
            .unwrap();
        assert_eq!(len(&rig.ok("bridge_status", json!({}))["pairings"]), 1);
        let left = rig.ok("bridge_revoke", json!({ "id": "a" }));
        assert_eq!(len(&left["pairings"]), 0);
    }

    #[test]
    fn what_happens_when_done_is_chosen_for_the_session() {
        let rig = rig();
        let chosen = || rig.ok("queue_status", json!({}))["whenDone"].clone();
        assert_eq!(chosen(), "nothing");
        // Nothing runs the queue here, and tests cannot put anything to sleep.
        for action in ["quit", "sleep", "shutdown"] {
            rig.ok("set_when_done", json!({ "action": action }));
            assert_eq!(chosen(), action);
        }
        // Calling off also counts between two countdowns.
        rig.ok("cancel_when_done", json!({}));
        assert_eq!(chosen(), "nothing");
        rig.ok("set_when_done", json!({ "action": "quit" }));
        rig.ok("set_when_done", json!({ "action": "nothing" }));
        assert_eq!(chosen(), "nothing");
    }

    /// Each command with arguments from the page: all as the interface names
    /// them, the last one of a kind it cannot be.
    #[test]
    fn an_argument_that_cannot_be_read_is_named_and_nothing_runs() {
        let rig = rig();
        let post = json!({ "service": "patreon", "creatorId": "7" });
        let creator = |last: &str| {
            let mut args = post.clone();
            args[last] = json!(5);
            args
        };
        let calls = [
            (
                "fit_window",
                "animate",
                json!({ "small": true, "animate": 5 }),
            ),
            ("update_settings", "patch", json!({})),
            ("export_settings", "path", json!({ "path": 5 })),
            ("import_settings", "path", json!({ "path": 5 })),
            (
                "preview_templates",
                "sample",
                json!({ "folder": "a", "file": "b", "archive": "c", "sample": 5 }),
            ),
            ("check_connection", "proxy", json!({ "proxy": 5 })),
            (
                "get_post",
                "postId",
                json!({ "service": "patreon", "creatorId": "7", "postId": 5 }),
            ),
            ("get_creator", "creatorId", creator("creatorId")),
            ("post_marks", "keys", json!({ "keys": 5, "hashes": [] })),
            ("post_marks", "hashes", json!({ "keys": [], "hashes": 5 })),
            ("get_linked_accounts", "creatorId", creator("creatorId")),
            (
                "move_creators",
                "apply",
                json!({ "from": "kemono", "to": "pawchive", "apply": 5 }),
            ),
            (
                "search_creators",
                "site",
                json!({ "query": "a", "service": null, "sort": null, "limit": null,
                    "refresh": null, "site": 5 }),
            ),
            (
                "get_creator_posts",
                "query",
                json!({ "service": "patreon", "creatorId": "7", "offset": 0, "query": 5 }),
            ),
            (
                "get_recent_posts",
                "site",
                json!({ "offset": 0, "query": null, "site": 5 }),
            ),
            ("open_media", "hash", json!({ "hash": 5 })),
            ("organize_find", "source", json!({ "source": 5 })),
            (
                "organize_scan",
                "creators",
                json!({ "source": null, "creators": 5 }),
            ),
            (
                "repair_library",
                "redownload",
                json!({ "posts": [], "redownload": 5 }),
            ),
            (
                "set_watch_options",
                "options",
                json!({ "key": "k", "options": 5 }),
            ),
            ("export_backup", "path", json!({ "path": 5 })),
            ("import_backup", "path", json!({ "path": 5 })),
            ("check_media", "url", json!({ "url": 5 })),
            ("bridge_revoke", "id", json!({ "id": 5 })),
            ("set_when_done", "action", json!({ "action": 5 })),
            ("create_job", "request", json!({ "request": 5 })),
            (
                "queue_links",
                "options",
                json!({ "text": "", "options": 5 }),
            ),
            ("job_items", "jobId", json!({ "jobId": 5 })),
            ("job_action", "action", json!({ "jobId": "j", "action": 5 })),
            ("jobs_action_all", "action", json!({ "action": 5 })),
            ("retry_item", "itemId", json!({ "jobId": "j", "itemId": 5 })),
            ("remove_history", "ids", json!({ "ids": 5 })),
            (
                "clear_history",
                "alsoKnownFiles",
                json!({ "alsoKnownFiles": 5 }),
            ),
            ("redownload", "id", json!({ "id": 5 })),
            ("add_watch", "name", creator("name")),
            ("remove_watch", "keys", json!({ "keys": 5 })),
            ("set_watch_auto", "on", json!({ "key": "k", "on": 5 })),
            ("mark_watch_seen", "ids", json!({ "key": null, "ids": 5 })),
            ("check_watch", "keys", json!({ "keys": 5 })),
            ("queue_watch_new", "ids", json!({ "key": "k", "ids": 5 })),
            ("add_favorite", "input", json!({ "input": 5 })),
            (
                "update_favorite",
                "note",
                json!({ "key": "k", "title": "t", "note": 5 }),
            ),
            ("remove_favorites", "keys", json!({ "keys": 5 })),
            ("queue_favorites", "keys", json!({ "keys": 5 })),
            ("export_favorites", "path", json!({ "path": 5 })),
            ("import_favorites", "path", json!({ "path": 5 })),
            ("export_logs", "path", json!({ "path": 5 })),
            ("write_text_file", "text", json!({ "path": "p", "text": 5 })),
            (
                "set_system_bars",
                "color",
                json!({ "dark": true, "color": 5 }),
            ),
            ("set_immersive", "on", json!({ "on": 5 })),
        ];
        for (command, argument, args) in calls {
            let error = rig.fail(command, args);
            assert!(
                error.contains(&format!("`{argument}`")),
                "{command}: {error}"
            );
        }
    }

    #[test]
    fn a_failed_update_check_says_why_and_offers_nothing() {
        let rig = rig();
        // Nothing leaves the computer: no request can be made at all.
        rig.core.client.set_http(crate::net::http::blocked_client());
        let info = rig.ok("check_updates", json!({}));
        assert_eq!(info["current"], env!("CARGO_PKG_VERSION"));
        assert_eq!(info["available"], false);
        assert_eq!(info["latest"], Value::Null);
        assert!(info["error"].is_string());
    }

    /// With the folder they would go to closed (a drive not plugged in, say),
    /// nothing is forgotten: the records are all that is left of the files.
    #[test]
    fn nothing_is_forgotten_when_the_files_cannot_be_downloaded_again() {
        let rig = rig();
        let blocker = rig.dir.path().join("a file");
        std::fs::write(&blocker, "x").unwrap();
        // One file went to a folder chosen for its download, one to the usual.
        let own = blocker.join("own");
        let mut entry = crate::store::records::HistoryEntry::sample("h", 1);
        entry.asked.download_dir = Some(text(&own));
        rig.core.store.add_history(&entry).unwrap();
        let gone = rig.dir.path().join("gone.png");
        for (hash, path) in [("h1", gone), ("h2", own.join("x.png"))] {
            let post = format!("patreon:7:{hash}");
            let path = text(&path);
            rig.core.store.record_file(hash, &post, &path, 1).unwrap();
        }
        let posts = rig.ok("check_library", json!({}))["posts"].clone();
        let refused = |posts: &Value| {
            let args = json!({ "posts": posts, "redownload": true });
            let error = rig.fail("repair_library", args);
            assert!(error.starts_with("folder-unwritable"), "{error}");
            assert_eq!(rig.core.store.counts().files, 2);
            assert_eq!(len(&rig.ok("list_jobs", json!({}))), 0);
        };
        // The own folder cannot take files.
        refused(&posts);
        // Nor can the download folder.
        let folder = rig.core.settings().download_dir;
        rig.core.settings.write().download_dir = text(&blocker.join("in"));
        refused(&json!([posts[0]]));
        rig.core.settings.write().download_dir = folder;
        // What can be queued is, and only that is forgotten.
        let odd = json!({ "post": "no-such-shape", "hashes": ["h2"] });
        let args = json!({ "posts": [posts[0], odd], "redownload": true });
        assert!(rig.ok("repair_library", args).is_string());
        assert_eq!(rig.core.store.counts().files, 1);
        assert!(rig.core.store.path_of("h2").is_some());
    }

    /// A drive plugged in again since the check: its files are kept.
    #[test]
    fn what_is_there_again_is_not_forgotten() {
        let rig = rig();
        let (back, gone) = (rig.dir.path().join("a.png"), rig.dir.path().join("b.png"));
        for (hash, path) in [("h1", &back), ("h2", &gone)] {
            rig.core
                .store
                .record_file(hash, "patreon:7:1", &text(path), 1)
                .unwrap();
        }
        let posts = rig.ok("check_library", json!({}))["posts"].clone();
        std::fs::write(&back, "x").unwrap();
        let forget = json!({ "posts": posts, "redownload": false });
        assert_eq!(rig.ok("repair_library", forget.clone()), Value::Null);
        assert!(rig.core.store.path_of("h1").is_some());
        assert!(rig.core.store.path_of("h2").is_none());
        std::fs::write(&gone, "x").unwrap();
        rig.core
            .store
            .record_file("h2", "patreon:7:1", &text(&gone), 1)
            .unwrap();
        assert_eq!(rig.fail("repair_library", forget), "files-back");
        assert_eq!(rig.core.store.counts().files, 2);
    }

    #[test]
    fn folders_that_cannot_be_reached_are_named() {
        let rig = rig();
        let away = rig.dir.path().join("away");
        let mut entry = crate::store::records::HistoryEntry::sample("h", 1);
        entry.asked.download_dir = Some(text(&away));
        rig.core.store.add_history(&entry).unwrap();
        rig.core
            .store
            .record_file("h1", "patreon:7:1", &text(&away.join("a.png")), 1)
            .unwrap();
        let check = rig.ok("check_library", json!({}));
        assert_eq!(check["unreachable"], json!([text(&away)]));
        let gallery = rig.ok("library_media", json!({}));
        assert_eq!(gallery["unreachable"], json!([text(&away)]));
        assert_eq!(gallery["missing"], 1);
        // There, and the file only deleted: nothing is out of reach.
        std::fs::create_dir_all(&away).unwrap();
        let check = rig.ok("check_library", json!({}));
        assert_eq!(check["unreachable"], json!([]));
        assert_eq!(rig.ok("library_media", json!({}))["unreachable"], json!([]));
    }

    /// With a drive away, the thumbnails of what was on it stay, also when it
    /// held only comics, which are no pictures the Library counts.
    #[test]
    fn thumbnails_stay_while_a_folder_with_comics_is_away() {
        let rig = rig();
        let away = rig.dir.path().join("away");
        let mut entry = crate::store::records::HistoryEntry::sample("h", 1);
        entry.asked.download_dir = Some(text(&away));
        entry.folder = text(&away.join("A (patreon)"));
        rig.core.store.add_history(&entry).unwrap();
        rig.core
            .store
            .record_file("h1", "patreon:7:1", &text(&away.join("set.cbz")), 1)
            .unwrap();
        let thumbs = rig.core.data_dir.join("thumbs");
        std::fs::create_dir_all(&thumbs).unwrap();
        let thumb = thumbs.join(format!("{}.jpg", "a".repeat(64)));
        std::fs::write(&thumb, "1").unwrap();
        let gallery = rig.ok("library_media", json!({}));
        assert_eq!(gallery["unreachable"], json!([text(&away)]));
        assert!(thumb.exists());
        // There again, and nothing in it: that picture is gone for good.
        std::fs::create_dir_all(&away).unwrap();
        rig.ok("library_media", json!({}));
        assert!(!thumb.exists());
    }

    /// The listing is there at once the next time, with its pictures, and is
    /// sent again only when it changed. Thumbnails go with their pictures and
    /// with what was forgotten.
    #[test]
    fn the_library_is_kept_and_its_thumbnails_go_with_their_pictures() {
        let rig = rig();
        assert_eq!(rig.ok("library_kept", json!({})), Value::Null);
        let folder = rig
            .out()
            .join("Pawchive/Aster (patreon)/2026-11-02 Lake [2]");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.png"), "a").unwrap();
        let gallery = rig.ok("library_media", json!({}));
        let id = gallery["posts"][0]["files"][0]["hash"].clone();
        let have = json!({ "have": gallery["revision"] });
        assert_eq!(rig.ok("library_media", have.clone()), Value::Null);
        // As at the next start: the picture is served before any look.
        rig.core.media_index.write().clear();
        let kept = rig.ok("library_kept", json!({}));
        assert_eq!(kept["revision"], gallery["revision"]);
        assert!(rig.core.media_of(id.as_str().unwrap()).is_some());

        let thumbs = rig.core.data_dir.join("thumbs");
        std::fs::create_dir_all(&thumbs).unwrap();
        let thumb = crate::gallery::thumb_path(&thumbs, id.as_str().unwrap());
        let other = crate::gallery::thumb_path(&thumbs, &"f".repeat(64));
        for file in [&thumb, &other] {
            std::fs::write(file, "1234").unwrap();
        }
        assert_eq!(rig.ok("thumbnails_size", json!({})), 8);
        // Of a picture that is not there.
        rig.ok("library_media", have);
        assert!(thumb.exists() && !other.exists());
        rig.ok("clear_thumbnails", json!({}));
        assert!(!thumb.exists());
        for (command, args) in [
            ("forget_known", json!({})),
            ("clear_history", json!({ "alsoKnownFiles": true })),
        ] {
            rig.ok("library_media", json!({}));
            std::fs::write(&thumb, "1234").unwrap();
            let avatars = rig.core.data_dir.join("avatars");
            std::fs::create_dir_all(&avatars).unwrap();
            rig.ok(command, args);
            assert!(!avatars.exists(), "{command}");
            assert_eq!(rig.ok("library_kept", json!({})), Value::Null, "{command}");
            assert!(!thumb.exists(), "{command}");
        }
    }

    #[test]
    fn a_finished_download_is_listed_from_its_folders() {
        let rig = rig();
        rig.creator();
        let (_, hash) = rig.post("1");
        rig.start();
        rig.ok("library_media", json!({}));
        let id = rig.ok("create_job", refs(&["1"]))["jobId"].clone();
        rig.wait_for_job(id.as_str().unwrap());
        let saved = PathBuf::from(rig.core.store.path_of(&hash).unwrap());
        // Put beside it by hand: found, as its folder is looked at again.
        std::fs::write(saved.with_file_name("beside.png"), "x").unwrap();
        let names = |gallery: &Value| {
            let files = gallery["posts"][0]["files"].as_array().unwrap();
            files.iter().map(|f| f["name"].clone()).collect::<Vec<_>>()
        };
        let gallery = rig.ok("library_media", json!({ "jobs": [id] }));
        assert!(names(&gallery).contains(&json!("beside.png")), "{gallery}");
        // One that left the queue: all is looked at.
        let gallery = rig.ok("library_media", json!({ "jobs": ["gone"] }));
        assert!(names(&gallery).contains(&json!("beside.png")));
    }

    #[test]
    fn missing_files_are_found_forgotten_and_fetched_again() {
        let rig = rig();
        let gone = text(&rig.dir.path().join("gone.png"));
        let record = || {
            rig.core
                .store
                .record_file("h1", "patreon:7:1", &gone, 1)
                .unwrap();
        };
        record();
        let check = rig.ok("check_library", json!({}));
        assert_eq!(check["missingFiles"], 1);
        assert_eq!(check["posts"][0]["post"], "patreon:7:1");
        let posts = check["posts"].clone();
        let repair = |posts: &Value, redownload: bool| {
            rig.ok(
                "repair_library",
                json!({ "posts": posts, "redownload": redownload }),
            )
        };
        assert_eq!(repair(&posts, false), Value::Null);
        assert_eq!(rig.ok("check_library", json!({}))["missingFiles"], 0);
        assert_eq!(len(&rig.ok("list_jobs", json!({}))), 0);

        record();
        assert!(repair(&posts, true).is_string());
        assert_eq!(
            rig.ok("list_jobs", json!({}))[0]["title"],
            "Missing files (posts: 1)"
        );
        assert_eq!(repair(&json!([]), true), Value::Null);
        let odd = json!([{ "post": "not-a-post", "hashes": [] }]);
        assert_eq!(repair(&odd, true), Value::Null);
        assert_eq!(len(&rig.ok("list_jobs", json!({}))), 1);
    }

    #[test]
    fn archives_are_found_unpacked_and_their_passwords_kept() {
        let rig = rig();
        rig.start();
        rig.ok("add_archive_password", json!({ "password": "secret" }));
        assert_eq!(rig.ok("archive_passwords", json!({})), json!(["secret"]));
        // Neither a backup nor the settings file takes it along.
        let dir = tempfile::tempdir().unwrap();
        for command in ["export_backup", "export_settings"] {
            let file = dir.path().join(format!("{command}.json"));
            rig.ok(command, json!({ "path": file.to_string_lossy() }));
            let written = std::fs::read_to_string(&file).unwrap();
            assert!(!written.contains("secret"), "{written}");
        }
        assert_eq!(
            rig.fail("add_archive_password", json!({ "password": "" })),
            "not-a-password"
        );
        rig.ok("remove_archive_password", json!({ "password": "secret" }));
        assert_eq!(rig.ok("archive_passwords", json!({})), json!([]));
        let gone = json!({ "jobId": "none", "itemId": "none", "remember": false });
        assert_eq!(rig.fail("unpack_item", gone.clone()), "not-found");
        rig.core.organizer.set_moving(true);
        assert_eq!(rig.fail("unpack_item", gone.clone()), "organizing");
        rig.core.organizer.set_moving(false);
        rig.ok("stop_unpacking", gone);

        let folder = PathBuf::from(&rig.core.settings().download_dir);
        let missing = json!({ "paths": [] });
        std::fs::remove_dir_all(&folder).ok();
        assert_eq!(rig.fail("unpack_find", missing.clone()), "folder-missing");
        std::fs::create_dir_all(&folder).unwrap();
        let archive =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/archives/plain.7z");
        std::fs::copy(archive, folder.join("a.7z")).unwrap();
        let status = || rig.ok("unpack_status", json!({}));
        assert_eq!(status()["phase"], "idle");
        let start = json!({ "ids": [0], "remember": false, "recycle": false });
        assert_eq!(rig.fail("unpack_start", start.clone()), "unpack-busy");
        assert!(rig.core.unpack.begin_look());
        assert_eq!(rig.fail("unpack_find", missing.clone()), "unpack-busy");
        rig.core.unpack.look(&[]);
        rig.ok("unpack_find", missing);
        wait_until("the look", || status()["phase"] == "ready");
        assert_eq!(status()["archives"][0]["name"], "a.7z");
        // Not while files are being moved.
        rig.core.organizer.set_moving(true);
        assert_eq!(rig.fail("unpack_start", start.clone()), "organizing");
        rig.core.organizer.set_moving(false);
        rig.ok("unpack_start", start);
        rig.ok("unpack_stop", json!({}));
        wait_until("the run", || status()["phase"] == "ready");
    }

    #[test]
    fn a_damaged_file_is_found_set_aside_and_downloaded_again() {
        let rig = rig();
        rig.creator();
        let (_, hash) = rig.post("1");
        rig.start();
        assert_eq!(rig.ok("health_status", json!({}))["phase"], "idle");
        let id = rig.ok("create_job", refs(&["1"]))["jobId"].clone();
        rig.wait_for_job(id.as_str().unwrap());
        let saved = PathBuf::from(rig.core.store.path_of(&hash).unwrap());
        // One byte turns, and the file keeps its date.
        let date = saved.metadata().unwrap().modified().unwrap();
        let sound = std::fs::read(&saved).unwrap();
        let mut bytes = sound.clone();
        bytes[0] ^= 1;
        std::fs::write(&saved, &bytes).unwrap();
        let file = std::fs::File::options().write(true).open(&saved).unwrap();
        file.set_modified(date).unwrap();
        drop(file);

        rig.ok("health_check", json!({}));
        let status = || rig.ok("health_status", json!({}));
        wait_until("the check", || status()["phase"] == "done");
        assert_eq!(status()["damagedFiles"], json!([text(&saved)]));
        let folder = rig.core.settings().download_dir;
        rig.core.settings.write().download_dir = text(&saved);
        rig.fail("health_repair", json!({}));
        rig.core.settings.write().download_dir = folder;
        // It comes back also when such files are not wanted any more.
        rig.core.settings.write().verify_hashes = false;
        for wanted in rig.core.settings.write().categories.values_mut() {
            *wanted = false;
        }
        let repair = rig.ok("health_repair", json!({}));
        assert_eq!(repair, json!({ "again": 1, "left": 0 }));
        wait_until("the new download", || {
            std::fs::read(&saved).is_ok_and(|now| now == sound)
        });
        let ext = saved.extension().unwrap().to_string_lossy();
        let stem = saved.file_stem().unwrap().to_string_lossy();
        let aside = saved.with_file_name(format!("{stem} (damaged).{ext}"));
        assert_eq!(std::fs::read(aside).unwrap(), bytes);
        let jobs = rig.ok("list_jobs", json!({}));
        let titles = jobs.as_array().unwrap().iter().map(|j| &j["title"]);
        assert!(titles.into_iter().any(|t| t == "Damaged files (posts: 1)"));
        // Started twice, it runs once; stopping what is over does nothing.
        assert!(rig.core.health.begin());
        rig.ok("health_check", json!({}));
        assert_eq!(status()["phase"], "reading");
        rig.ok("health_stop", json!({}));
    }

    #[test]
    fn saved_pictures_become_a_pdf() {
        let rig = rig();
        std::fs::create_dir_all(rig.out()).unwrap();
        let file = rig.out().join("01.png");
        image::RgbImage::new(30, 20).save(&file).unwrap();
        let hash = "a".repeat(64);
        rig.core
            .store
            .record_file(&hash, "patreon:7:1", &text(&file), 1)
            .unwrap();
        let ask = |folder: Value| {
            let chapters = json!([{ "title": "Forest", "files": [hash] }]);
            let document = json!({ "name": "Aster - Forest", "title": "Forest", "author": "Aster",
                "chapters": chapters });
            json!({ "request": { "documents": [document], "folder": folder, "paper": "a4",
                "smaller": false, "split": null } })
        };
        assert_eq!(rig.ok("pdf_status", json!({}))["phase"], "idle");
        let status = || rig.ok("pdf_status", json!({}));
        let usual = Path::new(&rig.core.settings().download_dir).join("PDF");
        // A folder that is none is not taken from the window.
        for folder in [Value::Null, json!("somewhere")] {
            assert_eq!(rig.ok("pdf_make", ask(folder)), text(&usual));
            wait_until("the PDF", || status()["phase"] == "done");
        }
        assert!(usual.join("Aster - Forest.pdf").is_file());
        assert!(usual.join("Aster - Forest (1).pdf").is_file());
        let other = rig.out().join("other");
        rig.ok("pdf_make", ask(json!(text(&other))));
        wait_until("the PDF", || status()["phase"] == "done");
        assert!(other.join("Aster - Forest.pdf").is_file());

        rig.fail("pdf_make", ask(json!(text(&file))));
        assert!(rig.core.pdf.begin(&Default::default(), &other));
        assert_eq!(rig.fail("pdf_make", ask(Value::Null)), "busy");
        rig.ok("pdf_stop", json!({}));
    }

    /// A comic, and a post with its text: their pictures are shown and served,
    /// and their words are found.
    #[test]
    fn the_library_opens_comics_and_searches_texts() {
        let rig = rig();
        let folder = rig.out().join("Pawchive/Aster Vale (patreon)");
        crate::inside::tests::pack(
            &folder.join("Aster Vale - 2026-11-01 Forest [1].cbz"),
            &[
                ("01_a.png", b"picture"),
                (
                    "ComicInfo.xml*",
                    b"<Summary>Pines at dawn</Summary><Tags>Moss, ink</Tags>",
                ),
            ],
        );
        let post = folder.join("2026-11-02 Lake [2]");
        std::fs::create_dir_all(&post).unwrap();
        std::fs::write(post.join("b.png"), "b").unwrap();
        std::fs::write(post.join("content.txt"), "Reeds\nand PINES").unwrap();
        let told = events(&rig.app, "library-words");
        // (Another test can be reading texts just now: then it is asked again.)
        let gallery = std::cell::RefCell::new(Value::Null);
        wait_until("the texts to be read", || {
            *gallery.borrow_mut() = rig.ok("library_media", json!({}));
            told.recv_timeout(Duration::from_millis(300)).is_ok()
        });
        let gallery = gallery.into_inner();
        let key = |title: &str| {
            let posts = gallery["posts"].as_array().unwrap();
            let post = posts.iter().find(|p| p["title"] == title).unwrap();
            (post["key"].clone(), post["files"][0].clone())
        };
        let ((forest, page), (lake, _)) = (key("Forest"), key("Lake"));
        assert!(page["archive"].as_str().unwrap().ends_with(".cbz"));
        let hits = rig.ok("library_search", json!({ "query": " Pines moss " }));
        assert_eq!(hits["words"], json!(["pines", "moss"]));
        assert_eq!(hits["posts"][0].as_array().unwrap().len(), 2);
        assert_eq!(hits["posts"][1], json!([forest]));
        let asked = json!({ "query": "pines ink", "posts": [forest, lake, "none"] });
        let found = rig.ok("library_found_in", asked);
        let of = |post: &Value| found[post.as_str().unwrap()].clone();
        assert_eq!(
            of(&forest),
            json!({ "tags": ["ink"], "text": "Pines at dawn", "seen": [] })
        );
        assert_eq!(
            of(&lake),
            json!({ "tags": [], "text": "and PINES", "seen": [] })
        );
        assert_eq!(
            found["none"],
            json!({ "tags": [], "text": null, "seen": [] })
        );
        // The archive is opened by the system, which tests lack.
        let hash = page["hash"].clone();
        assert_eq!(
            rig.fail("open_media", json!({ "hash": hash })),
            "not-supported"
        );
        // Its words are forgotten with the files.
        rig.ok("forget_known", json!({}));
        let hits = rig.ok("library_search", json!({ "query": "pines" }));
        assert_eq!(hits["posts"], json!([[]]));
    }

    #[test]
    fn the_library_shows_media_and_opens_only_that() {
        let rig = rig();
        std::fs::create_dir_all(rig.out()).unwrap();
        let record = |name: &str, seed: &str| {
            let file = rig.out().join(name);
            std::fs::write(&file, name).unwrap();
            let hash = seed.repeat(64);
            rig.core
                .store
                .record_file(&hash, "patreon:7:1", &text(&file), 1)
                .unwrap();
            (hash, file)
        };
        let (picture, _) = record("a.png", "a");
        let (notes, _) = record("notes.txt", "b");
        let (removed, path) = record("c.png", "c");
        std::fs::remove_file(path).unwrap();
        // Not recorded: the scan of the download folder finds it.
        std::fs::write(rig.out().join("found.jpg"), "found").unwrap();
        // Nor this one, in the folder of an earlier download.
        let earlier = rig.dir.path().join("earlier");
        std::fs::create_dir_all(&earlier).unwrap();
        std::fs::write(earlier.join("old.jpg"), "old").unwrap();
        for (id, folder) in [("h1", text(&earlier)), ("h2", String::new())] {
            let mut entry = crate::store::records::HistoryEntry::sample(id, 1);
            entry.folder = folder;
            rig.core.store.add_history(&entry).unwrap();
        }
        rig.core.watcher.add("patreon", "7", None, "Aster").unwrap();

        let gallery = rig.ok("library_media", json!({}));
        let files: Vec<(String, String)> = gallery["posts"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|p| p["files"].as_array().unwrap())
            .map(|f| {
                (
                    f["name"].as_str().unwrap().to_string(),
                    f["hash"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        let hash_of = |name: &str| files.iter().find(|f| f.0 == name).map(|f| f.1.clone());
        assert_eq!(hash_of("a.png"), Some(picture.clone()), "{files:?}");
        assert!(hash_of("old.jpg").is_some(), "{files:?}");
        assert_eq!(hash_of("c.png"), None);
        let found = hash_of("found.jpg").expect("the scanned file");

        // "not-supported": allowed through to the system, which tests lack.
        for hash in [picture.to_ascii_uppercase(), found] {
            assert_eq!(
                rig.fail("open_media", json!({ "hash": hash })),
                "not-supported"
            );
        }
        for hash in [notes, removed, "d".repeat(64), "../a.png".into()] {
            assert_eq!(rig.fail("open_media", json!({ "hash": hash })), "missing");
        }
    }

    #[test]
    fn a_folder_is_organized_and_put_back() {
        let rig = rig();
        rig.creator();
        let (post, _) = rig.post("1");
        rig.serve("/api/v1/patreon/user/7/posts", json!([post]));
        rig.serve(
            "/api/v1/creators",
            json!([{ "id": "7", "name": "Aster Vale", "service": "patreon" }]),
        );
        let source = rig.dir.path().join("old");
        let loose = source.join("Aster Vale").join("loose.bin");
        std::fs::create_dir_all(loose.parent().unwrap()).unwrap();
        std::fs::write(&loose, "file of post 1").unwrap();

        let phase = || rig.ok("organize_status", json!({}))["phase"].clone();
        assert_eq!(phase(), "idle");
        assert_eq!(rig.ok("organize_preview", json!({})), Value::Null);
        assert_eq!(rig.fail("organize_apply", json!({})), "no-plan");
        assert_eq!(rig.fail("organize_undo", json!({})), "nothing-to-undo");
        let missing = text(&rig.dir.path().join("nowhere"));
        rig.fail("organize_find", json!({ "source": &missing }));
        rig.fail(
            "organize_scan",
            json!({ "source": &missing, "creators": [] }),
        );

        let found = rig.ok("organize_find", json!({ "source": text(&source) }));
        assert_eq!(found["files"], 1);
        rig.ok(
            "organize_scan",
            json!({ "source": text(&source), "creators": [
                { "service": "patreon", "id": "7", "name": "Aster Vale" }] }),
        );
        wait_until("the plan", || phase() == "ready");
        let preview = rig.ok("organize_preview", json!({}));
        assert_eq!(len(&preview["moves"]), 1, "{preview}");

        rig.ok("organize_apply", json!({}));
        wait_until("the move", || phase() == "done");
        assert!(!loose.exists(), "moved");
        rig.ok("organize_undo", json!({}));
        wait_until("the way back", || loose.exists() && phase() == "done");
        rig.ok("organize_cancel", json!({}));

        // Or they are only remembered, where they are.
        assert_eq!(rig.fail("organize_remember", json!({})), "no-plan");
        rig.ok(
            "organize_scan",
            json!({ "source": text(&source), "creators": [
                { "service": "patreon", "id": "7", "name": "Aster Vale" }] }),
        );
        wait_until("the plan", || phase() == "ready");
        rig.ok("organize_remember", json!({}));
        wait_until("remembered", || phase() == "done");
        let report = rig.ok("organize_status", json!({}))["report"].clone();
        assert_eq!(report["rememberOnly"], true);
        assert_eq!(report["remembered"], json!({ "files": 1, "posts": 1 }));
        assert!(loose.exists());
    }

    #[test]
    fn a_fault_while_reading_the_library_is_an_error_and_nothing_more() {
        let rig = rig();
        let out = rig.out();
        std::fs::create_dir_all(&out).unwrap();
        let file = out.join("a.png");
        std::fs::write(&file, "x").unwrap();
        rig.core
            .store
            .record_file("h", "patreon:7:1", &text(&file), 1)
            .unwrap();
        let _scan = crate::seam::testing::at("gallery", out.display(), |_| panic!("broke"));
        let _check = crate::seam::testing::at("library-check", file.display(), |_| panic!("broke"));
        for command in ["library_media", "check_library"] {
            let error = rig.fail(command, json!({}));
            assert!(error.contains("panicked"), "{command}: {error}");
        }
        assert_eq!(rig.core.store.counts().files, 1);
    }

    fn refused(rig: &Rig, command: &str, args: Value) {
        let error = rig.fail(command, args);
        assert!(error.contains("refused"), "{command}: {error}");
    }

    #[test]
    fn what_the_library_refuses_to_keep_is_an_error() {
        let rig = rig();
        let file = rig.dir.path().join("settings.json");
        rig.ok("export_settings", json!({ "path": text(&file) }));
        let backup = rig.dir.path().join("backup.json");
        rig.ok("export_backup", json!({ "path": text(&backup) }));
        rig.ok(
            "add_watch",
            json!({ "service": "patreon", "creatorId": "7", "name": "Aster" }),
        );
        let input = json!({ "service": "patreon", "creatorId": "7", "title": "Aster" });
        let key = rig.ok("add_favorite", json!({ "input": input }))["key"].clone();
        rig.core
            .store
            .record_file("h", "patreon:7:1", "/a.png", 1)
            .unwrap();
        let theme = rig.core.settings().theme;

        rig.core.store.refuse("kv");
        refused(
            &rig,
            "update_settings",
            json!({ "patch": { "theme": "forest" } }),
        );
        refused(&rig, "reset_settings", json!({}));
        refused(&rig, "import_settings", json!({ "path": text(&file) }));
        refused(&rig, "import_backup", json!({ "path": text(&backup) }));
        refused(&rig, "bridge_revoke", json!({ "id": "a" }));
        refused(&rig, "finish_setup", json!({}));
        assert_eq!(rig.core.settings().theme, theme);
        rig.core.store.sql(
            "DROP TRIGGER no_INSERT_kv; DROP TRIGGER no_UPDATE_kv; DROP TRIGGER no_DELETE_kv;",
        );

        rig.core.store.refuse("watch");
        refused(
            &rig,
            "queue_watch_new",
            json!({ "key": "patreon:7", "ids": null }),
        );
        rig.core.store.refuse("favorites");
        refused(
            &rig,
            "update_favorite",
            json!({ "key": key, "title": "t", "note": "n" }),
        );
        refused(&rig, "queue_favorites", json!({ "keys": [key] }));
        let list = rig.dir.path().join("favorites.txt");
        std::fs::write(&list, "https://pawchive.pw/patreon/user/9\tNine\n").unwrap();
        refused(&rig, "import_favorites", json!({ "path": text(&list) }));
        assert_eq!(rig.core.store.list_favorites().len(), 1);

        rig.core.store.refuse("files");
        let missing =
            json!([{ "post": "patreon:7:1", "title": "a", "files": ["/a.png"], "hashes": ["h"] }]);
        refused(
            &rig,
            "repair_library",
            json!({ "posts": missing, "redownload": false }),
        );
        assert_eq!(rig.core.store.counts().files, 1);
    }

    #[test]
    fn a_missing_post_that_cannot_be_told_is_not_queued() {
        let rig = rig();
        let missing = json!([{ "post": "patreon:7", "title": "a", "files": [], "hashes": [] }]);
        let args = json!({ "posts": missing, "redownload": true });
        assert_eq!(rig.ok("repair_library", args), Value::Null);
        assert_eq!(rig.ok("list_jobs", json!({})), json!([]));
    }

    #[test]
    fn a_backup_that_cannot_be_kept_is_an_error() {
        let old = rig();
        old.ok(
            "add_watch",
            json!({ "service": "patreon", "creatorId": "7", "name": "Aster" }),
        );
        let input = json!({ "service": "patreon", "creatorId": "7", "title": "Aster" });
        old.ok("add_favorite", json!({ "input": input }));
        let entry = crate::store::records::HistoryEntry::sample("h1", 5);
        old.core.store.add_history(&entry).unwrap();
        let file = old.dir.path().join("backup.json");
        old.ok("export_backup", json!({ "path": text(&file) }));
        for table in ["watch", "favorites", "history"] {
            let new = rig();
            new.core.store.refuse(table);
            refused(&new, "import_backup", json!({ "path": text(&file) }));
        }
    }

    #[test]
    fn downloads_are_not_queued_into_a_folder_that_cannot_be_used() {
        let rig = rig();
        let mut entry = crate::store::records::HistoryEntry::sample("h1", 5);
        entry.refs = vec![crate::jobs::model::PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: "1".into(),
        }];
        rig.core.store.add_history(&entry).unwrap();
        rig.core.settings.write().download_dir = blocked_folder(&rig);
        let missing = json!([{ "post": "patreon:7:1", "title": "a", "files": [], "hashes": [] }]);
        for (command, args) in [
            (
                "repair_library",
                json!({ "posts": missing, "redownload": true }),
            ),
            ("redownload", json!({ "id": "h1" })),
            (
                "queue_watch_new",
                json!({ "key": "patreon:7", "ids": null }),
            ),
            ("queue_favorites", json!({ "keys": [] })),
        ] {
            let error = rig.fail(command, args);
            assert!(error.starts_with("folder"), "{command}: {error}");
        }
        assert_eq!(rig.ok("list_jobs", json!({})), json!([]));
    }

    #[test]
    fn only_the_system_setting_can_leave_the_choice_to_a_script() {
        assert_eq!(
            script_in_use(ProxyMode::System),
            system_proxy::uses_script()
        );
        assert!(!script_in_use(ProxyMode::None));
    }

    #[test]
    fn a_folder_nothing_can_be_written_into_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let probe = format!(".pawchive-write-test-{}", std::process::id());
        std::fs::create_dir(dir.path().join(probe)).unwrap();
        assert!(check_folder(&text(dir.path())).is_err());
    }

    #[test]
    fn a_list_that_cannot_be_written_or_read_is_an_error() {
        let rig = rig();
        let taken = rig.dir.path().join("list.txt");
        std::fs::create_dir(&taken).unwrap();
        rig.fail("export_favorites", json!({ "path": text(&taken) }));
        let missing = rig.dir.path().join("missing.txt");
        rig.fail("import_favorites", json!({ "path": text(&missing) }));
        assert!(rig.core.store.list_favorites().is_empty());
    }

    #[test]
    fn without_a_log_folder_no_crash_is_told_about() {
        let dir = tempfile::tempdir().unwrap();
        let core = |log_file: Option<PathBuf>| {
            Core::new(crate::core::CoreOptions {
                data_dir: dir.path().join("data"),
                log_file,
                origin_override: Some("http://127.0.0.1:9".into()),
                in_memory: true,
                fast_timing: true,
            })
            .unwrap()
        };
        assert_eq!(unseen_crash(&core(None)), None);
        let logs = dir.path().join("logs");
        let kept = core(Some(logs.join("app.log")));
        // A report from before time was counted.
        let report = std::fs::File::create(logs.join("crash-old.txt")).unwrap();
        report
            .set_modified(SystemTime::UNIX_EPOCH - Duration::from_secs(60))
            .unwrap();
        drop(report);
        assert_eq!(unseen_crash(&kept), None);
        std::fs::remove_dir_all(&logs).unwrap();
        assert_eq!(unseen_crash(&kept), None);
    }

    #[test]
    fn one_dead_server_is_not_no_network() {
        let rig = rig();
        rig.start();
        let body = b"here".to_vec();
        block(
            Mock::given(path("/data/a.png"))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
                .mount(&rig.server),
        );
        let file = |n: u32, url: &str| {
            json!({ "index": n, "role": "file", "name": format!("{n}.png"), "ext": "png",
                "hash": null, "path": format!("/{n}.png"), "url": url, "thumbnailUrl": null,
                "previewOnly": false, "category": "image" })
        };
        let request: crate::jobs::model::JobRequest = serde_json::from_value(json!({
            "kind": "posts",
            "posts": [{ "post": {
                "id": "1", "service": "patreon", "creatorId": "7", "title": "T",
                "contentHtml": "", "published": null, "added": null, "edited": null, "tags": [],
                "files": [
                    file(1, "https://n1.pawchive.pw/data/a.png"),
                    file(2, "http://127.0.0.1:1/dead.png"),
                ],
                "url": "https://pawchive.pw/patreon/user/7/post/1",
                "nextId": null, "prevId": null, "incomplete": false,
                "links": [], "passwords": [],
            } }],
        }))
        .unwrap();
        // (The site answered when the post was looked up.)
        rig.core
            .client
            .note_site_ok("https://pawchive.pw/api/v1/posts");
        let id = rig.core.engine.create(request);
        let done = |rig: &Rig| {
            let jobs = rig.core.engine.summaries();
            let job = jobs.iter().find(|j| j.id == id).unwrap();
            job.stats.done >= 1
        };
        wait_until("the good file", || done(&rig));
        std::thread::sleep(Duration::from_secs(8));
        assert!(
            !rig.core.queue_status().offline,
            "the app says it waits for the network; the network is fine"
        );
    }

    #[test]
    fn an_archive_waiting_for_a_server_lets_others_download() {
        let rig = rig();
        rig.core.settings.write().concurrency = 1;
        block(
            Mock::given(path("/data/a.png"))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(b"here".to_vec()))
                .mount(&rig.server),
        );
        let job = |post: &str, mode: &str, url: &str| -> crate::jobs::model::JobRequest {
            serde_json::from_value(json!({
                "kind": "posts",
                "options": { "mode": mode },
                "posts": [{ "post": {
                    "id": post, "service": "patreon", "creatorId": "7", "title": post,
                    "contentHtml": "", "published": null, "added": null, "edited": null, "tags": [],
                    "files": [{ "index": 1, "role": "file", "name": "a.png", "ext": "png",
                        "hash": null, "path": "/a.png", "url": url, "thumbnailUrl": null,
                        "previewOnly": false, "category": "image" }],
                    "url": "https://pawchive.pw/patreon/user/7/post/1",
                    "nextId": null, "prevId": null, "incomplete": false,
                    "links": [], "passwords": [],
                } }],
            }))
            .unwrap()
        };
        rig.start();
        rig.core
            .engine
            .create(job("1", "zip", "http://127.0.0.1:1/dead.png"));
        std::thread::sleep(Duration::from_millis(300));
        let good =
            rig.core
                .engine
                .create(job("2", "individual", "https://n1.pawchive.pw/data/a.png"));
        std::thread::sleep(Duration::from_secs(25));
        let jobs = rig.core.engine.summaries();
        let other = jobs.iter().find(|j| j.id == good).unwrap();
        assert_eq!(other.stats.done, 1, "it waits behind a server that is down");
    }
}
