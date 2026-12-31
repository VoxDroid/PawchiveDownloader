//! Turns posts into download items.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use chrono::Datelike;
use regex::Regex;
use sha2::{Digest, Sha256};
use url::Url;

use crate::naming::sanitize::{sanitize_path, sanitize_segment};
use crate::naming::template::{
    build_archive_path, build_file_path, build_folder_path, parse_date, NameContext,
};
use crate::pawchive::links::links_text;
use crate::pawchive::normalize::html_to_text;
use crate::pawchive::types::{FileCategory, Older, Post, PostFile};
use crate::settings::{ContentFormat, DownloadMode, PreviewOnlyAction};

use super::filter::remove_words;
use super::model::*;

/// The naming context with the user's unwanted words taken out of the title
/// and the file name (the extension stays).
fn cleaned_context(
    post: &Post,
    creator: Option<&CreatorInfo>,
    file: Option<&PostFile>,
    options: &JobOptions,
    now_ms: i64,
) -> NameContext {
    let mut ctx = name_context(post, creator, file, now_ms);
    if options.name_remove.is_empty() {
        return ctx;
    }
    ctx.post_title = remove_words(&ctx.post_title, &options.name_remove);
    if !ctx.file_name.is_empty() {
        let (stem, ext) = match ctx.file_name.rfind('.') {
            Some(dot) if dot > 0 => ctx.file_name.split_at(dot),
            _ => (ctx.file_name.as_str(), ""),
        };
        let stem = remove_words(stem, &options.name_remove);
        let stem = if stem.is_empty() {
            "file".to_string()
        } else {
            stem
        };
        ctx.file_name = format!("{stem}{ext}");
    }
    ctx
}

fn name_context(
    post: &Post,
    creator: Option<&CreatorInfo>,
    file: Option<&PostFile>,
    now_ms: i64,
) -> NameContext {
    NameContext {
        service: post.service.clone(),
        creator_id: post.creator_id.clone(),
        creator_name: creator
            .map(|c| c.name.clone())
            .unwrap_or_else(|| post.creator_id.clone()),
        post_id: post.id.clone(),
        post_title: post.title.clone(),
        published: post.published.clone(),
        added: post.added.clone(),
        index: file.map(|f| f.index).unwrap_or(0),
        count: post.files.len() as u32,
        file_name: file.map(|f| f.name.clone()).unwrap_or_default(),
        ext: file.map(|f| f.ext.clone()).unwrap_or_default(),
        hash: file.and_then(|f| f.hash.clone()),
        role: file
            .map(|f| f.role.as_str().to_string())
            .unwrap_or_default(),
        now_ms: Some(now_ms),
    }
}

/// `name.png` becomes `name_preview.png`, as KemonoDownloader names previews.
fn preview_file(file: &PostFile) -> PostFile {
    let stem = match file.name.rfind('.') {
        Some(dot) if dot > 0 => &file.name[..dot],
        _ => &file.name,
    };
    let ext = if file.ext.is_empty() {
        "jpg".to_string()
    } else {
        file.ext.clone()
    };
    PostFile {
        name: format!("{stem}_preview.{ext}"),
        ext,
        ..file.clone()
    }
}

pub fn metadata_json(post: &Post, creator: Option<&CreatorInfo>) -> String {
    let files: Vec<_> = post
        .files
        .iter()
        .map(|f| {
            serde_json::json!({
                "index": f.index, "name": f.name, "role": f.role, "hash": f.hash,
                "url": f.url, "previewOnly": f.preview_only,
            })
        })
        .collect();
    let value = serde_json::json!({
        "id": post.id,
        "service": post.service,
        "creator": { "id": post.creator_id, "name": creator.map(|c| c.name.clone()) },
        "title": post.title,
        "published": post.published,
        "added": post.added,
        "edited": post.edited,
        "tags": post.tags,
        "embed": post.embed,
        "url": post.url,
        "files": files,
    });
    format!("{}\n", serde_json::to_string_pretty(&value).unwrap())
}

pub(crate) fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// A post is a stranger's page: opened from the disk it shows its text and
/// pictures, and runs nothing. Nor does it open files: on Windows a picture at
/// `//server/share` would sign in to that server (`*` allows that, too).
const NO_SCRIPTS: &str = "default-src 'none'; img-src https: http: data:; media-src https: http: data:; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'";

fn content_html_document(post: &Post) -> String {
    // (Nor does it lead on to another page by itself.)
    static META: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<(meta\b)").unwrap());
    let title = escape_html(&post.title);
    let embed = post.embed.as_ref().map_or_else(String::new, |e| {
        let url = escape_html(&e.url);
        let name = escape_html(e.title.as_deref().unwrap_or(&e.url));
        format!("<p>Embedded: <a href=\"{url}\">{name}</a></p>\n")
    });
    format!(
        "<!doctype html>\n<html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"{NO_SCRIPTS}\"><title>{title}</title></head>\n<body>\n<h1>{title}</h1>\n<p><a href=\"{url}\">{url}</a></p>\n{embed}{body}\n</body></html>\n",
        url = escape_html(&post.url),
        body = META.replace_all(&post.content_html, "&lt;$1")
    )
}

fn content_text(post: &Post) -> String {
    let mut header = vec![post.title.clone()];
    if let Some(p) = &post.published {
        header.push(format!("Published: {p}"));
    }
    header.push(post.url.clone());
    if let Some(embed) = &post.embed {
        let title = embed.title.as_deref().map(|t| format!(" ({t})"));
        header.push(format!(
            "Embedded: {}{}",
            embed.url,
            title.unwrap_or_default()
        ));
    }
    let header: Vec<_> = header.into_iter().filter(|s| !s.is_empty()).collect();
    format!(
        "{}\n\n{}\n",
        header.join("\n"),
        html_to_text(&post.content_html)
    )
}

/// Whether reader apps show the file as a page of a comic.
fn is_page(file: &PostFile) -> bool {
    const PAGES: [&str; 8] = ["jpg", "jpeg", "jfif", "png", "gif", "webp", "avif", "bmp"];
    PAGES.contains(&file.ext.as_str())
}

pub const COMIC_INFO: &str = "ComicInfo.xml";

/// The details of a comic, as reader apps take them (ComicInfo 2.1). Its
/// parts have a fixed order. No number is given: the posts of a creator have
/// none, and by name they are in the order of their dates.
fn comic_info(post: &Post, creator: Option<&CreatorInfo>, pages: usize) -> String {
    let artist = creator.map_or(&post.creator_id, |c| &c.name);
    let date = parse_date(post.published.as_deref());
    let part =
        |f: fn(&chrono::DateTime<chrono::Utc>) -> u32| date.as_ref().map(f).map(|n| n.to_string());
    let title = [&post.title, &post.id].into_iter().find(|t| !t.is_empty());
    let tags: Vec<_> = post.tags.iter().map(|t| t.replace(',', " ")).collect();
    let details = [
        ("Title", title.cloned()),
        ("Series", Some(artist.clone())),
        ("Summary", Some(html_to_text(&post.content_html))),
        ("Year", date.map(|d| d.year().to_string())),
        ("Month", part(|d| d.month())),
        ("Day", part(|d| d.day())),
        ("Writer", Some(artist.clone())),
        ("Penciller", Some(artist.clone())),
        ("Tags", Some(tags.join(", "))),
        ("Web", Some(post.url.clone())),
        ("PageCount", Some(pages.to_string())),
    ];
    let mut xml = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ComicInfo>\n");
    for (name, value) in details {
        let value = value.unwrap_or_default();
        // (Most control characters have no place in XML at all.)
        let value = value.replace(|c: char| c.is_control() && c != '\n', "");
        if !value.is_empty() {
            xml += &format!("  <{name}>{}</{name}>\n", escape_html(&value));
        }
    }
    xml + "</ComicInfo>\n"
}

struct Planned {
    file: PostFile,
    path: String,
    entry_name: String,
    url: Option<String>,
    relay: bool,
    skip: Option<SkipReason>,
    fallback: bool,
}

fn plan_file(
    post: &Post,
    creator: Option<&CreatorInfo>,
    original: &PostFile,
    options: &JobOptions,
    known: &HashSet<String>,
    now_ms: i64,
) -> Planned {
    let mut file = original.clone();
    let mut url = file.url.clone();
    let mut relay = false;
    let mut skip = None;
    let mut fallback = false;

    if options.mode == DownloadMode::Thumbnails {
        url = file.thumbnail_url.clone();
        file = preview_file(&file);
        fallback = true;
    } else if file.preview_only {
        match options.preview_only {
            // (Its address would be of no use for long.)
            _ if options.mode == DownloadMode::Links => skip = Some(SkipReason::PreviewOnly),
            PreviewOnlyAction::Relay => {
                relay = true;
                url = file.temp_url.clone();
            }
            PreviewOnlyAction::Thumbnail if file.thumbnail_url.is_some() => {
                url = file.thumbnail_url.clone();
                file = preview_file(&file);
                fallback = true;
            }
            _ => skip = Some(SkipReason::PreviewOnly),
        }
    }
    // (A comic with pages missing is none, so those saved elsewhere count
    // as well; they are taken from there.)
    let page = options.mode == DownloadMode::Cbz && is_page(&file);
    if skip.is_none() && options.skip_downloaded && !fallback && !page {
        if let Some(hash) = &file.hash {
            if known.contains(hash) {
                skip = Some(SkipReason::Duplicate);
            }
        }
    }
    let ctx = cleaned_context(post, creator, Some(&file), options, now_ms);
    let path = build_file_path(&options.folder_template, &options.file_template, &ctx);
    let entry_name = if page {
        // Readers sort by name. (Few know the ending jfif.)
        let ext = if file.ext == "jfif" { "jpg" } else { &file.ext };
        format!("{:04}.{ext}", file.index)
    } else {
        build_file_path("", &options.file_template, &ctx)
    };
    Planned {
        file,
        path,
        entry_name,
        url,
        relay,
        skip,
        fallback,
    }
}

fn base_item(post: &Post, id: String, label: String, path: String, kind: ItemKind) -> Item {
    let post = PostRef {
        service: post.service.clone(),
        creator_id: post.creator_id.clone(),
        post_id: post.id.clone(),
    };
    new_item(post, id, label, path, kind)
}

fn new_item(post: PostRef, id: String, label: String, path: String, kind: ItemKind) -> Item {
    Item {
        id,
        post,
        label,
        path,
        target: None,
        status: ItemStatus::Pending,
        attempts: 0,
        bytes: 0,
        total_bytes: 0,
        error: None,
        skip_reason: None,
        not_before: None,
        fallback: false,
        waits: 0,
        failed_at: None,
        auto_retries: 0,
        hopeless: false,
        passwords: Vec::new(),
        force: false,
        date: None,
        sizes: None,
        shared: Shared::default(),
        unpack: Vec::new(),
        to_unpack: None,
        kind,
    }
}

fn file_item(post: &Post, p: &Planned) -> Item {
    let mut item = base_item(
        post,
        format!("{}:{}", post.id, p.file.index),
        p.file.name.clone(),
        p.path.clone(),
        ItemKind::File {
            source: FileSource {
                url: p.url.clone(),
                relay: p.relay,
                path: p.file.path.clone(),
                name: p.file.name.clone(),
                thumbnail: if p.fallback {
                    None
                } else {
                    p.file.thumbnail_url.clone()
                },
            },
            hash: if p.fallback {
                None
            } else {
                p.file.hash.clone()
            },
            category: p.file.category,
        },
    );
    item.fallback = p.fallback;
    if let Some(skip) = p.skip {
        item.status = ItemStatus::Skipped;
        item.skip_reason = Some(skip);
    }
    item
}

/// The names a file of this post can be saved under when files of other
/// posts have those before.
pub fn other_names(path: &str, service: &str, id: &str) -> [String; 2] {
    [id.to_string(), format!("{service} {id}")].map(|who| {
        let who = crate::naming::sanitize::sanitize_segment(&who, "post");
        add_to_name(path, &format!(" [{who}]"))
    })
}

/// Adds something to the name of a file, before its extension:
/// `A/b.png` and ` (1)` give `A/b (1).png`.
pub fn add_to_name(path: &str, what: &str) -> String {
    let name = path.rfind('/').map_or(0, |i| i + 1);
    match path[name..].rfind('.') {
        Some(dot) if dot > 0 => {
            let (stem, ext) = path.split_at(name + dot);
            format!("{stem}{what}{ext}")
        }
        _ => format!("{path}{what}"),
    }
}

/// The name for a file of a post, numbered when another file of the post has
/// it. The same content twice keeps one name: it is one file.
fn free_name<'a>(
    path: &str,
    hash: Option<&'a str>,
    names: &mut HashMap<String, Option<&'a str>>,
) -> String {
    let mut name = path.to_string();
    let mut n = 0;
    loop {
        match names.get(&name.to_lowercase()) {
            Some(other) if other.is_none() || *other != hash => {
                n += 1;
                name = add_to_name(path, &format!(" ({n})"));
            }
            _ => break,
        }
    }
    names.insert(name.to_lowercase(), hash);
    name
}

/// Turns one post into download items: a file item per file (or a single ZIP
/// item holding them), plus the post text and metadata when asked for.
///
/// `file_indexes` is an explicit user selection and wins over the category
/// filter; without it the job's categories decide.
pub fn plan_post(
    post: &Post,
    creator: Option<&CreatorInfo>,
    options: &JobOptions,
    file_indexes: Option<&[u32]>,
    known: &HashSet<String>,
    now_ms: i64,
) -> Vec<Item> {
    let texts = HashSet::new();
    plan_known(post, creator, options, file_indexes, known, &texts, now_ms)
}

/// `plan_post` for a post that has these kinds of text already (see
/// `Store::texts_of`), wherever they are now: where all its files are there,
/// too, those are not saved again.
pub fn plan_known(
    post: &Post,
    creator: Option<&CreatorInfo>,
    options: &JobOptions,
    file_indexes: Option<&[u32]>,
    known: &HashSet<String>,
    texts: &HashSet<String>,
    now_ms: i64,
) -> Vec<Item> {
    let mut items = plan_items(post, creator, options, file_indexes, known, texts, now_ms);
    let sizes = options.filter.sizes().filter(|_| file_indexes.is_none());
    for item in &mut items {
        item.date = date_of(post, options);
        item.sizes = match item.kind {
            // The sizes are about the files behind a link, unless those were
            // picked by hand: which of the post's own were says nothing.
            ItemKind::External { .. } => options
                .filter
                .sizes()
                .filter(|_| item.shared.pick.is_none()),
            _ => sizes.filter(|_| !item.fallback),
        };
    }
    items
}

/// The date the files of a post get, when they are to have the post's.
fn date_of(post: &Post, options: &JobOptions) -> Option<i64> {
    let at = parse_date(post.published.as_deref()).filter(|_| options.post_dates)?;
    Some(at.timestamp_millis()).filter(|ms| *ms > 0)
}

/// What tells a file of a post from others: its content, or where it is. One
/// the site has only as a preview goes by the same content as the full one an
/// older version can still have, and does not stand for it.
fn file_mark(file: &PostFile) -> String {
    // (One that is there for some weeks only has no more than a name.)
    let place = Some(&file.path).filter(|p| !p.is_empty());
    let mark = file.hash.as_ref().or(place).unwrap_or(&file.name);
    if file.preview_only {
        format!("preview:{mark}")
    } else {
        mark.clone()
    }
}

/// What tells the text of a post (with its title) from another.
fn text_mark(post: &Post) -> String {
    let text = format!("{}\n{}", post.title, html_to_text(&post.content_html));
    format!("text:{}", hex::encode(Sha256::digest(text.as_bytes())))
}

/// Which kind of text (see `TEXT_KINDS`) is saved under this name.
fn text_kind(name: &str) -> Option<&'static str> {
    match name {
        "content.txt" => Some("text"),
        "content.html" => Some("html"),
        "post.json" => Some("metadata"),
        "links.txt" => Some("links"),
        _ => None,
    }
}

/// The kinds of text an item saves with its post: an archive several.
pub fn texts_of(item: &Item) -> Vec<&'static str> {
    match &item.kind {
        ItemKind::Comments { .. } => vec!["comments"],
        ItemKind::External { .. } | ItemKind::Browser { .. } => vec!["outside"],
        ItemKind::Zip { entries, .. } => {
            let texts = entries.iter().filter(|e| e.text.is_some());
            texts.filter_map(|e| text_kind(&e.name)).collect()
        }
        // (Those of an older version are not the post's.)
        ItemKind::Text { .. } if !item.id.contains(":older:") => {
            let name = item.id.rsplit(':').next();
            name.and_then(text_kind).into_iter().collect()
        }
        _ => Vec::new(),
    }
}

/// The files older versions of a post had and the newer ones have not, and
/// their texts, each version in a folder beside the list of them. Returns
/// that list and the items.
pub fn plan_older(
    item: &Item,
    older: &[Older],
    creator: Option<&CreatorInfo>,
    options: &JobOptions,
    known: &HashSet<String>,
    now_ms: i64,
) -> (String, Vec<Item>) {
    let ItemKind::Older { title, url, now } = &item.kind else {
        return Default::default();
    };
    let mut seen: HashSet<String> = now.iter().cloned().collect();
    let base = item.path.rfind('/').map_or("", |slash| &item.path[..slash]);
    let matcher = options.filter.matcher();
    let mut list = format!(
        "{title}\n{url}\n\nOlder versions of this post: {}\n",
        older.len()
    );
    // The post's page has links only for the files it has now, and one of them
    // can have the name of an old one: these files are never asked for there.
    let options = &JobOptions {
        preview_only: match options.preview_only {
            PreviewOnlyAction::Relay if options.thumbnail_fallback => PreviewOnlyAction::Thumbnail,
            PreviewOnlyAction::Relay => PreviewOnlyAction::Skip,
            chosen => chosen,
        },
        ..options.clone()
    };
    let mut items = Vec::new();
    for Older { id, post } in older {
        let day = [&post.edited, &post.published, &post.added];
        let day = day.into_iter().flatten().next();
        let day = parse_date(day.map(String::as_str)).map(|d| d.format("%Y-%m-%d ").to_string());
        let name = sanitize_segment(&format!("{}({id})", day.unwrap_or_default()), "version");
        let folder = format!("{base}/{name}");
        list.push_str(&format!("\n{name}\n  {}\n", post.title));
        let start = items.len();
        let mut names = HashMap::new();
        for file in &post.files {
            let full = file.hash.as_ref().is_some_and(|h| seen.contains(h));
            let fresh = seen.insert(file_mark(file)) && !full;
            let wanted = options.categories.contains(&file.category)
                && matcher.accepts_file(file)
                && options.wants(file);
            let state = if fresh {
                ""
            } else {
                " (also in a newer version)"
            };
            list.push_str(&format!("  - {}{state}\n", file.name));
            if !fresh || !wanted {
                continue;
            }
            let mut planned = plan_file(post, creator, file, options, known, now_ms);
            let path = format!("{folder}/{}", planned.entry_name);
            planned.path = free_name(&path, file.hash.as_deref(), &mut names);
            let mut found = file_item(post, &planned);
            found.id = format!("{}:older:{id}:{}", post.id, file.index);
            found.sizes = options.filter.sizes().filter(|_| !found.fallback);
            items.push(found);
        }
        let has_text = !html_to_text(&post.content_html).is_empty();
        if has_text && seen.insert(text_mark(post)) {
            for (name, text) in post_texts(post, options.save_content) {
                items.push(base_item(
                    post,
                    format!("{}:older:{id}:{name}", post.id),
                    name.to_string(),
                    format!("{folder}/{name}"),
                    ItemKind::Text { text },
                ));
            }
        }
        for new in &mut items[start..] {
            // They belong to the post the list is for, whatever the site
            // says in the old version.
            new.post = item.post.clone();
            new.date = date_of(post, options).or(item.date);
            new.passwords = item.passwords.clone();
            new.force = item.force;
        }
    }
    (list, items)
}

/// The text of a post in the formats asked for.
fn post_texts(post: &Post, format: ContentFormat) -> Vec<(&'static str, String)> {
    let mut texts = Vec::new();
    if matches!(format, ContentFormat::Txt | ContentFormat::Both) {
        texts.push(("content.txt", content_text(post)));
    }
    if matches!(format, ContentFormat::Html | ContentFormat::Both) {
        texts.push(("content.html", content_html_document(post)));
    }
    texts
}

fn plan_items(
    post: &Post,
    creator: Option<&CreatorInfo>,
    options: &JobOptions,
    file_indexes: Option<&[u32]>,
    known: &HashSet<String>,
    saved_texts: &HashSet<String>,
    now_ms: i64,
) -> Vec<Item> {
    let chosen: Vec<&PostFile> = match file_indexes {
        Some(indexes) => post
            .files
            .iter()
            .filter(|f| indexes.contains(&f.index) && options.wants(f))
            .collect(),
        None => {
            let matcher = options.filter.matcher();
            post.files
                .iter()
                .filter(|f| options.categories.contains(&f.category) && matcher.accepts_file(f))
                .filter(|f| options.wants(f))
                .collect()
        }
    };
    let thumbnails = options.mode == DownloadMode::Thumbnails;
    // Named with all files of the post in mind: which of two with the same
    // name gets a number does not depend on which are downloaded now.
    let mut names = HashMap::new();
    let planned: Vec<Planned> = post
        .files
        .iter()
        .filter(|f| !thumbnails || f.thumbnail_url.is_some())
        .map(|f| {
            let mut planned = plan_file(post, creator, f, options, known, now_ms);
            planned.path = free_name(&planned.path, f.hash.as_deref(), &mut names);
            planned
        })
        .filter(|p| chosen.iter().any(|f| f.index == p.file.index))
        .collect();
    let folder_ctx = cleaned_context(post, creator, None, options, now_ms);
    let folder = build_folder_path(&options.folder_template, &folder_ctx);
    let in_folder = |name: &str| {
        if folder.is_empty() {
            name.to_string()
        } else {
            format!("{folder}/{name}")
        }
    };

    let mut texts: Vec<(&str, String)> = Vec::new();
    let already_saved = !planned.is_empty()
        && planned
            .iter()
            .all(|p| p.skip == Some(SkipReason::Duplicate));
    // When posts share a folder (no post-specific part in the template),
    // each post's text gets its id in the name so they do not collide.
    let shared_folder = !per_post_folder(&options.folder_template);
    // The id goes into a file name here, so it is cleaned like one: an id
    // such as `../x` must not lead out of the download folder.
    let safe_id = sanitize_segment(&post.id, "post");
    let wanted = |kind: &str| !already_saved || !saved_texts.contains(kind);
    // (A post can be nothing but a video from elsewhere.)
    let has_content = post.embed.is_some() || !html_to_text(&post.content_html).is_empty();
    // The thumbnail mode always keeps the description, like KemonoDownloader's.
    let content = if thumbnails && options.save_content == ContentFormat::None {
        ContentFormat::Txt
    } else {
        options.save_content
    };
    if has_content {
        texts = post_texts(post, content);
        texts.retain(|(name, _)| text_kind(name).is_some_and(wanted));
    }
    if options.save_metadata && wanted("metadata") {
        texts.push(("post.json", metadata_json(post, creator)));
    }
    if options.save_links && options.mode != DownloadMode::Links && wanted("links") {
        if let Some(text) = links_text(&post.title, &post.url, &post.links, &post.passwords) {
            texts.push(("links.txt", text));
        }
    }
    let text_item = |name: &str, text: &String| {
        let file = if shared_folder {
            format!("{safe_id}_{name}")
        } else {
            name.to_string()
        };
        base_item(
            post,
            format!("{}:{name}", post.id),
            file.clone(),
            in_folder(&file),
            ItemKind::Text { text: text.clone() },
        )
    };

    // Where the archive of the post goes, without its ending.
    let archive = options.mode.archive().map(|_| {
        let path = build_archive_path(
            &options.folder_template,
            &options.archive_template,
            &folder_ctx,
        );
        path.trim_end_matches(".zip").to_string()
    });

    // Comments are fetched when the item runs; next to an archive.
    let comments = (options.save_comments && wanted("comments")).then(|| {
        let path = if let Some(archive) = &archive {
            sanitize_path(&format!("{archive} - comments.txt"))
        } else if shared_folder {
            in_folder(&format!("{safe_id}_comments.txt"))
        } else {
            in_folder("comments.txt")
        };
        let label = path
            .rsplit('/')
            .next()
            .unwrap_or("comments.txt")
            .to_string();
        base_item(
            post,
            format!("{}:comments", post.id),
            label,
            path,
            ItemKind::Comments {
                title: post.title.clone(),
                url: post.url.clone(),
            },
        )
    });

    // Older versions are looked up when the item runs, too, and lie in a
    // folder of their own: next to the archive in ZIP mode. Also when all of
    // the post is there already: this may be new to it.
    let older = (options.save_older && !thumbnails && post.may_have_older()).then(|| {
        // (Cleaned once more, a long name would become that of another folder.)
        let folder = if let Some(archive) = &archive {
            sanitize_path(&format!("{archive} - older versions"))
        } else if shared_folder {
            in_folder(&format!("{safe_id}_older versions"))
        } else {
            in_folder("Older versions")
        };
        let marks = post.files.iter().map(file_mark);
        let mut item = base_item(
            post,
            format!("{}:older", post.id),
            "versions.txt".into(),
            format!("{folder}/versions.txt"),
            ItemKind::Older {
                title: post.title.clone(),
                url: post.url.clone(),
                now: marks.chain([text_mark(post)]).collect(),
            },
        );
        item.passwords = post.passwords.clone();
        item
    });

    // Files the post shares on Mega, Google Drive and other hosts.
    let mut outside: Vec<Item> = Vec::new();
    if options.download_links && wanted("outside") {
        let base = if let Some(archive) = &archive {
            sanitize_path(&format!("{archive} - links"))
        } else {
            in_folder("Links")
        };
        let hosts: Vec<Option<crate::hosts::Host>> =
            post.links.iter().map(|l| crate::hosts::detect(l)).collect();
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let asked = |link: &String| {
            options
                .only_links
                .as_ref()
                .is_none_or(|only| only.contains(link))
        };
        for (n, link) in post.links.iter().enumerate() {
            let Some(host) = hosts[n] else {
                if asked(link) {
                    let mut item = base_item(
                        post,
                        format!("{}:link:{n}", post.id),
                        short_link(link),
                        in_folder("links.txt"),
                        ItemKind::Browser { url: link.clone() },
                    );
                    item.status = ItemStatus::Skipped;
                    item.skip_reason = Some(SkipReason::Browser);
                    outside.push(item);
                }
                continue;
            };
            // Several links of one host each get a folder of their own: two
            // shares with a file of the same name would otherwise write into
            // one file (at the same time, as links download side by side).
            let of_host = hosts.iter().filter(|h| **h == Some(host)).count();
            let k = seen.entry(host.name()).or_default();
            *k += 1;
            let folder = if of_host > 1 {
                format!("{base}/{}/{k}", host.name())
            } else {
                format!("{base}/{}", host.name())
            };
            // (Its folder is the same as with all the links of the post.)
            if !asked(link) {
                continue;
            }
            let mut item = base_item(
                post,
                format!("{}:link:{n}", post.id),
                format!("{}: {}", host.name(), short_link(link)),
                folder,
                ItemKind::External {
                    url: link.clone(),
                    host,
                },
            );
            item.passwords = post.passwords.clone();
            item.shared = shared_of(link, options);
            outside.push(item);
        }
    }

    let (Some(archive), Some(ending)) = (archive, options.mode.archive()) else {
        let mut items: Vec<Item> = planned.iter().map(|p| file_item(post, p)).collect();
        for item in items.iter_mut() {
            item.passwords = post.passwords.clone();
        }
        items.extend(texts.iter().map(|(n, t)| text_item(n, t)));
        items.extend(comments);
        items.extend(older);
        items.extend(outside);
        return items;
    };

    // One archive per post. Skipped files are still listed so the job report
    // can say why they are missing; videos may go alongside, and what is no
    // page of a comic does.
    let comic = options.mode == DownloadMode::Cbz;
    let mut items = Vec::new();
    let mut entries = Vec::new();
    for p in &planned {
        let separate = if comic {
            !is_page(&p.file)
        } else {
            options.zip_videos_separately && p.file.category == FileCategory::Video
        };
        if p.skip.is_some() || separate {
            items.push(file_item(post, p));
            continue;
        }
        entries.push(ZipEntry {
            name: p.entry_name.clone(),
            source: Some(FileSource {
                url: p.url.clone(),
                relay: p.relay,
                path: p.file.path.clone(),
                name: p.file.name.clone(),
                thumbnail: if p.fallback {
                    None
                } else {
                    p.file.thumbnail_url.clone()
                },
            }),
            text: None,
            hash: if p.fallback {
                None
            } else {
                p.file.hash.clone()
            },
            category: p.file.category,
            fetched: false,
            failed: false,
            preview: p.fallback,
        });
    }
    if entries.iter().any(|e| e.source.is_some()) {
        if comic {
            texts.push((COMIC_INFO, comic_info(post, creator, entries.len())));
        }
        for (name, text) in &texts {
            entries.push(ZipEntry {
                name: name.to_string(),
                source: None,
                text: Some(text.clone()),
                hash: None,
                category: FileCategory::Text,
                fetched: true,
                failed: false,
                preview: false,
            });
        }
        let archive = format!("{archive}{ending}");
        let label = archive
            .rsplit('/')
            .next()
            .unwrap_or("archive.zip")
            .to_string();
        items.insert(
            0,
            base_item(
                post,
                format!("{}:zip", post.id),
                label,
                archive,
                ItemKind::Zip { entries, parts: 0 },
            ),
        );
    } else {
        // Nothing binary left to archive: save the texts as plain files instead.
        items.extend(texts.iter().map(|(n, t)| text_item(n, t)));
    }
    items.extend(comments);
    items.extend(older);
    items.extend(outside);
    items
}

/// What was said of this link when its download was asked for.
fn shared_of(link: &str, options: &JobOptions) -> Shared {
    let opened = options.opened_link.clone();
    Shared {
        pick: options.link_files.clone(),
        unlocked: opened.filter(|_| crate::hosts::mega::is_locked(link)),
        ..Shared::default()
    }
}

/// The item of a shared link that is downloaded by itself, into a folder of
/// its own named after the share. None for a link the app cannot download.
pub fn link_item(url: &str, title: Option<&str>, options: &JobOptions) -> Option<Item> {
    let host = crate::hosts::detect(url)?;
    let id = hex::encode(&Sha256::digest(url.as_bytes())[..8]);
    // Without a name of its own: the end of its address.
    let end = plain_link(url);
    let end = end
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let name = title
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or(end);
    let name = sanitize_segment(name, &id);
    let kind = ItemKind::External {
        url: url.to_string(),
        host,
    };
    let post = PostRef {
        service: LINK_SERVICE.into(),
        creator_id: host.name().into(),
        post_id: id,
    };
    let label = format!("{}: {}", host.name(), short_link(url));
    let path = format!("Links/{}/{name}", host.name());
    let mut item = new_item(post, "link".into(), label, path, kind);
    item.shared = shared_of(url, options);
    item.sizes = options
        .filter
        .sizes()
        .filter(|_| item.shared.pick.is_none());
    Some(item)
}

/// A link without what may be a key or a password: its query, what follows
/// `#`, and who signs in. Of what is no link nothing is told apart.
fn plain_link(link: &str) -> String {
    if !Url::parse(link).is_ok_and(|url| url.has_host()) {
        return "link".into();
    }
    let rest = link.split(['?', '#']).next().unwrap_or_default();
    let rest = rest.split_once("://").map_or(rest, |(_, rest)| rest);
    let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = host.rsplit('@').next().unwrap_or(host);
    format!("{host}{path}")
}

/// `mega.nz/folder/AbCd...` for labels and titles.
pub fn short_link(link: &str) -> String {
    let rest = plain_link(link);
    let rest = rest.trim_start_matches("www.");
    if rest.chars().count() > 48 {
        format!("{}...", rest.chars().take(46).collect::<String>())
    } else {
        rest.to_string()
    }
}

/// The folder a creator's own files go in: the folder template up to the
/// first part that belongs to a single post.
pub fn creator_folder(options: &JobOptions, creator: &CreatorInfo, now_ms: i64) -> String {
    let shared: Vec<&str> = options
        .folder_template
        .split('/')
        .take_while(|segment| !per_post_folder(segment))
        .collect();
    let ctx = NameContext {
        service: creator.service.clone(),
        creator_id: creator.id.clone(),
        creator_name: creator.name.clone(),
        now_ms: Some(now_ms),
        ..Default::default()
    };
    build_folder_path(&shared.join("/"), &ctx)
}

/// Takes the addresses of a post's files into the job's list of them, and its
/// links to other hosts into a second one, with the passwords it mentions.
/// What is left are the files that are not in a list, to say why.
pub fn list_links(job: &mut Job, post: &Post, mut items: Vec<Item>, now_ms: i64) -> Vec<Item> {
    let mut found = Vec::new();
    items.retain(|i| match &i.kind {
        ItemKind::File { source, .. } if i.status == ItemStatus::Pending => {
            found.extend(source.url.clone());
            false
        }
        _ => true,
    });
    add_to_list(job, post, ("job:links", "file links.txt"), found, now_ms);

    if !job.options.save_links {
        return items;
    }
    const OUTSIDE: &str = "job:outside";
    let listed = job.items.iter().find_map(|i| match &i.kind {
        ItemKind::Links { urls } if i.id == OUTSIDE => Some(urls),
        _ => None,
    });
    // Creators often repeat a link under every post: the first one counts.
    let is_new = |link: &&String| {
        let mut lines = listed.into_iter().flatten().flat_map(|text| text.lines());
        !lines.any(|line| line == link.as_str())
    };
    let links: Vec<String> = post.links.iter().filter(is_new).cloned().collect();
    let text = links_text(&post.title, &post.url, &links, &post.passwords);
    let texts = text.into_iter().collect();
    add_to_list(job, post, (OUTSIDE, "outside links.txt"), texts, now_ms);
    items
}

/// Adds lines to one of the job's lists, which is made with the first ones.
fn add_to_list(
    job: &mut Job,
    post: &Post,
    (id, file): (&str, &str),
    mut lines: Vec<String>,
    now_ms: i64,
) {
    let at = job.items.iter().position(|i| i.id == id);
    // (A list that is there is no longer that of its first post, also when
    // this one adds nothing.)
    if at.is_none() && lines.is_empty() {
        return;
    }
    let name = if job.post_count == 0 && !post.title.is_empty() {
        let title = sanitize_segment(&post.title, "post");
        format!("{title} - {file}")
    } else {
        file.to_string()
    };
    let mut list = match at {
        Some(at) => job.items.remove(at),
        None => {
            let kind = ItemKind::Links { urls: Vec::new() };
            let mut list = base_item(post, id.into(), String::new(), String::new(), kind);
            // It is no part of a single post.
            list.post.post_id = String::new();
            list
        }
    };
    if let ItemKind::Links { urls } = &mut list.kind {
        urls.append(&mut lines);
    }
    // With files of several creators it is in none of their folders.
    let one = (&list.post.service, &list.post.creator_id) == (&post.service, &post.creator_id);
    if !one {
        list.post.creator_id = String::new();
    }
    let creator = job.creator.as_ref().filter(|_| one);
    let folder = creator.map(|c| creator_folder(&job.options, c, now_ms));
    let path = format!("{}/{name}", folder.unwrap_or_default());
    list.path = sanitize_path(path.trim_start_matches('/'));
    list.label = name;
    job.items.push(list);
}

/// The item that saves a creator's announcements.
pub fn announcements_item(options: &JobOptions, creator: &CreatorInfo, now_ms: i64) -> Item {
    let folder = creator_folder(options, creator, now_ms);
    let path = if folder.is_empty() {
        "announcements.txt".to_string()
    } else {
        sanitize_path(&format!("{folder}/announcements.txt"))
    };
    Item {
        id: "creator:announcements".into(),
        post: PostRef {
            service: creator.service.clone(),
            creator_id: creator.id.clone(),
            post_id: String::new(),
        },
        label: "announcements.txt".into(),
        path,
        target: None,
        status: ItemStatus::Pending,
        attempts: 0,
        bytes: 0,
        total_bytes: 0,
        error: None,
        skip_reason: None,
        not_before: None,
        fallback: false,
        waits: 0,
        failed_at: None,
        auto_retries: 0,
        hopeless: false,
        passwords: Vec::new(),
        force: false,
        date: None,
        sizes: None,
        shared: Shared::default(),
        unpack: Vec::new(),
        to_unpack: None,
        kind: ItemKind::Announcements {
            name: creator.name.clone(),
        },
    }
}

/// The text of a comments file, replies indented under their parent.
pub fn comments_text(
    title: &str,
    url: &str,
    comments: &[crate::pawchive::types::Comment],
) -> String {
    use std::collections::HashMap;
    let id_of = |v: &Option<serde_json::Value>| match v {
        Some(serde_json::Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(serde_json::Value::Number(n)) => Some(n.to_string()),
        _ => None,
    };
    // Each comment once: the site may list one twice, and replies are
    // looked up by id, so a repeated id would print its replies again for
    // every copy, level after level.
    let mut unique = std::collections::HashSet::new();
    let comments: Vec<&crate::pawchive::types::Comment> = comments
        .iter()
        .filter(|c| unique.insert(c.id.as_str()))
        .collect();
    let mut children: HashMap<String, Vec<usize>> = HashMap::new();
    let mut roots = Vec::new();
    let ids: std::collections::HashSet<&str> = comments.iter().map(|c| c.id.as_str()).collect();
    for (i, c) in comments.iter().enumerate() {
        match id_of(&c.parent_id).filter(|p| ids.contains(p.as_str()) && *p != c.id) {
            Some(parent) => children.entry(parent).or_default().push(i),
            None => roots.push(i),
        }
    }
    let mut out = format!("Comments on {title}\n{url}\n");
    fn write(
        out: &mut String,
        comments: &[&crate::pawchive::types::Comment],
        children: &HashMap<String, Vec<usize>>,
        written: &mut [bool],
        i: usize,
        depth: usize,
    ) {
        if depth > 20 || written[i] {
            return;
        }
        written[i] = true;
        let c = &comments[i];
        let pad = "    ".repeat(depth);
        let who = c.commenter_name.as_deref().unwrap_or("Anonymous");
        let when = c.published.as_deref().unwrap_or("").replace('T', " ");
        // (To the second: some sites say it to the millionth.)
        let when = when.split('.').next().unwrap_or_default();
        out.push_str(&format!("\n{pad}{who}  {when}\n"));
        for line in html_to_text(c.content.as_deref().unwrap_or("")).lines() {
            out.push_str(&format!("{pad}{line}\n"));
        }
        for &child in children.get(&c.id).into_iter().flatten() {
            write(out, comments, children, written, child, depth + 1);
        }
    }
    let mut written = vec![false; comments.len()];
    for i in roots {
        write(&mut out, &comments, &children, &mut written, i, 0);
    }
    // Replies to each other in a loop have no first comment: they are
    // written after the rest instead of left out.
    for i in 0..comments.len() {
        write(&mut out, &comments, &children, &mut written, i, 0);
    }
    out
}

/// The text of an announcements file, newest first.
pub fn announcements_text(name: &str, list: &[crate::pawchive::types::Announcement]) -> String {
    let mut out = format!("Announcements by {name}\n");
    for a in list {
        let when = a
            .published
            .as_deref()
            .or(a.added.as_deref())
            .unwrap_or("")
            .replace('T', " ");
        out.push_str(&format!("\n{when}\n"));
        out.push_str(html_to_text(a.content.as_deref().unwrap_or("")).trim());
        out.push_str("\n\n----\n");
    }
    out
}

/// Whether a folder template gives each post a folder of its own.
pub fn per_post_folder(template: &str) -> bool {
    static POST: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\{(post_id|title|published|added)").unwrap()
    });
    POST.is_match(template)
}

/// Hashes of every file a set of posts would download (for duplicate checks).
pub fn hashes_of<'a>(posts: impl IntoIterator<Item = &'a Post>) -> Vec<String> {
    let mut seen = HashSet::new();
    posts
        .into_iter()
        .flat_map(|p| p.files.iter().filter_map(|f| f.hash.clone()))
        .filter(|h| seen.insert(h.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pawchive::normalize::normalize_post;
    use crate::settings::Settings;

    fn post() -> Post {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        normalize_post(serde_json::from_value(serde_json::json!({
            "id": "1", "user": "9", "service": "patreon", "title": "T", "published": "2026-01-02T00:00:00",
            "content": "<p>Body</p>",
            "file": {"name": "a.png", "path": format!("/aa/aa/{a}.png"), "server": "https://n1.pawchive.pw"},
            "attachments": [
                {"name": "v.mp4", "path": format!("/bb/bb/{b}.mp4"), "server": "https://n1.pawchive.pw"},
                {"name": "p.jpg", "path": format!("/cc/cc/{}.jpg", "c".repeat(64)), "preview_only": true}
            ]
        })).unwrap())
    }

    fn options(f: impl FnOnce(&mut Settings)) -> JobOptions {
        let mut s = Settings {
            download_dir: "/dl".into(),
            ..Default::default()
        };
        f(&mut s);
        JobOptions::from_settings(&s, &JobOverrides::default())
    }

    #[test]
    fn plans_individual_files_and_text() {
        let items = plan_post(&post(), None, &options(|_| {}), None, &HashSet::new(), 0);
        assert_eq!(items.len(), 4);
        assert_eq!(
            items[0].path,
            "Pawchive/9 (patreon)/2026-01-02 T [1]/01_a.png"
        );
        match &items[2].kind {
            ItemKind::File { source, .. } => {
                assert!(source.relay);
                assert!(source.url.is_none());
            }
            _ => panic!(),
        }
        assert_eq!(items[3].label, "content.txt");
        assert!(matches!(&items[3].kind, ItemKind::Text { text } if text.contains("Body")));
    }

    #[test]
    fn a_size_never_leaves_out_the_preview_of_an_older_version() {
        let opts = options(|s| {
            s.thumbnail_fallback = true;
            s.filter.min_size_kb = 9;
        });
        let mut item = plan_post(&post(), None, &opts, None, &HashSet::new(), 0).remove(0);
        item.kind = ItemKind::Older {
            title: "T".into(),
            url: "u".into(),
            now: vec![],
        };
        let older = Older {
            id: "4".into(),
            post: post(),
        };
        // Nor is such a file looked for on the page of the post as it is now.
        for (action, thumbnails, skipped) in [
            (
                PreviewOnlyAction::Relay,
                false,
                Some(SkipReason::PreviewOnly),
            ),
            (PreviewOnlyAction::Skip, true, Some(SkipReason::PreviewOnly)),
            (PreviewOnlyAction::Thumbnail, false, None),
        ] {
            let opts = options(|s| {
                s.preview_only = action;
                s.thumbnail_fallback = thumbnails;
            });
            let older = older.clone();
            let (_, items) = plan_older(&item, &[older], None, &opts, &HashSet::new(), 0);
            assert_eq!(items[2].skip_reason, skipped);
            assert!(items.iter().all(|i| !i.is_temporary()));
        }
        let (_, items) = plan_older(&item, &[older], None, &opts, &HashSet::new(), 0);
        let sized: Vec<(bool, bool)> = items
            .iter()
            .filter(|i| matches!(i.kind, ItemKind::File { .. }))
            .map(|i| (i.fallback, i.sizes.is_some()))
            .collect();
        assert_eq!(sized, [(false, true), (false, true), (true, false)]);
    }

    #[test]
    fn skips_known_files_and_previews() {
        let known: HashSet<String> = ["a".repeat(64), "b".repeat(64)].into_iter().collect();
        let opts = options(|s| s.preview_only = crate::settings::PreviewOnlyAction::Skip);
        let items = plan_post(&post(), None, &opts, None, &known, 0);
        assert_eq!(items[0].skip_reason, Some(SkipReason::Duplicate));
        assert_eq!(items[2].skip_reason, Some(SkipReason::PreviewOnly));
        let opts = options(|s| s.preview_only = crate::settings::PreviewOnlyAction::Thumbnail);
        let items = plan_post(&post(), None, &opts, Some(&[3]), &HashSet::new(), 0);
        assert_eq!(items[0].label, "p_preview.jpg");
        assert!(items[0].fallback);
    }

    #[test]
    fn plans_one_archive_per_post() {
        let opts = options(|s| {
            s.download_mode = DownloadMode::Zip;
            s.zip_videos_separately = true;
            s.save_metadata = true;
        });
        let creator = CreatorInfo {
            service: "patreon".into(),
            id: "9".into(),
            name: "Cat".into(),
        };
        let items = plan_post(&post(), Some(&creator), &opts, None, &HashSet::new(), 0);
        assert_eq!(items.len(), 2);
        assert_eq!(
            items[0].path,
            "Pawchive/Cat (patreon)/Cat - 2026-01-02 T [1].zip"
        );
        match &items[0].kind {
            ItemKind::Zip { entries, .. } => {
                let names: Vec<_> = entries.iter().map(|e| e.name.as_str()).collect();
                assert_eq!(names, ["01_a.png", "03_p.jpg", "content.txt", "post.json"]);
            }
            _ => panic!(),
        }
        assert_eq!(items[1].label, "v.mp4");
    }

    #[test]
    fn names_text_files_by_post_when_posts_share_a_folder() {
        let opts = options(|s| s.folder_template = "Pawchive/{creator}".into());
        let items = plan_post(&post(), None, &opts, None, &HashSet::new(), 0);
        let text = items.iter().find(|i| i.kind_name() == "text").unwrap();
        assert_eq!(text.path, "Pawchive/9/1_content.txt");
        assert!(per_post_folder("x/{published:YYYY} y"));
        assert!(!per_post_folder("Pawchive/{creator} ({service})"));
    }

    /// Two files of one post with the same name are both saved, under names
    /// that stay the same when only one of them is wanted.
    #[test]
    fn files_of_one_name_in_a_post_are_numbered() {
        let mut p = post();
        p.links = vec!["https://mega.nz/folder/abc#key".into()];
        p.files.truncate(1);
        for (n, hash) in [(2, "b"), (3, "a"), (4, "c")] {
            let mut f = p.files[0].clone();
            f.index = n;
            f.name = "A.png".into();
            f.hash = Some(hash.repeat(64));
            p.files.push(f);
        }
        let mut opts = options(|s| {
            s.file_template = "{filename}".into();
            s.folder_template = "All".into();
            s.save_content = ContentFormat::None;
            s.save_links = false;
        });
        opts.download_links = true;
        let paths = |indexes: Option<&[u32]>| -> Vec<String> {
            let items = plan_post(&p, None, &opts, indexes, &HashSet::new(), 0);
            items.into_iter().map(|i| i.path).collect()
        };
        // (The third is the first again.)
        assert_eq!(
            paths(None),
            [
                "All/a.png",
                "All/A (1).png",
                "All/A.png",
                "All/A (2).png",
                "All/Links/Mega"
            ]
        );
        assert_eq!(paths(Some(&[4])), ["All/A (2).png", "All/Links/Mega"]);
        assert_eq!(add_to_name("A.b/c", " (1)"), "A.b/c (1)");
        assert_eq!(add_to_name("A/.c", " (1)"), "A/.c (1)");
    }

    #[test]
    fn filters_files_and_cleans_names() {
        let opts = options(|s| {
            s.filter.skip_extensions = vec!["mp4".into()];
            s.name_remove = vec!["T".into()];
            s.folder_template = "{title}x".into();
            s.file_template = "{name}.{ext}".into();
        });
        let items = plan_post(&post(), None, &opts, None, &HashSet::new(), 0);
        let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["a.png", "p.jpg", "content.txt"]);
        // An emptied title falls back to the post id.
        assert_eq!(items[0].path, "1x/a.png");
        // An explicit pick of files ignores the filter.
        let items = plan_post(&post(), None, &opts, Some(&[2]), &HashSet::new(), 0);
        assert_eq!(items[0].label, "v.mp4");
    }

    #[test]
    fn saves_links_and_plans_comments() {
        let mut p = post();
        p.links = vec!["https://mega.nz/folder/x".into()];
        let opts = options(|s| s.save_comments = true);
        let items = plan_post(&p, None, &opts, None, &HashSet::new(), 0);
        let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(&labels[3..], ["content.txt", "links.txt", "comments.txt"]);
        let zip = options(|s| {
            s.save_comments = true;
            s.download_mode = DownloadMode::Zip;
        });
        let items = plan_post(&p, None, &zip, None, &HashSet::new(), 0);
        let last = items.last().unwrap();
        assert_eq!(
            last.path,
            "Pawchive/9 (patreon)/9 - 2026-01-02 T [1] - comments.txt"
        );
        let off = options(|s| s.save_links = false);
        let items = plan_post(&p, None, &off, None, &HashSet::new(), 0);
        assert!(items.iter().all(|i| i.label != "links.txt"));
    }

    #[test]
    fn gives_several_links_of_one_host_a_folder_each() {
        let mut p = post();
        p.links = vec![
            "https://mega.nz/folder/a#k".into(),
            "https://mega.nz/folder/b#k".into(),
            "https://pixeldrain.com/u/abc".into(),
        ];
        let opts = options(|s| s.download_outside_links = true);
        let items = plan_post(&p, None, &opts, None, &HashSet::new(), 0);
        let links: Vec<_> = items
            .iter()
            .filter(|i| matches!(i.kind, ItemKind::External { .. }))
            .map(|i| i.path.as_str())
            .collect();
        assert_eq!(links.len(), 3);
        assert!(links[0].ends_with("/Links/Mega/1"), "{links:?}");
        assert!(links[1].ends_with("/Links/Mega/2"), "{links:?}");
        // A host with one link keeps its folder.
        assert!(links[2].ends_with("/Links/Pixeldrain"), "{links:?}");
    }

    #[test]
    fn nests_replies_and_finds_the_creator_folder() {
        use crate::pawchive::types::Comment;
        let c = |id: &str, parent: Option<&str>, who: &str, text: &str| Comment {
            id: id.into(),
            parent_id: parent.map(|p| serde_json::json!(p)),
            commenter_name: Some(who.into()),
            content: Some(text.into()),
            published: Some("2026-11-15T06:10:09".into()),
        };
        let text = comments_text(
            "T",
            "u",
            &[
                c("1", None, "Ann", "Nice"),
                c("2", Some("1"), "Bo", "Agreed"),
                c("3", Some("9"), "Cy", "Hi"),
            ],
        );
        assert_eq!(
            text,
            "Comments on T\nu\n\nAnn  2026-11-15 06:10:09\nNice\n\n    Bo  2026-11-15 06:10:09\n    Agreed\n\nCy  2026-11-15 06:10:09\nHi\n"
        );
        let creator = CreatorInfo {
            service: "fanbox".into(),
            id: "5".into(),
            name: "Cat".into(),
        };
        let item = announcements_item(&options(|_| {}), &creator, 0);
        assert_eq!(item.path, "Pawchive/Cat (fanbox)/announcements.txt");
    }

    #[test]
    fn thumbnail_mode_saves_previews_and_text() {
        let opts = options(|s| {
            s.download_mode = DownloadMode::Thumbnails;
            s.save_content = ContentFormat::None;
        });
        let items = plan_post(&post(), None, &opts, None, &HashSet::new(), 0);
        let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["a_preview.png", "p_preview.jpg", "content.txt"]);
        assert_eq!(hashes_of([&post()]).len(), 3);
    }

    #[test]
    fn emptied_and_extensionless_names_still_name_the_file() {
        let mut p = post();
        p.files.truncate(1);
        p.files[0].name = "HD".into();
        p.files[0].ext = String::new();
        p.files[0].thumbnail_url = Some("https://img.pawchive.pw/t.jpg".into());
        let opts = options(|s| {
            s.name_remove = vec!["HD".into()];
            s.file_template = "{filename}".into();
            s.folder_template = String::new();
            s.save_content = ContentFormat::None;
        });
        let items = plan_post(&p, None, &opts, None, &HashSet::new(), 0);
        assert_eq!(items[0].path, "file");
        // Its preview gets a name and a type.
        let thumbs = options(|s| {
            s.download_mode = DownloadMode::Thumbnails;
            s.folder_template = String::new();
        });
        let items = plan_post(&p, None, &thumbs, None, &HashSet::new(), 0);
        assert_eq!(items[0].label, "HD_preview.jpg");
        // With no folder, the post's text sits at the top under its post id.
        assert_eq!(items[1].path, "1_content.txt");
    }

    #[test]
    fn keeps_the_post_text_as_a_web_page_too() {
        let mut p = post();
        p.title = "A <b> & \"c\" 'd'".into();
        p.published = None;
        let opts = options(|s| s.save_content = ContentFormat::Both);
        let items = plan_post(&p, None, &opts, None, &HashSet::new(), 0);
        let text = |label: &str| match &items.iter().find(|i| i.label == label).unwrap().kind {
            ItemKind::Text { text } => text.clone(),
            other => panic!("{other:?}"),
        };
        let html = text("content.html");
        assert!(
            html.contains("<h1>A &lt;b&gt; &amp; &quot;c&quot; &#39;d&#39;</h1>"),
            "{html}"
        );
        assert!(html.contains("<p>Body</p>"));
        // Whatever the post has in it, opened it runs nothing and leads nowhere.
        let policy = html.find("default-src 'none'").unwrap();
        assert!(policy < html.find("<body>").unwrap());
        let hostile = Post {
            content_html: "<META http-equiv=refresh content='0;url=https://x.y'><script>1</script>"
                .into(),
            ..p.clone()
        };
        let html = content_html_document(&hostile);
        assert!(html.contains("&lt;META http-equiv"), "{html}");
        // `*` would let it open files, on other computers of the network too.
        assert!(html.contains("img-src https: http: data:; media-src https: http: data:;"));
        assert_eq!(
            text("content.txt"),
            format!("{}\n{}\n\nBody\n", p.title, p.url)
        );
        let only = options(|s| s.save_content = ContentFormat::Html);
        let items = plan_post(&p, None, &only, None, &HashSet::new(), 0);
        assert!(items.iter().all(|i| i.label != "content.txt"));
    }

    /// Texts are saved once with a post, whatever the folders are called by now;
    /// those it has not come, also where all its files are there.
    #[test]
    fn only_texts_a_post_has_not_are_saved_beside_files_that_are_there() {
        let mut p = post();
        p.links = vec!["https://mega.nz/file/abcdefgh#ijklmnop".into()];
        let known: HashSet<String> = p.files.iter().filter_map(|f| f.hash.clone()).collect();
        p.files.retain(|f| f.hash.is_some());
        let opts = options(|s| {
            s.save_content = ContentFormat::Both;
            s.save_metadata = true;
            s.save_links = true;
            s.save_comments = true;
            s.download_outside_links = true;
        });
        let planned = |known: &HashSet<String>, has: &[&str]| -> Vec<&str> {
            let has = has.iter().map(|k| k.to_string()).collect();
            let items = plan_known(&p, None, &opts, None, known, &has, 0);
            items.iter().flat_map(texts_of).collect()
        };
        let all = crate::store::TEXT_KINDS;
        assert_eq!(planned(&known, &[]), all);
        assert_eq!(
            planned(&known, &["text", "links", "outside"]),
            ["html", "metadata", "comments"]
        );
        assert_eq!(planned(&known, &all), Vec::<&str>::new());
        // With a file to come its texts do, too: both may have been deleted.
        assert_eq!(planned(&HashSet::new(), &all), all);
    }

    /// With a long name, too.
    #[test]
    fn older_versions_are_in_the_folder_of_their_post() {
        let mut p = post();
        p.title = "Cat ".repeat(30);
        p.edited = Some("2026-02-02T00:00:00".into());
        let name = "Aster Vale ".repeat(5);
        let creator = CreatorInfo {
            service: "patreon".into(),
            id: "9".into(),
            name,
        };
        for template in ["{creator}/{title} [{post_id}]", "{creator}"] {
            let opts = options(|s| {
                s.save_older = true;
                s.folder_template = template.into();
            });
            let items = plan_post(&p, Some(&creator), &opts, None, &HashSet::new(), 0);
            let list = items.last().unwrap();
            assert!(matches!(list.kind, ItemKind::Older { .. }), "{items:?}");
            let folder = items[0].path.rsplit_once('/').unwrap().0;
            assert!(
                list.path.starts_with(&format!("{folder}/")),
                "{}",
                list.path
            );
        }
    }

    #[test]
    fn an_archive_with_nothing_left_to_hold_is_not_made() {
        let known: HashSet<String> = ["a".repeat(64), "b".repeat(64)].into_iter().collect();
        let mut p = post();
        p.files.truncate(2);
        p.links = vec![
            format!("https://pixeldrain.com/u/{}", "x".repeat(60)),
            "https://example.com/not-a-host".into(),
        ];
        let opts = options(|s| {
            s.download_mode = DownloadMode::Zip;
            s.save_metadata = true;
            s.download_outside_links = true;
            s.save_links = false;
        });
        // Some files are left: an archive, and the links beside it.
        let items = plan_post(&p, None, &opts, None, &HashSet::new(), 0);
        assert_eq!(items[0].kind_name(), "zip");
        let link = &items[1];
        assert_eq!(
            link.path,
            "Pawchive/9 (patreon)/9 - 2026-01-02 T [1] - links/Pixeldrain"
        );
        assert_eq!(
            link.label,
            format!("Pixeldrain: pixeldrain.com/u/{}...", "x".repeat(29))
        );
        // What only a browser can open is listed, with nothing to fetch.
        let browser = &items[2];
        assert_eq!(
            (browser.kind_name(), browser.status, browser.skip_reason),
            ("browser", ItemStatus::Skipped, Some(SkipReason::Browser))
        );
        assert_eq!(items.len(), 3);
        // All there already: each file says so and no archive is planned.
        let texts = crate::store::TEXT_KINDS.map(str::to_string).into();
        let items = plan_known(&p, None, &opts, None, &known, &texts, 0);
        let labels: Vec<_> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, ["a.png", "v.mp4"]);
        assert_eq!(items[0].skip_reason, Some(SkipReason::Duplicate));
        // Previews in an archive carry no thumbnail to fall back to.
        let mut p = post();
        p.files[0].thumbnail_url = Some("https://img.pawchive.pw/t.jpg".into());
        let thumbs = options(|s| {
            s.download_mode = DownloadMode::Zip;
            s.preview_only = PreviewOnlyAction::Thumbnail;
        });
        p.files[2].thumbnail_url = Some("https://img.pawchive.pw/p.jpg".into());
        let items = plan_post(&p, None, &thumbs, None, &HashSet::new(), 0);
        let ItemKind::Zip { entries, .. } = &items[0].kind else {
            panic!("{items:?}");
        };
        let preview = entries
            .iter()
            .find(|e| e.name == "03_p_preview.jpg")
            .unwrap();
        assert_eq!(preview.hash, None);
        assert_eq!(preview.source.as_ref().unwrap().thumbnail, None);
    }

    #[test]
    fn comments_of_a_shared_folder_are_named_by_post() {
        let opts = options(|s| {
            s.folder_template = "Pawchive/{creator}".into();
            s.save_comments = true;
        });
        let items = plan_post(&post(), None, &opts, None, &HashSet::new(), 0);
        let last = items.last().unwrap();
        assert_eq!(
            (last.label.as_str(), last.path.as_str()),
            ("1_comments.txt", "Pawchive/9/1_comments.txt")
        );
        // A creator without a folder of their own.
        let creator = CreatorInfo {
            service: "fanbox".into(),
            id: "5".into(),
            name: "Cat".into(),
        };
        let flat = options(|s| s.folder_template = "{post_id}".into());
        let item = announcements_item(&flat, &creator, 0);
        assert_eq!(item.path, "announcements.txt");
    }

    #[test]
    fn writes_announcements_newest_first_as_listed() {
        use crate::pawchive::types::Announcement;
        let entry = |published: Option<&str>, added: Option<&str>, content: Option<&str>| {
            serde_json::from_value::<Announcement>(serde_json::json!({
                "published": published, "added": added, "content": content,
            }))
            .unwrap()
        };
        assert_eq!(
            announcements_text(
                "Cat",
                &[
                    entry(Some("2026-02-03T04:05:06"), None, Some("<p>Hi</p>")),
                    entry(None, Some("2026-01-01T00:00:00"), None),
                    entry(None, None, Some("old")),
                ]
            ),
            "Announcements by Cat\n\n2026-02-03 04:05:06\nHi\n\n----\n\n2026-01-01 00:00:00\n\n\n----\n\n\nold\n\n----\n"
        );
    }

    #[test]
    fn comments_with_odd_parents_are_still_written() {
        use crate::pawchive::types::Comment;
        let comment = |id: &str, parent: serde_json::Value| Comment {
            id: id.into(),
            parent_id: Some(parent),
            commenter_name: None,
            content: Some(format!("text {id}")),
            published: None,
        };
        let mut list = vec![
            comment("1", serde_json::json!("")),
            // A number names its parent as well as a string does.
            comment("2", serde_json::json!(1)),
            comment("3", serde_json::json!("3")),
            comment("4", serde_json::json!(true)),
        ];
        // A chain of replies deeper than is indented.
        list.extend((5..40).map(|i| comment(&i.to_string(), serde_json::json!(i - 1))));
        let text = comments_text("T", "u", &list);
        assert!(text.contains("\nAnonymous  \ntext 1\n"), "{text}");
        assert!(text.contains("\n    Anonymous  \n    text 2\n"), "{text}");
        assert!(text.contains("\ntext 3\n"), "{text}");
        // Nobody is left out, however deep.
        for i in 1..40 {
            assert_eq!(text.matches(&format!("text {i}\n")).count(), 1, "{i}");
        }
    }
}

#[cfg(test)]
mod comment_tests {
    use super::*;
    use crate::pawchive::types::Comment;

    fn comment(id: &str, parent: Option<&str>, content: &str) -> Comment {
        Comment {
            id: id.into(),
            parent_id: parent.map(|p| serde_json::Value::String(p.into())),
            commenter_name: None,
            content: Some(content.into()),
            published: None,
        }
    }

    #[test]
    fn repeated_and_looping_comments_are_each_written_once() {
        let mut list = Vec::new();
        // Thirty copies of a long thread: written once, not thirty to the
        // power of its depth.
        for _ in 0..30 {
            list.push(comment("root", None, "root text"));
            for d in 1..25 {
                let parent = if d > 1 {
                    format!("c{}", d - 1)
                } else {
                    "root".into()
                };
                list.push(comment(
                    &format!("c{d}"),
                    Some(&parent),
                    &format!("reply {d}"),
                ));
            }
        }
        list.push(comment("x", Some("y"), "loop one"));
        list.push(comment("y", Some("x"), "loop two"));
        let text = comments_text("T", "u", &list);
        assert_eq!(text.matches("root text").count(), 1);
        assert_eq!(text.matches("reply 24\n").count(), 1);
        assert_eq!(text.matches("loop one").count(), 1);
        assert_eq!(text.matches("loop two").count(), 1);
    }
}
