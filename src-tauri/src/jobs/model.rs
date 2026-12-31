//! Download jobs and their items. A job is what the user asked for (a post, a
//! selection, a whole creator); its items are the files, texts and archives
//! that make it up. Jobs are saved as JSON so they survive a crash.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::filter::{PostFilter, Sizes};
use crate::pawchive::types::{FileCategory, Post, PostFile};
use crate::pawchive::urls::Site;
use crate::settings::{ConflictAction, ContentFormat, DownloadMode, PreviewOnlyAction, Settings};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Resolving,
    Queued,
    Running,
    Paused,
    Done,
    Failed,
    Cancelled,
}

impl JobStatus {
    pub fn finished(self) -> bool {
        matches!(
            self,
            JobStatus::Done | JobStatus::Failed | JobStatus::Cancelled
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemStatus {
    Pending,
    Active,
    Done,
    Failed,
    Skipped,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkipReason {
    Duplicate,
    PreviewOnly,
    NoRelay,
    Exists,
    /// Nothing to save (a post without comments).
    Empty,
    /// Smaller or larger than the filter allows.
    Size,
    /// The site said lately that it does not have the file any more.
    Gone,
    /// Left out by the file filters, or by hand.
    LeftOut,
    /// A link to a host that only lets a web browser in.
    Browser,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobOptions {
    pub mode: DownloadMode,
    pub categories: Vec<FileCategory>,
    pub save_content: ContentFormat,
    pub save_metadata: bool,
    #[serde(default)]
    pub save_links: bool,
    #[serde(default)]
    pub save_comments: bool,
    #[serde(default)]
    pub save_announcements: bool,
    /// Also what earlier versions of an edited post had.
    #[serde(default)]
    pub save_older: bool,
    /// End the scan of a creator where everything is downloaded already.
    #[serde(default)]
    pub stop_at_known: bool,
    /// (Only said when it is on: what a creator was scanned with before the
    /// setting was there still counts.)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub complete_folders: bool,
    /// Give files the date of their post.
    #[serde(default)]
    pub post_dates: bool,
    #[serde(default)]
    pub download_links: bool,
    /// Look for links in the comments, too. (Only said when it is on, like
    /// `complete_folders`.)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub comment_links: bool,
    /// "off", "keep" or "delete".
    #[serde(default = "extract_off")]
    pub extract_archives: String,
    pub preview_only: PreviewOnlyAction,
    pub skip_downloaded: bool,
    pub verify_hashes: bool,
    pub thumbnail_fallback: bool,
    pub folder_template: String,
    pub file_template: String,
    pub archive_template: String,
    pub conflict_action: ConflictAction,
    pub zip_max_size_mb: u32,
    pub zip_videos_separately: bool,
    /// Where this job saves; fixed when the job is created.
    pub download_dir: String,
    #[serde(default)]
    pub filter: PostFilter,
    #[serde(default)]
    pub apply_post_filter: bool,
    /// Words taken out of post titles and file names.
    #[serde(default)]
    pub name_remove: Vec<String>,
    /// Only the files with these checksums.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<Vec<String>>,
    /// Only these of the outside links.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_links: Option<Vec<String>>,
    /// Only these files behind them, picked by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_files: Option<Vec<String>>,
    /// What a locked link among them gave when its password was typed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_link: Option<String>,
}

/// Per-job changes to the settings, sent by the UI.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct JobOverrides {
    pub mode: Option<DownloadMode>,
    pub categories: Option<Vec<FileCategory>>,
    pub save_content: Option<ContentFormat>,
    pub save_metadata: Option<bool>,
    pub save_comments: Option<bool>,
    pub save_announcements: Option<bool>,
    pub save_older: Option<bool>,
    pub download_links: Option<bool>,
    pub links_in_comments: Option<bool>,
    pub preview_only: Option<PreviewOnlyAction>,
    pub skip_downloaded: Option<bool>,
    pub download_dir: Option<String>,
    /// Replaces the filter from the settings.
    pub filter: Option<PostFilter>,
    /// Apply the post rules of the filter to the posts of a list of links
    /// too (they otherwise apply to creator scans only).
    pub apply_post_filter: Option<bool>,
    /// Only the files with these checksums, which they are held against.
    pub only: Option<Vec<String>>,
    /// Also files another post has, as copies.
    pub complete_folders: Option<bool>,
    /// Only these of the posts' outside links.
    pub only_links: Option<Vec<String>>,
    /// Only these files behind them, by what their host calls them.
    pub link_files: Option<Vec<String>>,
    /// What a locked link gave when its password was typed: the link with its
    /// key. (The password itself is never part of a job.)
    pub opened_link: Option<String>,
}

impl JobOptions {
    pub fn from_settings(s: &Settings, o: &JobOverrides) -> Self {
        let mut categories = o
            .categories
            .clone()
            .unwrap_or_else(|| s.enabled_categories());
        if s.fast_mode && o.categories.is_none() {
            categories = FileCategory::ALL.to_vec();
        }
        let download_dir = o
            .download_dir
            .clone()
            .filter(|d| crate::settings::usable_download_dir(d))
            .unwrap_or_else(|| s.download_dir.clone());
        let mode = o.mode.unwrap_or(s.download_mode);
        // A list of addresses comes alone.
        let files = mode != DownloadMode::Links;
        // Single files wanted again come without the texts of their posts.
        let extras = files && (o.only.is_none() || mode.archive().is_some());
        let save_content = o.save_content.unwrap_or(s.save_content);
        // (That list has a second one, of the outside links.)
        let save_links = (extras || !files) && s.save_links;
        let download_links = extras && o.download_links.unwrap_or(s.download_outside_links);
        Self {
            mode,
            categories,
            save_content: if extras {
                save_content
            } else {
                ContentFormat::None
            },
            save_metadata: extras && o.save_metadata.unwrap_or(s.save_metadata),
            save_links,
            save_comments: extras && o.save_comments.unwrap_or(s.save_comments),
            save_announcements: extras && o.save_announcements.unwrap_or(s.save_announcements),
            save_older: files && o.save_older.unwrap_or(s.save_older),
            stop_at_known: s.stop_at_known,
            complete_folders: o.complete_folders.unwrap_or(s.complete_folders)
                && o.skip_downloaded.unwrap_or(s.skip_downloaded),
            post_dates: s.post_dates,
            download_links,
            comment_links: o.only.is_none()
                && o.links_in_comments.unwrap_or(s.links_in_comments)
                && (save_links || download_links),
            extract_archives: s.extract_archives.clone(),
            preview_only: o.preview_only.unwrap_or(s.preview_only),
            skip_downloaded: o.skip_downloaded.unwrap_or(s.skip_downloaded),
            verify_hashes: s.verify_hashes || o.only.is_some(),
            thumbnail_fallback: s.thumbnail_fallback,
            folder_template: s.folder_template.clone(),
            file_template: s.file_template.clone(),
            archive_template: s.archive_template.clone(),
            conflict_action: s.conflict_action,
            zip_max_size_mb: s.zip_max_size_mb,
            zip_videos_separately: s.zip_videos_separately,
            download_dir,
            filter: o.filter.as_ref().unwrap_or(&s.filter).cleaned(),
            apply_post_filter: o.apply_post_filter.unwrap_or(false),
            name_remove: s.name_remove.clone(),
            only: o.only.clone(),
            only_links: o.only_links.clone(),
            link_files: o.link_files.clone(),
            opened_link: o.opened_link.clone(),
        }
    }

    /// Stands for what decides which files behind a link are left out: the
    /// picks of the download, else its filters, and what was skipped by hand.
    pub fn link_mark(&self, pick: Option<&[String]>, skip: &[String]) -> String {
        let sorted = |ids: &[String]| {
            let mut ids = ids.to_vec();
            ids.sort();
            ids
        };
        let kinds = FileCategory::ALL.iter();
        let kinds: Vec<_> = kinds.filter(|k| self.categories.contains(k)).collect();
        let f = &self.filter;
        let by = match pick {
            Some(pick) => serde_json::json!([sorted(pick), sorted(skip)]),
            None => serde_json::json!([
                kinds,
                f.extensions,
                f.skip_extensions,
                f.file_skip_words,
                f.min_size_kb,
                f.max_size_kb,
                sorted(skip)
            ]),
        };
        hex::encode(Sha256::digest(by.to_string().as_bytes()))
    }

    /// Whether a file is one of those the job is for.
    pub fn wants(&self, file: &PostFile) -> bool {
        let Some(only) = &self.only else {
            return true;
        };
        // (An archive has previews in it that nobody knows the content of.)
        let listed = |h: &String| only.iter().any(|o| o.eq_ignore_ascii_case(h));
        file.hash.as_ref().is_some_and(listed)
            || (file.preview_only && self.mode.archive().is_some())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PostRef {
    pub service: String,
    pub creator_id: String,
    pub post_id: String,
}

impl PostRef {
    pub fn key(&self) -> String {
        format!("{}:{}:{}", self.service, self.creator_id, self.post_id)
    }

    pub fn from_key(key: &str) -> Option<Self> {
        let mut parts = key.splitn(3, ':').map(str::to_string);
        Some(Self {
            service: parts.next()?,
            creator_id: parts.next()?,
            post_id: parts.next()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatorInfo {
    pub service: String,
    pub id: String,
    pub name: String,
}

/// How to fetch one file's bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSource {
    /// Direct URL, when known up front. Of a relayed file: the temporary
    /// link the site sent with the post, good for a while.
    pub url: Option<String>,
    /// The full file has to come from the post page's temporary relay.
    pub relay: bool,
    /// Storage path, used to find the relay link on the post page.
    pub path: String,
    /// Original name, the fallback key for relay lookup.
    pub name: String,
    /// Thumbnail to save instead when the media server keeps failing.
    #[serde(default)]
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZipEntry {
    /// Path inside the archive.
    pub name: String,
    #[serde(default)]
    pub source: Option<FileSource>,
    #[serde(default)]
    pub text: Option<String>,
    pub hash: Option<String>,
    pub category: FileCategory,
    /// Fetched into the staging folder already (survives restarts).
    #[serde(default)]
    pub fetched: bool,
    #[serde(default)]
    pub failed: bool,
    /// A thumbnail in place of the file: the size filter is not about it.
    #[serde(default)]
    pub preview: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ItemKind {
    #[serde(rename_all = "camelCase")]
    File {
        source: FileSource,
        hash: Option<String>,
        category: FileCategory,
    },
    #[serde(rename_all = "camelCase")]
    Text { text: String },
    #[serde(rename_all = "camelCase")]
    Zip {
        entries: Vec<ZipEntry>,
        #[serde(default)]
        parts: u32,
    },
    /// The post's comments, fetched when the item runs.
    #[serde(rename_all = "camelCase")]
    Comments { title: String, url: String },
    /// What older versions of the post had that it does not have any more.
    /// They are looked up when the item runs, which adds their files to the
    /// job; the item itself writes the list of them.
    #[serde(rename_all = "camelCase")]
    Older {
        title: String,
        url: String,
        /// What the post has now: the marks of its files and of its text.
        now: Vec<String>,
    },
    /// The addresses of the files of all posts of the job.
    #[serde(rename_all = "camelCase")]
    Links { urls: Vec<String> },
    /// The creator's announcements, fetched when the item runs.
    #[serde(rename_all = "camelCase")]
    Announcements { name: String },
    /// A link to an outside file host; the files behind it are found and
    /// downloaded when the item runs.
    #[serde(rename_all = "camelCase")]
    External {
        url: String,
        host: crate::hosts::Host,
    },
    /// A link to a host that only lets a web browser in: nothing to fetch,
    /// it is listed to be opened by hand.
    #[serde(rename_all = "camelCase")]
    Browser { url: String },
}

/// The service of a download of a shared link by itself, which is of no post.
pub const LINK_SERVICE: &str = "link";

/// The files behind an outside link, one by one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Shared {
    /// The ones picked by hand; none for all that the filters let through.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pick: Option<Vec<String>>,
    /// The ones the user left out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skip: Vec<String>,
    /// What the link had when it was last looked at.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<SharedFile>,
    /// A file was asked for again while the item was at work.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
    /// The link a locked one gave when its password was typed. (The password
    /// itself is nowhere.)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unlocked: Option<String>,
}

impl Shared {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn tally(&self) -> Option<Tally> {
        let count = |state| self.files.iter().filter(|f| f.state == state).count() as u32;
        (!self.files.is_empty()).then(|| Tally {
            total: self.files.len() as u32,
            done: count(FileState::Done) + count(FileState::Saved),
            failed: count(FileState::Failed),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedFile {
    /// What its host calls it.
    pub id: String,
    /// With the folders it lies in.
    pub name: String,
    pub size: Option<u64>,
    pub state: FileState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileState {
    Waiting,
    Active,
    Done,
    /// Downloaded before, and still there.
    Saved,
    LeftOut,
    /// Another file has its name, and stays.
    Exists,
    Failed,
    /// Its item ended before its turn came.
    NotTried,
}

/// One file of a link as the window lists it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SharedFileView {
    #[serde(flatten)]
    pub file: SharedFile,
    /// Left out by the user.
    pub skipped: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Tally {
    pub total: u32,
    pub done: u32,
    pub failed: u32,
}

fn extract_off() -> String {
    "off".into()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub post: PostRef,
    /// Short label shown in the UI (file name).
    pub label: String,
    /// Target path relative to the job's download folder.
    pub path: String,
    /// The absolute file actually written, fixed at the first start so a
    /// resumed transfer keeps writing to the same file.
    #[serde(default)]
    pub target: Option<String>,
    pub status: ItemStatus,
    pub attempts: u32,
    pub bytes: u64,
    pub total_bytes: u64,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub skip_reason: Option<SkipReason>,
    /// Do not start again before this time (epoch ms), for retry backoff.
    #[serde(default)]
    pub not_before: Option<i64>,
    /// Saved as a thumbnail because the full file was not available.
    #[serde(default)]
    pub fallback: bool,
    /// Times this item waited for the network to come back.
    #[serde(default)]
    pub waits: u32,
    /// When it failed (epoch ms), for retrying it automatically later.
    #[serde(default)]
    pub failed_at: Option<i64>,
    /// Automatic retries it has had.
    #[serde(default)]
    pub auto_retries: u32,
    /// It failed for a reason that stays: a link that leads nowhere.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hopeless: bool,
    /// Passwords found in the post, for unpacking archives.
    #[serde(default)]
    pub passwords: Vec<String>,
    /// Asked to download again although it was there already: neither the
    /// library nor an existing file skips it, and the file is replaced.
    #[serde(default)]
    pub force: bool,
    /// The date its files get (epoch ms), when they are to have the post's.
    #[serde(default)]
    pub date: Option<i64>,
    /// The sizes its files may have; none for files picked by hand.
    #[serde(default)]
    pub sizes: Option<Sizes>,
    #[serde(default, skip_serializing_if = "Shared::is_empty")]
    pub shared: Shared,
    /// Archives it saved that are still packed, though they were to be
    /// unpacked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpack: Vec<Left>,
    /// A file that is saved while its unpacking still waits (paused, or the
    /// app closed): it is not fetched again, whatever else was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_unpack: Option<String>,
    #[serde(flatten)]
    pub kind: ItemKind,
}

/// An archive that is still packed, and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Left {
    /// The part of it the item saved.
    pub path: String,
    pub why: LeftWhy,
    /// The part that is not there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LeftWhy {
    Locked,
    /// The password typed for it did not open it.
    WrongPassword,
    Missing,
    Damaged,
    NoRoom,
    Stopped,
    /// It could not be written where it was to go.
    NotWritten,
    /// The archive is not where it was saved any more.
    Gone,
}

impl Item {
    pub fn is_open(&self) -> bool {
        matches!(self.status, ItemStatus::Pending | ItemStatus::Active)
    }
    /// Whether a file still needs a temporary link, even if none is live.
    pub fn is_temporary(&self) -> bool {
        self.has_relay(|_| true)
    }

    pub fn has_relay(&self, matches: impl Fn(&FileSource) -> bool) -> bool {
        let wanted = |source: &FileSource| source.relay && matches(source);
        match &self.kind {
            ItemKind::File { source, .. } => wanted(source),
            ItemKind::Zip { entries, .. } => entries
                .iter()
                .any(|e| !e.fetched && !e.failed && e.source.as_ref().is_some_and(wanted)),
            _ => false,
        }
    }

    /// Forgets temporary links that are of no use any more, so that nobody
    /// looks at them again.
    pub fn keep_relays(&mut self, live: impl Fn(&str) -> bool) {
        let check = |source: &mut FileSource| {
            if source.relay && source.url.as_deref().is_some_and(|url| !live(url)) {
                source.url = None;
            }
        };
        match &mut self.kind {
            ItemKind::File { source, .. } => check(source),
            ItemKind::Zip { entries, .. } => entries
                .iter_mut()
                .filter_map(|e| e.source.as_mut())
                .for_each(check),
            _ => {}
        }
    }

    pub fn hash(&self) -> Option<&str> {
        match &self.kind {
            ItemKind::File { hash, .. } => hash.as_deref(),
            _ => None,
        }
    }
    /// The marks of all files in it, also of an archive.
    pub fn hashes(&self) -> Vec<&str> {
        match &self.kind {
            ItemKind::Zip { entries, .. } => {
                entries.iter().filter_map(|e| e.hash.as_deref()).collect()
            }
            _ => self.hash().into_iter().collect(),
        }
    }
    pub fn kind_name(&self) -> &'static str {
        match self.kind {
            ItemKind::File { .. } => "file",
            ItemKind::Text { .. }
            | ItemKind::Comments { .. }
            | ItemKind::Older { .. }
            | ItemKind::Links { .. }
            | ItemKind::Announcements { .. } => "text",
            ItemKind::Zip { .. } => "zip",
            ItemKind::External { .. } => "link",
            ItemKind::Browser { .. } => "browser",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStats {
    pub total: u32,
    pub done: u32,
    pub failed: u32,
    pub skipped: u32,
    /// Skipped because they were downloaded before and are still there.
    #[serde(default)]
    pub already: u32,
    /// Links that only a web browser can open (counted as skipped, too).
    #[serde(default)]
    pub browser: u32,
    /// Items with an archive that is still packed (done all the same).
    #[serde(default)]
    pub packed: u32,
    pub cancelled: u32,
    pub active: u32,
    pub bytes: u64,
    pub total_bytes: u64,
    /// How far the running items are, summed as fractions (0..active).
    pub partial: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scan {
    pub pages: u32,
    pub posts: u32,
    pub matched: u32,
}

/// The files picked in posts, by the post.
pub type Picks = BTreeMap<String, Vec<u32>>;

/// What the UI sends to start a job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum JobRequest {
    #[serde(rename_all = "camelCase")]
    Posts {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        creator: Option<CreatorInfo>,
        posts: Vec<SelectedPost>,
        #[serde(default)]
        options: JobOverrides,
    },
    #[serde(rename_all = "camelCase")]
    Refs {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        creator: Option<CreatorInfo>,
        refs: Vec<PostRef>,
        /// Which files of these posts (by post), when not all of them.
        #[serde(default, skip_serializing_if = "Picks::is_empty")]
        picks: Picks,
        #[serde(default)]
        options: JobOverrides,
    },
    #[serde(rename_all = "camelCase")]
    Creator {
        service: String,
        creator_id: String,
        #[serde(default)]
        query: Option<String>,
        /// Only posts with this tag.
        #[serde(default)]
        tag: Option<String>,
        /// Only these posts; all of the creator's posts when omitted.
        #[serde(default)]
        post_ids: Option<Vec<String>>,
        /// Only posts published after this ISO date.
        #[serde(default)]
        since: Option<String>,
        /// Only posts published before this ISO date.
        #[serde(default)]
        until: Option<String>,
        #[serde(default)]
        options: JobOverrides,
    },
    /// The first posts that a search of a whole site finds, by any creator.
    #[serde(rename_all = "camelCase")]
    Search {
        site: Site,
        query: String,
        /// How many results are looked at.
        limit: u32,
        #[serde(default)]
        options: JobOverrides,
    },
    /// A shared link by itself (Mega, Google Drive and the like).
    #[serde(rename_all = "camelCase")]
    Link {
        url: String,
        /// What the share is called, when it is known.
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        options: JobOverrides,
    },
}

impl JobRequest {
    pub fn options_mut(&mut self) -> &mut JobOverrides {
        match self {
            JobRequest::Posts { options, .. }
            | JobRequest::Refs { options, .. }
            | JobRequest::Creator { options, .. }
            | JobRequest::Search { options, .. }
            | JobRequest::Link { options, .. } => options,
        }
    }

    pub fn options(&self) -> &JobOverrides {
        match self {
            JobRequest::Posts { options, .. }
            | JobRequest::Refs { options, .. }
            | JobRequest::Creator { options, .. }
            | JobRequest::Search { options, .. }
            | JobRequest::Link { options, .. } => options,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectedPost {
    pub post: Post,
    #[serde(default)]
    pub file_indexes: Option<Vec<u32>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub created_at: i64,
    #[serde(default)]
    pub started_at: Option<i64>,
    #[serde(default)]
    pub finished_at: Option<i64>,
    pub title: String,
    pub subtitle: String,
    pub creator: Option<CreatorInfo>,
    pub status: JobStatus,
    pub options: JobOptions,
    /// Kept while the job still has to look up its posts.
    #[serde(default)]
    pub request: Option<JobRequest>,
    #[serde(default)]
    pub scan: Option<Scan>,
    pub post_count: u32,
    pub items: Vec<Item>,
    #[serde(default)]
    pub error: Option<String>,
    /// Posts to re-create this job later from history ("download again").
    pub refs: Vec<PostRef>,
    /// What was asked for, to notice the same download queued twice.
    #[serde(default)]
    pub signature: Option<String>,
    /// What is complete of the creator once all of this job is done.
    #[serde(default)]
    pub whole: Option<Whole>,
    /// Whose posts it has, when they are not all by `creator`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub others: Vec<CreatorInfo>,
    /// What was asked for beside the settings, for "download again".
    #[serde(default)]
    pub asked: JobOverrides,
    #[serde(default, skip_serializing_if = "Picks::is_empty")]
    pub picks: Picks,
    /// Times its lookup was tried again by itself after it failed.
    #[serde(default)]
    pub lookups: u32,
    /// The site does not have what was asked for.
    #[serde(default)]
    pub gone: bool,
    /// Items that were over before the app was closed, of posts still to be
    /// planned again: by their ids, as they were.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub noted: BTreeMap<String, Item>,
}

/// Up to when a creator is downloaded without a gap.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Whole {
    /// What was asked for of the creator.
    pub of: String,
    /// The options it was downloaded with: others may want other files.
    pub how: String,
    /// The date of the newest post.
    pub newest: String,
    /// When all is to be looked through again: the sites did not have some of
    /// the files, and may have them by then.
    #[serde(default)]
    pub again: Option<i64>,
}

/// The light version of a job sent to the UI several times a second.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobSummary {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub creator: Option<CreatorInfo>,
    pub status: JobStatus,
    pub mode: DownloadMode,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub post_count: u32,
    pub stats: JobStats,
    pub scan: Option<Scan>,
    /// Ended before all its posts were looked up; a retry goes on with them.
    pub lookup_left: bool,
    pub error: Option<String>,
    /// Bytes per second over the last few seconds.
    pub speed: f64,
    /// Labels of the items transferring right now.
    pub current: Vec<String>,
    pub folder: String,
    /// The page this download came from, to open it in Browse again.
    pub browse_url: Option<String>,
}

/// The page a download came from: the post when there is one, else the
/// creator (when all its posts share one).
pub fn browse_url(creator: Option<&CreatorInfo>, refs: &[PostRef]) -> Option<String> {
    use crate::pawchive::urls::page;
    if let [only] = refs {
        return Some(page::post(&only.service, &only.creator_id, &only.post_id));
    }
    if let Some(c) = creator {
        return Some(page::creator(&c.service, &c.id));
    }
    let first = refs.first()?;
    refs.iter()
        .all(|r| r.service == first.service && r.creator_id == first.creator_id)
        .then(|| page::creator(&first.service, &first.creator_id))
}

/// One item as the job details view shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemView {
    pub id: String,
    pub kind: &'static str,
    pub label: String,
    pub path: String,
    pub target: Option<String>,
    pub status: ItemStatus,
    pub bytes: u64,
    pub total_bytes: u64,
    pub attempts: u32,
    pub error: Option<String>,
    pub skip_reason: Option<SkipReason>,
    pub fallback: bool,
    pub service: String,
    pub creator_id: String,
    pub post_id: String,
    /// The fetched files are being written into the archive.
    pub building: bool,
    /// The outside link it is for.
    pub link: Option<String>,
    /// How the files behind that link are.
    pub files: Option<Tally>,
    /// An archive of it is being unpacked.
    pub unpacking: bool,
    /// The first of its archives that is still packed.
    pub left: Option<Left>,
}

pub fn compute_stats(items: &[Item]) -> JobStats {
    let mut s = JobStats {
        total: items.len() as u32,
        ..Default::default()
    };
    for item in items {
        s.packed += u32::from(!item.unpack.is_empty());
        match item.status {
            ItemStatus::Done => s.done += 1,
            ItemStatus::Failed => s.failed += 1,
            ItemStatus::Skipped => {
                s.skipped += 1;
                if item.skip_reason == Some(SkipReason::Browser) {
                    s.browser += 1;
                }
                if matches!(
                    item.skip_reason,
                    Some(SkipReason::Duplicate | SkipReason::Exists)
                ) {
                    s.already += 1;
                }
            }
            ItemStatus::Cancelled => s.cancelled += 1,
            ItemStatus::Active => {
                s.active += 1;
                if item.total_bytes > 0 {
                    s.partial += (item.bytes as f64 / item.total_bytes as f64).min(1.0);
                }
            }
            ItemStatus::Pending => {}
        }
        s.bytes += item.bytes;
        s.total_bytes += item.total_bytes.max(item.bytes);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pawchive::urls::page;

    fn of(service: &str, creator_id: &str, post_id: &str) -> PostRef {
        PostRef {
            service: service.into(),
            creator_id: creator_id.into(),
            post_id: post_id.into(),
        }
    }

    #[test]
    fn only_the_files_asked_for_are_wanted() {
        let file = |hash: Option<&str>, preview_only: bool| {
            serde_json::from_value::<PostFile>(serde_json::json!({
                "index": 1, "role": "attachment", "name": "a.png", "ext": "png",
                "hash": hash, "path": "/a.png", "url": null, "thumbnailUrl": null,
                "previewOnly": preview_only, "category": "image",
            }))
            .unwrap()
        };
        let options = |mode, only: Option<&str>| {
            let only = only.map(|h| vec![h.to_string()]);
            let overrides = JobOverrides {
                mode: Some(mode),
                only,
                ..Default::default()
            };
            JobOptions::from_settings(&Settings::default(), &overrides)
        };
        let files = [
            file(Some("AB"), false),
            file(Some("cd"), false),
            file(None, false),
            file(None, true),
        ];
        let wanted = |o: &JobOptions| files.iter().map(|f| o.wants(f)).collect::<Vec<_>>();
        let single = options(DownloadMode::Individual, Some("ab"));
        assert_eq!(wanted(&single), [true, false, false, false]);
        assert_eq!(single.save_content, ContentFormat::None);
        // An archive is made anew as it was, with previews and texts.
        let archive = options(DownloadMode::Zip, Some("ab"));
        assert_eq!(wanted(&archive), [true, false, false, true]);
        assert_ne!(archive.save_content, ContentFormat::None);
        let all = options(DownloadMode::Individual, None);
        assert_eq!(wanted(&all), [true; 4]);
    }

    #[test]
    fn a_download_leads_back_to_its_post_or_creator() {
        let creator = CreatorInfo {
            service: "fanbox".into(),
            id: "5".into(),
            name: "Cat".into(),
        };
        let one = of("patreon", "7", "1");
        let same = [one.clone(), of("patreon", "7", "2")];
        let mixed = [one.clone(), of("patreon", "8", "2")];
        assert_eq!(
            browse_url(Some(&creator), std::slice::from_ref(&one)),
            Some(page::post("patreon", "7", "1"))
        );
        assert_eq!(
            browse_url(Some(&creator), &mixed),
            Some(page::creator("fanbox", "5"))
        );
        assert_eq!(browse_url(None, &same), Some(page::creator("patreon", "7")));
        assert_eq!(browse_url(None, &mixed), None);
        assert_eq!(browse_url(None, &[]), None);
    }

    #[test]
    fn a_job_takes_what_was_asked_over_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let folder = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
        let mut settings = Settings {
            download_dir: folder("settings"),
            fast_mode: true,
            ..Default::default()
        };
        settings.categories.insert(FileCategory::Video, false);
        let none = JobOptions::from_settings(&settings, &JobOverrides::default());
        // Fast mode takes every kind of file, unless kinds were picked.
        assert_eq!(none.categories, FileCategory::ALL.to_vec());
        assert_eq!(none.download_dir, settings.download_dir);
        let mut request = JobRequest::Refs {
            picks: Default::default(),
            title: None,
            creator: None,
            refs: vec![],
            options: JobOverrides::default(),
        };
        let asked = request.options_mut();
        asked.categories = Some(vec![FileCategory::Image]);
        asked.download_dir = Some(folder("other"));
        let picked = JobOptions::from_settings(&settings, asked);
        assert_eq!(picked.categories, [FileCategory::Image]);
        assert_eq!(picked.download_dir, folder("other"));
        // A folder that cannot be used is not.
        asked.download_dir = Some("not/absolute".into());
        let unusable = JobOptions::from_settings(&settings, asked);
        assert_eq!(unusable.download_dir, settings.download_dir);
        // A job saved before archives could be unpacked leaves them.
        let mut saved = serde_json::to_value(&none).unwrap();
        saved.as_object_mut().unwrap().remove("extractArchives");
        let old: JobOptions = serde_json::from_value(saved).unwrap();
        assert_eq!(old.extract_archives, "off");
    }

    #[test]
    fn a_jobs_numbers_add_up_from_its_items() {
        let creator = CreatorInfo {
            service: "fanbox".into(),
            id: "5".into(),
            name: "Cat".into(),
        };
        let options = JobOptions::from_settings(&Settings::default(), &JobOverrides::default());
        let item = |status, reason, bytes, total_bytes| {
            let mut item = crate::jobs::plan::announcements_item(&options, &creator, 0);
            item.status = status;
            item.skip_reason = reason;
            item.bytes = bytes;
            item.total_bytes = total_bytes;
            item
        };
        let items = [
            item(ItemStatus::Done, None, 10, 10),
            item(ItemStatus::Failed, None, 3, 0),
            item(ItemStatus::Skipped, Some(SkipReason::Duplicate), 0, 0),
            item(ItemStatus::Skipped, Some(SkipReason::Exists), 0, 0),
            item(ItemStatus::Skipped, Some(SkipReason::Empty), 0, 0),
            item(ItemStatus::Cancelled, None, 0, 0),
            item(ItemStatus::Active, None, 5, 20),
            // Size not known yet.
            item(ItemStatus::Active, None, 7, 0),
            item(ItemStatus::Pending, None, 0, 4),
        ];
        let s = compute_stats(&items);
        assert_eq!(
            (s.total, s.done, s.failed, s.skipped, s.already),
            (9, 1, 1, 3, 2)
        );
        assert_eq!((s.cancelled, s.active, s.partial), (1, 2, 0.25));
        assert_eq!((s.bytes, s.total_bytes), (25, 44));
        assert!(items[6].is_open() && items[8].is_open() && !items[0].is_open());

        let mut other = items[0].clone();
        assert_eq!((other.kind_name(), other.hash()), ("text", None));
        for (kind, name) in [
            (
                ItemKind::File {
                    source: FileSource {
                        url: None,
                        relay: false,
                        path: String::new(),
                        name: String::new(),
                        thumbnail: None,
                    },
                    hash: Some("h".into()),
                    category: FileCategory::Image,
                },
                "file",
            ),
            (ItemKind::Text { text: "t".into() }, "text"),
            (
                ItemKind::Comments {
                    title: "t".into(),
                    url: "u".into(),
                },
                "text",
            ),
            (
                ItemKind::Zip {
                    entries: vec![],
                    parts: 0,
                },
                "zip",
            ),
            (
                ItemKind::External {
                    url: "https://mega.nz/folder/x#k".into(),
                    host: crate::hosts::detect("https://mega.nz/folder/x#k").unwrap(),
                },
                "link",
            ),
        ] {
            other.kind = kind;
            assert_eq!(other.kind_name(), name);
            assert_eq!(other.hash(), (name == "file").then_some("h"));
        }
    }
}
