//! File name sanitizing. Every path segment is cleaned so it is valid on
//! Windows, macOS and Linux, cannot hide its real extension and cannot point
//! outside the download folder.

use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::UnicodeNormalization;

pub const MAX_SEGMENT_LENGTH: usize = 120;
pub const MAX_PATH_LENGTH: usize = 240;
/// Linux and macOS limit a name to 255 bytes of UTF-8 (a Japanese character
/// takes 3), Windows to 255 UTF-16 units. 200 bytes leaves room for the
/// `.part` suffix and a ` (12)` number added later.
pub const MAX_SEGMENT_BYTES: usize = 200;

// Windows also keeps `COM¹`-`COM³` and `LPT¹`-`LPT³` (superscript digits).
static RESERVED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(con|prn|aux|nul|com[\d¹²³]|lpt[\d¹²³]|conin\$|conout\$|clock\$)$").unwrap()
});
// Extensions the shell treats as shortcuts or system hooks, and the one of
// files that are still being written: `a.zip.part` is where `a.zip` grows.
static SHELL_EXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\.(lnk|local|scf|url|website|desktop|library-ms|searchconnector-ms|search-ms|theme|themepack|pif|sys|cpl|cfg|ini|part)$").unwrap()
});
static SPACES: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

fn is_invisible(c: char) -> bool {
    matches!(c as u32,
        0x0000..=0x001f | 0x007f..=0x009f | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x2069 | 0xfeff)
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

fn take_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// The longest start of `s` within `max_chars` characters and `max_bytes`
/// bytes, never cutting a character in half.
fn take_within(s: &str, max_chars: usize, max_bytes: usize) -> &str {
    let mut end = 0;
    for (count, (i, c)) in s.char_indices().enumerate() {
        if count >= max_chars || i + c.len_utf8() > max_bytes {
            break;
        }
        end = i + c.len_utf8();
    }
    &s[..end]
}

/// Shortens a name to `max` characters and `MAX_SEGMENT_BYTES` bytes,
/// keeping a short extension.
pub fn truncate_keeping_extension(value: &str, max: usize) -> String {
    if char_len(value) <= max && value.len() <= MAX_SEGMENT_BYTES {
        return value.to_string();
    }
    let ext = match value.rfind('.') {
        Some(dot) if dot > 0 && char_len(&value[dot..]) <= 12 => &value[dot..],
        _ => "",
    };
    let stem = take_within(
        value,
        max.saturating_sub(char_len(ext)),
        MAX_SEGMENT_BYTES.saturating_sub(ext.len()),
    )
    .trim_end();
    format!("{stem}{ext}")
}

/// Whether Windows takes a name for one of its devices, whatever follows a
/// dot.
pub fn is_device_name(name: &str) -> bool {
    // (`NUL .jpg` is the device, too, up to Windows 10.)
    let stem = name.split('.').next().unwrap_or(name);
    RESERVED.is_match(stem.trim_end())
}

pub fn sanitize_segment(input: &str, fallback: &str) -> String {
    let mut value: String = input
        .nfc()
        .map(|c| {
            if matches!(c, '\t' | '\n' | '\r') {
                ' '
            } else {
                c
            }
        })
        .filter(|c| !is_invisible(*c))
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
                '_'
            } else {
                c
            }
        })
        .collect();
    value = SPACES.replace_all(&value, " ").trim().to_string();
    value = value
        .trim_start_matches(['.', '~', ' '])
        .trim_end_matches(['.', ' '])
        .to_string();
    if value.is_empty() {
        value = fallback.to_string();
    }
    if is_device_name(&value) {
        value = format!("_{value}");
    }
    let marked = |mut value: String| {
        if SHELL_EXT.is_match(&value) {
            value.push('_');
        }
        value
    };
    value = truncate_keeping_extension(&marked(value), MAX_SEGMENT_LENGTH);
    // (Again: what was cut off can have hidden one.)
    let value = marked(value.trim_end_matches(['.', ' ']).to_string());
    if value.is_empty() {
        fallback.to_string()
    } else {
        value
    }
}

/// Cleans a relative path. Empty segments, `.` and `..` are dropped so a name
/// from the server can never point outside the download folder.
pub fn sanitize_path(input: &str) -> String {
    let segments: Vec<String> = input
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "." && *s != "..")
        .map(|s| sanitize_segment(s, "_"))
        .collect();
    if segments.is_empty() {
        return "_".into();
    }
    fit_path_length(segments)
}

/// So much of the path is for the file name. The folders share the rest,
/// whatever the file is called: all files of a post are in one.
const FILE_ROOM: usize = 60;

/// Shortens the longest folder names until they fit, then the file name.
fn fit_path_length(mut segments: Vec<String>) -> String {
    let file = segments.pop().unwrap_or_default();
    let room = MAX_PATH_LENGTH - FILE_ROOM;
    // (With the slash after each.)
    let total = |s: &[String]| s.iter().map(|x| char_len(x) + 1).sum::<usize>();
    while total(&segments) > room {
        let mut longest = 0;
        for i in 1..segments.len() {
            if char_len(&segments[i]) > char_len(&segments[longest]) {
                longest = i;
            }
        }
        let current = segments[longest].clone();
        let excess = total(&segments) - room;
        let target = char_len(&current).saturating_sub(excess).max(8);
        if target >= char_len(&current) {
            // All of them are that short: those in the middle go.
            segments.remove(1);
            continue;
        }
        // A folder: one name alone is short enough already. A cleaned name
        // starts with neither a space nor a dot, so something is left.
        segments[longest] = take_chars(&current, target)
            .trim_end_matches(|c: char| c.is_whitespace() || c == '.')
            .to_string();
    }
    let left = MAX_PATH_LENGTH - total(&segments);
    segments.push(truncate_keeping_extension(&file, left));
    segments.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_segments() {
        assert_eq!(sanitize_segment("a<b>:c\"d|e?f*g", "_"), "a_b__c_d_e_f_g");
        assert_eq!(sanitize_segment("  ..hidden. ", "_"), "hidden");
        assert_eq!(sanitize_segment("CON.txt", "_"), "_CON.txt");
        assert_eq!(sanitize_segment("evil\u{202e}gpj.exe", "_"), "evilgpj.exe");
        assert_eq!(sanitize_segment("link.lnk", "_"), "link.lnk_");
        assert_eq!(sanitize_segment("a.zip.part", "_"), "a.zip.part_");
        // Nor when it only shows once a long name is cut.
        let hidden = format!("{}.scf.1234567890123", "a".repeat(116));
        assert!(sanitize_segment(&hidden, "_").ends_with(".scf_"));
        assert_eq!(sanitize_segment("tab\tand\nnew", "_"), "tab and new");
        assert_eq!(sanitize_segment("...", "x"), "x");
        // Long CJK names stay within the byte limit of Linux and macOS.
        let cjk = sanitize_segment(&format!("{}.jpg", "\u{540d}".repeat(300)), "_");
        assert!(cjk.len() <= MAX_SEGMENT_BYTES, "{}", cjk.len());
        assert!(cjk.ends_with(".jpg"));
        assert_eq!(cjk.chars().count(), (MAX_SEGMENT_BYTES - 4) / 3 + 4);
        let folder = sanitize_segment(&"\u{9577}".repeat(200), "_");
        assert!(folder.len() <= MAX_SEGMENT_BYTES);
        let long = format!("{}.png", "a".repeat(200));
        let out = sanitize_segment(&long, "_");
        assert_eq!(out.chars().count(), MAX_SEGMENT_LENGTH);
        assert!(out.ends_with(".png"));
    }

    #[test]
    fn never_escapes_the_root() {
        assert_eq!(sanitize_path("../../etc/passwd"), "etc/passwd");
        assert_eq!(sanitize_path("a\\..\\b//c"), "a/b/c");
        assert_eq!(sanitize_path("/"), "_");
    }

    #[test]
    fn fits_long_paths() {
        let path = format!(
            "{}/{}/{}.jpg",
            "f".repeat(110),
            "g".repeat(110),
            "n".repeat(100)
        );
        let out = sanitize_path(&path);
        assert!(out.chars().count() <= MAX_PATH_LENGTH, "{}", out.len());
        assert!(out.ends_with(".jpg"));
        let unicode = format!("{}/{}.png", "日".repeat(130), "本".repeat(130));
        assert!(sanitize_path(&unicode).chars().count() <= MAX_PATH_LENGTH);
        // A folder cut right after a dot loses the dot (Windows drops a
        // trailing one, so the folder written would not be the one asked for).
        let dotted = format!(
            "{}.{}/{}/file.png",
            "a".repeat(57),
            "b".repeat(62),
            "c".repeat(120)
        );
        let dotted_out = sanitize_path(&dotted);
        assert!(dotted_out.chars().count() <= MAX_PATH_LENGTH);
        assert_eq!(dotted_out.split('/').next().unwrap(), "a".repeat(57));
        // Deep nesting of short folders still fits: middle folders go first.
        let deep = format!("{}/file.png", vec!["abcdefgh"; 35].join("/"));
        let deep_out = sanitize_path(&deep);
        assert!(deep_out.chars().count() <= MAX_PATH_LENGTH, "{deep_out}");
        assert!(deep_out.starts_with("abcdefgh/"));
        assert!(deep_out.ends_with("/abcdefgh/file.png"));
    }

    /// Files with short and long names of one post are in one folder.
    #[test]
    fn the_folder_does_not_depend_on_the_file() {
        for post in [100, 120] {
            let folder = format!("Pawchive/{}/{}", "c".repeat(60), "p".repeat(post));
            let folder_of = |file: &str| {
                let path = sanitize_path(&format!("{folder}/{file}"));
                assert!(path.chars().count() <= MAX_PATH_LENGTH);
                path.rsplit_once('/').unwrap().0.to_string()
            };
            let long = format!("02_{}.png", "n".repeat(110));
            assert_eq!(folder_of("01.png"), folder_of(&long));
            assert_eq!(folder_of("01.png") == folder, post == 100);
        }
    }

    #[test]
    fn short_folders_leave_the_cut_to_the_file_name() {
        // Folders of 8 characters cannot shrink: the file name does.
        let path = format!("{}/{}.png", vec!["abcdefgh"; 20].join("/"), "n".repeat(116));
        let out = sanitize_path(&path);
        assert!(out.chars().count() <= MAX_PATH_LENGTH, "{out}");
        assert_eq!(out.matches("abcdefgh").count(), 20);
        assert!(out.ends_with("n.png"));
        assert_eq!(truncate_keeping_extension("short.txt", 120), "short.txt");
        assert_eq!(sanitize_segment("abc", ""), "abc");
        assert_eq!(sanitize_segment(". .", ""), "");
        assert_eq!(take_chars("ab", 5), "ab");
    }
}

#[cfg(test)]
mod hostile {
    use super::*;

    /// Names a server or a template could produce that try to escape the
    /// download folder, crash a file system or hide what a file is.
    #[test]
    fn hostile_names_stay_safe() {
        let zalgo = format!("a{}", "\u{0301}".repeat(2000));
        let long = "x".repeat(10_000);
        let emoji = "😀".repeat(300);
        let cjk = "漢".repeat(300);
        let inputs = [
            r"..\..\Windows\System32",
            "../../../etc/passwd",
            "....//....//x",
            "/absolute/path",
            r"C:\Users\x",
            r"\\server\share\x",
            "a\u{0}b/c\u{7}d",
            "\u{202e}gpj.exe",
            "CON",
            "con.txt",
            "NUL.tar.gz",
            "COM1/LPT9/aux ",
            " . / .. / ... ",
            "file.exe",
            "trailing. . .",
            "%2e%2e/%2e%2e/x",
            &zalgo,
            &long,
            &emoji,
            &cjk,
            "",
            "/",
            "\u{feff}\u{200b}",
        ];
        for input in inputs {
            let out = sanitize_path(input);
            assert!(!out.is_empty(), "{input:?}");
            assert!(
                !out.starts_with('/') && !out.starts_with('\\'),
                "{input:?} -> {out}"
            );
            for seg in out.split('/') {
                assert!(
                    !seg.is_empty() && seg != "." && seg != "..",
                    "{input:?} -> {out}"
                );
                assert!(
                    seg.len() <= MAX_SEGMENT_BYTES + 4,
                    "{input:?}: {} bytes",
                    seg.len()
                );
                assert!(
                    !seg.ends_with('.') && !seg.ends_with(' '),
                    "{input:?} -> {seg:?}"
                );
                assert!(
                    !seg.contains(['\\', ':', '*', '?', '"', '<', '>', '|']),
                    "{seg:?}"
                );
                assert!(!seg.chars().any(is_invisible), "{input:?} -> {seg:?}");
                let stem = seg.split('.').next().unwrap_or(seg);
                assert!(!RESERVED.is_match(stem), "{input:?} -> {seg:?}");
            }
            assert!(out.chars().count() <= MAX_PATH_LENGTH + 10, "{input:?}");
        }
    }
}

#[cfg(test)]
mod reserved_tests {
    use super::*;

    #[test]
    fn windows_also_reserves_superscript_device_names() {
        for name in ["COM¹", "lpt²", "CONIN$", "conout$.txt", "NUL .jpg"] {
            assert_ne!(sanitize_segment(name, "_"), name, "{name}");
        }
        assert_eq!(sanitize_segment("COM10", "_"), "COM10");
        // Explorer opens these by itself, or starts what they name.
        for name in ["a.library-ms", "a.searchconnector-ms", "a.website", "a.PIF"] {
            assert_eq!(sanitize_segment(name, "_"), format!("{name}_"));
        }
    }

    #[test]
    fn the_longest_folder_is_shortened_first() {
        let long = "m".repeat(110);
        let path = sanitize_path(&format!("short/{long}/{long}{long}/name.png"));
        assert!(char_len(&path) <= MAX_PATH_LENGTH, "{path}");
        assert!(path.starts_with("short/"), "{path}");
        assert!(path.ends_with("/name.png"), "{path}");
    }
}
