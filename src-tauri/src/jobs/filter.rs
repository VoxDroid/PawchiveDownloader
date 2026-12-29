//! Post and file filters: keywords a post must have, words that skip a post
//! or a file, file types, and a limit on how many posts a scan takes.
//!
//! Terms match case-insensitively as plain text. A term written as `/.../`
//! is a regular expression instead (also case-insensitive).

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

use crate::pawchive::normalize::{category_of, html_to_text};
use crate::pawchive::types::{FileCategory, Post, PostFile};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FilterScope {
    /// The title and the tags.
    #[default]
    Title,
    /// The title, the tags and the post text.
    All,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PostFilter {
    /// A post needs at least one of these (none: every post).
    pub keywords: Vec<String>,
    /// It needs all of them.
    pub all_keywords: bool,
    /// A post with any of these is skipped.
    pub skip_words: Vec<String>,
    pub scope: FilterScope,
    /// A file whose name has any of these is skipped.
    pub file_skip_words: Vec<String>,
    /// Only files with these extensions (none: every extension).
    pub extensions: Vec<String>,
    /// Files with these extensions are skipped.
    pub skip_extensions: Vec<String>,
    /// Files smaller than this many KB are skipped (0: none).
    pub min_size_kb: u32,
    /// Files larger than this many KB are skipped (0: none).
    pub max_size_kb: u32,
    /// Stop a creator scan after this many posts (0: no limit).
    pub max_posts: u32,
}

/// The sizes a file may have, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sizes {
    pub min: u64,
    pub max: u64,
}

impl Sizes {
    pub fn allow(&self, bytes: u64) -> bool {
        (self.min..=self.max).contains(&bytes)
    }
}

pub const MAX_TERMS: usize = 100;
const MAX_TERM_LENGTH: usize = 200;

/// Cleans a list of terms typed by the user: trimmed, deduplicated, bounded,
/// and invalid regular expressions dropped.
pub fn clean_terms(terms: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for term in terms {
        let term: String = term.trim().chars().take(MAX_TERM_LENGTH).collect();
        if term.is_empty() || out.iter().any(|t| t.to_lowercase() == term.to_lowercase()) {
            continue;
        }
        if let Some(pattern) = regex_body(&term) {
            if build_regex(pattern).is_none() {
                continue;
            }
        }
        out.push(term);
        if out.len() >= MAX_TERMS {
            break;
        }
    }
    out
}

/// Extensions without dots, lower case.
pub fn clean_extensions(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for ext in list {
        let ext = ext.trim().trim_start_matches('.').to_lowercase();
        if ext.is_empty() || ext.len() > 16 || out.contains(&ext) {
            continue;
        }
        out.push(ext);
        if out.len() >= MAX_TERMS {
            break;
        }
    }
    out
}

impl PostFilter {
    pub fn cleaned(&self) -> Self {
        let (mut min, mut max) = (self.min_size_kb, self.max_size_kb);
        // The wrong way round, no file would pass.
        if max > 0 && min > max {
            (min, max) = (max, min);
        }
        Self {
            min_size_kb: min,
            max_size_kb: max,
            keywords: clean_terms(&self.keywords),
            all_keywords: self.all_keywords,
            skip_words: clean_terms(&self.skip_words),
            scope: self.scope,
            file_skip_words: clean_terms(&self.file_skip_words),
            extensions: clean_extensions(&self.extensions),
            skip_extensions: clean_extensions(&self.skip_extensions),
            max_posts: self.max_posts.min(1_000_000),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.keywords.is_empty()
            && self.skip_words.is_empty()
            && self.file_skip_words.is_empty()
            && self.extensions.is_empty()
            && self.skip_extensions.is_empty()
            && self.sizes().is_none()
            && self.max_posts == 0
    }

    /// The sizes files may have; None when any will do.
    pub fn sizes(&self) -> Option<Sizes> {
        let bytes = |kb: u32| u64::from(kb) * 1024;
        (self.min_size_kb > 0 || self.max_size_kb > 0).then(|| Sizes {
            min: bytes(self.min_size_kb),
            max: match self.max_size_kb {
                0 => u64::MAX,
                kb => bytes(kb),
            },
        })
    }

    pub fn matcher(&self) -> Matcher {
        Matcher {
            keywords: compile(&self.keywords),
            all_keywords: self.all_keywords,
            skip_words: compile(&self.skip_words),
            scope: self.scope,
            file_skip_words: compile(&self.file_skip_words),
            extensions: self.extensions.clone(),
            skip_extensions: self.skip_extensions.clone(),
        }
    }
}

fn regex_body(term: &str) -> Option<&str> {
    (term.len() > 2 && term.starts_with('/') && term.ends_with('/'))
        .then(|| &term[1..term.len() - 1])
}

fn build_regex(pattern: &str) -> Option<Regex> {
    RegexBuilder::new(pattern)
        .case_insensitive(true)
        .size_limit(1 << 20)
        .build()
        .ok()
}

enum Term {
    Text(String),
    Pattern(Regex),
}

impl Term {
    fn found_in(&self, haystack_lower: &str, haystack: &str) -> bool {
        match self {
            Term::Text(t) => haystack_lower.contains(t.as_str()),
            Term::Pattern(r) => r.is_match(haystack),
        }
    }
}

fn compile(terms: &[String]) -> Vec<Term> {
    terms
        .iter()
        .filter_map(|t| match regex_body(t) {
            Some(p) => build_regex(p).map(Term::Pattern),
            None => Some(Term::Text(t.to_lowercase())),
        })
        .collect()
}

/// A compiled filter.
pub struct Matcher {
    keywords: Vec<Term>,
    all_keywords: bool,
    skip_words: Vec<Term>,
    scope: FilterScope,
    file_skip_words: Vec<Term>,
    extensions: Vec<String>,
    skip_extensions: Vec<String>,
}

impl Matcher {
    /// Whether a post passes the keyword and skip-word rules.
    pub fn accepts_post(&self, post: &Post) -> bool {
        if self.keywords.is_empty() && self.skip_words.is_empty() {
            return true;
        }
        let mut text = format!("{}\n{}", post.title, post.tags.join("\n"));
        if self.scope == FilterScope::All {
            text.push('\n');
            text.push_str(&html_to_text(&post.content_html));
        }
        let lower = text.to_lowercase();
        if self.skip_words.iter().any(|t| t.found_in(&lower, &text)) {
            return false;
        }
        let mut keywords = self.keywords.iter();
        self.keywords.is_empty()
            || if self.all_keywords {
                keywords.all(|t| t.found_in(&lower, &text))
            } else {
                keywords.any(|t| t.found_in(&lower, &text))
            }
    }

    /// Whether a file passes the extension and file-name rules.
    pub fn accepts_file(&self, file: &PostFile) -> bool {
        self.accepts(&file.name, &file.ext)
    }

    fn accepts(&self, name: &str, ext: &str) -> bool {
        let ext = ext.to_lowercase();
        if !self.extensions.is_empty() && !self.extensions.contains(&ext) {
            return false;
        }
        if self.skip_extensions.contains(&ext) {
            return false;
        }
        let lower = name.to_lowercase();
        !self
            .file_skip_words
            .iter()
            .any(|t| t.found_in(&lower, name))
    }

    /// The same for a file behind an outside link, which only its name tells
    /// of: also whether its kind is one of those wanted.
    pub fn accepts_name(&self, name: &str, categories: &[FileCategory]) -> bool {
        let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
        categories.contains(&category_of(&ext.to_lowercase())) && self.accepts(name, ext)
    }
}

/// Removes the given words from a name (case-insensitive), then tidies the
/// spaces and separators left behind.
pub fn remove_words(name: &str, words: &[String]) -> String {
    if words.is_empty() {
        return name.to_string();
    }
    let mut out = name.to_string();
    for word in words {
        let pattern = match regex_body(word) {
            Some(p) => p.to_string(),
            None => regex::escape(word),
        };
        if let Some(re) = build_regex(&pattern) {
            out = re.replace_all(&out, "").into_owned();
        }
    }
    static SPACES: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"\s{2,}").unwrap());
    static EMPTY: std::sync::LazyLock<Regex> =
        std::sync::LazyLock::new(|| Regex::new(r"[\[\(\{]\s*[\]\)\}]").unwrap());
    let out = EMPTY.replace_all(&out, "");
    let out = SPACES.replace_all(&out, " ");
    out.trim_matches(|c: char| c.is_whitespace() || c == '-' || c == '_')
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pawchive::types::FileRole;

    fn post(title: &str, tags: &[&str], content: &str) -> Post {
        Post {
            id: "1".into(),
            service: "fanbox".into(),
            creator_id: "2".into(),
            title: title.into(),
            content_html: content.into(),
            published: None,
            added: None,
            edited: None,
            tags: tags.iter().map(|t| t.to_string()).collect(),
            files: vec![],
            url: String::new(),
            next_id: None,
            prev_id: None,
            incomplete: false,
            links: vec![],
            passwords: vec![],
            embed: None,
        }
    }

    fn file(name: &str) -> PostFile {
        let ext = name
            .rsplit_once('.')
            .map(|(_, e)| e.to_lowercase())
            .unwrap_or_default();
        PostFile {
            index: 1,
            role: FileRole::Attachment,
            name: name.into(),
            ext,
            hash: None,
            path: String::new(),
            url: None,
            thumbnail_url: None,
            preview_only: false,
            temp_url: None,
            category: FileCategory::Other,
        }
    }

    fn terms(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn keywords_and_skip_words() {
        let f = PostFilter {
            keywords: terms(&["Comic", "/ch(apter)?\\s*\\d+/"]),
            skip_words: terms(&["WIP"]),
            ..Default::default()
        }
        .cleaned();
        let m = f.matcher();
        assert!(m.accepts_post(&post("My comic page", &[], "")));
        assert!(m.accepts_post(&post("Chapter 12", &[], "")));
        assert!(m.accepts_post(&post("x", &["comic"], "")));
        assert!(!m.accepts_post(&post("Comic wip", &[], "")));
        assert!(!m.accepts_post(&post("Sketch", &[], "<p>comic</p>")));
        let all = PostFilter {
            scope: FilterScope::All,
            ..f
        }
        .matcher();
        assert!(all.accepts_post(&post("Sketch", &[], "<p>comic</p>")));
        assert!(PostFilter::default()
            .matcher()
            .accepts_post(&post("", &[], "")));

        let every = PostFilter {
            keywords: terms(&["comic", "colour"]),
            all_keywords: true,
            ..Default::default()
        }
        .cleaned()
        .matcher();
        assert!(every.accepts_post(&post("Comic", &["Colour"], "")));
        assert!(!every.accepts_post(&post("Comic", &[], "")));
    }

    #[test]
    fn files_by_extension_and_name() {
        let f = PostFilter {
            extensions: terms(&[".PNG", "jpg", "png"]),
            file_skip_words: terms(&["preview"]),
            ..Default::default()
        }
        .cleaned();
        assert_eq!(f.extensions, ["png", "jpg"]);
        let m = f.matcher();
        assert!(m.accepts_file(&file("a.PNG")));
        assert!(!m.accepts_file(&file("a.psd")));
        assert!(!m.accepts_file(&file("Preview_1.png")));
        let skip = PostFilter {
            skip_extensions: terms(&["psd"]),
            ..Default::default()
        }
        .cleaned()
        .matcher();
        assert!(skip.accepts_file(&file("a.png")));
        assert!(!skip.accepts_file(&file("a.PSD")));
    }

    #[test]
    fn files_of_an_outside_link_by_name_and_kind() {
        let m = PostFilter {
            skip_extensions: terms(&["psd"]),
            file_skip_words: terms(&["wip"]),
            ..Default::default()
        }
        .cleaned()
        .matcher();
        let images = [FileCategory::Image, FileCategory::Other];
        assert!(m.accepts_name("a.PNG", &images));
        assert!(!m.accepts_name("layers.PSD", &FileCategory::ALL));
        assert!(!m.accepts_name("WIP 2.png", &images));
        assert!(!m.accepts_name("movie.mp4", &images));
        // Without an ending it is of the other kind.
        assert!(m.accepts_name("readme", &images));
        assert!(!m.accepts_name("readme", &[FileCategory::Image]));
    }

    #[test]
    fn cleans_terms() {
        let t = clean_terms(&terms(&[" a ", "A", "", "/(/", "/ok/"]));
        assert_eq!(t, ["a", "/ok/"]);
        assert!(PostFilter::default().is_empty());
    }

    #[test]
    fn removes_words_from_names() {
        let words = terms(&["[HD]", "patreon", "/v\\d+/"]);
        assert_eq!(remove_words("Cat [HD] - Patreon v2", &words), "Cat");
        assert_eq!(remove_words("(patreon) Dog_", &words), "Dog");
        assert_eq!(remove_words("keep", &[]), "keep");
    }

    #[test]
    fn lists_of_terms_stay_bounded() {
        let many: Vec<String> = (0..MAX_TERMS + 5).map(|i| format!("w{i}")).collect();
        let cleaned = clean_terms(&many);
        assert_eq!(cleaned.len(), MAX_TERMS);
        assert_eq!(cleaned.last().unwrap(), "w99");
        let exts = clean_extensions(&many);
        assert_eq!(exts.len(), MAX_TERMS);
        assert_eq!(
            clean_extensions(&terms(&["", ".", "seventeen-letters", "a", "A"])),
            ["a"]
        );
        // A broken pattern that was never cleaned matches nothing and takes
        // nothing out of a name.
        let broken = PostFilter {
            skip_words: terms(&["/(/"]),
            ..Default::default()
        };
        assert!(broken.matcher().accepts_post(&post("(", &[], "")));
        assert_eq!(remove_words("a ( b", &terms(&["/(/"])), "a ( b");
        assert!(!PostFilter {
            max_posts: 2,
            ..Default::default()
        }
        .is_empty());
    }

    #[test]
    fn sizes_have_a_smallest_and_a_largest() {
        let filter = |min_size_kb, max_size_kb| PostFilter {
            min_size_kb,
            max_size_kb,
            ..Default::default()
        };
        let allowed = |min, max, bytes| filter(min, max).cleaned().sizes().unwrap().allow(bytes);
        assert_eq!(filter(0, 0).sizes(), None);
        assert!(filter(0, 0).is_empty());
        assert!(!filter(1, 0).is_empty() && !filter(0, 1).is_empty());
        assert!(!allowed(2, 0, 2047) && allowed(2, 0, 2048) && allowed(2, 0, u64::MAX));
        assert!(allowed(0, 2, 0) && allowed(0, 2, 2048) && !allowed(0, 2, 2049));
        // The wrong way round they are put right.
        assert!(!allowed(9, 2, 1024) && allowed(9, 2, 5000) && !allowed(9, 2, 10_000));
    }
}
