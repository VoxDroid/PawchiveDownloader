//! Turns API answers into the app's models.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use url::Url;

use super::relay::is_relay_url;
use super::types::*;
use super::urls::{file_url, hash_from_path, is_site_url, page, qualify, thumbnail_url, Site};

pub fn extension_of(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    match base.rfind('.') {
        Some(dot) if dot > 0 && dot < base.len() - 1 => base[dot + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

pub fn category_of(ext: &str) -> FileCategory {
    match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "bmp" | "tif" | "tiff" | "jfif"
        | "heic" | "psd" | "clip" | "svg" => FileCategory::Image,
        "mp4" | "m4v" | "webm" | "mkv" | "mov" | "avi" | "wmv" | "flv" | "mpg" | "mpeg" | "ts" => {
            FileCategory::Video
        }
        "mp3" | "wav" | "flac" | "ogg" | "oga" | "m4a" | "aac" | "opus" | "wma" => {
            FileCategory::Audio
        }
        "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "lzh" | "cbz" => {
            FileCategory::Archive
        }
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "epub" | "rtf" => {
            FileCategory::Document
        }
        "txt" | "md" | "json" | "csv" | "html" | "htm" | "xml" | "srt" | "ass" | "vtt" => {
            FileCategory::Text
        }
        _ => FileCategory::Other,
    }
}

/// Thumbnails exist only for these; the server answers 404 for anything else.
fn has_thumbnail(ext: &str) -> bool {
    matches!(
        ext,
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "avif" | "bmp" | "jfif"
    )
}

/// Whether the site has a file only for some weeks: all it tells of it is a
/// name, and later a link.
fn is_brief(raw: &RawFile) -> bool {
    let named = raw.name.as_deref().is_some_and(|n| !n.trim().is_empty());
    let placed = raw.path.as_deref().is_some_and(|p| !p.is_empty());
    named && !placed && raw.deferred == Some(true)
}

fn build_file(site: Site, raw: &RawFile, role: FileRole, index: u32) -> Option<PostFile> {
    let link = [&raw.temp_download_url, &raw.temp_url];
    let link = link.into_iter().flatten().find(|u| is_relay_url(u));
    let path = raw.path.clone().unwrap_or_default();
    // Large videos and archives have no place on the site: it offers them for
    // some weeks, with a link only the full post has.
    if path.is_empty() && !is_brief(raw) {
        return None;
    }
    let info = hash_from_path(&path);
    let name = raw
        .name
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .or_else(|| {
            path.rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| format!("file-{index}"));
    let mut ext = extension_of(&name);
    if ext.is_empty() {
        ext = info.as_ref().map(|i| i.1.clone()).unwrap_or_default();
    }
    let url = file_url(site, raw);
    Some(PostFile {
        index,
        role,
        thumbnail_url: if has_thumbnail(&ext) {
            thumbnail_url(site, &path)
        } else {
            None
        },
        preview_only: url.is_none(),
        temp_url: link.cloned().filter(|_| url.is_none()),
        category: category_of(&ext),
        hash: info.map(|i| i.0),
        name,
        ext,
        path,
        url,
    })
}

static IMG_SRC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)<img\b[^>]*?\bsrc\s*=\s*(["'])(.*?)["']"#).unwrap());

/// Decodes HTML entities in one pass, so text that really contains `&amp;lt;`
/// comes out as `&lt;` and not `<`. Unknown names and invalid numbers are left
/// as written.
pub fn decode_entities(value: &str) -> String {
    static ENTITY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"&(?:#([0-9]{1,7})|#[xX]([0-9a-fA-F]{1,6})|([a-zA-Z]+));").unwrap()
    });
    ENTITY
        .replace_all(value, |c: &regex::Captures| {
            let decoded = if let Some(dec) = c.get(1) {
                dec.as_str()
                    .parse::<u32>()
                    .ok()
                    .filter(|&n| n > 0)
                    .and_then(char::from_u32)
            } else if let Some(hex) = c.get(2) {
                u32::from_str_radix(hex.as_str(), 16)
                    .ok()
                    .filter(|&n| n > 0)
                    .and_then(char::from_u32)
            } else {
                match c[3].to_ascii_lowercase().as_str() {
                    "amp" => Some('&'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "nbsp" => Some(' '),
                    _ => None,
                }
            };
            decoded.map_or_else(|| c[0].to_string(), String::from)
        })
        .into_owned()
}

/// The tags of a post: a list where a single post is asked for, one text in
/// the lists of posts, as the site's database writes it: `{art,"fan art"}`.
fn tags_of(value: Option<&serde_json::Value>) -> Vec<String> {
    let text = match value {
        Some(serde_json::Value::Array(items)) => {
            let texts = items.iter().filter_map(|t| t.as_str());
            return texts.map(str::to_string).collect();
        }
        Some(serde_json::Value::String(text)) => text.trim(),
        _ => return Vec::new(),
    };
    let Some(inner) = text.strip_prefix('{').and_then(|t| t.strip_suffix('}')) else {
        return Vec::from_iter((!text.is_empty()).then(|| text.to_string()));
    };
    let mut tags = Vec::new();
    let (mut tag, mut quoted, mut quotes) = (String::new(), false, false);
    let mut chars = inner.chars();
    loop {
        match chars.next() {
            Some('\\') => tag.extend(chars.next()),
            Some('"') => (quotes, quoted) = (!quotes, true),
            Some(c) if quotes || c != ',' => tag.push(c),
            end => {
                // (Without quotes, NULL is no tag but the lack of one.)
                let tag = std::mem::take(&mut tag);
                if !tag.trim().is_empty() && (quoted || tag != "NULL") {
                    tags.push(tag);
                }
                quoted = false;
                if end.is_none() {
                    return tags;
                }
            }
        }
    }
}

/// Removes every tag, repeating until none is left, so `<<b>i>` cannot
/// rebuild one. A `<` that does not start a tag is kept.
///
/// Real posts settle in a pass or two. Text built to need thousands (`<a`
/// repeated, then `>` repeated) would take one pass each: after a few, the
/// angle brackets left are dropped, which leaves no tag either.
pub fn strip_tags(html: &str) -> String {
    static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<[a-z!/?][^<>]*>").unwrap());
    let mut text = html.to_string();
    for _ in 0..8 {
        let next = TAG.replace_all(&text, "").into_owned();
        if next == text {
            return text;
        }
        text = next;
    }
    text.retain(|c| c != '<' && c != '>');
    text
}

/// Images embedded in the post body that live on the site's own servers.
/// On Pawchive a bare `/data/...` path is only a preview; Kemono and Coomer
/// serve the full file there.
pub fn inline_images(content_html: &str, site: Site) -> Vec<RawFile> {
    let mut found = Vec::new();
    for caps in IMG_SRC_RE.captures_iter(content_html) {
        let src = decode_entities(caps.get(2).map(|m| m.as_str()).unwrap_or(""))
            .trim()
            .to_string();
        if src.is_empty() {
            continue;
        }
        if src.starts_with('/') {
            if hash_from_path(src.split('?').next().unwrap_or("")).is_none() {
                continue;
            }
            let path = src
                .trim_start_matches("/data")
                .split('?')
                .next()
                .unwrap_or("")
                .to_string();
            let name = path.rsplit('/').next().map(str::to_string);
            found.push(RawFile {
                path: Some(path),
                name,
                server: None,
                preview_only: (site == Site::Pawchive).then_some(true),
                temp_url: None,
                temp_download_url: None,
                deferred: None,
            });
            continue;
        }
        let Some(url) = Url::parse(&src).ok().filter(|_| is_site_url(&src)) else {
            continue;
        };
        let path = url.path().trim_start_matches("/data").to_string();
        if hash_from_path(&path).is_none() {
            continue;
        }
        let name = url
            .query_pairs()
            .find(|(k, _)| k == "f")
            .map(|(_, v)| v.into_owned())
            .or_else(|| path.rsplit('/').next().map(str::to_string));
        found.push(RawFile {
            path: Some(path),
            name,
            server: Some(url.origin().ascii_serialization()),
            preview_only: None,
            temp_url: None,
            temp_download_url: None,
            deferred: None,
        });
    }
    found
}

fn id_of(value: &Option<serde_json::Value>) -> Option<String> {
    match value {
        Some(serde_json::Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(serde_json::Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

/// The page a post embeds, when it is a web address.
fn embed_of(value: Option<&serde_json::Value>) -> Option<Embed> {
    let text = |name: &str| {
        let text = value?.get(name)?.as_str()?.trim();
        (!text.is_empty()).then(|| text.to_string())
    };
    let url = Url::parse(&decode_entities(&text("url")?)).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| Embed {
        url: url.to_string(),
        title: text("subject").or_else(|| text("title")),
    })
}

/// The API repeats the main file among the attachments, and the body may embed
/// the same images again, so files are de-duplicated by content hash (or path).
pub fn normalize_post(raw: RawPost) -> Post {
    normalize_post_on(Site::Pawchive, raw)
}

/// Normalizes a post of the given site; its service gets the site attached.
pub fn normalize_post_on(site: Site, mut raw: RawPost) -> Post {
    raw.service = qualify(site, &raw.service);
    let content_html = raw
        .content
        .clone()
        .or(raw.substring.clone())
        .unwrap_or_default();
    let mut candidates: Vec<(RawFile, FileRole)> = Vec::new();
    if let Some(file) = raw
        .file
        .as_ref()
        .filter(|f| is_brief(f) || f.path.as_deref().is_some_and(|p| !p.is_empty()))
    {
        candidates.push((file.clone(), FileRole::File));
    }
    for a in raw.attachments.iter().flatten() {
        candidates.push((a.clone(), FileRole::Attachment));
    }
    for i in inline_images(&content_html, site) {
        candidates.push((i, FileRole::Inline));
    }
    let mut seen = HashSet::new();
    let mut files = Vec::new();
    for (raw_file, role) in candidates {
        let Some(file) = build_file(site, &raw_file, role, files.len() as u32 + 1) else {
            continue;
        };
        // (Without a place, by its name and link. The signature in the link is
        // a new one each time.)
        let link = file.temp_url.as_deref().and_then(|u| u.split('?').next());
        let key = match &file.hash {
            Some(hash) => hash.clone(),
            None if file.path.is_empty() => format!("{}|{}", file.name, link.unwrap_or_default()),
            None => file.path.clone(),
        };
        if !seen.insert(key) {
            continue;
        }
        files.push(file);
    }
    let incomplete = raw.attachments.iter().flatten().any(|a| {
        let link = a.temp_download_url.is_some() || a.temp_url.is_some();
        !link && a.path.as_deref().is_none_or(str::is_empty)
    });
    // Each tag once: the post page lists tags by name.
    let mut tag_seen = HashSet::new();
    let tags = tags_of(raw.tags.as_ref())
        .into_iter()
        .filter(|t| tag_seen.insert(t.clone()))
        .collect();
    let embed = embed_of(raw.embed.as_ref());
    // The embedded page is a link of the post like those in its text. (Not one
    // in the home network: a post must not make the app ask there.)
    let mut links = super::links::file_host_links(&content_html);
    let is_link = |e: &&Embed| !links.contains(&e.url) && crate::hosts::is_public_http_url(&e.url);
    if let Some(embed) = embed.as_ref().filter(is_link) {
        links.push(embed.url.clone());
    }
    Post {
        url: page::post(&raw.service, &raw.user, &raw.id),
        id: raw.id,
        service: raw.service,
        creator_id: raw.user,
        title: raw.title.unwrap_or_default().trim().to_string(),
        published: raw.published.filter(|s| !s.is_empty()),
        added: raw.added.filter(|s| !s.is_empty()),
        edited: raw.edited.filter(|s| !s.is_empty()),
        tags,
        files,
        next_id: id_of(&raw.next),
        prev_id: id_of(&raw.prev),
        incomplete,
        links,
        passwords: super::links::passwords(&content_html),
        embed,
        content_html,
    }
}

fn to_iso(value: &Option<serde_json::Value>) -> Option<String> {
    match value {
        Some(serde_json::Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(serde_json::Value::Number(n)) => n
            .as_f64()
            .and_then(|secs| chrono::DateTime::from_timestamp(secs as i64, 0))
            .map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string()),
        _ => None,
    }
}

pub fn normalize_creator(raw: RawProfile) -> Creator {
    normalize_creator_on(Site::Pawchive, raw)
}

pub fn normalize_creator_on(site: Site, mut raw: RawProfile) -> Creator {
    raw.service = qualify(site, &raw.service);
    Creator {
        name: raw
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or(&raw.id)
            .to_string(),
        url: page::creator(&raw.service, &raw.id),
        icon_url: page::icon(&raw.service, &raw.id),
        banner_url: page::banner(&raw.service, &raw.id),
        updated: to_iso(&raw.updated),
        public_id: raw.public_id,
        post_count: raw.post_count,
        channels: Vec::new(),
        id: raw.id,
        service: raw.service,
    }
}

/// Converts post body HTML into readable plain text for `content.txt`.
pub fn html_to_text(html: &str) -> String {
    static BR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<\s*br\s*/?>").unwrap());
    static BLOCK_END: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)<\s*/\s*(p|div|h[1-6]|li|blockquote|pre|tr)\s*>").unwrap()
    });
    static LI: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)<\s*li\b[^>]*>").unwrap());
    static LINK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?is)<a\b[^>]*?href\s*=\s*["']([^"']*)["'][^>]*>(.*?)</a>"#).unwrap()
    });
    static GAPS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());

    let text = html.replace("\r\n", "\n").replace('\r', "\n");
    let text = BR.replace_all(&text, "\n");
    let text = BLOCK_END.replace_all(&text, "\n");
    let text = LI.replace_all(&text, "- ");
    let text = LINK.replace_all(&text, |c: &regex::Captures| {
        let href = &c[1];
        let inner = strip_tags(&c[2]);
        if !inner.is_empty() && inner != href {
            format!("{inner} ({href})")
        } else {
            href.to_string()
        }
    });
    let text = decode_entities(&strip_tags(&text));
    let joined = text
        .split('\n')
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    GAPS.replace_all(&joined, "\n\n").trim().to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn entities_decode_once_and_keep_invalid_ones() {
        assert_eq!(decode_entities("&amp;lt;b&amp;gt;"), "&lt;b&gt;");
        assert_eq!(decode_entities("&#38;amp;"), "&amp;");
        assert_eq!(
            decode_entities("&lt;a&gt; &quot;x&quot; &#39;y&#x27; a&nbsp;b"),
            "<a> \"x\" 'y' a b"
        );
        assert_eq!(decode_entities("&#233;&#xE9;&#x1F43E;"), "éé🐾");
        for raw in [
            "&#99999999;",
            "&#xFFFFFF;",
            "&#0;",
            "&#xD800;",
            "&bogus;",
            "& alone",
            "&amp",
        ] {
            assert_eq!(decode_entities(raw), raw);
        }
    }

    #[test]
    fn tags_cannot_rebuild_themselves() {
        assert!(!strip_tags("<<b>script>alert(1)<</b>/script>").contains("<script"));
        assert_eq!(strip_tags("a <b>bold</b> c"), "a bold c");
        assert_eq!(strip_tags("1 < 2 and 3 > 2"), "1 < 2 and 3 > 2");
        assert_eq!(
            html_to_text("<p>&amp;lt;script&amp;gt;</p>"),
            "&lt;script&gt;"
        );
        assert_eq!(html_to_text("<p>&lt;3 you</p>"), "<3 you");
    }

    use super::*;

    fn hash(c: char) -> String {
        std::iter::repeat_n(c, 64).collect()
    }

    fn raw(json: serde_json::Value) -> RawPost {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn dedupes_main_file_attachments_and_inline_images() {
        let a = hash('a');
        let b = hash('b');
        let post = normalize_post(raw(serde_json::json!({
            "id": 7, "user": "42", "service": "patreon", "title": "  Hello  ",
            "content": format!("<p>Hi</p><img src=\"https://n2.pawchive.pw/data/bb/bb/{b}.jpg?f=pic.jpg\">"),
            "file": {"name": "main.png", "path": format!("/aa/aa/{a}.png"), "server": "https://n1.pawchive.pw"},
            "attachments": [
                {"name": "main.png", "path": format!("/aa/aa/{a}.png"), "server": "https://n1.pawchive.pw"},
                {"name": "clip.mp4", "path": "/cc/cc/clip.mp4", "preview_only": true}
            ],
            "tags": ["x", 1], "next": 8
        })));
        assert_eq!(post.id, "7");
        assert_eq!(post.title, "Hello");
        assert_eq!(post.tags, vec!["x"]);
        assert_eq!(post.next_id.as_deref(), Some("8"));
        assert_eq!(post.files.len(), 3);
        assert_eq!(post.files[0].role, FileRole::File);
        assert_eq!(post.files[0].hash.as_deref(), Some(a.as_str()));
        assert!(post.files[0].thumbnail_url.is_some());
        assert!(post.files[1].preview_only);
        assert_eq!(post.files[1].category, FileCategory::Video);
        assert!(post.files[1].thumbnail_url.is_none());
        assert_eq!(post.files[2].role, FileRole::Inline);
        assert_eq!(post.files[2].name, "pic.jpg");
        assert_eq!(post.files[2].index, 3);
        assert!(!post.incomplete);
        let listed = normalize_post(raw(serde_json::json!({
            "id": 1, "user": 2, "service": "patreon", "attachments": [{"name": "v.mp4", "deferred": true}]
        })));
        assert!(listed.incomplete);
        // (Listed with its name; the full post has its link.)
        assert_eq!(listed.files.len(), 1);
        assert!(listed.files[0].preview_only && listed.files[0].temp_url.is_none());
    }

    /// Large files Pawchive has for some weeks, as it gives them.
    #[test]
    fn files_that_are_there_for_some_weeks_are_files_of_the_post() {
        let watch = "https://t2.pawchive.pw/v/ab/master.m3u8?e=1&s=x";
        let video = "https://t2.pawchive.pw/d/ab/clip.mp4?e=1&s=x";
        let pack = "https://t4.pawchive.pw/f/cd/pack.zip?e=1&s=x";
        let post = normalize_post(raw(serde_json::json!({
            "id": 1, "user": 2, "service": "patreon",
            "file": {"name": "clip.mp4", "deferred": true, "temp_url": watch,
                "temp_download_url": video},
            "attachments": [
                {"name": "clip.mp4", "deferred": true, "temp_url": watch,
                    "temp_download_url": "https://t2.pawchive.pw/d/ab/clip.mp4?e=2&s=y"},
                {"name": "clip.mp4", "deferred": true,
                    "temp_download_url": "https://t2.pawchive.pw/d/ef/clip.mp4?e=1&s=x"},
                {"name": "pack.zip", "deferred": true, "temp_url": pack},
                {"name": "only-to-watch.mp4", "deferred": true, "temp_url": watch},
                {"name": "elsewhere.mp4", "deferred": true,
                    "temp_download_url": "https://t2.example.com/d/ab/clip.mp4"},
                {"name": "said nothing.mp4"}, {"name": " ", "deferred": true}
            ]
        })));
        let names: Vec<_> = post.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "clip.mp4",
                "clip.mp4",
                "pack.zip",
                "only-to-watch.mp4",
                "elsewhere.mp4"
            ]
        );
        let links: Vec<_> = post.files.iter().map(|f| f.temp_url.as_deref()).collect();
        assert_eq!(links[0], Some(video));
        assert_eq!(links[2], Some(pack));
        assert_eq!(links[3..], [None, None]);
        assert!(post
            .files
            .iter()
            .all(|f| f.preview_only && f.path.is_empty()));
        assert_eq!(post.files[0].category, FileCategory::Video);
        assert_eq!(
            (&post.files[0].hash, &post.files[0].thumbnail_url),
            (&None, &None)
        );
    }

    #[test]
    fn categorises_extensions() {
        assert_eq!(extension_of("a/b.TAR.GZ"), "gz");
        assert_eq!(extension_of(".hidden"), "");
        assert_eq!(category_of("PSD"), FileCategory::Image);
        assert_eq!(category_of("weird"), FileCategory::Other);
    }

    #[test]
    fn converts_html_to_text() {
        let text = html_to_text("<p>One &amp; two</p><ul><li>a</li><li>b</li></ul><a href=\"https://x.y\">site</a><br>end&nbsp;");
        assert_eq!(text, "One & two\n- a\n- b\nsite (https://x.y)\nend");
    }

    #[test]
    fn normalizes_creators() {
        let c = normalize_creator(
            serde_json::from_value(serde_json::json!({
                "id": "5", "name": " ", "service": "fanbox", "updated": 1700000000
            }))
            .unwrap(),
        );
        assert_eq!(c.name, "5");
        assert_eq!(c.updated.as_deref(), Some("2023-11-14T22:13:20"));
        assert_eq!(c.icon_url, "https://pawchive.pw/icons/fanbox/5");
    }

    #[test]
    fn sorts_files_into_every_kind() {
        for (ext, category) in [
            ("flac", FileCategory::Audio),
            ("7z", FileCategory::Archive),
            ("epub", FileCategory::Document),
            ("srt", FileCategory::Text),
        ] {
            assert_eq!(category_of(ext), category, "{ext}");
        }
        assert_eq!(decode_entities("it&apos;s"), "it's");
    }

    #[test]
    fn a_file_without_a_name_is_named_from_what_there_is() {
        let h = hash('c');
        let post = normalize_post(raw(serde_json::json!({
            "id": "1", "user": "7", "service": "patreon",
            "published": "", "added": "2024-01-02", "edited": "",
            "next": "", "prev": "0",
            "attachments": [
                { "path": "/aa/bb/from-path.zip" },
                { "path": "/aa/bb/" },
                { "path": format!("/cc/cc/{h}.png"), "name": "no extension" },
            ],
        })));
        let names: Vec<_> = post.files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["from-path.zip", "file-2", "no extension"]);
        assert_eq!(post.files[1].ext, "");
        assert_eq!(post.files[2].ext, "png");
        assert_eq!(post.published, None);
        assert_eq!(post.added.as_deref(), Some("2024-01-02"));
        assert_eq!(post.edited, None);
        assert_eq!(post.next_id, None);
        assert_eq!(post.prev_id.as_deref(), Some("0"));
    }

    #[test]
    fn takes_only_the_sites_own_pictures_from_the_text() {
        let h = hash('d');
        let html = format!(
            r#"<img src="  "><img src="/assets/logo.png">
               <img src="/data/dd/dd/{h}.jpg?f=ignored">
               <img src="https://example.com/data/dd/dd/{h}.jpg">
               <img src="https://n1.pawchive.pw/banner.png">
               <img src="https://n1.pawchive.pw/data/dd/dd/{h}.gif">"#
        );
        let found = inline_images(&html, Site::Pawchive);
        let path = format!("/dd/dd/{h}.jpg");
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].path.as_deref(), Some(path.as_str()));
        assert_eq!(found[0].name, Some(format!("{h}.jpg")));
        assert_eq!(found[0].preview_only, Some(true));
        assert_eq!(found[0].server, None);
        assert_eq!(found[1].name, Some(format!("{h}.gif")));
        assert_eq!(found[1].server.as_deref(), Some("https://n1.pawchive.pw"));
        let kemono = inline_images(&html, Site::Kemono);
        assert_eq!(kemono[0].preview_only, None);
    }

    #[test]
    fn keeps_the_date_a_creator_was_updated_as_written() {
        let creator = |updated: serde_json::Value| {
            let raw = serde_json::json!({ "id": "1", "service": "fanbox", "updated": updated });
            normalize_creator(serde_json::from_value(raw).unwrap()).updated
        };
        let written = "2024-05-06T07:08:09";
        assert_eq!(creator(written.into()).as_deref(), Some(written));
        assert_eq!(creator("".into()), None);
        assert_eq!(creator(true.into()), None);
    }
}

#[cfg(test)]
mod hardening_tests {
    use super::*;

    #[test]
    fn stripping_nested_tags_stays_quick_and_leaves_no_brackets() {
        let nasty = "<".repeat(20_000) + &"a>".repeat(20_000);
        let started = std::time::Instant::now();
        let text = strip_tags(&nasty);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert!(!text.contains('<') && !text.contains('>'));
        assert_eq!(strip_tags("<b>bold</b> <i>x</i>"), "bold x");
    }

    #[test]
    fn a_tag_listed_twice_is_shown_once() {
        let raw: RawPost = serde_json::from_value(serde_json::json!({
            "id": "1", "user": "7", "service": "patreon",
            "tags": ["art", "art", "wip", "art"],
        }))
        .unwrap();
        assert_eq!(normalize_post(raw).tags, ["art", "wip"]);
    }

    #[test]
    fn reads_tags_as_lists_of_posts_write_them() {
        let tags = |value: &str| tags_of(Some(&serde_json::json!(value)));
        assert_eq!(
            tags(r#"{promo,"New Patch","a, b","say \"hi\"","back\\slash",R-18}"#),
            [
                "promo",
                "New Patch",
                "a, b",
                "say \"hi\"",
                "back\\slash",
                "R-18"
            ]
        );
        assert_eq!(tags(r#"{NULL,"NULL",""}"#), ["NULL"]);
        assert_eq!(tags(r#"{"cut off}"#), ["cut off"]);
        assert_eq!(tags("just one"), ["just one"]);
        assert!(tags("{}").is_empty() && tags(" ").is_empty());
        assert!(tags_of(Some(&serde_json::json!(5))).is_empty() && tags_of(None).is_empty());
    }

    fn of(json: serde_json::Value) -> RawPost {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn keeps_what_a_post_embeds() {
        let read = |embed: serde_json::Value, content: &str| {
            normalize_post(of(serde_json::json!({
                "id": 1, "user": 2, "service": "patreon", "content": content, "embed": embed,
            })))
        };
        let video = "https://www.youtube.com/watch?v=abc&t=5";
        let post = read(
            serde_json::json!({ "url": "https://www.youtube.com/watch?v=abc&amp;t=5", "subject": " A film ", "description": null }),
            "<a href='https://mega.nz/file/a#b'>x</a>",
        );
        let embed = post.embed.unwrap();
        assert_eq!(
            (embed.url.as_str(), embed.title.as_deref()),
            (video, Some("A film"))
        );
        assert_eq!(post.links, ["https://mega.nz/file/a#b", video]);
        // A file host that is linked in the text as well is one link.
        let link = "https://mega.nz/file/a#b";
        let twice = read(serde_json::json!({ "url": link, "title": "t" }), link);
        assert_eq!(twice.links, [link]);
        assert_eq!(twice.embed.unwrap().title.as_deref(), Some("t"));
        // An address in the home network is no link to download.
        let home = read(
            serde_json::json!({ "url": "http://192.168.1.1/reboot/now.zip" }),
            "",
        );
        assert!(home.links.is_empty());
        for none in [
            serde_json::json!({}),
            serde_json::json!(null),
            serde_json::json!("https://a.example"),
            serde_json::json!({ "url": "" }),
            serde_json::json!({ "url": 5 }),
            serde_json::json!({ "url": "no address" }),
            serde_json::json!({ "url": "javascript:alert(1)" }),
        ] {
            let post = read(none, "");
            assert_eq!((post.embed, post.links.len()), (None, 0));
        }
    }

    #[test]
    fn a_post_never_edited_has_no_older_versions() {
        let may = |published: Option<&str>, edited: Option<&str>| {
            normalize_post(of(serde_json::json!({
                "id": 1, "user": 2, "service": "x", "published": published, "edited": edited,
            })))
            .may_have_older()
        };
        let (early, late) = (Some("2026-01-01T00:00:00"), Some("2026-01-01T00:00:01"));
        assert!(may(early, late));
        assert!(!may(early, early));
        // Not every service says so.
        assert!(may(early, None) && may(None, late) && may(None, None));

        // Pawchive has what it saw itself: an edit before it first took the
        // post in left nothing there. The other sites change that time.
        let taken = |site: Site, added: &str| {
            normalize_post_on(
                site,
                of(serde_json::json!({
                    "id": 1, "user": 2, "service": "x", "published": "2026-01-01T00:00:00",
                    "edited": "2026-01-05T00:00:00", "added": added,
                })),
            )
            .may_have_older()
        };
        assert!(taken(Site::Pawchive, "2026-01-04T00:00:00"));
        assert!(!taken(Site::Pawchive, "2026-01-06T00:00:00"));
        assert!(taken(Site::Kemono, "2026-01-06T00:00:00"));
    }
}
