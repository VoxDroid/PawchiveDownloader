//! Records kept in the library: history entries, watched creators, favorites.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::jobs::model::{CreatorInfo, JobOverrides, JobStatus, Picks, PostRef};
use crate::naming::template::parse_date;
use crate::pawchive::discord::is_discord;
use crate::pawchive::types::Post;
use crate::pawchive::urls::PAGE_SIZE;
use crate::settings::DownloadMode;

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileCounts {
    pub done: u32,
    pub failed: u32,
    pub skipped: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub creator: Option<CreatorInfo>,
    pub mode: DownloadMode,
    pub status: JobStatus,
    pub created_at: i64,
    pub started_at: Option<i64>,
    pub finished_at: i64,
    pub post_count: u32,
    pub files: FileCounts,
    pub bytes: u64,
    /// Absolute folder that holds the job's files.
    pub folder: String,
    /// One saved file, used to reveal the folder in the file manager.
    #[serde(default)]
    pub first_file: Option<String>,
    pub refs: Vec<PostRef>,
    #[serde(default)]
    pub errors: Vec<String>,
    /// Whose posts they were, when not all by `creator`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub creators: Vec<CreatorShare>,
    /// What was asked for beside the settings, and which files of the posts.
    #[serde(default)]
    pub asked: JobOverrides,
    #[serde(default, skip_serializing_if = "Picks::is_empty")]
    pub picks: Picks,
}

/// What one creator had in a download with posts of several.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatorShare {
    #[serde(flatten)]
    pub creator: CreatorInfo,
    pub files: u32,
    pub bytes: u64,
}

impl HistoryEntry {
    /// Every creator it names.
    pub fn named(&self) -> impl Iterator<Item = &CreatorInfo> {
        let others = self.creators.iter().map(|s| &s.creator);
        self.creator.iter().chain(others)
    }

    #[cfg(test)]
    pub fn sample(id: &str, finished_at: i64) -> Self {
        Self {
            id: id.into(),
            title: "T".into(),
            subtitle: String::new(),
            creator: None,
            mode: DownloadMode::Individual,
            status: JobStatus::Done,
            created_at: 0,
            started_at: None,
            finished_at,
            post_count: 1,
            files: FileCounts::default(),
            bytes: 0,
            folder: String::new(),
            first_file: None,
            refs: vec![],
            errors: vec![],
            creators: vec![],
            asked: Default::default(),
            picks: Default::default(),
        }
    }
}

pub const SEEN_LIMIT: usize = 300;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewPost {
    pub id: String,
    pub title: String,
    pub published: Option<String>,
    pub files: u32,
}

/// A creator the user follows for new posts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchEntry {
    pub key: String,
    pub service: String,
    pub creator_id: String,
    /// Only the posts with this tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    /// The id of a Discord channel, which stays when it gets another name.
    /// Known once a message was seen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    /// The creator's name.
    pub name: String,
    pub added_at: i64,
    pub last_checked_at: Option<i64>,
    /// The last check that worked.
    #[serde(default)]
    pub good_at: Option<i64>,
    /// Ids of the newest posts already seen (bounded).
    pub seen_ids: Vec<String>,
    pub new_posts: Vec<NewPost>,
    pub error: Option<String>,
    /// Queue new posts for download automatically when found.
    pub auto_download: bool,
    /// How this creator's new posts are downloaded.
    #[serde(default)]
    pub options: WatchOptions,
    /// When the site last had news of this creator, as of the last look for
    /// posts it added late (see `add_late`).
    #[serde(default)]
    pub updated_seen: Option<String>,
    /// When older pages were last looked through for such posts.
    #[serde(default)]
    pub late_checked_at: Option<i64>,
    /// When the site was last asked whether it has such posts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_at: Option<i64>,
    /// Came from another site, and was not checked on this one yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub moved: bool,
}

/// Per-creator choices for the watchlist; empty fields use the settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WatchOptions {
    /// Absolute folder for this creator's downloads.
    pub download_dir: Option<String>,
    pub mode: Option<crate::settings::DownloadMode>,
    /// Which new posts and files to take.
    pub filter: Option<crate::jobs::filter::PostFilter>,
    /// Only these kinds of files (none: the ones Settings name).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub categories: Option<Vec<crate::pawchive::types::FileCategory>>,
}

/// `service:creator`, or `service:creator?tag`. A site takes a tag however it
/// is written, so two spellings are one entry.
pub fn watch_key(service: &str, creator_id: &str, tag: Option<&str>) -> String {
    let creator = format!("{service}:{creator_id}");
    match tag {
        Some(tag) => format!("{creator}?{}", tag.to_lowercase()),
        None => creator,
    }
}

impl WatchEntry {
    pub fn new(service: &str, creator_id: &str, tag: Option<&str>, name: &str, now: i64) -> Self {
        Self {
            key: watch_key(service, creator_id, tag),
            service: service.into(),
            creator_id: creator_id.into(),
            tag: tag.map(str::to_string),
            channel: None,
            name: name.into(),
            added_at: now,
            last_checked_at: None,
            good_at: None,
            seen_ids: vec![],
            new_posts: vec![],
            error: None,
            auto_download: false,
            options: WatchOptions::default(),
            updated_seen: None,
            late_checked_at: None,
            asked_at: None,
            moved: false,
        }
    }

    /// The creator's name, with the tag that is followed.
    pub fn title(&self) -> String {
        match &self.tag {
            Some(tag) => format!("{} #{tag}", self.name),
            None => self.name.clone(),
        }
    }

    /// Learns from its messages which channel is followed, and what it is
    /// called now. `taken` are the keys of the watchlist.
    pub fn know_channel(&mut self, posts: &[Post], taken: &[String]) {
        let (Some(post), true) = (posts.first(), is_discord(&self.service)) else {
            return;
        };
        self.channel = post.id.split_once('-').map(|(id, _)| id.to_string());
        let name = post.tags.first().map(String::as_str);
        let key = watch_key(&self.service, &self.creator_id, name);
        if key != self.key && !taken.contains(&key) {
            self.tag = name.map(str::to_string);
            self.key = key;
        }
    }

    /// Follows the same creator on another site. Posts are numbered alike
    /// there, so what was seen stays seen, and what is new stays new.
    pub fn move_to(&mut self, service: &str) {
        self.key = watch_key(service, &self.creator_id, self.tag.as_deref());
        self.service = service.into();
        // (A failed check was the other site's.)
        if self.error.take().is_some() {
            self.last_checked_at = None;
        }
        self.good_at = None;
        self.updated_seen = None;
        self.late_checked_at = None;
        self.asked_at = None;
        self.moved = true;
    }

    /// Applies a fresh first page of posts (newest first). The first check
    /// only records a baseline, so following a creator does not flag their
    /// whole back catalogue as new. Returns the posts found new this time.
    pub fn apply_check(&mut self, page: &[Post], now: i64) -> Vec<NewPost> {
        // No successful check yet: never checked, or every check so far
        // failed (offline, the site down). A failed first check must not
        // turn the next good one into "the whole first page is new".
        let baseline =
            self.seen_ids.is_empty() && (self.last_checked_at.is_none() || self.error.is_some());
        // The other site had not all of the older posts, maybe: only what comes
        // before the first one known is new.
        let first_known = |p: &Post| self.seen_ids.contains(&p.id);
        let newest = match std::mem::take(&mut self.moved) {
            true => page.iter().position(first_known).unwrap_or(0),
            false => page.len(),
        };
        let mut found = if baseline {
            vec![]
        } else {
            self.unseen(&page[..newest])
        };
        // Where a newer post was taken down, an old one moves up to the end of
        // the page: after all that is known, only what the site added since is
        // new.
        if page.len() >= PAGE_SIZE as usize {
            let last = page.iter().rposition(|p| self.knows(&p.id));
            // (A failed check says nothing of what came before it.)
            let checked = match self.error {
                None => self.last_checked_at,
                Some(_) => self.good_at,
            };
            // By the site's own clock, up to where all was looked through.
            let looked = parse_date(self.updated_seen.as_deref()).map(|at| at.timestamp_millis());
            let since = checked.into_iter().chain(looked).min().unwrap_or(0);
            let old = |p: &Post| {
                let added = parse_date(p.added.as_deref());
                added.is_none_or(|at| at.timestamp_millis() <= since)
            };
            let after = last.map_or(page.len(), |at| at + 1);
            let slid = page[after..].iter().filter(|p| old(p));
            let slid: HashSet<&String> = slid.map(|p| &p.id).collect();
            found.retain(|p| !slid.contains(&p.id));
        }
        self.remember(page, &found);
        self.last_checked_at = Some(now);
        self.good_at = Some(now);
        self.error = None;
        found
    }

    /// Takes in posts the site added late: their date is an old one, so they
    /// are not among the newest. Returns the ones that are new here.
    pub fn add_late(&mut self, late: &[Post]) -> Vec<NewPost> {
        let found = self.unseen(late);
        self.remember(late, &found);
        found
    }

    /// Whether a post was on a page before.
    pub fn knows(&self, id: &String) -> bool {
        self.seen_ids.contains(id) || self.new_posts.iter().any(|p| p.id == *id)
    }

    /// The posts that are neither seen nor among the new ones.
    fn unseen(&self, posts: &[Post]) -> Vec<NewPost> {
        let new = self.new_posts.iter().map(|p| &p.id);
        let mut known: HashSet<&String> = self.seen_ids.iter().chain(new).collect();
        posts
            .iter()
            // `insert` also drops a post the site lists twice.
            .filter(|p| known.insert(&p.id))
            .map(new_post)
            .collect()
    }

    fn remember(&mut self, posts: &[Post], found: &[NewPost]) {
        self.new_posts.splice(0..0, found.iter().cloned());
        let mut ids: Vec<String> = Vec::new();
        let mut unique = HashSet::new();
        for id in posts
            .iter()
            .map(|p| p.id.clone())
            .chain(self.seen_ids.drain(..))
        {
            if unique.insert(id.clone()) {
                ids.push(id);
            }
        }
        ids.truncate(SEEN_LIMIT);
        self.seen_ids = ids;
    }

    /// Takes the `wanted` ones of the posts just read as new again, seen
    /// before or not, and says how many. Of a creator not checked yet the
    /// others count as seen: they must not turn up as new later. After a
    /// check they stay as they were, or one posted since would never be told.
    pub fn take_as_new(&mut self, read: &[Post], wanted: impl Fn(&Post) -> bool) -> usize {
        let new: HashSet<&String> = self.new_posts.iter().map(|p| &p.id).collect();
        let mut unique = HashSet::new();
        let found: Vec<NewPost> = read
            .iter()
            .filter(|p| wanted(p) && !new.contains(&p.id) && unique.insert(&p.id))
            .map(new_post)
            .collect();
        if self.good_at.is_none() && self.seen_ids.is_empty() {
            self.remember(read, &found);
        } else {
            let ids: HashSet<&String> = found.iter().map(|p| &p.id).collect();
            let taken: Vec<Post> = read
                .iter()
                .filter(|p| ids.contains(&p.id))
                .cloned()
                .collect();
            self.remember(&taken, &found);
        }
        // Newest first, as a check leaves them.
        self.new_posts.sort_by(|a, b| b.published.cmp(&a.published));
        found.len()
    }

    pub fn mark_seen(&mut self, ids: Option<&[String]>) {
        match ids {
            None => self.new_posts.clear(),
            Some(ids) => self.new_posts.retain(|p| !ids.contains(&p.id)),
        }
    }
}

fn new_post(p: &Post) -> NewPost {
    NewPost {
        id: p.id.clone(),
        title: p.title.clone(),
        published: p.published.clone(),
        files: u32::try_from(p.files.len()).unwrap_or(u32::MAX),
    }
}

pub fn total_new(entries: &[WatchEntry]) -> usize {
    entries.iter().map(|e| e.new_posts.len()).sum()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FavoriteKind {
    Post,
    Creator,
}

/// A bookmarked post or creator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Favorite {
    pub key: String,
    pub kind: FavoriteKind,
    pub service: String,
    pub creator_id: String,
    #[serde(default)]
    pub post_id: Option<String>,
    /// Of a creator: only the posts with this tag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<String>,
    pub title: String,
    #[serde(default)]
    pub creator_name: Option<String>,
    #[serde(default)]
    pub note: String,
    pub added_at: i64,
    #[serde(default)]
    pub last_downloaded_at: Option<i64>,
}

/// `c:service:creator`, or `c:service:creator?tag` (see `watch_key`).
pub fn creator_key(service: &str, creator_id: &str, tag: Option<&str>) -> String {
    format!("c:{}", watch_key(service, creator_id, tag))
}

impl Favorite {
    pub fn creator(service: &str, creator_id: &str, name: &str, now: i64) -> Self {
        Self {
            key: creator_key(service, creator_id, None),
            kind: FavoriteKind::Creator,
            service: service.into(),
            creator_id: creator_id.into(),
            post_id: None,
            tag: None,
            title: name.into(),
            creator_name: Some(name.into()),
            note: String::new(),
            added_at: now,
            last_downloaded_at: None,
        }
    }

    /// A creator's favorite narrowed to a tag, when one is given.
    pub fn tagged(mut self, tag: Option<&str>) -> Self {
        let tag = tag.map(str::trim).filter(|t| !t.is_empty());
        self.key = creator_key(&self.service, &self.creator_id, tag);
        self.tag = tag.map(str::to_string);
        self
    }

    /// The same creator on another site, with the note and dates.
    pub fn on(&self, service: &str) -> Self {
        Self {
            key: creator_key(service, &self.creator_id, self.tag.as_deref()),
            service: service.into(),
            ..self.clone()
        }
    }

    pub fn post(
        service: &str,
        creator_id: &str,
        post_id: &str,
        title: &str,
        creator_name: Option<&str>,
        now: i64,
    ) -> Self {
        Self {
            key: format!("p:{service}:{creator_id}:{post_id}"),
            kind: FavoriteKind::Post,
            service: service.into(),
            creator_id: creator_id.into(),
            post_id: Some(post_id.into()),
            tag: None,
            title: title.into(),
            creator_name: creator_name.map(str::to_string),
            note: String::new(),
            added_at: now,
            last_downloaded_at: None,
        }
    }

    pub fn url(&self) -> String {
        use crate::pawchive::urls::{enc, page};
        match (&self.post_id, &self.tag) {
            (Some(p), _) => page::post(&self.service, &self.creator_id, p),
            (None, Some(tag)) => {
                let creator = page::creator(&self.service, &self.creator_id);
                format!("{creator}?tag={}", enc(tag))
            }
            (None, None) => page::creator(&self.service, &self.creator_id),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_names_all_of_its_creators() {
        let creator = |name: &str| CreatorInfo {
            service: "patreon".into(),
            id: name.into(),
            name: name.into(),
        };
        let mut entry = HistoryEntry::sample("a", 1);
        entry.creator = Some(creator("Aster"));
        entry.creators = vec![CreatorShare {
            creator: creator("Histy"),
            files: 1,
            bytes: 1,
        }];
        let names: Vec<_> = entry.named().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Aster", "Histy"]);
    }

    /// Posts seen before can be taken as new again, each once and the newest
    /// first.
    #[test]
    fn posts_are_taken_as_new_again() {
        let mut entry = WatchEntry::new("s", "1", None, "C", 0);
        entry.apply_check(&posts(&["3", "2", "1"]), 1);
        let mut again = posts(&["3", "2", "2"]);
        again[0].published = Some("2026-01-03".into());
        again[1].published = Some("2026-01-02".into());
        assert_eq!(entry.take_as_new(&again, |_| true), 2);
        assert_eq!(entry.take_as_new(&again, |_| true), 0);
        let new: Vec<&str> = entry.new_posts.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(new, ["3", "2"]);
        assert!(entry.knows(&"1".to_string()));

        // Checked before: a post nobody was told of yet stays untold, whatever
        // day is picked, and the next check finds it.
        let mut checked = WatchEntry::new("s", "1", None, "C", 0);
        checked.apply_check(&posts(&["1"]), 1);
        let read = posts(&["3", "2", "1"]);
        assert_eq!(checked.take_as_new(&read, |p| p.id == "3"), 1);
        let found = checked.apply_check(&read, 2);
        assert_eq!(found.iter().map(|p| &p.id[..]).collect::<Vec<_>>(), ["2"]);

        // Not checked yet: what is older than asked for is not new later.
        let mut fresh = WatchEntry::new("s", "1", None, "C", 0);
        assert_eq!(fresh.take_as_new(&posts(&["3", "2"]), |p| p.id == "3"), 1);
        assert!(fresh.apply_check(&posts(&["3", "2"]), 1).is_empty());
        assert_eq!(fresh.new_posts.len(), 1);
    }

    #[test]
    fn a_favorite_of_a_tag_keeps_it_on_another_site() {
        let whole = Favorite::creator("patreon", "7", "Cat", 0);
        let tagged = whole.clone().tagged(Some(" WIP "));
        assert_eq!(tagged.key, "c:patreon:7?wip");
        assert_eq!(tagged.on("patreon@kemono").key, "c:patreon@kemono:7?wip");
        assert_eq!(tagged.url(), "https://pawchive.pw/patreon/user/7?tag=WIP");
        assert_eq!(whole.clone().tagged(Some("  ")), whole);
        assert_eq!(whole.clone().tagged(None), whole);
    }

    #[test]
    fn a_creator_moved_after_a_failed_check_starts_anew() {
        let mut entry = WatchEntry::new("patreon@kemono", "7", None, "Cat", 0);
        entry.last_checked_at = Some(1);
        entry.error = Some("down".into());
        entry.move_to("patreon");
        let mut fresh = WatchEntry::new("patreon", "7", None, "Cat", 0);
        fresh.moved = true;
        assert_eq!(entry, fresh);
        assert!(entry.apply_check(&posts(&["2", "1"]), 5).is_empty());
    }

    #[test]
    fn old_posts_the_other_site_did_not_have_are_not_new() {
        let mut entry = WatchEntry::new("patreon@kemono", "7", None, "Cat", 0);
        entry.apply_check(&posts(&["8", "6"]), 1);
        assert_eq!(entry.apply_check(&posts(&["9", "8", "6"]), 2).len(), 1);
        entry.move_to("patreon");
        assert_eq!(entry.new_posts.len(), 1, "what was new still is");
        let ids = |found: Vec<NewPost>| found.into_iter().map(|p| p.id).collect::<Vec<_>>();
        let page = posts(&["10", "8", "7", "6", "5"]);
        assert_eq!(ids(entry.apply_check(&page, 3)), ["10"]);
        // From then on it goes as usual.
        assert_eq!(ids(entry.apply_check(&posts(&["10", "7", "4"]), 4)), ["4"]);
        // With nothing in common, it cannot be told what is new.
        entry.move_to("patreon@kemono");
        assert!(entry.apply_check(&posts(&["99", "98"]), 5).is_empty());
    }
    use crate::pawchive::normalize::normalize_post;

    fn posts(ids: &[&str]) -> Vec<Post> {
        ids.iter()
            .map(|id| normalize_post(serde_json::from_value(serde_json::json!({"id": id, "user": "1", "service": "s", "title": format!("P{id}")})).unwrap()))
            .collect()
    }

    /// A newer post is taken down, and the first of the second page moves up.
    #[test]
    fn an_old_post_that_moves_up_is_not_new() {
        let ids: Vec<String> = (0..52).rev().map(|n| n.to_string()).collect();
        let page = |from: usize| {
            let ids: Vec<&str> = ids[from..from + 50].iter().map(String::as_str).collect();
            posts(&ids)
        };
        let mut w = WatchEntry::new("s", "1", None, "C", 0);
        w.apply_check(&page(0), 1_000_000);
        assert!(w.apply_check(&page(1), 2_000_000).is_empty());
        // One the site added since is, wherever it stands.
        let mut next = page(2);
        next[49].added = Some("1970-01-01T01:00:00".into());
        assert_eq!(w.apply_check(&next, 9_000_000).len(), 1);
        // A check that failed in between hides none that came before it.
        let mut w = WatchEntry::new("s", "1", None, "C", 0);
        w.apply_check(&page(0), 1_000_000);
        w.last_checked_at = Some(9_000_000);
        w.error = Some("offline".into());
        let mut next = page(1);
        next[49].added = Some("1970-01-01T01:00:00".into());
        assert_eq!(w.apply_check(&next, 9_500_000).len(), 1);
        // With no post in common, all of them are.
        let mut far = WatchEntry::new("s", "1", None, "C", 0);
        far.apply_check(&posts(&["x"]), 1);
        assert_eq!(far.apply_check(&page(0), 2).len(), 50);
    }

    #[test]
    fn first_check_is_a_baseline() {
        let mut w = WatchEntry::new("s", "1", None, "C", 0);
        assert!(w.apply_check(&posts(&["3", "2", "1"]), 10).is_empty());
        assert_eq!(w.seen_ids, ["3", "2", "1"]);
        let found = w.apply_check(&posts(&["5", "4", "3"]), 20);
        assert_eq!(
            found.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["5", "4"]
        );
        assert_eq!(w.new_posts.len(), 2);
        // Seen again: not new twice.
        assert!(w.apply_check(&posts(&["5", "4"]), 30).is_empty());
        assert_eq!(w.seen_ids[0], "5");
        w.mark_seen(Some(&["5".to_string()]));
        assert_eq!(w.new_posts.len(), 1);
        assert_eq!(total_new(&[w.clone()]), 1);
        w.mark_seen(None);
        assert!(w.new_posts.is_empty());
    }

    #[test]
    fn a_failed_first_check_still_takes_a_baseline() {
        let mut w = WatchEntry::new("s", "1", None, "C", 0);
        // What a failed check leaves behind.
        w.error = Some("offline".into());
        w.last_checked_at = Some(5);
        assert!(w.apply_check(&posts(&["3", "2", "1"]), 10).is_empty());
        assert!(w.new_posts.is_empty());
        assert_eq!(w.apply_check(&posts(&["4", "3"]), 20).len(), 1);
        // A creator with no posts yet: their first post is new.
        let mut empty = WatchEntry::new("s", "2", None, "D", 0);
        assert!(empty.apply_check(&[], 10).is_empty());
        assert_eq!(empty.apply_check(&posts(&["1"]), 20).len(), 1);
    }

    #[test]
    fn favorites_have_keys_and_urls() {
        let f = Favorite::post("s", "1", "9", "T", None, 0);
        assert_eq!(f.key, "p:s:1:9");
        assert_eq!(f.url(), "https://pawchive.pw/s/user/1/post/9");
        assert_eq!(
            Favorite::creator("s", "1", "C", 0).url(),
            "https://pawchive.pw/s/user/1"
        );
    }

    #[test]
    fn a_failed_check_does_not_make_old_posts_new() {
        let ids: Vec<String> = (0..52).rev().map(|n| n.to_string()).collect();
        // Every post was added long before the first check (1 s after 1970).
        let page = |from: usize| -> Vec<Post> {
            ids[from..from + 50]
                .iter()
                .map(|id| {
                    normalize_post(
                        serde_json::from_value(serde_json::json!({"id": id, "user": "1",
                            "service": "s", "title": id, "added": "1970-01-01T00:00:01"}))
                        .unwrap(),
                    )
                })
                .collect()
        };
        let mut w = WatchEntry::new("s", "1", None, "C", 0);
        w.apply_check(&page(1), 1_000_000);
        // What watch.rs does when the site cannot be reached.
        w.error = Some("offline".into());
        w.last_checked_at = Some(2_000_000);
        // The newest post was taken down meanwhile: an old one moves up.
        let found = w.apply_check(&page(2), 3_000_000);
        let found: Vec<_> = found.iter().map(|p| p.id.clone()).collect();
        assert!(found.is_empty(), "an old post counts as new: {found:?}");
    }
}
