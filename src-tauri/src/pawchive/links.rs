//! Links to outside file hosts (Mega, Google Drive, Dropbox and the like) and
//! archive passwords found in a post's text. Creators often share the large
//! files there instead of attaching them.

use std::sync::LazyLock;

use regex::Regex;
use url::Url;

use super::normalize::html_to_text;

/// Hosts that serve downloads. Matched against the end of the host name.
const FILE_HOSTS: [&str; 46] = [
    "mega.nz",
    "mega.co.nz",
    "mega.io",
    "drive.google.com",
    "docs.google.com",
    "dropbox.com",
    "db.tt",
    "mediafire.com",
    "gofile.io",
    "pixeldrain.com",
    "catbox.moe",
    "workupload.com",
    "1drv.ms",
    "onedrive.live.com",
    "sharepoint.com",
    "box.com",
    "terabox.com",
    "1024terabox.com",
    "krakenfiles.com",
    "files.fm",
    "wetransfer.com",
    "we.tl",
    "send.cm",
    "buzzheavier.com",
    "cyberdrop.me",
    "uploadhaven.com",
    "4shared.com",
    "yadi.sk",
    "disk.yandex.com",
    "disk.yandex.ru",
    "pan.baidu.com",
    "alipan.com",
    "aliyundrive.com",
    "icloud.com",
    "drive.proton.me",
    "swisstransfer.com",
    "filen.io",
    "gigafile.nu",
    "firestorage.jp",
    "xgf.nu",
    "getuploader.com",
    "axfc.net",
    "fileditchfiles.me",
    "qiwi.gg",
    "ranoz.gg",
    "bowfile.com",
];

/// Domains with numbered or changing top-level names (bunkr.si, bunkr.cr...).
const FILE_HOST_NAMES: [&str; 2] = ["bunkr", "bunkrr"];

static HREF_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)href\s*=\s*(?:"([^"]+)"|'([^']+)')"#).unwrap());
static URL_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\bhttps?://[^\s<>"'\]\)]+"#).unwrap());
/// "Password: abc", "pass：abc", "PW=abc", "パスワード：abc", "密码：abc". A
/// separator is required, so ordinary text such as "pass the test" is not
/// taken for a password.
static PASSWORD_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)(?:\b(?:password|passwd|pass|pwd|pw|contraseña|senha|passwort|mot de passe|пароль)\b|パスワード|解凍パス|パス|密码|解压码|提取码|비밀번호|비번)\s*[:：=]\s*[「『"']?([^\s「」『』"'<>]{2,64})"#,
    )
    .unwrap()
});

fn is_file_host(url: &Url) -> bool {
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_start_matches("www.").to_ascii_lowercase();
    if FILE_HOSTS
        .iter()
        .any(|h| host == *h || host.ends_with(&format!(".{h}")))
    {
        // (A form or a drawing is no download.)
        return host != "docs.google.com"
            || url.path().contains("/file/")
            || crate::hosts::google_doc(url.as_str()).is_some();
    }
    let name = host.split('.').rev().nth(1);
    // (Not `bunkr.local`, which is somebody's home network.)
    name.is_some_and(|name| FILE_HOST_NAMES.contains(&name)) && crate::hosts::is_public_host(url)
}

/// A public link straight to a file, on any server: its address ends in the
/// ending of a kind of file. (The sites' own files are the posts' already.)
fn is_direct_file(url: &Url) -> bool {
    crate::hosts::is_public_host(url)
        && !url.host_str().is_some_and(super::urls::is_site_host)
        && crate::hosts::ends_like_a_file(url.path())
}

/// Whether a link is one of a host that serves downloads, whether or not the
/// app can take them from it.
pub(crate) fn is_on_file_host(link: &str) -> bool {
    Url::parse(link).is_ok_and(|url| is_file_host(&url))
}

fn clean(raw: &str) -> Option<Url> {
    let raw = raw
        .trim()
        .replace("&amp;", "&")
        .trim_end_matches(['.', ',', ';', ':', '!', '?', '>'])
        .to_string();
    let url = Url::parse(&raw).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

/// A Mega link written without its key, followed by the key: posts often
/// put it after a space ("mega.nz/file/ID #KEY") or label it ("Key: KEY").
/// Returns the key (22 characters for a folder, 43 for a file).
static MEGA_KEY_AFTER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^[\s:：]*(?:(?:decryption\s+)?key|キー|復号キー|密钥|密鑰|키)?[\s:：=]*[#!]?([A-Za-z0-9_-]{43}|[A-Za-z0-9_-]{22})(?:[^A-Za-z0-9_-]|$)",
    )
    .unwrap()
});

fn is_mega(url: &Url) -> bool {
    url.host_str().is_some_and(|h| {
        let h = h.trim_start_matches("www.").to_ascii_lowercase();
        h == "mega.nz" || h == "mega.co.nz" || h == "mega.io"
    })
}

/// What a link leads to: the same document whatever is asked about it.
fn target(url: &Url) -> String {
    let document = crate::hosts::google_doc(url.as_str()).map(|(address, _)| address);
    document.unwrap_or_else(|| url.to_string())
}

/// Links to download in a post's HTML: to file hosts and straight to files,
/// in order, without duplicates.
pub fn file_host_links(content_html: &str) -> Vec<String> {
    links_in(content_html, true)
}

/// The same for a comment, which anyone can write: file hosts only, so that
/// nobody can have the app fetch from a server of their own.
pub fn comment_links(content_html: &str) -> Vec<String> {
    links_in(content_html, false)
}

fn links_in(content_html: &str, any_server: bool) -> Vec<String> {
    // (A word right after a link is not part of its address.)
    let text = html_to_text(&content_html.replace("</a>", "</a> "));
    let hrefs = HREF_RE
        .captures_iter(content_html)
        .filter_map(|c| c.get(1).or(c.get(2)).map(|m| m.as_str().to_string()));
    // Links in the text, with a Mega key that follows the link attached.
    let written = URL_RE.find_iter(&text).map(|m| {
        let raw = m.as_str().to_string();
        let lacks_key = !raw.contains('#') && clean(&raw).is_some_and(|u| is_mega(&u));
        match MEGA_KEY_AFTER_RE.captures(&text[m.end()..]) {
            Some(c) if lacks_key => format!("{raw}#{}", &c[1]),
            _ => raw,
        }
    });
    let mut out: Vec<Url> = Vec::new();
    for raw in hrefs.chain(written) {
        let Some(url) = clean(&raw) else { continue };
        if !is_file_host(&url) && !(any_server && is_direct_file(&url)) {
            continue;
        }
        // The words of a link can be its address, up to where one written in a
        // text would end; and a document can be linked in more than one way.
        let same = target(&url);
        let there = |u: &Url| {
            let rest = u.as_str().strip_prefix(url.as_str());
            target(u) == same || rest.is_some_and(|r| r.starts_with([')', '\'', ']']))
        };
        if !out.iter().any(there) {
            out.push(url);
        }
        if out.len() >= 200 {
            break;
        }
    }
    // A Mega link without its key cannot be opened: drop it when the same
    // link with its key is there too.
    let keyed: Vec<Url> = out
        .iter()
        .filter(|u| is_mega(u) && u.fragment().is_some_and(|f| !f.is_empty()))
        .map(|u| {
            let mut bare = u.clone();
            bare.set_fragment(None);
            bare
        })
        .collect();
    out.into_iter()
        .filter(|u| !(is_mega(u) && u.fragment().is_none() && keyed.contains(u)))
        .map(|u| u.to_string())
        .collect()
}

/// Passwords written next to "password", "pass", "パスワード" and the like.
pub fn passwords(content_html: &str) -> Vec<String> {
    let text = html_to_text(content_html);
    let mut out: Vec<String> = Vec::new();
    for caps in PASSWORD_RE.captures_iter(&text) {
        let value = caps[1]
            .trim_end_matches(['.', ',', ';', ')', '）'])
            .to_string();
        // A link is not a password ("Download: https://...").
        if value.len() < 2 || value.starts_with("http") || value.contains("://") {
            continue;
        }
        if !out.contains(&value) {
            out.push(value);
        }
        if out.len() >= 20 {
            break;
        }
    }
    out
}

/// The text of a `links.txt` file, or None when the post has neither.
pub fn links_text(
    title: &str,
    url: &str,
    links: &[String],
    passwords: &[String],
) -> Option<String> {
    if links.is_empty() && passwords.is_empty() {
        return None;
    }
    let mut out = format!("{title}\n{url}\n");
    if !links.is_empty() {
        out.push_str("\nLinks\n");
        for l in links {
            out.push_str(l);
            out.push('\n');
        }
    }
    if !passwords.is_empty() {
        out.push_str("\nPasswords\n");
        for p in passwords {
            out.push_str(p);
            out.push('\n');
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_each_address_as_it_is_and_once() {
        let html = r#"<a href="https://docs.google.com/document/d/1AbCdEfGhIjK/edit?usp=sharing">https://docs.google.com/document/d/1AbCdEfGhIjK/edit?usp=sharing</a>Vote now
            <a href="https://docs.google.com/document/d/1AbCdEfGhIjK/edit?tab=t.0">again</a>
            <a href="https://www.mediafire.com/file/x/It's+(Dark+Version).mp3/file">https://www.mediafire.com/file/x/It's+(Dark+Version).mp3/file</a>
            <a href='https://mega.nz/folder/abc#key/file/x'>one</a> https://mega.nz/folder/abc#key
            <a href="https://pixeldrain.com/l/D1phWtov">https://pixeldrain.com/l/D1phWtov</a>UPLOAD"#;
        assert_eq!(
            file_host_links(html),
            [
                "https://docs.google.com/document/d/1AbCdEfGhIjK/edit?usp=sharing",
                "https://www.mediafire.com/file/x/It's+(Dark+Version).mp3/file",
                "https://mega.nz/folder/abc#key/file/x",
                "https://pixeldrain.com/l/D1phWtov",
                "https://mega.nz/folder/abc#key",
            ]
        );
    }

    /// A zip on a creator's own server is a link to download, too.
    #[test]
    fn takes_public_links_straight_to_a_file() {
        let html = r#"<p><a href="https://files.example.com/sets/pack.zip">pack</a>
            https://example.org/movie.MP4?key=1 https://example.org/page.html
            https://example.org/about http://192.168.1.2/a.zip http://nas.local/a.zip
            https://n1.pawchive.pw/data/aa/bb/c.png https://kemono.cr/data/a.zip</p>"#;
        assert_eq!(
            file_host_links(html),
            [
                "https://files.example.com/sets/pack.zip",
                "https://example.org/movie.MP4?key=1",
            ]
        );
        // Not from a comment, which anyone can write.
        assert!(comment_links(html).is_empty());
        assert_eq!(comment_links("https://mega.nz/folder/a#k").len(), 1);
    }

    #[test]
    fn finds_file_host_links_once() {
        let html = r#"<p>Full set: <a href="https://mega.nz/folder/abc#key">mega</a></p>
            <p>Mirror https://drive.google.com/file/d/xyz/view?usp=sharing.</p>
            <p>https://mega.nz/folder/abc#key and https://www.dropbox.com/s/q/a.zip?dl=0</p>
            <p>https://bunkr.si/a/zz http://bunkr.local/a.zip https://twitter.com/me https://docs.google.com/forms/d/1AbCdEfGhIjK</p>
            <p>https://docs.google.com/file/d/2</p>
            <p>https://docs.google.com/document/d/1AbCdEfGhIjK/edit</p>"#;
        assert_eq!(
            file_host_links(html),
            [
                "https://mega.nz/folder/abc#key",
                "https://drive.google.com/file/d/xyz/view?usp=sharing",
                "https://www.dropbox.com/s/q/a.zip?dl=0",
                "https://bunkr.si/a/zz",
                "https://docs.google.com/file/d/2",
                "https://docs.google.com/document/d/1AbCdEfGhIjK/edit",
            ]
        );
    }

    #[test]
    fn joins_a_mega_key_written_after_the_link() {
        // As real posts write them: the key after a space, the link itself
        // a hyperlink without it.
        let html = r#"<p><a href="https://mega.nz/file/T4cm1IRK">https://mega.nz/file/T4cm1IRK</a> #cO7-iSoezOPlHu1ABmdziM-wHPUQeXimksZY7g3rJ5o</p>
            <p>trailer : https://mega.nz/file/C59iTDIT #n9uLn5UMPxKP_3ve9LCwQ-IOnc5_OfUBsBlfjvfa04Q Hello guys</p>
            <p>https://mega.nz/folder/AbCdEfGh</p><p>Decryption key: 9ELgROMHalKV81hwrtjixg</p>
            <p>https://mega.nz/folder/ZzZzZzZz キー：GsrlRIZXgNCaDsKm5uGGcw</p>
            <p>https://mega.nz/file/NoKey123 Password: hunter2</p>"#;
        assert_eq!(
            file_host_links(html),
            [
                "https://mega.nz/file/T4cm1IRK#cO7-iSoezOPlHu1ABmdziM-wHPUQeXimksZY7g3rJ5o",
                "https://mega.nz/file/C59iTDIT#n9uLn5UMPxKP_3ve9LCwQ-IOnc5_OfUBsBlfjvfa04Q",
                "https://mega.nz/folder/AbCdEfGh#9ELgROMHalKV81hwrtjixg",
                "https://mega.nz/folder/ZzZzZzZz#GsrlRIZXgNCaDsKm5uGGcw",
                // No key to be found: kept as it is, a password is no key.
                "https://mega.nz/file/NoKey123",
            ]
        );
        // A link with its key keeps it; text after it is not taken.
        assert_eq!(
            file_host_links(
                "<p>https://mega.nz/file/A#key1 #cO7-iSoezOPlHu1ABmdziM-wHPUQeXimksZY7g3rJ5o</p>"
            ),
            ["https://mega.nz/file/A#key1"]
        );
    }

    #[test]
    fn finds_passwords_in_many_languages() {
        let html = "<p>Password: cat123</p><p>パスワード：「にゃん」</p><p>密码：abcd</p>\
                    <p>pass: https://mega.nz/x</p><p>pw: cat123</p><p>compass: north</p>\
                    <p>pass the test</p>";
        assert_eq!(passwords(html), ["cat123", "にゃん", "abcd"]);
        assert!(passwords("<p>Nothing here</p>").is_empty());
    }

    #[test]
    fn writes_a_links_file_only_when_there_is_something() {
        assert!(links_text("T", "u", &[], &[]).is_none());
        let text = links_text("T", "u", &["https://mega.nz/a".into()], &["pw".into()]).unwrap();
        assert_eq!(text, "T\nu\n\nLinks\nhttps://mega.nz/a\n\nPasswords\npw\n");
    }

    #[test]
    fn stops_collecting_from_an_endless_post() {
        let links: String = (0..210)
            .map(|i| format!("<p>https://mega.nz/folder/f{i}#k</p>"))
            .collect();
        assert_eq!(file_host_links(&links).len(), 200);
        let words: String = (0..30).map(|i| format!("<p>pass: word{i}</p>")).collect();
        assert_eq!(passwords(&words).len(), 20);
    }

    #[test]
    fn an_address_without_a_host_is_no_file_host() {
        assert!(!is_file_host(&Url::parse("data:text/plain,x").unwrap()));
    }

    #[test]
    fn a_links_file_names_only_what_there_is() {
        let one = ["x".to_string()];
        let links = links_text("T", "u", &one, &[]).unwrap();
        assert_eq!(links, "T\nu\n\nLinks\nx\n");
        let words = links_text("T", "u", &[], &one).unwrap();
        assert_eq!(words, "T\nu\n\nPasswords\nx\n");
    }
}
