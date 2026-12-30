//! The list of every creator Pawchive has, for searching creators by name.
//!
//! The site publishes it as one large JSON file (about 100,000 creators, 3 MB
//! compressed). It is fetched at most once a day, kept on disk, and searched
//! in memory.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Deserializer, Serialize};
use tokio_util::sync::CancellationToken;

use super::client::{ApiError, PawchiveClient};
use super::urls::{page, qualify, split_service, Site};

/// How long a fetched list is used before it is fetched again.
pub const MAX_AGE_MS: i64 = 24 * 60 * 60 * 1000;
pub const MAX_RESULTS: usize = 200;

fn string_or_number<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(s) => s,
        serde_json::Value::Number(n) => n.to_string(),
        _ => String::new(),
    })
}

fn text_or_none<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::String(s) => Some(s),
        serde_json::Value::Number(n) => Some(n.to_string()),
        _ => None,
    })
}

/// How long to wait before trying again when fetching a list failed.
const RETRY_MS: i64 = 15 * 60 * 1000;

fn number_or_zero<'de, D: Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    Ok(match serde_json::Value::deserialize(d)? {
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0),
        serde_json::Value::String(s) => s.parse().unwrap_or(0),
        _ => 0,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    #[serde(deserialize_with = "string_or_number")]
    pub id: String,
    #[serde(default, deserialize_with = "string_or_number")]
    pub name: String,
    pub service: String,
    #[serde(default, deserialize_with = "text_or_none")]
    pub public_id: Option<String>,
    /// How many Pawchive users favorited the creator.
    #[serde(default, deserialize_with = "number_or_zero")]
    pub favorited: i64,
    /// Unix seconds of the newest import.
    #[serde(default, deserialize_with = "number_or_zero")]
    pub updated: i64,
}

#[derive(Serialize, Deserialize)]
struct Cache {
    fetched_at: i64,
    entries: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    pub id: String,
    pub name: String,
    pub service: String,
    pub public_id: Option<String>,
    pub favorited: i64,
    /// Epoch milliseconds of the newest import, 0 when unknown.
    pub updated: i64,
    pub url: String,
    pub icon_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub creators: Vec<Hit>,
    /// Matches before the result limit.
    pub total: usize,
    /// Creators in the whole list.
    pub size: usize,
    /// When the list was fetched (epoch ms).
    pub fetched_at: i64,
    /// Sites asked for whose list could not be had.
    pub failed: Vec<Site>,
    /// Sites whose list is still to be fetched, when only what is there was
    /// asked for.
    pub pending: Vec<Site>,
}

/// What is looked for in the lists.
pub struct Query<'a> {
    pub query: &'a str,
    pub service: Option<&'a str>,
    pub sort: Sort,
    /// Matches passed over: the ones shown already.
    pub offset: usize,
    pub limit: usize,
    /// Creators left out (`service:id`).
    pub hidden: &'a HashSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    /// Best match, then most favorited.
    #[default]
    Relevance,
    Favorited,
    Updated,
    Name,
}

struct Loaded {
    fetched_at: i64,
    entries: Arc<Vec<Entry>>,
    /// Lower-case names, searched instead of lower-casing on every query.
    folded: Arc<Vec<String>>,
}

pub struct Directory {
    site: Site,
    path: PathBuf,
    loaded: RwLock<Option<Loaded>>,
    fetching: tokio::sync::Mutex<()>,
    /// When and why the last try for a first list failed.
    failed: Mutex<Option<(i64, ApiError)>>,
}

/// Lower case and without the spaces and marks people leave out when typing.
fn fold(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '_' | '-' | '.' | '\u{30fb}'))
        .flat_map(char::to_lowercase)
        .collect()
}

fn rank(name_folded: &str, entry: &Entry, query: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(3);
    }
    if entry.id == query
        || entry.public_id.as_deref().is_some_and(|p| fold(p) == query)
        || name_folded == query
    {
        return Some(0);
    }
    if name_folded.starts_with(query) {
        return Some(1);
    }
    if name_folded.contains(query) {
        return Some(2);
    }
    if entry
        .public_id
        .as_deref()
        .is_some_and(|p| fold(p).contains(query))
    {
        return Some(2);
    }
    None
}

impl Directory {
    /// Pawchive's list.
    pub fn new(data_dir: PathBuf) -> Self {
        Self::for_site(data_dir, Site::Pawchive)
    }

    pub fn for_site(data_dir: PathBuf, site: Site) -> Self {
        let file = match site {
            Site::Pawchive => "creators.json".to_string(),
            other => format!("creators-{}.json", other.id()),
        };
        Self {
            site,
            path: data_dir.join(file),
            loaded: RwLock::new(None),
            fetching: tokio::sync::Mutex::new(()),
            failed: Mutex::new(None),
        }
    }

    fn set(&self, fetched_at: i64, mut entries: Vec<Entry>) {
        for e in &mut entries {
            e.service = qualify(self.site, &e.service);
        }
        let folded = entries.iter().map(|e| fold(&e.name)).collect();
        *self.loaded.write() = Some(Loaded {
            fetched_at,
            entries: Arc::new(entries),
            folded: Arc::new(folded),
        });
    }

    fn read_disk(&self) -> Option<Cache> {
        let bytes = std::fs::read(&self.path).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// The old list stays in use, and counts as fresh for a while: without
    /// this every search would download the whole list again while the site
    /// cannot send it.
    fn retry_later(&self, now_ms: i64) {
        if let Some(loaded) = self.loaded.write().as_mut() {
            loaded.fetched_at = loaded.fetched_at.max(now_ms - MAX_AGE_MS + RETRY_MS);
        }
    }

    fn fetched_at(&self) -> Option<i64> {
        self.loaded.read().as_ref().map(|l| l.fetched_at)
    }

    /// Reads the saved list unless one is here, and says whether one is now.
    /// No site is asked. Blocking.
    pub fn load_disk(&self) -> bool {
        if self.fetched_at().is_none() {
            if let Some(cache) = self.read_disk() {
                self.set(cache.fetched_at, cache.entries);
            }
        }
        self.fetched_at().is_some()
    }

    /// Why there is no list, while the last try is too recent for another:
    /// without this every search would wait for the same site again.
    pub fn failure(&self, now_ms: i64) -> Option<ApiError> {
        let failed = self.failed.lock();
        let recent = failed
            .as_ref()
            .filter(|(at, _)| (now_ms - at).abs() < RETRY_MS);
        match self.fetched_at() {
            Some(_) => None,
            None => recent.map(|(_, e)| e.clone()),
        }
    }

    /// The next call asks the site again, for someone who wants it tried.
    pub fn forget_failure(&self) {
        *self.failed.lock() = None;
    }

    /// Whether `ensure` would ask the site now.
    pub fn due(&self, now_ms: i64) -> bool {
        let fresh = self.fetched_at().is_some_and(|at| now_ms - at < MAX_AGE_MS);
        !fresh && self.failure(now_ms).is_none()
    }

    /// Makes sure a list is loaded, fetching a new one when there is none or
    /// it is older than a day (or when `force`). An old list is still used
    /// when the site cannot be reached; with none at all, a failure is
    /// answered again for a while without asking (unless `force`).
    pub async fn ensure(
        &self,
        client: &PawchiveClient,
        now_ms: i64,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<(), ApiError> {
        let fresh = |at: Option<i64>| at.is_some_and(|at| now_ms - at < MAX_AGE_MS);
        if !force && fresh(self.fetched_at()) {
            return Ok(());
        }
        let _guard = self.fetching.lock().await;
        self.load_disk();
        if !force && fresh(self.fetched_at()) {
            return Ok(());
        }
        if let Some(e) = self.failure(now_ms).filter(|_| !force) {
            return Err(e);
        }
        let error = match client.get_creator_list(self.site, cancel).await {
            Ok(entries) if !entries.is_empty() => {
                let cache = Cache {
                    fetched_at: now_ms,
                    entries,
                };
                let json = serde_json::to_vec(&cache).expect("only text and numbers");
                let _ = self.path.parent().map(std::fs::create_dir_all);
                let tmp = self.path.with_extension("json.tmp");
                if std::fs::write(&tmp, json).is_ok() {
                    let _ = std::fs::rename(&tmp, &self.path);
                }
                self.set(cache.fetched_at, cache.entries);
                self.forget_failure();
                return Ok(());
            }
            Ok(_) => ApiError::Format {
                url: "creators".into(),
            },
            Err(e) => e,
        };
        // (Stopping is not the site failing.)
        if error.is_cancelled() {
            return Err(error);
        }
        if self.fetched_at().is_some() {
            self.retry_later(now_ms);
            return Ok(());
        }
        *self.failed.lock() = Some((now_ms, error.clone()));
        Err(error)
    }

    /// The names of these creators (`service:id`), as far as a list is here
    /// already: no site is asked. Blocking.
    pub fn names_of(&self, wanted: &HashSet<String>) -> HashMap<String, String> {
        self.load_disk();
        let guard = self.loaded.read();
        let entries = guard.iter().flat_map(|l| l.entries.iter());
        entries
            .map(|e| (format!("{}:{}", e.service, e.id), e))
            .filter(|(key, _)| wanted.contains(key))
            .map(|(key, e)| (key, e.name.clone()))
            .collect()
    }

    /// Creators with this id, on any service (some folder names carry only
    /// the id). Needs a loaded list.
    pub fn with_id(&self, id: &str) -> Vec<Hit> {
        self.matching(|e, _| e.id == id)
    }

    /// Creators with exactly this name (letter case aside), on this bare
    /// service when one is given. Needs a loaded list.
    pub fn named(&self, name: &str, service: Option<&str>) -> Vec<Hit> {
        let name = fold(name.trim());
        self.matching(|e, folded| {
            *folded == name && service.is_none_or(|s| split_service(&e.service).1 == s)
        })
    }

    fn matching(&self, keep: impl Fn(&Entry, &String) -> bool) -> Vec<Hit> {
        let guard = self.loaded.read();
        let Some(loaded) = guard.as_ref() else {
            return vec![];
        };
        loaded
            .entries
            .iter()
            .zip(loaded.folded.iter())
            .filter(|(e, f)| keep(e, f))
            .take(MAX_RESULTS)
            .map(|(e, _)| hit(e))
            .collect()
    }

    /// One list searched from its start.
    pub fn search(
        &self,
        query: &str,
        service: Option<&str>,
        sort: Sort,
        limit: usize,
    ) -> SearchResult {
        search_in(
            &[self],
            &Query {
                query,
                service,
                sort,
                offset: 0,
                limit,
                hidden: &HashSet::new(),
            },
        )
    }
}

/// Searches the lists that are loaded, as one.
pub fn search_in(lists: &[&Directory], wanted: &Query) -> SearchResult {
    let guards: Vec<_> = lists.iter().map(|d| d.loaded.read()).collect();
    let loaded: Vec<&Loaded> = guards.iter().filter_map(|g| g.as_ref()).collect();
    let query = fold(wanted.query.trim());
    let shown = |e: &Entry| {
        wanted
            .service
            .is_none_or(|s| split_service(&e.service).1 == s)
            && (wanted.hidden.is_empty()
                || !wanted.hidden.contains(&format!("{}:{}", e.service, e.id)))
    };
    let mut hits: Vec<(u8, &Entry, &String)> = loaded
        .iter()
        .flat_map(|l| l.entries.iter().zip(l.folded.iter()))
        .filter(|(e, _)| shown(e))
        .filter_map(|(e, name)| rank(name, e, &query).map(|r| (r, e, name)))
        .collect();
    hits.sort_by(|(ra, a, an), (rb, b, bn)| match wanted.sort {
        Sort::Relevance => ra.cmp(rb).then(b.favorited.cmp(&a.favorited)),
        Sort::Favorited => b.favorited.cmp(&a.favorited),
        Sort::Updated => b.updated.cmp(&a.updated),
        Sort::Name => an.cmp(bn),
    });
    let total = hits.len();
    let creators = hits
        .into_iter()
        .skip(wanted.offset)
        .take(wanted.limit.clamp(1, MAX_RESULTS))
        .map(|(_, e, _)| hit(e))
        .collect();
    SearchResult {
        creators,
        total,
        size: loaded.iter().map(|l| l.entries.len()).sum(),
        fetched_at: loaded.iter().map(|l| l.fetched_at).min().unwrap_or(0),
        failed: Vec::new(),
        pending: Vec::new(),
    }
}

fn hit(e: &Entry) -> Hit {
    Hit {
        id: e.id.clone(),
        name: if e.name.trim().is_empty() {
            e.id.clone()
        } else {
            e.name.clone()
        },
        service: e.service.clone(),
        public_id: e.public_id.clone(),
        favorited: e.favorited,
        updated: e.updated.saturating_mul(1000),
        url: page::creator(&e.service, &e.id),
        icon_url: page::icon(&e.service, &e.id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, name: &str, service: &str, favorited: i64) -> Entry {
        Entry {
            id: id.into(),
            name: name.into(),
            service: service.into(),
            public_id: Some(format!("p{id}")),
            favorited,
            updated: favorited,
        }
    }

    /// Names come from the list that is here, or on the disk, or not at all.
    #[test]
    fn names_are_found_without_asking_a_site() {
        let folder = tempfile::tempdir().unwrap();
        let wanted: HashSet<String> = ["patreon:1", "patreon:9"].map(String::from).into();
        let dir = Directory::new(folder.path().into());
        assert!(dir.names_of(&wanted).is_empty());
        let cache = Cache {
            fetched_at: 1,
            entries: vec![
                entry("1", "Cat", "patreon", 1),
                entry("2", "Dog", "patreon", 1),
            ],
        };
        std::fs::write(&dir.path, serde_json::to_vec(&cache).unwrap()).unwrap();
        for _ in 0..2 {
            let names = dir.names_of(&wanted);
            assert_eq!(names.len(), 1);
            assert_eq!(names["patreon:1"], "Cat");
        }
    }

    #[test]
    fn ranks_exact_then_prefix_then_contains_then_favorites() {
        let dir = Directory::new(std::env::temp_dir().join("pdl-dir-test"));
        dir.set(
            1,
            vec![
                entry("1", "Big Cat Art", "patreon", 900),
                entry("2", "cat", "fanbox", 5),
                entry("3", "Catherine", "patreon", 50),
                entry("4", "Dog", "patreon", 1000),
                entry("5", "ねこ 絵", "fanbox", 7),
            ],
        );
        let names = |r: SearchResult| r.creators.into_iter().map(|c| c.name).collect::<Vec<_>>();
        assert_eq!(
            names(dir.search("Cat", None, Sort::Relevance, 10)),
            ["cat", "Catherine", "Big Cat Art"]
        );
        assert_eq!(
            names(dir.search("bigcat", None, Sort::Relevance, 10)),
            ["Big Cat Art"]
        );
        assert_eq!(
            names(dir.search("ねこ絵", None, Sort::Relevance, 10)),
            ["ねこ 絵"]
        );
        assert_eq!(names(dir.search("4", None, Sort::Relevance, 10)), ["Dog"]);
        assert_eq!(
            names(dir.search("p3", None, Sort::Relevance, 10)),
            ["Catherine"]
        );
        let fanbox = dir.search("", Some("fanbox"), Sort::Favorited, 10);
        assert_eq!(fanbox.total, 2);
        assert_eq!(names(fanbox), ["ねこ 絵", "cat"]);
        let top = dir.search("", None, Sort::Relevance, 2);
        assert_eq!(top.total, 5);
        assert_eq!(top.size, 5);
        assert_eq!(names(top), ["Dog", "Big Cat Art"]);
    }

    #[test]
    fn reads_the_site_format() {
        let raw = r#"[{"id":"30500811","name":"BOKABA","public_id":"BOKABA","service":"patreon","indexed":1785423600,"updated":1794960000,"favorited":3729,"ever_imported":true},{"id":5,"name":null,"service":"fanbox"}]"#;
        let list: Vec<Entry> = serde_json::from_str(raw).unwrap();
        assert_eq!(list[1].name, "");
        assert_eq!(list[0].favorited, 3729);
        assert_eq!(list[1].id, "5");
        assert_eq!(list[1].favorited, 0);
    }

    use crate::net::limiter::SiteLimiter;
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    const LIST: &str = r#"[{"id":"1","name":"Cat","service":"patreon","updated":"20","favorited":"3"},
        {"id":"2","name":"  ","service":"fanbox","public_id":7,"updated":50,"favorited":"x"},
        {"id":"3","name":"ant","service":"patreon","public_id":{},"updated":[],"favorited":1.5}]"#;

    fn client_of(server: &MockServer) -> PawchiveClient {
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let limiter = SiteLimiter::new(5, std::time::Duration::ZERO);
        let client = PawchiveClient::new(http, limiter).with_origin_override(server.uri());
        client.configure(0, std::time::Duration::ZERO);
        client
    }

    async fn sends(server: &MockServer, status: u16, body: &str) {
        server.reset().await;
        Mock::given(path("/api/v1/creators"))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(server)
            .await;
    }

    async fn asked(server: &MockServer) -> usize {
        server.received_requests().await.unwrap().len()
    }

    #[tokio::test]
    async fn fetches_the_list_once_a_day_and_keeps_it_on_disk() {
        let server = MockServer::start().await;
        sends(&server, 200, LIST).await;
        let client = client_of(&server);
        let folder = tempfile::tempdir().unwrap();
        // The folder for the data does not exist yet.
        let data = folder.path().join("data");
        let dir = Directory::new(data.clone());
        let cancel = CancellationToken::new();
        let empty = dir.search("cat", None, Sort::Relevance, 10);
        assert_eq!((empty.total, empty.size, empty.fetched_at), (0, 0, 0));
        assert!(dir.with_id("1").is_empty());

        let now = 5 * MAX_AGE_MS;
        for (at, force, requests) in [(now, false, 1), (now + 1000, false, 1), (now, true, 2)] {
            dir.ensure(&client, at, force, &cancel).await.unwrap();
            assert_eq!(asked(&server).await, requests, "{at} {force}");
        }
        assert!(data.join("creators.json").is_file());
        // The next start reads it from disk, until it is a day old.
        let later = Directory::new(data.clone());
        later
            .ensure(&client, now + 1000, false, &cancel)
            .await
            .unwrap();
        assert_eq!(asked(&server).await, 2);
        assert_eq!(later.search("", None, Sort::Name, 10).size, 3);
        later
            .ensure(&client, now + MAX_AGE_MS, false, &cancel)
            .await
            .unwrap();
        assert_eq!(asked(&server).await, 3);
    }

    #[tokio::test]
    async fn keeps_the_old_list_when_no_new_one_comes() {
        let server = MockServer::start().await;
        let client = client_of(&server);
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("creators.json"), "half a fi").unwrap();
        let dir = Directory::new(folder.path().to_path_buf());
        let cancel = CancellationToken::new();
        // Nothing usable yet: an empty list and a refusal are errors.
        sends(&server, 200, "[]").await;
        let error = dir.ensure(&client, 0, false, &cancel).await;
        assert!(matches!(error, Err(ApiError::Format { .. })), "{error:?}");
        // Answered again for a while, and the site is left alone.
        sends(&server, 500, "").await;
        let error = dir.ensure(&client, 1, false, &cancel).await;
        assert!(matches!(error, Err(ApiError::Format { .. })), "{error:?}");
        assert_eq!(asked(&server).await, 0);
        assert!(!dir.due(1));
        assert!(dir.due(RETRY_MS));
        let error = dir.ensure(&client, RETRY_MS, false, &cancel).await;
        assert!(
            matches!(error, Err(ApiError::Status { status: 500, .. })),
            "{error:?}"
        );

        // Whoever asks for it again does not wait.
        sends(&server, 200, LIST).await;
        dir.ensure(&client, RETRY_MS + 1, true, &cancel)
            .await
            .unwrap();
        assert_eq!(dir.failure(RETRY_MS + 1), None);
        for (day, status, body) in [(2, 200, "[]"), (4, 500, "")] {
            sends(&server, status, body).await;
            let now = day * MAX_AGE_MS;
            dir.ensure(&client, now, false, &cancel).await.unwrap();
            assert_eq!(dir.search("", None, Sort::Name, 10).total, 3);
            // Not asked again on the next search.
            dir.ensure(&client, now + 1, false, &cancel).await.unwrap();
            assert_eq!(asked(&server).await, 1);
        }
        // Stopping is not the same as the site failing.
        cancel.cancel();
        let stopped = dir.ensure(&client, 0, true, &cancel).await;
        assert_eq!(stopped, Err(ApiError::Cancelled));
    }

    #[test]
    fn sorts_and_finds_by_every_field() {
        let dir = Directory::for_site(PathBuf::from("unused"), Site::Kemono);
        assert!(dir.path.ends_with("creators-kemono.json"));
        dir.set(9, serde_json::from_str(LIST).unwrap());
        let ids = |hits: Vec<Hit>| hits.into_iter().map(|h| h.id).collect::<Vec<_>>();
        let search = |query: &str, sort| ids(dir.search(query, None, sort, 10).creators);
        assert_eq!(search("", Sort::Updated), ["2", "1", "3"]);
        // Blank names sort first.
        assert_eq!(search("", Sort::Name), ["2", "3", "1"]);
        assert_eq!(search("", Sort::default()), ["1", "2", "3"]);
        assert_eq!(search("7", Sort::Relevance), ["2"]);
        assert!(search("zebra", Sort::Relevance).is_empty());
        // At least one result, whatever limit is asked for.
        assert_eq!(dir.search("", None, Sort::Name, 0).creators.len(), 1);

        let blank = &dir.with_id("2")[0];
        assert_eq!(blank.name, "2");
        assert_eq!(blank.service, "fanbox@kemono");
        assert_eq!(blank.public_id.as_deref(), Some("7"));
        assert_eq!(blank.updated, 50_000);
        assert_eq!(blank.url, "https://kemono.cr/fanbox/user/2");
        assert_eq!(blank.icon_url, "https://img.kemono.cr/icons/fanbox/2");
        assert_eq!(dir.with_id("3")[0].public_id, None);
        assert_eq!(ids(dir.named(" CAT ", None)), ["1"]);
        assert_eq!(ids(dir.named("cat", Some("patreon"))), ["1"]);
        assert!(dir.named("cat", Some("fanbox")).is_empty());
    }

    #[test]
    fn a_part_of_a_public_id_is_found() {
        let dir = Directory::new(PathBuf::from("unused"));
        dir.set(1, vec![entry("123", "Name", "patreon", 1)]);
        assert_eq!(dir.search("p12", None, Sort::Relevance, 5).total, 1);
        let odd: Entry = serde_json::from_str(r#"{"id":null,"service":"x"}"#).unwrap();
        assert_eq!(odd.id, "");
    }

    #[test]
    fn an_answer_that_breaks_off_is_not_an_entry() {
        for broken in [
            r#"{"id":"#,
            r#"{"id":1,"name":"#,
            r#"{"id":1,"service":"x","public_id":"#,
            r#"{"id":1,"service":"x","favorited":"#,
        ] {
            assert!(serde_json::from_str::<Entry>(broken).is_err(), "{broken}");
        }
    }

    #[tokio::test]
    async fn a_list_that_cannot_be_saved_is_still_used() {
        let server = MockServer::start().await;
        sends(&server, 200, LIST).await;
        let client = client_of(&server);
        // Where the data folder should be there is a file.
        let file = tempfile::NamedTempFile::new().unwrap();
        let dir = Directory::new(file.path().to_path_buf());
        // Nothing to keep fresh yet.
        dir.retry_later(1);
        assert_eq!(dir.fetched_at(), None);
        let cancel = CancellationToken::new();
        dir.ensure(&client, 1, false, &cancel).await.unwrap();
        assert_eq!(dir.search("", None, Sort::Name, 10).total, 3);
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;

    #[test]
    fn a_failed_refresh_keeps_the_old_list_fresh_for_a_while() {
        let dir = Directory::new(std::env::temp_dir().join("pdl-dir-retry-test"));
        dir.set(0, Vec::new());
        let now = MAX_AGE_MS * 3;
        dir.retry_later(now);
        let at = dir.fetched_at().unwrap();
        assert!(
            now - at < MAX_AGE_MS,
            "not fetched again on the next search"
        );
        assert!(now + RETRY_MS - at >= MAX_AGE_MS, "tried again later");
    }
}
