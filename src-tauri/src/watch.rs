//! The watchlist: followed creators are checked for new posts on a schedule.
//! New posts raise a notification and can be queued automatically.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use parking_lot::{Mutex, RwLock};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use crate::jobs::engine::{now_ms, Engine};
use crate::jobs::model::{CreatorInfo, JobOverrides, JobRequest, PostRef};
use crate::logs::Logger;
use crate::pawchive::client::{ApiError, PawchiveClient};
use crate::settings::Settings;
use crate::store::records::{total_new, NewPost, WatchEntry};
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

pub struct Watcher {
    store: Arc<Store>,
    client: Arc<PawchiveClient>,
    engine: Arc<Engine>,
    settings: Arc<RwLock<Settings>>,
    log: Arc<Logger>,
    notify: RwLock<Option<Notify>>,
    on_change: RwLock<Option<OnChange>>,
    running: tokio::sync::Mutex<()>,
    /// Serialises edits so a check cannot overwrite a concurrent change.
    edit: Mutex<()>,
    pub checking: AtomicBool,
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
            edit: Mutex::new(()),
            checking: AtomicBool::new(false),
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
        let result = {
            let _guard = self.edit.lock();
            let mut entries = self.store.list_watch();
            let result = f(&mut entries);
            self.store.save_watch(&entries)?;
            result
        };
        self.changed();
        Ok(result)
    }

    pub fn add(&self, service: &str, creator_id: &str, name: &str) -> Result<bool, String> {
        self.update(|entries| {
            if entries
                .iter()
                .any(|e| e.service == service && e.creator_id == creator_id)
            {
                return false;
            }
            entries.push(WatchEntry::new(service, creator_id, name, now_ms()));
            true
        })
    }

    /// Checks the given creators (all when None).
    pub async fn check(
        &self,
        keys: Option<Vec<String>>,
        cancel: &CancellationToken,
    ) -> CheckReport {
        let _running = self.running.lock().await;
        self.checking.store(true, Ordering::Relaxed);
        self.changed();
        let targets: Vec<WatchEntry> = self
            .store
            .list_watch()
            .into_iter()
            .filter(|e| keys.as_ref().is_none_or(|k| k.contains(&e.key)))
            .collect();
        let mut report = CheckReport::default();
        let mut found_all: Vec<(WatchEntry, Vec<NewPost>, Vec<String>)> = Vec::new();
        for target in targets {
            if cancel.is_cancelled() {
                break;
            }
            let page = self
                .client
                .get_creator_page(&target.service, &target.creator_id, 0, None, cancel)
                .await;
            if matches!(page, Err(ApiError::Cancelled)) {
                break;
            }
            report.checked += 1;
            let outcome = self.update(|entries| {
                let entry = entries.iter_mut().find(|e| e.key == target.key)?;
                Some(match &page {
                    Ok(page) => {
                        let found = entry.apply_check(&page.posts, now_ms());
                        // Posts to download are taken off the new ones in the
                        // same step, so "Download new" clicked meanwhile does
                        // not queue them again.
                        let claimed: Vec<String> = if entry.auto_download {
                            let ids: Vec<String> = found.iter().map(|p| p.id.clone()).collect();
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
                    found_all.push((entry, found, claimed));
                }
                Ok(Some(Err(e))) => {
                    report.failed += 1;
                    self.log
                        .warn(format!("Could not check {}", target.name), Some(e));
                }
                _ => {}
            }
        }
        for (entry, found, claimed) in &found_all {
            self.log
                .info(format!("{} new posts from {}", found.len(), entry.name));
            self.queue(entry, claimed.clone());
        }
        if !found_all.is_empty() && self.settings.read().notifications == "all" {
            if let Some(notify) = self.notify.read().clone() {
                let total: usize = found_all.iter().map(|(_, f, _)| f.len()).sum();
                let names: Vec<String> = found_all
                    .iter()
                    .map(|(e, _, _)| e.name.clone())
                    .take(3)
                    .collect();
                notify(total, names.join(", "));
            }
        }
        if keys.is_none() && !cancel.is_cancelled() {
            let _ = self.store.set("watch.lastRun", &now_ms());
        }
        self.checking.store(false, Ordering::Relaxed);
        self.changed();
        report
    }

    /// Queues posts of a watched creator for download.
    pub fn queue(&self, entry: &WatchEntry, post_ids: Vec<String>) -> Option<String> {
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
            title: Some(format!("{} ({count} new)", entry.name)),
            creator: Some(CreatorInfo {
                service: entry.service.clone(),
                id: entry.creator_id.clone(),
                name: entry.name.clone(),
            }),
            refs,
            options: JobOverrides {
                download_dir: entry.options.download_dir.clone(),
                mode: entry.options.mode,
                apply_post_filter: entry.options.filter.as_ref().map(|_| true),
                filter: entry.options.filter.clone(),
                ..Default::default()
            },
        }))
    }

    /// Checks on the schedule set in Settings until shutdown.
    pub async fn run(self: Arc<Self>, cancel: CancellationToken) {
        // Give the app a moment to settle before the first check.
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(20)) => {},
            _ = cancel.cancelled() => return,
        }
        loop {
            let minutes = self.settings.read().watch_interval_minutes;
            if minutes > 0 && !self.store.list_watch().is_empty() {
                let last: i64 = self.store.get("watch.lastRun").unwrap_or(0);
                if now_ms() - last >= i64::from(minutes) * 60_000 {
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
        rig.core.watcher.add("patreon", "7", "Aster").unwrap();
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
        rig.core.watcher.add("patreon", "7", "Aster").unwrap();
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

    #[test]
    fn a_check_stops_in_the_middle_of_an_answer() {
        let rig = rig();
        rig.slow("/api/v1/patreon/user/7/posts");
        rig.core.watcher.add("patreon", "7", "Aster").unwrap();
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
        rig.core.watcher.add("patreon", "7", "Aster").unwrap();
        let cancel = rig.core.cancel.child_token();
        cancel.cancel();
        let report = block(rig.core.watcher.check(None, &cancel));
        assert_eq!((report.checked, report.failed), (0, 0));
        assert_eq!(rig.core.watcher.list()[0].last_checked_at, None);
    }

    #[test]
    fn a_creator_no_longer_watched_when_the_answer_comes_is_passed_over() {
        let rig = rig();
        rig.core.watcher.add("patreon", "7", "Aster").unwrap();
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
