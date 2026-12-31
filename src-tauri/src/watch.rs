//! The watchlist: followed creators are checked for new posts on a schedule.
//! New posts raise a notification and can be queued automatically.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::{FuturesUnordered, StreamExt};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::jobs::engine::{now_ms, went_by, Engine};
use crate::jobs::model::{CreatorInfo, JobOverrides, JobRequest, PostRef};
use crate::logs::Logger;
use crate::pawchive::client::{background, interactive, ApiError, PawchiveClient, PostsPage};
use crate::pawchive::discord::is_discord;
use crate::pawchive::types::Post;
use crate::pawchive::urls::PAGE_SIZE;
use crate::settings::Settings;
use crate::store::records::{total_new, WatchEntry};
use crate::store::Store;

/// Shows a notification: (count of new posts, creator names).
pub type Notify = Arc<dyn Fn(usize, String) + Send + Sync>;
pub type OnChange = Arc<dyn Fn(usize) + Send + Sync>;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckReport {
    pub checked: u32,
    pub found: u32,
    pub failed: u32,
}

/// Pages read for new posts when the first has none that is known.
const NEW_PAGES: u32 = 10;
/// Older pages looked through for posts the site added late...
const LATE_PAGES: u32 = 4;
/// ...at most once in this time per creator, which is also how often the site
/// is asked whether there are any.
const LATE_EVERY_MS: i64 = 24 * 60 * 60 * 1000;
/// Creators looked at at once, so that a slow answer does not hold up the next
/// question. The questions still start no faster than the client's pace.
const AT_ONCE: usize = 2;
/// Up to this many posts found late are downloaded without being asked.
const LATE_AUTO: usize = 25;
/// How long an entry taken off the list from outside the app is kept aside...
const KEPT_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// ...and where.
const KEPT_KEY: &str = "watch.kept";
/// Where it is noted when each was taken off, so that a change that waited in
/// the browser since before does not bring it back...
const REMOVED_KEY: &str = "watch.removed";
/// ...for as long as the extension keeps one waiting.
const REMOVED_MS: i64 = 90 * 24 * 60 * 60 * 1000;

#[derive(Serialize, Deserialize)]
struct Kept {
    at: i64,
    entry: WatchEntry,
}

/// What a question about late posts found.
struct Late {
    posts: Vec<Post>,
    /// When the site last had news of the creator, where that is taken as
    /// seen now.
    updated: Option<String>,
    /// Whether older pages were read (not when there is nothing to compare
    /// with yet).
    looked: bool,
}

/// What `since` found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Since {
    /// Posts that are new again now.
    pub found: u32,
    /// There are more posts since then than are read at once.
    pub more: bool,
}

pub struct Watcher {
    store: Arc<Store>,
    client: Arc<PawchiveClient>,
    engine: Arc<Engine>,
    settings: Arc<RwLock<Settings>>,
    log: Arc<Logger>,
    notify: RwLock<Option<Notify>>,
    on_change: RwLock<Option<OnChange>>,
    /// One check of all at a time.
    running: tokio::sync::Mutex<()>,
    /// One check of picked creators at a time. It does not wait for a check
    /// of all, which can take an hour while downloads run.
    picked: tokio::sync::Mutex<()>,
    /// Serialises edits so a check cannot overwrite a concurrent change.
    edit: Mutex<()>,
    /// How many checks are under way.
    checking: AtomicUsize,
}

impl Watcher {
    pub fn new(
        store: Arc<Store>,
        client: Arc<PawchiveClient>,
        engine: Arc<Engine>,
        settings: Arc<RwLock<Settings>>,
        log: Arc<Logger>,
    ) -> Arc<Self> {
        Arc::new(Self {
            store,
            client,
            engine,
            settings,
            log,
            notify: RwLock::new(None),
            on_change: RwLock::new(None),
            running: tokio::sync::Mutex::new(()),
            picked: tokio::sync::Mutex::new(()),
            edit: Mutex::new(()),
            checking: AtomicUsize::new(0),
        })
    }

    pub fn set_notify(&self, f: Notify) {
        *self.notify.write() = Some(f);
    }

    pub fn set_on_change(&self, f: OnChange) {
        *self.on_change.write() = Some(f);
    }

    pub fn new_count(&self) -> usize {
        total_new(&self.store.list_watch())
    }

    fn changed(&self) {
        let count = self.new_count();
        if let Some(f) = self.on_change.read().clone() {
            f(count);
        }
    }

    pub fn list(&self) -> Vec<WatchEntry> {
        self.store.list_watch()
    }

    /// Changes the watchlist under the edit lock.
    pub fn update<R>(&self, f: impl FnOnce(&mut Vec<WatchEntry>) -> R) -> Result<R, String> {
        self.update_then(f, |_| {})
    }

    /// Like `update`. `then` runs once the change is saved, still under the
    /// lock.
    pub(crate) fn update_then<R>(
        &self,
        f: impl FnOnce(&mut Vec<WatchEntry>) -> R,
        then: impl FnOnce(&R),
    ) -> Result<R, String> {
        let result = {
            let _guard = self.edit.lock();
            let mut entries = self.store.read_watch()?;
            let result = f(&mut entries);
            self.store.save_watch(&entries)?;
            then(&result);
            result
        };
        self.changed();
        Ok(result)
    }

    /// Follows a creator, or only their posts with a tag. False when that is
    /// followed already. One kept aside (see `set_aside`) comes back as it was.
    pub fn add(
        &self,
        service: &str,
        creator_id: &str,
        tag: Option<&str>,
        name: &str,
    ) -> Result<bool, String> {
        self.add_chosen(service, creator_id, tag, name, None)
    }

    /// Like `add`, for a choice made outside the app at `at`: false, too, when
    /// it was taken off the list after that.
    pub fn add_chosen(
        &self,
        service: &str,
        creator_id: &str,
        tag: Option<&str>,
        name: &str,
        at: Option<i64>,
    ) -> Result<bool, String> {
        // (New messages turn up in any channel of a server: one is followed.)
        if tag.is_none() && is_discord(service) {
            return Ok(false);
        }
        let now = now_ms();
        // (A time that is still to come says nothing.)
        let at = at.filter(|&at| at <= now);
        // From when it was chosen, not from when it arrives: a stop chosen in
        // between is the newer choice.
        let entry = WatchEntry::new(service, creator_id, tag, name, at.unwrap_or(now));
        let keys = [entry.key.clone()];
        self.update_then(
            |entries| {
                if entries.iter().any(|e| e.key == entry.key) {
                    return Ok(false);
                }
                if let Some(at) = at {
                    let removed = self.removed()?.0.get(&entry.key).copied();
                    if removed.is_some_and(|removed| removed > at) {
                        return Ok(false);
                    }
                }
                // What cannot be read now is not nothing: a bare entry would
                // take its place.
                let kept = self.kept()?.into_iter().find(|k| k.entry.key == entry.key);
                entries.push(match kept {
                    // Put on the list anew, as far as an older stop goes.
                    // (Nothing shows or checks by this time.)
                    Some(k) => WatchEntry {
                        added_at: entry.added_at,
                        ..k.entry
                    },
                    None => entry,
                });
                Ok(true)
            },
            |added| {
                if *added == Ok(true) {
                    let _ = self.forget(&keys);
                }
            },
        )?
    }

    /// Stops following, asked from outside the app, where nothing could be
    /// asked first: following it again within KEPT_MS brings back its settings
    /// and posts. False when it is not followed, or was put on the list after
    /// `chosen`, when the person asked for this.
    pub fn set_aside(&self, key: &str, chosen: Option<i64>) -> Result<bool, String> {
        self.update(|entries| {
            let Some(place) = entries.iter().position(|e| e.key == key) else {
                return Ok(false);
            };
            let now = now_ms();
            let chosen = chosen.filter(|&at| at <= now);
            // (Added at a time still to come: the clock was wrong then.)
            let added = entries[place].added_at;
            if chosen.is_some_and(|at| added > at && added <= now) {
                return Ok(false);
            }
            let mut kept = self.kept()?;
            kept.retain(|k| k.entry.key != key);
            kept.push(Kept {
                at: now,
                entry: entries[place].clone(),
            });
            // Kept first: what cannot be kept is not taken off.
            self.store.set(KEPT_KEY, &kept)?;
            self.note_removed(&[key.to_string()], chosen.unwrap_or(now))?;
            entries.remove(place);
            Ok(true)
        })?
    }

    /// Stops following for good, as the app's own pages do: nothing is kept.
    pub fn remove(&self, keys: &[String]) -> Result<(), String> {
        self.update_then(
            |entries| {
                let listed = entries.iter().map(|e| e.key.clone());
                let gone: Vec<String> = listed.filter(|k| keys.contains(k)).collect();
                entries.retain(|e| !keys.contains(&e.key));
                gone
            },
            |gone| {
                let _ = self.forget(keys);
                let _ = self.note_removed(gone, now_ms());
            },
        )
        .map(drop)
    }

    /// The entries kept aside, without those kept long enough.
    fn kept(&self) -> Result<Vec<Kept>, String> {
        Ok(self.all_kept()?.0)
    }

    /// Like `kept`, and whether the library holds more than those.
    fn all_kept(&self) -> Result<(Vec<Kept>, bool), String> {
        let all: Option<Vec<serde_json::Value>> = self.store.read_value(KEPT_KEY)?;
        let all = all.unwrap_or_default();
        let count = all.len();
        let now = now_ms();
        // One that cannot be read must not lose the others.
        let kept: Vec<Kept> = all
            .into_iter()
            .filter_map(|v| serde_json::from_value::<Kept>(v).ok())
            .filter(|k| now - k.at < KEPT_MS)
            .collect();
        let more = count > kept.len();
        Ok((kept, more))
    }

    fn forget(&self, keys: &[String]) -> Result<(), String> {
        let mut kept = self.kept()?;
        let before = kept.len();
        kept.retain(|k| !keys.contains(&k.entry.key));
        if kept.len() < before {
            self.store.set(KEPT_KEY, &kept)?;
        }
        Ok(())
    }

    /// When each was taken off the list, without those noted long enough; and
    /// whether the library holds more than those.
    fn removed(&self) -> Result<(BTreeMap<String, i64>, bool), String> {
        let all: Option<BTreeMap<String, i64>> = self.store.read_value(REMOVED_KEY)?;
        let mut noted = all.unwrap_or_default();
        let count = noted.len();
        let now = now_ms();
        // (Noted at a time still to come: the clock was wrong then.)
        noted.retain(|_, at| (0..REMOVED_MS).contains(&(now - *at)));
        let more = count > noted.len();
        Ok((noted, more))
    }

    /// Notes that these were taken off the list, by a choice made at `at`.
    /// Call under the edit lock.
    pub(crate) fn note_removed(&self, keys: &[String], at: i64) -> Result<(), String> {
        let mut noted = self.removed()?.0;
        noted.extend(keys.iter().map(|k| (k.clone(), at)));
        self.store.set(REMOVED_KEY, &noted)
    }

    /// Takes out of the library what was kept or noted long enough.
    fn tidy(&self) -> Result<(), String> {
        let _guard = self.edit.lock();
        let (kept, more) = self.all_kept()?;
        if more {
            self.store.set(KEPT_KEY, &kept)?;
        }
        let (noted, more) = self.removed()?;
        if more {
            self.store.set(REMOVED_KEY, &noted)?;
        }
        Ok(())
    }

    /// Whether a check is under way.
    pub fn is_checking(&self) -> bool {
        self.checking.load(Ordering::Relaxed) > 0
    }

    /// Checks the given creators (all when None).
    pub async fn check(
        &self,
        keys: Option<Vec<String>>,
        cancel: &CancellationToken,
    ) -> CheckReport {
        let lock = match keys {
            Some(_) => &self.picked,
            None => &self.running,
        };
        let _running = lock.lock().await;
        self.checking.fetch_add(1, Ordering::Relaxed);
        self.changed();
        let mut targets: Vec<WatchEntry> = self
            .store
            .list_watch()
            .into_iter()
            .filter(|e| keys.as_ref().is_none_or(|k| k.contains(&e.key)))
            .collect();
        // Longest not looked at first: a check cut short (the app is closed)
        // goes on with the others the next time.
        targets.sort_by_key(|e| e.last_checked_at);
        let mut targets = targets.into_iter();
        let mut report = CheckReport::default();
        let mut names: Vec<String> = Vec::new();
        // Someone who picked creators is waiting for the answer.
        let asked = keys.is_some();
        let mut looks = FuturesUnordered::new();
        loop {
            while looks.len() < AT_ONCE && !cancel.is_cancelled() {
                let Some(target) = targets.next() else { break };
                looks.push(self.look(target, asked, cancel));
            }
            let next = match asked {
                true => looks.next().await,
                false => background(looks.next()).await,
            };
            let Some((target, page, late)) = next else {
                break;
            };
            if matches!(page, Err(ApiError::Cancelled)) {
                break;
            }
            report.checked += 1;
            let outcome = self.update(|entries| {
                let keys: Vec<String> = entries.iter().map(|e| e.key.clone()).collect();
                let entry = entries.iter_mut().find(|e| e.key == target.key)?;
                Some(match &page {
                    Ok(page) => {
                        let mut found = entry.apply_check(&page.posts, now_ms());
                        entry.know_channel(&page.posts, &keys);
                        let mut to_get = found.len();
                        if let Some(late) = &late {
                            found.extend(entry.add_late(&late.posts));
                            // A site can take in all a creator ever posted at
                            // once. That is shown, not downloaded unasked.
                            if found.len() - to_get <= LATE_AUTO {
                                to_get = found.len();
                            }
                            entry.asked_at = Some(now_ms());
                            if let Some(updated) = &late.updated {
                                entry.updated_seen = Some(updated.clone());
                            }
                            if late.looked {
                                entry.late_checked_at = Some(now_ms());
                            }
                        }
                        // Posts to download are taken off the new ones in the
                        // same step, so "Download new" clicked meanwhile does
                        // not queue them again.
                        let claimed: Vec<String> = if entry.auto_download {
                            let ids: Vec<String> =
                                found[..to_get].iter().map(|p| p.id.clone()).collect();
                            entry.mark_seen(Some(&ids));
                            ids
                        } else {
                            Vec::new()
                        };
                        Ok((entry.clone(), found, claimed))
                    }
                    Err(e) => {
                        entry.error = Some(e.to_string());
                        entry.last_checked_at = Some(now_ms());
                        Err(e.to_string())
                    }
                })
            });
            match outcome {
                Ok(Some(Ok((entry, found, claimed)))) if !found.is_empty() => {
                    report.found += found.len() as u32;
                    self.log
                        .info(format!("{} new posts from {}", found.len(), entry.title()));
                    // At once: they are no longer new, so a check that is cut
                    // short (the app is closed, the power fails) loses none.
                    self.queue(&entry, claimed, false);
                    names.push(entry.title());
                }
                Ok(Some(Err(e))) => {
                    report.failed += 1;
                    self.log
                        .warn(format!("Could not check {}", target.title()), Some(e));
                }
                _ => {}
            }
        }
        if !names.is_empty() && self.settings.read().notifications == "all" {
            if let Some(notify) = self.notify.read().clone() {
                names.truncate(3);
                notify(report.found as usize, names.join(", "));
            }
        }
        if keys.is_none() && !cancel.is_cancelled() {
            let _ = self.store.set("watch.lastRun", &now_ms());
        }
        self.checking.fetch_sub(1, Ordering::Relaxed);
        self.changed();
        report
    }

    /// Asks the site about one creator: the newest posts, and on a full page
    /// whether older ones were added.
    async fn look(
        &self,
        target: WatchEntry,
        asked: bool,
        cancel: &CancellationToken,
    ) -> (WatchEntry, Result<PostsPage, ApiError>, Option<Late>) {
        let page = self.new_page(&target, cancel).await;
        // On a page that is not full, every post there is was seen.
        let late = match &page {
            Ok(page) if page.full() => self.late_posts(&target, asked, cancel).await,
            _ => None,
        };
        (target, page, late)
    }

    /// Takes the posts of a creator from a day on (`2026-11-30`) as new again.
    pub async fn since(
        &self,
        key: &str,
        day: &str,
        cancel: &CancellationToken,
    ) -> Result<Since, String> {
        let entries = self.store.read_watch()?;
        let entry = entries.into_iter().find(|e| e.key == key);
        let entry = entry.ok_or("not-found")?;
        let recent = |p: &Post| {
            let published = p.published.as_deref();
            published.is_some_and(|at| at.get(..10).is_some_and(|at| at >= day))
        };
        let mut read = Vec::new();
        let mut more = true;
        for n in 0..NEW_PAGES {
            let page = interactive(self.page(&entry, n * PAGE_SIZE, cancel)).await;
            let page = page.map_err(|e| match e.not_found() {
                true => "not-found".to_string(),
                false => e.to_string(),
            })?;
            // (A channel of Discord can have a page without any message.)
            let last = !page.full();
            let older = !page.posts.is_empty() && !page.posts.iter().any(recent);
            read.extend(page.posts);
            if last || older {
                more = false;
                break;
            }
        }
        let found = self.update(|entries| {
            let entry = entries.iter_mut().find(|e| e.key == key)?;
            Some(entry.take_as_new(&read, recent) as u32)
        })?;
        Ok(Since {
            found: found.ok_or("not-found")?,
            more,
        })
    }

    async fn page(
        &self,
        entry: &WatchEntry,
        offset: u32,
        cancel: &CancellationToken,
    ) -> Result<PostsPage, ApiError> {
        let (service, id) = (&entry.service, &entry.creator_id);
        let tag = entry.channel.as_deref().or(entry.tag.as_deref());
        self.client
            .get_creator_page(service, id, offset, None, tag, cancel)
            .await
    }

    /// The first page of posts, and more where that has none that is known:
    /// there are more new ones than fit on it.
    async fn new_page(
        &self,
        entry: &WatchEntry,
        cancel: &CancellationToken,
    ) -> Result<PostsPage, ApiError> {
        let first = self.page(entry, 0, cancel).await?;
        let known = |page: &PostsPage| page.posts.iter().any(|p| entry.knows(&p.id));
        // (A channel of Discord lists only messages with files: often none on a page.)
        let whole = !is_discord(&entry.service) && first.full();
        if entry.seen_ids.is_empty() || !whole || known(&first) {
            return Ok(first);
        }
        let mut posts = first.posts.clone();
        for n in 1..NEW_PAGES {
            let page = self.page(entry, n * PAGE_SIZE, cancel).await?;
            let (found, last) = (known(&page), !page.full());
            posts.extend(page.posts);
            if found || last {
                return Ok(PostsPage { posts, ..first });
            }
        }
        // None of those known is there any more: as if it were the first look.
        Ok(first)
    }

    /// Looks for posts that the site added since the last look but that have
    /// an older date than the newest page of posts. None when there is
    /// nothing to note: the site was asked lately, or did not answer, and the
    /// next check goes by the same time again. `asked`: someone waits for this
    /// creator, so the site is asked even if it was asked lately.
    async fn late_posts(
        &self,
        entry: &WatchEntry,
        asked: bool,
        cancel: &CancellationToken,
    ) -> Option<Late> {
        let waits =
            |at: Option<i64>| at.is_some_and(|at| (0..LATE_EVERY_MS).contains(&(now_ms() - at)));
        if waits(entry.late_checked_at) || !asked && waits(entry.asked_at) {
            return None;
        }
        let (service, id) = (&entry.service, &entry.creator_id);
        let creator = self.client.get_creator(service, id, cancel).await.ok()?;
        let mut late = Late {
            posts: Vec::new(),
            updated: None,
            looked: false,
        };
        let Some(updated) = creator.updated else {
            return Some(late);
        };
        let Some(seen) = &entry.updated_seen else {
            late.updated = Some(updated);
            return Some(late);
        };
        if updated <= *seen {
            return Some(late);
        }
        late.updated = Some(updated);
        late.looked = true;
        for n in 1..=LATE_PAGES {
            let page = self.page(entry, n * PAGE_SIZE, cancel).await.ok()?;
            let full = page.full();
            let added = |p: &Post| p.added.as_ref().is_some_and(|a| a > seen);
            late.posts.extend(page.posts.into_iter().filter(added));
            if !full {
                break;
            }
        }
        Some(late)
    }

    /// Queues posts of a watched creator for download. The rules for which
    /// posts to skip apply, unless someone picked these by hand.
    pub fn queue(&self, entry: &WatchEntry, post_ids: Vec<String>, picked: bool) -> Option<String> {
        if post_ids.is_empty() {
            return None;
        }
        let count = post_ids.len();
        let refs: Vec<PostRef> = post_ids
            .into_iter()
            .map(|post_id| PostRef {
                service: entry.service.clone(),
                creator_id: entry.creator_id.clone(),
                post_id,
            })
            .collect();
        Some(self.engine.create(JobRequest::Refs {
            picks: Default::default(),
            title: Some(format!("{} ({count} new)", entry.title())),
            creator: Some(CreatorInfo {
                service: entry.service.clone(),
                id: entry.creator_id.clone(),
                name: entry.name.clone(),
            }),
            refs,
            options: JobOverrides {
                download_dir: entry.options.download_dir.clone(),
                mode: entry.options.mode,
                apply_post_filter: (!picked).then_some(true),
                filter: entry.options.filter.clone(),
                categories: entry.options.categories.clone(),
                ..Default::default()
            },
        }))
    }

    /// Queues the new posts of several creators, those of `seen` that are
    /// still new, in one change of the list. Says how many posts went in.
    pub fn queue_all(&self, seen: &BTreeMap<String, Vec<String>>) -> Result<u32, String> {
        let taken = self.update(|entries| {
            let mut taken = Vec::new();
            for entry in entries.iter_mut() {
                let Some(asked) = seen.get(&entry.key) else {
                    continue;
                };
                let asked: HashSet<&String> = asked.iter().collect();
                let new = entry.new_posts.iter().map(|p| &p.id);
                let ids: Vec<String> = new.filter(|id| asked.contains(id)).cloned().collect();
                entry.mark_seen(Some(&ids));
                taken.push((entry.clone(), ids));
            }
            taken
        })?;
        let mut posts = 0;
        for (entry, ids) in taken {
            posts += ids.len() as u32;
            self.queue(&entry, ids, false);
        }
        Ok(posts)
    }

    /// Marks these posts of several creators as seen.
    pub fn mark_all_seen(&self, seen: &BTreeMap<String, Vec<String>>) -> Result<(), String> {
        self.update(|entries| {
            for entry in entries.iter_mut() {
                if let Some(ids) = seen.get(&entry.key) {
                    entry.mark_seen(Some(ids));
                }
            }
        })
    }

    /// Checks on the schedule set in Settings until shutdown.
    pub async fn run(self: Arc<Self>, cancel: CancellationToken) {
        // Give the app a moment to settle before the first check.
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(20)) => {},
            _ = cancel.cancelled() => return,
        }
        loop {
            let _ = self.tidy();
            let minutes = self.settings.read().watch_interval_minutes;
            if minutes > 0 && !self.store.list_watch().is_empty() {
                let last: i64 = self.store.get("watch.lastRun").unwrap_or(0);
                if went_by(last, now_ms(), i64::from(minutes) * 60_000) {
                    let report = self.check(None, &cancel).await;
                    self.log.debug(format!(
                        "Watchlist check: {} checked, {} new",
                        report.checked, report.found
                    ));
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(60)) => {},
                _ = cancel.cancelled() => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::*;

    #[test]
    fn the_timer_checks_the_list_and_notes_what_failed() {
        let rig = rig();
        rig.core.log.set_level(crate::logs::Level::Debug);
        // The site has no posts page for this creator.
        rig.core.watcher.add("patreon", "7", None, "Aster").unwrap();
        // (A removal noted long ago: the timer takes it out.)
        let old = serde_json::json!({ "patreon:9": 1 });
        rig.core.store.set("watch.removed", &old).unwrap();
        rig.start();
        wait_until("the first check", || {
            rig.core
                .log
                .entries()
                .iter()
                .any(|e| e.message.starts_with("Watchlist check: "))
        });
        let entry = &rig.core.watcher.list()[0];
        assert!(entry.error.is_some());
        assert!(entry.last_checked_at.is_some());
        assert!(rig
            .core
            .log
            .entries()
            .iter()
            .any(|e| e.message == "Could not check Aster"));
        assert!(rig.core.store.get::<i64>("watch.lastRun").is_some());
        let noted = rig.core.store.get_raw("watch.removed");
        assert_eq!(noted, Some(serde_json::json!({})));
    }

    /// New posts of a creator set to download by itself are queued, and not
    /// left among the new ones.
    #[test]
    fn new_posts_download_by_themselves_when_asked() {
        let rig = rig();
        let post = |id: &str| serde_json::json!({ "id": id, "user": "7", "service": "patreon", "title": id });
        let page = |ids: &[&str]| {
            let posts: Vec<_> = ids.iter().map(|id| post(id)).collect();
            wiremock::Mock::given(wiremock::matchers::path("/api/v1/patreon/user/7/posts"))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(posts))
        };
        block(page(&["1"]).up_to_n_times(1).mount(&rig.server));
        block(page(&["2", "1"]).mount(&rig.server));
        rig.core.watcher.add("patreon", "7", None, "Aster").unwrap();
        rig.core
            .watcher
            .update(|entries| entries[0].auto_download = true)
            .unwrap();
        let check = || block(rig.core.watcher.check(None, &rig.core.cancel.child_token()));
        assert_eq!(check().found, 0);
        assert!(rig.core.engine.summaries().is_empty());
        assert_eq!(check().found, 1);
        assert_eq!(rig.core.engine.summaries().len(), 1);
        assert!(rig.core.watcher.list()[0].new_posts.is_empty());
        assert_eq!(check().found, 0);
    }

    /// A check of all can take very long; one of a picked creator does not
    /// wait for it, and the app still says that a check is going on.
    #[test]
    fn a_picked_creator_is_checked_while_all_are() {
        let rig = rig();
        rig.serve("/api/v1/patreon/user/7/posts", serde_json::json!([]));
        let watcher = &rig.core.watcher;
        watcher.add("patreon", "7", None, "Aster").unwrap();
        let cancel = rig.core.cancel.child_token();
        let report = block(async {
            let _all = watcher.running.lock().await;
            let picked = watcher.check(Some(vec!["patreon:7".into()]), &cancel);
            tokio::time::timeout(std::time::Duration::from_secs(20), picked).await
        });
        assert_eq!(report.expect("it waited for the check of all").checked, 1);
        assert!(!watcher.is_checking());
    }

    /// The app is closed in the middle of a check: what was found so far is in
    /// the queue, since it no longer counts as new.
    #[test]
    fn new_posts_are_queued_before_the_next_creator_is_asked() {
        let rig = rig();
        let post = |id: &str| serde_json::json!({ "id": id, "user": "7", "service": "patreon", "title": id });
        let page = |ids: &[&str]| {
            let posts: Vec<_> = ids.iter().map(|id| post(id)).collect();
            wiremock::Mock::given(wiremock::matchers::path("/api/v1/patreon/user/7/posts"))
                .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(posts))
        };
        block(page(&["1"]).up_to_n_times(1).mount(&rig.server));
        block(page(&["2", "1"]).mount(&rig.server));
        let watcher = &rig.core.watcher;
        watcher.add("patreon", "7", None, "Aster").unwrap();
        watcher
            .update(|entries| entries[0].auto_download = true)
            .unwrap();
        block(watcher.check(None, &rig.core.cancel.child_token()));
        rig.slow("/api/v1/patreon/user/8/posts");
        watcher.add("patreon", "8", None, "Birch").unwrap();
        let cancel = rig.core.cancel.child_token();
        std::thread::scope(|scope| {
            scope.spawn(|| block(watcher.check(None, &cancel)));
            for _ in 0..400 {
                if !rig.core.engine.summaries().is_empty() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            let queued = rig.core.engine.summaries().len();
            let going_on = watcher.is_checking();
            cancel.cancel();
            assert_eq!((queued, going_on), (1, true));
        });
    }

    /// Kemono's lists do not say when a post was added, so what is not on the
    /// pages read now is never found later.
    #[test]
    fn more_new_posts_than_fit_on_a_page_are_all_found() {
        let rig = rig();
        let post = |id: u32| serde_json::json!({ "id": id.to_string(), "user": "7", "service": "patreon", "title": "t" });
        let serve = |offset: Option<u32>, ids: std::ops::Range<u32>, times: u64| {
            let posts: Vec<_> = ids.rev().map(post).collect();
            let path = wiremock::matchers::path("/api/v1/patreon/user/7/posts");
            let mock = match offset {
                Some(n) => wiremock::Mock::given(path)
                    .and(wiremock::matchers::query_param("o", n.to_string())),
                None => wiremock::Mock::given(path),
            };
            let answer = wiremock::ResponseTemplate::new(200).set_body_json(posts);
            let mock = mock.respond_with(answer).up_to_n_times(times);
            block(mock.mount(&rig.server));
        };
        let check = || block(rig.core.watcher.check(None, &rig.core.cancel.child_token()));
        rig.core.watcher.add("patreon", "7", None, "Aster").unwrap();
        serve(None, 100..150, 1);
        assert_eq!(check().found, 0);
        // 120 more: the third page has the ones known.
        serve(Some(50), 170..220, 1);
        serve(Some(100), 120..170, 1);
        serve(None, 220..270, 1);
        assert_eq!(check().found, 120);
        // All that was known is gone: only the first page counts.
        serve(None, 1000..1050, 10);
        assert_eq!(check().found, 50);
        // Fewer posts than a page, after a first page of only new ones.
        serve(Some(50), 2000..2010, 1);
        serve(None, 2010..2060, 1);
        assert_eq!(check().found, 60);
        // The site fails on the way: all of them are left for the next time.
        serve(None, 3010..3060, 1);
        let report = check();
        assert_eq!((report.found, report.failed), (0, 1));
        serve(Some(50), 2050..2060, 1);
        serve(None, 3010..3060, 1);
        assert_eq!(check().found, 50);
    }

    /// The posts of creator 7 the mock site serves, and whether the check
    /// that downloads by itself got them.
    fn answer(rig: &Rig, at: &str, body: serde_json::Value) {
        let answer = wiremock::ResponseTemplate::new(200).set_body_json(body);
        let mock = wiremock::Mock::given(wiremock::matchers::path(at)).respond_with(answer);
        block(mock.mount(&rig.server));
    }

    fn answer_status(rig: &Rig, at: &str, status: u16) {
        let answer = wiremock::ResponseTemplate::new(status);
        let mock = wiremock::Mock::given(wiremock::matchers::path(at)).respond_with(answer);
        block(mock.mount(&rig.server));
    }

    fn asked(rig: &Rig) -> Vec<String> {
        let requests = block(rig.server.received_requests()).unwrap();
        requests.iter().map(|r| r.url.path().to_string()).collect()
    }

    /// The rules of Settings for which posts to skip count for what the
    /// watchlist downloads, but not for posts picked by hand.
    #[test]
    fn posts_settings_skip_are_not_downloaded_unless_picked() {
        let rig = rig();
        rig.start();
        rig.core.settings.write().filter.skip_words = vec!["wip".into()];
        for id in ["1", "2", "3"] {
            let title = if id == "3" { "Final" } else { "WIP sketch" };
            answer(
                &rig,
                &format!("/api/v1/patreon/user/7/post/{id}"),
                serde_json::json!({ "id": id, "user": "7", "service": "patreon", "title": title }),
            );
        }
        answer(
            &rig,
            "/api/v1/patreon/user/7/profile",
            serde_json::json!({ "id": "7", "name": "Aster", "service": "patreon" }),
        );
        let watcher = &rig.core.watcher;
        watcher.add("patreon", "7", None, "Aster").unwrap();
        let entry = watcher.list().remove(0);
        let posts = |picked: bool, ids: &[&str]| {
            let ids = ids.iter().map(|id| id.to_string()).collect();
            let job = watcher.queue(&entry, ids, picked).unwrap();
            let job = || {
                rig.core
                    .engine
                    .summaries()
                    .into_iter()
                    .find(|j| j.id == job)
            };
            wait_until("the job", || job().unwrap().status.finished());
            job().unwrap().post_count
        };
        assert_eq!(posts(false, &["1", "3"]), 1);
        assert_eq!(posts(true, &["2"]), 1);
    }

    /// The site is asked about posts added late once a day for a creator, not
    /// at every check; a check of that creator alone asks at once.
    #[test]
    fn late_posts_are_asked_about_once_a_day() {
        let rig = rig();
        let posts: Vec<_> = (0..50)
            .map(|id| serde_json::json!({ "id": id.to_string(), "user": "7", "service": "patreon", "title": "t" }))
            .collect();
        answer(
            &rig,
            "/api/v1/patreon/user/7/posts",
            serde_json::json!(posts),
        );
        answer(
            &rig,
            "/api/v1/patreon/user/7/profile",
            serde_json::json!({ "id": "7", "name": "Aster", "service": "patreon", "updated": "2026-01-01T00:00:00" }),
        );
        let watcher = &rig.core.watcher;
        watcher.add("patreon", "7", None, "Aster").unwrap();
        let questions = |keys: Option<Vec<String>>| {
            block(rig.server.received_requests()).unwrap();
            block(watcher.check(keys, &rig.core.cancel.child_token()));
            asked(&rig)
                .iter()
                .filter(|p| p.ends_with("/profile"))
                .count()
        };
        assert_eq!(questions(None), 1);
        rig.core.client.forget_answers();
        assert_eq!(questions(None), 1);
        assert_eq!(questions(Some(vec!["patreon:7".into()])), 2);
        // A day later it is asked again.
        watcher.update(|e| e[0].asked_at = Some(1)).unwrap();
        assert_eq!(questions(None), 3);
    }

    /// A day later the site has news: posts it added with an old date are
    /// found on the older pages.
    #[test]
    fn posts_added_late_are_found_when_the_site_has_news() {
        let rig = rig();
        let page = |from: u32, added: &str| {
            let posts: Vec<_> = (from..from + 50)
                .map(|id| serde_json::json!({ "id": id.to_string(), "user": "7", "service": "patreon", "title": "t", "added": added }))
                .collect();
            serde_json::json!(posts)
        };
        let serve = |offset: &str, body: serde_json::Value| {
            let mock =
                wiremock::Mock::given(wiremock::matchers::path("/api/v1/patreon/user/7/posts"))
                    .and(wiremock::matchers::query_param("o", offset))
                    .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(body));
            block(mock.mount(&rig.server));
        };
        serve("0", page(100, "2025-01-01T00:00:00"));
        serve("50", page(200, "2027-01-01T00:00:00"));
        serve("100", serde_json::json!([]));
        let creator = |updated: &str| {
            let mut body = serde_json::json!({ "id": "7", "name": "Aster", "service": "patreon" });
            body["updated"] = updated.into();
            answer(&rig, "/api/v1/patreon/user/7/profile", body);
        };
        creator("2026-01-01T00:00:00");
        let watcher = &rig.core.watcher;
        watcher.add("patreon", "7", None, "Aster").unwrap();
        let check = || block(watcher.check(None, &rig.core.cancel.child_token()));
        assert_eq!(check().found, 0);
        block(rig.server.reset());
        rig.core.client.forget_answers();
        serve("0", page(100, "2025-01-01T00:00:00"));
        serve("50", page(200, "2027-01-01T00:00:00"));
        serve("100", serde_json::json!([]));
        creator("2026-12-01T00:00:00");
        watcher.update(|e| e[0].asked_at = Some(1)).unwrap();
        assert_eq!(check().found, 50);
        let entry = watcher.list().remove(0);
        assert_eq!(entry.updated_seen.as_deref(), Some("2026-12-01T00:00:00"));
        assert!(entry.late_checked_at.is_some());
    }

    /// A site can leave out when it last had news of a creator: that is asked
    /// about once a day, too.
    #[test]
    fn a_creator_without_a_date_of_news_is_not_asked_about_again() {
        let rig = rig();
        let posts: Vec<_> = (0..50)
            .map(|id| serde_json::json!({ "id": id.to_string(), "user": "8", "service": "patreon", "title": "t" }))
            .collect();
        answer(
            &rig,
            "/api/v1/patreon/user/8/posts",
            serde_json::json!(posts),
        );
        let profile = serde_json::json!({ "id": "8", "name": "Birch", "service": "patreon" });
        answer(&rig, "/api/v1/patreon/user/8/profile", profile);
        let watcher = &rig.core.watcher;
        watcher.add("patreon", "8", None, "Birch").unwrap();
        for _ in 0..2 {
            block(watcher.check(None, &rig.core.cancel.child_token()));
            rig.core.client.forget_answers();
        }
        let questions = asked(&rig)
            .iter()
            .filter(|p| p.ends_with("/profile"))
            .count();
        assert_eq!(questions, 1);
        assert!(watcher.list()[0].asked_at.is_some());
    }

    /// Two creators are looked at at once, those longest not looked at first.
    #[test]
    fn creators_longest_not_looked_at_come_first_two_at_a_time() {
        let rig = rig();
        let watcher = &rig.core.watcher;
        for id in ["1", "2", "3", "4"] {
            watcher.add("patreon", id, None, "Aster").unwrap();
            rig.slow(&format!("/api/v1/patreon/user/{id}/posts"));
        }
        watcher
            .update(|entries| {
                for (entry, at) in entries.iter_mut().zip([Some(9), Some(3), None, Some(5)]) {
                    entry.last_checked_at = at;
                }
            })
            .unwrap();
        let cancel = rig.core.cancel.child_token();
        std::thread::scope(|scope| {
            scope.spawn(|| block(watcher.check(None, &cancel)));
            wait_until("two questions", || asked(&rig).len() >= 2);
            std::thread::sleep(std::time::Duration::from_millis(100));
            let mut first = asked(&rig);
            cancel.cancel();
            first.sort();
            assert_eq!(
                first,
                [
                    "/api/v1/patreon/user/2/posts",
                    "/api/v1/patreon/user/3/posts"
                ]
            );
        });
    }

    #[test]
    fn posts_from_a_day_on_are_new_again_as_far_as_they_are_read() {
        let rig = rig();
        let full: Vec<_> = (0..50)
            .map(|id| serde_json::json!({ "id": id.to_string(), "user": "7", "service": "patreon", "title": "t", "published": "2026-11-02T00:00:00" }))
            .collect();
        answer(
            &rig,
            "/api/v1/patreon/user/7/posts",
            serde_json::json!(full),
        );
        let watcher = &rig.core.watcher;
        watcher.add("patreon", "7", None, "Aster").unwrap();
        let since = |key: &str| block(watcher.since(key, "2026-11-01", &rig.core.cancel));
        // Every page is full of recent posts: there is more.
        let found = super::Since {
            found: 50,
            more: true,
        };
        assert_eq!(since("patreon:7"), Ok(found));
        assert_eq!(asked(&rig).len(), super::NEW_PAGES as usize);
        assert_eq!(watcher.list()[0].new_posts.len(), 50);
        assert!(since("patreon:8").is_err());
        block(rig.server.reset());
        rig.core.client.forget_answers();
        answer_status(&rig, "/api/v1/patreon/user/7/posts", 403);
        let refused = since("patreon:7").unwrap_err();
        assert!(refused.contains("403"), "{refused}");
        block(rig.server.reset());
        answer(
            &rig,
            "/api/v1/patreon/user/7/posts",
            serde_json::json!(full),
        );
        rig.core.store.refuse("watch");
        assert!(since("patreon:7").is_err());
        assert!(watcher.mark_all_seen(&Default::default()).is_err());
        assert!(watcher.queue_all(&Default::default()).is_err());
        rig.core.store.break_reads("watch", true);
        assert!(since("patreon:7").is_err());
    }

    #[test]
    fn a_creator_taken_off_while_a_day_is_looked_up_is_not_found() {
        let rig = rig();
        rig.core.watcher.add("patreon", "7", None, "Aster").unwrap();
        let core = std::sync::Arc::downgrade(&rig.core);
        block(
            wiremock::Mock::given(wiremock::matchers::path("/api/v1/patreon/user/7/posts"))
                .respond_with(move |_: &wiremock::Request| {
                    let core = core.upgrade().unwrap();
                    core.watcher.update(|entries| entries.clear()).unwrap();
                    wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!([]))
                })
                .mount(&rig.server),
        );
        let since = rig
            .core
            .watcher
            .since("patreon:7", "2026-11-01", &rig.core.cancel);
        assert_eq!(block(since), Err("not-found".to_string()));
    }

    #[test]
    fn a_watchlist_that_cannot_be_read_is_not_changed() {
        let rig = rig();
        rig.core.watcher.add("patreon", "7", None, "Aster").unwrap();
        rig.core.store.break_reads("watch", true);
        assert!(rig.core.watcher.add("patreon", "8", None, "Birch").is_err());
        assert!(rig.core.watcher.list().is_empty());
        rig.core.store.break_reads("watch", false);
        assert_eq!(rig.core.watcher.list().len(), 1);
    }

    #[test]
    fn what_was_kept_aside_is_not_brought_back_after_long_or_after_a_removal() {
        let rig = rig();
        let watcher = &rig.core.watcher;
        let store = &rig.core.store;
        let follow = |id: &str| watcher.add("patreon", id, None, "Aster").unwrap();
        let auto = |key: &str| {
            let list = watcher.list();
            list.iter().find(|e| e.key == key).unwrap().auto_download
        };
        for id in ["7", "8"] {
            follow(id);
        }
        watcher
            .update(|entries| entries.iter_mut().for_each(|e| e.auto_download = true))
            .unwrap();
        assert_eq!(watcher.set_aside("patreon:7", None), Ok(true));
        assert_eq!(watcher.set_aside("patreon:8", None), Ok(true));
        assert_eq!(watcher.set_aside("patreon:8", None), Ok(false));

        // Removed in the app: gone for good, also what was kept of it (a
        // backup can bring an entry back without using what was kept).
        let kept: serde_json::Value = store.get("watch.kept").unwrap();
        watcher
            .update(|entries| {
                entries.push(serde_json::from_value(kept[0]["entry"].clone()).unwrap())
            })
            .unwrap();
        watcher.remove(&["patreon:7".into()]).unwrap();
        assert!(follow("7"));
        assert!(!auto("patreon:7"));

        // The other was not touched by that, until it was kept long enough.
        let mut kept: serde_json::Value = store.get("watch.kept").unwrap();
        assert_eq!(kept.as_array().unwrap().len(), 1);
        kept[0]["at"] = (crate::jobs::engine::now_ms() - super::KEPT_MS).into();
        store.set("watch.kept", &kept).unwrap();
        assert!(follow("8"));
        assert!(!auto("patreon:8"));
    }

    /// Taken off from the browser and watched again: the kinds of files and
    /// when the site was asked come back with the rest.
    #[test]
    fn what_was_set_aside_comes_back_with_all_of_it() {
        let rig = rig();
        let watcher = &rig.core.watcher;
        watcher.add("patreon", "7", None, "Aster").unwrap();
        watcher
            .update(|entries| {
                entries[0].asked_at = Some(5);
                entries[0].options.categories =
                    Some(vec![crate::pawchive::types::FileCategory::Video]);
            })
            .unwrap();
        let before = watcher.list();
        watcher.set_aside("patreon:7", None).unwrap();
        watcher.add("patreon", "7", None, "Aster").unwrap();
        let mut after = watcher.list();
        after[0].added_at = before[0].added_at;
        assert_eq!(after, before);
    }

    #[test]
    fn nothing_is_taken_off_or_replaced_when_it_cannot_be_kept() {
        let rig = rig();
        let watcher = &rig.core.watcher;
        let store = &rig.core.store;
        watcher.add("patreon", "7", None, "Aster").unwrap();
        watcher.add("patreon", "8", None, "Birch").unwrap();
        watcher
            .update(|entries| entries.iter_mut().for_each(|e| e.auto_download = true))
            .unwrap();
        store.refuse("kv");
        assert!(watcher.set_aside("patreon:7", None).is_err());
        assert_eq!(watcher.list().len(), 2);
        store.sql("DROP TRIGGER no_INSERT_kv; DROP TRIGGER no_UPDATE_kv");
        assert_eq!(watcher.set_aside("patreon:7", None), Ok(true));

        store.break_reads("kv", true);
        assert!(watcher.set_aside("patreon:8", None).is_err());
        assert!(watcher.add("patreon", "7", None, "Aster").is_err());
        assert_eq!(watcher.list().len(), 1);
        store.break_reads("kv", false);
        assert_eq!(watcher.add("patreon", "7", None, "Aster"), Ok(true));
        assert!(watcher.list().iter().all(|e| e.auto_download));
    }

    /// Each of the two notes can fail by itself: what is asked then fails with
    /// it, or goes on where the note only helps.
    #[test]
    fn a_note_that_cannot_be_read_or_kept_is_said() {
        let rig = rig();
        let watcher = &rig.core.watcher;
        let store = &rig.core.store;
        let add = |id: &str| watcher.add_chosen("patreon", id, None, "Aster", Some(5));
        let spoil = |key: &str| {
            store.set(key, &0).unwrap();
            store.sql(&format!("UPDATE kv SET value = X'00' WHERE key = '{key}'"));
        };
        let mend = |key: &str| store.sql(&format!("DELETE FROM kv WHERE key = '{key}'"));
        assert_eq!(add("7"), Ok(true));

        spoil("watch.removed");
        assert!(add("8").is_err());
        assert!(watcher.set_aside("patreon:7", None).is_err());
        assert_eq!(watcher.list().len(), 1);
        assert!(watcher.tidy().is_err());
        mend("watch.removed");

        spoil("watch.kept");
        assert!(watcher.tidy().is_err());
        // Taken off for good all the same.
        assert_eq!(watcher.remove(&["patreon:7".into()]), Ok(()));
        assert!(watcher.list().is_empty());
        mend("watch.kept");

        // What is over cannot be taken out: first one, then the other.
        assert_eq!(add("9"), Ok(true));
        let aside = |at: i64| {
            let entry = &watcher.list()[0];
            serde_json::json!([{ "at": at, "entry": entry }])
        };
        let writes = |fail: bool| match fail {
            true => store.refuse("kv"),
            false => store.sql(
                "DROP TRIGGER no_INSERT_kv; DROP TRIGGER no_UPDATE_kv; DROP TRIGGER no_DELETE_kv",
            ),
        };
        for (key, old) in [
            ("watch.kept", aside(1)),
            ("watch.removed", serde_json::json!({ "patreon:8": 1 })),
        ] {
            store.set(key, &old).unwrap();
            writes(true);
            assert!(watcher.tidy().is_err());
            writes(false);
            assert_eq!(watcher.tidy(), Ok(()));
        }

        // Taken off for good, though what was kept of it stays for now.
        store
            .set("watch.kept", &aside(crate::jobs::engine::now_ms()))
            .unwrap();
        writes(true);
        assert_eq!(watcher.remove(&["patreon:9".into()]), Ok(()));
        assert!(watcher.list().is_empty());
    }

    /// A change can wait in the browser for weeks: what was done here since
    /// counts.
    #[test]
    fn a_change_that_waited_does_not_overrule_a_newer_choice() {
        let rig = rig();
        let watcher = &rig.core.watcher;
        let now = crate::jobs::engine::now_ms;
        let add = |at: i64| {
            let added = watcher.add_chosen("patreon", "7", None, "Aster", Some(at));
            added.unwrap()
        };
        let stop = |at: Option<i64>| watcher.set_aside("patreon:7", at).unwrap();
        let then = now() - 60_000;
        assert!(add(then));

        // Put on the list after that stop was chosen: it stays.
        assert!(!stop(Some(then - 1)));
        assert_eq!(watcher.list().len(), 1);
        assert!(stop(Some(then + 10)));
        // Taken off after that watch was chosen: it stays off.
        assert!(!add(then + 9));
        assert!(watcher.list().is_empty());
        assert!(add(then + 11));
        // Brought back counts from when that was chosen, not from when it got
        // here: a stop chosen meanwhile is the newer choice.
        assert!(!stop(Some(then + 10)));
        assert!(stop(Some(then + 12)));
        assert!(add(then + 13));
        // Brought back in the app counts from now.
        assert!(stop(Some(then + 14)));
        assert!(watcher.add("patreon", "7", None, "Aster").unwrap());
        assert!(!stop(Some(then + 15)));

        // The same after a removal in the app's own pages.
        let before = now() - 1;
        watcher.remove(&["patreon:7".into()]).unwrap();
        assert!(!add(before));
        assert!(add(now()));

        // A time that is still to come says nothing: not noted as such.
        assert!(stop(Some(now() + 60_000)));
        assert!(add(now()));

        // Without a time, as ever.
        assert!(stop(None));
        assert!(watcher.add("patreon", "7", None, "Aster").unwrap());

        // The clock was ahead when it was put on or taken off, and is right
        // again: such a time must not stand in the way until it comes.
        let ahead = now() + 60_000;
        watcher.update(|e| e[0].added_at = ahead).unwrap();
        assert!(stop(Some(now())));
        watcher.note_removed(&["patreon:7".into()], ahead).unwrap();
        assert!(add(now()));
    }

    /// Removals are heeded as long as the extension keeps a change waiting,
    /// and nothing stays in the library for longer than it counts.
    #[test]
    fn what_was_kept_or_noted_long_enough_leaves_the_library() {
        let rig = rig();
        let watcher = &rig.core.watcher;
        let store = &rig.core.store;
        let now = crate::jobs::engine::now_ms;
        for id in ["7", "8"] {
            watcher.add("patreon", id, None, "Aster").unwrap();
            watcher.set_aside(&format!("patreon:{id}"), None).unwrap();
        }
        let long_ago = now() - super::REMOVED_MS;
        let mut kept: serde_json::Value = store.get("watch.kept").unwrap();
        kept[0]["at"] = long_ago.into();
        store.set("watch.kept", &kept).unwrap();
        let mut noted: serde_json::Value = store.get("watch.removed").unwrap();
        noted["patreon:7"] = long_ago.into();
        store.set("watch.removed", &noted).unwrap();

        // No longer heeded, even before it is taken out.
        let waited = Some(long_ago - 1);
        assert!(watcher
            .add_chosen("patreon", "7", None, "Aster", waited)
            .unwrap());
        for _ in 0..2 {
            watcher.tidy().unwrap();
            let kept: serde_json::Value = store.get("watch.kept").unwrap();
            assert_eq!(kept.as_array().unwrap().len(), 1);
            assert_eq!(kept[0]["entry"]["key"], "patreon:8");
            let noted: serde_json::Value = store.get("watch.removed").unwrap();
            assert_eq!(noted.as_object().unwrap().len(), 1);
            assert!(noted.get("patreon:8").is_some());
        }
    }

    /// A channel of Discord gets another name, and one more its old one.
    #[test]
    fn a_channel_is_followed_under_every_name() {
        let rig = rig();
        let serve = |at: &str, body: serde_json::Value| {
            let answer = wiremock::ResponseTemplate::new(200).set_body_json(body);
            let mock = wiremock::Mock::given(wiremock::matchers::path(at)).respond_with(answer);
            block(mock.mount(&rig.server));
        };
        let watcher = &rig.core.watcher;
        let server = "discord@kemono";
        watcher.add(server, "9", Some("Art"), "Den").unwrap();
        watcher.add(server, "9", Some("taken"), "Den").unwrap();
        let channel =
            |id: &str, name: &str| serde_json::json!({ "id": id, "name": name, "post_count": 1 });
        let message = |id: &str| serde_json::json!([{ "id": id, "content": "https://a.b" }]);
        let check = |channels: &[(&str, &str)], new: &str| {
            block(rig.server.reset());
            rig.core.client.forget_answers();
            let channels: Vec<_> = channels
                .iter()
                .map(|(id, name)| channel(id, name))
                .collect();
            let info = serde_json::json!({ "name": "Den", "channels": channels });
            serve("/api/v1/discord/server/9", info);
            serve("/api/v1/discord/channel/11", message(new));
            serve("/api/v1/discord/channel/12", message("7"));
            let keys = Some(vec![watcher.list()[0].key.clone()]);
            let report = block(watcher.check(keys, &rig.core.cancel.child_token()));
            let entry = watcher.list().remove(0);
            (report.found, report.failed, entry.title(), entry.channel)
        };
        let is = |found, title: &str| (found, 0, title.to_string(), Some("11".to_string()));
        assert_eq!(check(&[("11", "art")], "1"), is(0, "Den #Art"));
        assert_eq!(
            check(&[("11", "sketches"), ("12", "art")], "2"),
            is(1, "Den #sketches")
        );
        let twice = check(&[("11", "art"), ("12", "art")], "3");
        assert_eq!(twice, is(1, "Den #art (11)"));
        // (A name that is followed already stays that one's.)
        assert_eq!(check(&[("11", "taken")], "4"), is(1, "Den #art (11)"));
    }

    #[test]
    fn a_check_stops_in_the_middle_of_an_answer() {
        let rig = rig();
        rig.slow("/api/v1/patreon/user/7/posts");
        rig.core.watcher.add("patreon", "7", None, "Aster").unwrap();
        let cancel = rig.core.cancel.child_token();
        let stop = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            stop.cancel();
        });
        let report = block(rig.core.watcher.check(None, &cancel));
        assert_eq!((report.checked, report.failed), (0, 0));
        assert_eq!(rig.core.watcher.list()[0].error, None);
    }

    #[test]
    fn a_check_stops_when_the_app_is_leaving() {
        let rig = rig();
        rig.core.watcher.add("patreon", "7", None, "Aster").unwrap();
        let cancel = rig.core.cancel.child_token();
        cancel.cancel();
        let report = block(rig.core.watcher.check(None, &cancel));
        assert_eq!((report.checked, report.failed), (0, 0));
        assert_eq!(rig.core.watcher.list()[0].last_checked_at, None);
    }

    #[test]
    fn a_creator_no_longer_watched_when_the_answer_comes_is_passed_over() {
        let rig = rig();
        rig.core.watcher.add("patreon", "7", None, "Aster").unwrap();
        let core = std::sync::Arc::downgrade(&rig.core);
        block(
            wiremock::Mock::given(wiremock::matchers::path("/api/v1/patreon/user/7/posts"))
                .respond_with(move |_: &wiremock::Request| {
                    let core = core.upgrade().unwrap();
                    core.watcher.update(|entries| entries.clear()).unwrap();
                    wiremock::ResponseTemplate::new(200).set_body_json(serde_json::json!([]))
                })
                .mount(&rig.server),
        );
        let report = block(rig.core.watcher.check(None, &rig.core.cancel.child_token()));
        assert_eq!((report.checked, report.found, report.failed), (1, 0, 0));
        assert!(rig.core.watcher.list().is_empty());
    }
}
