//! Shapes of the Pawchive JSON API (a Kemono fork) as observed on pawchive.pw,
//! and the normalized models the rest of the app works with.

use serde::{Deserialize, Deserializer, Serialize};

use serde::de::Error as _;
use serde_json::Value;

/// Accepts a string or a number (the API is not consistent about ids).
/// Anything else is refused: an entry without a usable id is left out.
fn string_or_number<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    match Value::deserialize(d)? {
        Value::String(s) if !s.trim().is_empty() => Ok(s),
        Value::Number(n) => Ok(n.to_string()),
        _ => Err(D::Error::custom("not an id")),
    }
}

// The site's answers are read leniently: a field of the wrong type (a title
// that is an object, a file that is a string) is treated as missing instead
// of losing the post, or the whole page of fifty posts with it.

fn lenient_text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => Some(s),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

fn lenient_bool<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    Ok(Value::deserialize(d)?.as_bool())
}

fn lenient_count<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    Ok(Value::deserialize(d)?.as_u64())
}

fn file_of(value: Value) -> Option<RawFile> {
    value
        .is_object()
        .then(|| serde_json::from_value(value).ok())
        .flatten()
}

fn lenient_file<'de, D: Deserializer<'de>>(d: D) -> Result<Option<RawFile>, D::Error> {
    Ok(file_of(Value::deserialize(d)?))
}

fn lenient_files<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<RawFile>>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Array(items) => Some(items.into_iter().filter_map(file_of).collect()),
        _ => None,
    })
}

/// An id that is safe in a web address and a folder name: no slashes, no
/// `..`, nothing invisible. Ids on the sites are numbers or short words.
pub fn usable_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.chars().any(|c| c != '.')
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '@'))
}

/// A file entry as the API returns it. An empty object when a post has no file.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct RawFile {
    #[serde(default, deserialize_with = "lenient_text")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "lenient_text")]
    pub path: Option<String>,
    /// Media server that holds the full file, e.g. `https://n1.pawchive.pw`.
    #[serde(default, deserialize_with = "lenient_text")]
    pub server: Option<String>,
    /// The site only keeps the thumbnail; the full file is not on its servers.
    #[serde(default, deserialize_with = "lenient_bool")]
    pub preview_only: Option<bool>,
    /// The full file for a while, when only its preview stays.
    #[serde(default, deserialize_with = "lenient_text")]
    pub temp_url: Option<String>,
    /// The same for a video, whose `temp_url` is only for watching it.
    #[serde(default, deserialize_with = "lenient_text")]
    pub temp_download_url: Option<String>,
    /// The site has it for some weeks only, and nothing of it afterwards.
    #[serde(default, deserialize_with = "lenient_bool")]
    pub deferred: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawPost {
    #[serde(deserialize_with = "string_or_number")]
    pub id: String,
    #[serde(deserialize_with = "string_or_number")]
    pub user: String,
    pub service: String,
    #[serde(default, deserialize_with = "lenient_text")]
    pub title: Option<String>,
    #[serde(default, deserialize_with = "lenient_text")]
    pub content: Option<String>,
    /// Listing endpoints send a short HTML excerpt instead of `content`.
    #[serde(default, deserialize_with = "lenient_text")]
    pub substring: Option<String>,
    #[serde(default, deserialize_with = "lenient_text")]
    pub added: Option<String>,
    #[serde(default, deserialize_with = "lenient_text")]
    pub published: Option<String>,
    #[serde(default, deserialize_with = "lenient_text")]
    pub edited: Option<String>,
    #[serde(default, deserialize_with = "lenient_file")]
    pub file: Option<RawFile>,
    #[serde(default, deserialize_with = "lenient_files")]
    pub attachments: Option<Vec<RawFile>>,
    #[serde(default)]
    pub tags: Option<serde_json::Value>,
    /// A video or page shown in the post; an empty object when there is none.
    #[serde(default)]
    pub embed: Option<serde_json::Value>,
    #[serde(default)]
    pub next: Option<serde_json::Value>,
    #[serde(default)]
    pub prev: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RawProfile {
    #[serde(deserialize_with = "string_or_number")]
    pub id: String,
    #[serde(default, deserialize_with = "lenient_text")]
    pub name: Option<String>,
    pub service: String,
    #[serde(default, deserialize_with = "lenient_text")]
    pub public_id: Option<String>,
    #[serde(default)]
    pub updated: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "lenient_count")]
    pub post_count: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileCategory {
    Image,
    Video,
    Audio,
    Archive,
    Document,
    Text,
    Other,
}

impl FileCategory {
    pub const ALL: [FileCategory; 7] = [
        FileCategory::Image,
        FileCategory::Video,
        FileCategory::Audio,
        FileCategory::Archive,
        FileCategory::Document,
        FileCategory::Text,
        FileCategory::Other,
    ];
}

/// Where a file came from inside a post.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileRole {
    File,
    Attachment,
    Inline,
}

impl FileRole {
    pub fn as_str(self) -> &'static str {
        match self {
            FileRole::File => "file",
            FileRole::Attachment => "attachment",
            FileRole::Inline => "inline",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostFile {
    /// 1-based position among the post's unique files, used for numbering.
    pub index: u32,
    pub role: FileRole,
    /// Original file name as uploaded.
    pub name: String,
    /// Lower-case extension without the dot, may be empty.
    pub ext: String,
    /// Content hash taken from the storage path (sha256 hex) when available.
    pub hash: Option<String>,
    /// Server path as the API sent it. Empty for a file that is there for some
    /// weeks only.
    pub path: String,
    /// Direct download URL, or None when the site only has a preview.
    pub url: Option<String>,
    pub thumbnail_url: Option<String>,
    pub preview_only: bool,
    /// Where the full file of a preview-only one is for a while.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_url: Option<String>,
    pub category: FileCategory,
}

/// What a post shows from another site (a video on YouTube, Vimeo...).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Embed {
    pub url: String,
    pub title: Option<String>,
}

/// An earlier state of a post that was edited or imported again.
#[derive(Debug, Clone, PartialEq)]
pub struct Older {
    /// The site's number for it.
    pub id: String,
    pub post: Post,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Post {
    pub id: String,
    pub service: String,
    pub creator_id: String,
    pub title: String,
    pub content_html: String,
    pub published: Option<String>,
    pub added: Option<String>,
    pub edited: Option<String>,
    pub tags: Vec<String>,
    pub files: Vec<PostFile>,
    pub url: String,
    pub next_id: Option<String>,
    pub prev_id: Option<String>,
    /// Listings leave out some files (marked `deferred`, without a path); the
    /// full post has them.
    #[serde(default)]
    pub incomplete: bool,
    /// Links to outside file hosts (Mega, Google Drive...) found in the text.
    #[serde(default)]
    pub links: Vec<String>,
    /// Archive passwords found in the text.
    #[serde(default)]
    pub passwords: Vec<String>,
    #[serde(default)]
    pub embed: Option<Embed>,
}

impl Post {
    /// Whether the site can have older versions of this post: only when it
    /// was edited, and on Pawchive only when that was after the site first
    /// took it in (`added` stays that time there), since it cannot know what
    /// was before.
    pub fn may_have_older(&self) -> bool {
        let later = |than: &Option<String>| match (&self.edited, than) {
            (Some(edited), Some(than)) => edited > than,
            _ => true,
        };
        let pawchive = super::urls::split_service(&self.service).0 == super::urls::Site::Pawchive;
        later(&self.published) && (!pawchive || later(&self.added))
    }

    /// Whether the post has this tag, however it is written.
    pub fn has_tag(&self, tag: &str) -> bool {
        let wanted = tag.trim().to_lowercase();
        self.tags.iter().any(|t| t.trim().to_lowercase() == wanted)
    }
}

/// A comment under a post.
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    #[serde(deserialize_with = "string_or_number")]
    pub id: String,
    #[serde(default, alias = "parent_id")]
    pub parent_id: Option<serde_json::Value>,
    #[serde(default, alias = "commenter_name", deserialize_with = "lenient_text")]
    pub commenter_name: Option<String>,
    #[serde(default, deserialize_with = "lenient_text")]
    pub content: Option<String>,
    #[serde(default, deserialize_with = "lenient_text")]
    pub published: Option<String>,
}

/// A creator's announcement (community post).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct Announcement {
    #[serde(default, deserialize_with = "lenient_text")]
    pub content: Option<String>,
    #[serde(default, deserialize_with = "lenient_text")]
    pub added: Option<String>,
    #[serde(default, deserialize_with = "lenient_text")]
    pub published: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Creator {
    pub id: String,
    pub service: String,
    pub name: String,
    pub public_id: Option<String>,
    pub url: String,
    pub icon_url: String,
    pub banner_url: String,
    pub updated: Option<String>,
    pub post_count: Option<u64>,
    /// The channels of a Discord server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<ChannelName>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelName {
    pub id: String,
    pub name: String,
}

/// A temporary, signed link to the full version of a preview-only file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayLink {
    pub url: String,
    /// Unix epoch milliseconds after which the link stops working, if known.
    pub expires_at: Option<i64>,
    /// File name the page offers for the download.
    pub name: Option<String>,
}

#[cfg(test)]
mod lenient_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn odd_fields_are_read_as_missing_instead_of_losing_the_post() {
        let raw: RawPost = serde_json::from_value(json!({
            "id": 12,
            "user": "7",
            "service": "patreon",
            "title": { "en": "x" },
            "content": null,
            "published": 1700000000,
            "file": "not a file",
            "attachments": [null, "x", { "name": 3, "path": "/ab/cd.png", "preview_only": "yes" }],
        }))
        .unwrap();
        assert_eq!(raw.id, "12");
        assert_eq!(raw.title, None);
        assert_eq!(raw.published.as_deref(), Some("1700000000"));
        assert_eq!(raw.file, None);
        let files = raw.attachments.unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name.as_deref(), Some("3"));
        assert_eq!(files[0].preview_only, None);
    }

    #[test]
    fn an_entry_without_a_real_id_is_refused() {
        for id in [json!(null), json!(""), json!("  "), json!({}), json!([1])] {
            let raw = serde_json::from_value::<RawPost>(
                json!({ "id": id, "user": "7", "service": "patreon" }),
            );
            assert!(raw.is_err(), "{id}");
        }
    }

    #[test]
    fn ids_that_could_leave_a_folder_are_not_usable() {
        for ok in ["123", "abc_def-9", "user@site", "v1.2", "ねこ"] {
            assert!(usable_id(ok), "{ok}");
        }
        for bad in ["", ".", "..", "a/b", "a\\b", "x y", "a\u{0}b", "a\u{202E}b"] {
            assert!(!usable_id(bad), "{bad:?}");
        }
        assert!(!usable_id(&"1".repeat(129)));
    }

    #[test]
    fn an_answer_that_breaks_off_is_an_error() {
        for broken in [
            r#"{"id":"#,
            r#"{"title":"#,
            r#"{"file":"#,
            r#"{"attachments":"#,
            r#"{"file":{"preview_only":"#,
        ] {
            assert!(serde_json::from_str::<RawPost>(broken).is_err(), "{broken}");
        }
        let flag = r#"{"preview_only":"#;
        assert!(serde_json::from_str::<RawFile>(flag).is_err());
        let broken = r#"{"post_count":"#;
        assert!(serde_json::from_str::<RawProfile>(broken).is_err());
    }

    #[test]
    fn counts_and_lists_of_the_wrong_kind_are_left_out() {
        let profile = |count: serde_json::Value| {
            let raw = json!({ "id": 1, "service": "fanbox", "post_count": count });
            serde_json::from_value::<RawProfile>(raw)
                .unwrap()
                .post_count
        };
        assert_eq!(profile(json!(4)), Some(4));
        assert_eq!(profile(json!("4")), None);
        let raw = json!({ "id": 1, "user": 2, "service": "x", "attachments": {} });
        let post: RawPost = serde_json::from_value(raw).unwrap();
        assert_eq!(post.attachments, None);
        let roles = [FileRole::File, FileRole::Attachment, FileRole::Inline];
        assert_eq!(
            roles.map(FileRole::as_str),
            ["file", "attachment", "inline"]
        );
    }

    /// The same rules when the answer is read straight from its text.
    #[test]
    fn reads_odd_fields_from_the_text_of_an_answer() {
        let read = |text: &str| serde_json::from_str::<RawProfile>(text);
        let numbers = read(r#"{"id":5,"service":"x","name":6,"public_id":null}"#).unwrap();
        assert_eq!(numbers.id, "5");
        assert_eq!(numbers.name.as_deref(), Some("6"));
        assert_eq!(numbers.public_id, None);
        assert!(read(r#"{"id":true,"service":"x"}"#).is_err());
        let post: RawPost = serde_json::from_str(
            r#"{"id":"1","user":"2","service":"x","title":"t","file":{},"attachments":7}"#,
        )
        .unwrap();
        assert_eq!(post.title.as_deref(), Some("t"));
        assert_eq!(post.attachments, None);
        let listed: RawPost = serde_json::from_str(
            r#"{"id":"1","user":"2","service":"x","attachments":[{"path":"/a"},"junk"]}"#,
        )
        .unwrap();
        assert_eq!(listed.attachments.map(|files| files.len()), Some(1));
    }
}
