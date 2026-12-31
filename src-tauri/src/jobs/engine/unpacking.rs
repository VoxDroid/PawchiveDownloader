//! Unpacking the archives a download saves: right after it, or later when a
//! password was typed or the user asked again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;

use parking_lot::Mutex;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::jobs::extract::{self, Set, Want, Why};
use crate::jobs::model::{Left, LeftWhy};

/// Where the user's own passwords are kept. Apart from the settings, so that
/// no backup or settings file takes them along.
const PASSWORDS: &str = "archivePasswords";
/// The most of them.
const MOST_PASSWORDS: usize = 100;

#[derive(Default)]
pub(super) struct Unpacking {
    /// One archive at a time: they fill the same drives and memory.
    turn: Arc<tokio::sync::Mutex<()>>,
    /// Those unpacked again, by item (`job/item`).
    runs: Mutex<HashMap<String, Arc<Progress>>>,
    /// What was unpacked, by first part, with the size of its parts then: each
    /// part of a split archive asks, and once is enough.
    done: Mutex<HashMap<PathBuf, u64>>,
    /// Passwords typed for locked links, for the archives behind them. Never
    /// saved.
    typed: Mutex<HashMap<String, String>>,
}

impl Unpacking {
    pub(super) fn progress_of(&self, me: &str) -> Option<Arc<Progress>> {
        self.runs.lock().get(me).cloned()
    }
}

fn size_of(set: &Set) -> u64 {
    let sizes = set.parts.iter().filter_map(|p| std::fs::metadata(p).ok());
    sizes.map(|m| m.len()).sum()
}

/// The name a file of the item had where it came from: its parts are told
/// apart by it, whatever name they were saved under.
fn original(item: &Item, target: &Path) -> String {
    let saved = target.file_name().unwrap_or_default().to_string_lossy();
    match &item.kind {
        ItemKind::File { source, .. } if extract::part_of(&source.name).is_some() => {
            source.name.clone()
        }
        _ => saved.into_owned(),
    }
}

fn left(path: &Path, why: &Why) -> Left {
    let (why, part) = match why {
        Why::Locked => (LeftWhy::Locked, None),
        Why::Missing(part) => (LeftWhy::Missing, Some(part.clone())),
        Why::NoRoom { .. } => (LeftWhy::NoRoom, None),
        Why::Stopped => (LeftWhy::Stopped, None),
        Why::Damaged(_) => (LeftWhy::Damaged, None),
        Why::Disk(_) => (LeftWhy::NotWritten, None),
    };
    Left {
        path: path.to_string_lossy().into_owned(),
        why,
        part,
    }
}

impl Engine {
    /// The passwords kept by the user.
    pub fn saved_passwords(&self) -> Vec<String> {
        self.store.get(PASSWORDS).unwrap_or_default()
    }

    /// Keeps a password for archives. They are never written to the log.
    pub fn add_password(&self, password: &str) -> Result<(), String> {
        if password.is_empty() || password.len() > 1000 {
            return Err("not-a-password".into());
        }
        let list: Option<Vec<String>> = self.store.read_value(PASSWORDS)?;
        let mut list = list.unwrap_or_default();
        if !list.iter().any(|p| p == password) {
            if list.len() >= MOST_PASSWORDS {
                return Err("too-many-passwords".into());
            }
            list.push(password.to_string());
            self.store.set(PASSWORDS, &list)?;
        }
        Ok(())
    }

    pub fn remove_password(&self, password: &str) -> Result<(), String> {
        let list: Option<Vec<String>> = self.store.read_value(PASSWORDS)?;
        let mut list = list.unwrap_or_default();
        list.retain(|p| p != password);
        self.store.set(PASSWORDS, &list)
    }

    /// The password typed for a locked link: tried on its archives, too, while
    /// the app runs.
    pub fn remember_link_password(&self, opened: &str, password: &str) {
        let mut typed = self.unpacking.typed.lock();
        typed.insert(opened.to_string(), password.to_string());
    }

    /// Those to try, in order: the post's, the link's, the user's own.
    pub(super) fn passwords_for(&self, item: &Item) -> Vec<String> {
        let typed = item.shared.unlocked.as_ref();
        let typed = typed.and_then(|link| self.unpacking.typed.lock().get(link).cloned());
        let mut all = item.passwords.clone();
        for password in typed.into_iter().chain(self.saved_passwords()) {
            if !all.contains(&password) {
                all.push(password);
            }
        }
        all
    }

    /// The archive the file at `target` is (a part of): with the parts other
    /// files of its post were saved as, and those beside it.
    fn set_of_item(&self, job_id: &str, item: &Item, target: &Path) -> Option<Set> {
        // (Saved without the ending of an archive, it is left as it is.)
        extract::part_of(&target.file_name().unwrap_or_default().to_string_lossy())?;
        let name = original(item, target);
        let state = self.state.lock();
        let job = state.jobs.iter().find(|j| j.id == job_id);
        let others = job.into_iter().flat_map(|j| &j.items);
        let others: Vec<(String, PathBuf)> = others
            .filter(|i| i.post == item.post && i.id != item.id)
            .filter_map(|i| {
                let at = Path::new(i.target.as_deref()?);
                Some((original(i, at), at.to_path_buf()))
            })
            .collect();
        drop(state);
        // (Looked at without the queue held: a drive can be slow to answer.)
        // One is whole once it has its own name.
        let whole = |(_, at): &(String, PathBuf)| at.is_file() && !part_path(at).exists();
        let mut files = vec![(name.clone(), target.to_path_buf())];
        files.extend(others.into_iter().filter(whole));
        for (name, path) in extract::neighbors(target) {
            if !files.iter().any(|(_, there)| *there == path) {
                files.push((name, path));
            }
        }
        let set = extract::set_among(&name, &files);
        set.filter(|set| set.parts.iter().any(|part| part == target))
    }

    /// What `want` an archive of the item is unpacked with.
    fn want(
        &self,
        item: &Item,
        passwords: Vec<String>,
        progress: &Arc<Progress>,
        cancel: &CancellationToken,
    ) -> Want {
        let reserve = u64::from(self.settings.read().min_free_space_mb) * 1024 * 1024;
        let (stop, shown) = (Arc::clone(progress), Arc::clone(progress));
        let cancel = cancel.clone();
        Want {
            passwords,
            date: item.date,
            reserve,
            stop: Arc::new(move || {
                cancel.is_cancelled() || stop.stop_unpack.load(Ordering::Relaxed)
            }),
            progress: Arc::new(move |done, all| {
                shown.unpacked.store(done, Ordering::Relaxed);
                shown.unpack_total.store(all, Ordering::Relaxed);
            }),
            ..Want::default()
        }
    }

    /// Unpacks `set` when its turn comes. None when it was unpacked already.
    pub(super) async fn unpack_in_turn(
        &self,
        set: &Set,
        want: Want,
        progress: &Progress,
    ) -> Option<Result<PathBuf, Why>> {
        let stop = Arc::clone(&want.stop);
        let stopped = async move {
            while !stop() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let turn = match self.unpacking.turn.try_lock() {
            Ok(turn) => Some(turn),
            Err(_) => {
                // Its place in the queue is free while it waits.
                progress.queued.store(true, Ordering::Relaxed);
                self.changed();
                let turn = tokio::select! {
                    turn = self.unpacking.turn.lock() => Some(turn),
                    _ = stopped => None,
                };
                progress.queued.store(false, Ordering::Relaxed);
                turn
            }
        };
        let Some(_turn) = turn else {
            return Some(Err(Why::Stopped));
        };
        let size = size_of(set);
        let first = set.parts[0].clone();
        let before = self.unpacking.done.lock().get(&first).copied();
        // (Also when its parts have been deleted since.)
        let gone = set.parts.iter().any(|p| !p.exists());
        if before.is_some_and(|done| done == size || gone) && set.folder().is_dir() {
            return None;
        }
        let run = set.clone();
        let result = tokio::task::spawn_blocking(move || {
            seam!("extract", run.parts[0].display());
            extract::unpack(&run, &want)
        })
        .await
        .unwrap_or_else(|e| Err(Why::Damaged(e.to_string())));
        if result.is_ok() {
            self.unpacking.done.lock().insert(first, size);
        }
        Some(result)
    }

    /// Writes down what became of an archive: the items of its parts forget
    /// what was left of them, and the one at `target` says why when it failed.
    fn unpacked(
        &self,
        job_id: &str,
        item_id: &str,
        set: &Set,
        target: &Path,
        result: &Result<PathBuf, Why>,
        options: &JobOptions,
    ) {
        let name = set.name();
        let note = match result {
            Ok(folder) => {
                self.log
                    .info(format!("Unpacked {name} into {}", folder.display()));
                self.hooks.read().saved(folder);
                // Deleted only when the folder stands for each of them.
                let stands = |part: &PathBuf| extract::folder_for(part) == *folder;
                if options.extract_archives == "delete" && set.parts.iter().all(stands) {
                    if set.kind == extract::Kind::Zip {
                        for part in &set.parts {
                            let _ = std::fs::remove_file(part);
                        }
                    } else {
                        // Their readers are new here: these can be had back.
                        crate::unpack::put_in_bin(&self.log, set);
                    }
                }
                None
            }
            Err(why) => {
                let said = format!("Could not unpack {name}");
                self.log.warn(said, Some(why.to_string()));
                Some(left(target, why))
            }
        };
        let of_set = |path: &str| set.parts.iter().any(|p| p == Path::new(path));
        let mut state = self.state.lock();
        let job = state.jobs.iter_mut().find(|j| j.id == job_id);
        for item in job.into_iter().flat_map(|j| &mut j.items) {
            item.unpack.retain(|l| !of_set(&l.path));
            if item.id == item_id {
                item.unpack.extend(note.clone());
            }
        }
        state.dirty.insert(job_id.to_string());
    }

    /// Unpacks the archive a download just saved, when the settings say so.
    /// Only a pause or the app closing comes back as an error: the item then
    /// waits, and unpacks it when it runs again.
    pub(super) async fn maybe_extract(
        &self,
        job_id: &str,
        target: &Path,
        item: &Item,
        options: &JobOptions,
        cancel: &CancellationToken,
        progress: &Arc<Progress>,
    ) -> Result<(), FetchError> {
        if options.extract_archives == "off" {
            return Ok(());
        }
        let Some(set) = self.set_of_item(job_id, item, target) else {
            return Ok(());
        };
        let want = self.want(item, self.passwords_for(item), progress, cancel);
        let result = if let Some(missing) = &set.missing {
            Err(Why::Missing(missing.clone()))
        } else {
            progress.unpacking.store(true, Ordering::Relaxed);
            let result = self.unpack_in_turn(&set, want, progress).await;
            progress.unpacking.store(false, Ordering::Relaxed);
            let by_hand = progress.stop_unpack.load(Ordering::Relaxed);
            let Some(result) = result else {
                return Ok(());
            };
            if result == Err(Why::Stopped) && !by_hand && cancel.is_cancelled() {
                let me = key(job_id, &item.id);
                let stop = self.state.lock().active.get(&me).and_then(|a| a.stop);
                // (Cancelled, it is not run again: it says it is not unpacked.)
                if stop != Some(Stop::Cancel) {
                    return Err(FetchError::Cancelled);
                }
            }
            result
        };
        self.unpacked(job_id, &item.id, &set, target, &result, options);
        Ok(())
    }

    /// `maybe_extract` for a file of a shared link, by the item `me` is.
    pub(super) async fn extract_shared(
        &self,
        me: &str,
        target: &Path,
        item: &Item,
        options: &JobOptions,
        cancel: &CancellationToken,
        progress: &Arc<Progress>,
    ) -> Result<(), FetchError> {
        let job_id = me.split_once('/').map_or(me, |(job, _)| job);
        self.maybe_extract(job_id, target, item, options, cancel, progress)
            .await
    }

    /// For a file of a link that was here already: saved, but not unpacked
    /// yet (after a pause, or a locked one).
    pub(super) async fn extract_left(
        &self,
        me: &str,
        target: &Path,
        item: &Item,
        options: &JobOptions,
        cancel: &CancellationToken,
        progress: &Arc<Progress>,
    ) -> Result<(), FetchError> {
        if !target.is_file() || extract::folder_for(target).is_dir() {
            return Ok(());
        }
        self.extract_shared(me, target, item, options, cancel, progress)
            .await
    }

    /// Tells whoever listens that something new is in `path`.
    pub fn saved(&self, path: &Path) {
        self.hooks.read().saved(path);
    }

    /// Whether an archive is being unpacked for an item that is over.
    pub fn is_unpacking(&self) -> bool {
        !self.unpacking.runs.lock().is_empty()
    }

    /// The turn archives are unpacked in, for the tool that unpacks by hand.
    pub fn unpack_turn(&self) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(&self.unpacking.turn)
    }

    /// Unpacks again what is left packed of an item: with a password typed for
    /// it, or with all that are known. With `remember`, the typed one is kept
    /// when it opens the archive.
    pub fn unpack_again(
        self: &Arc<Self>,
        job_id: &str,
        item_id: &str,
        password: Option<String>,
        remember: bool,
    ) -> Result<(), String> {
        let (item, options) = {
            let state = self.state.lock();
            let job = state.jobs.iter().find(|j| j.id == job_id);
            let item = job.and_then(|j| j.items.iter().find(|i| i.id == item_id));
            let found = item.zip(job).filter(|(i, _)| !i.unpack.is_empty());
            let (item, job) = found.ok_or("not-found")?;
            (item.clone(), job.options.clone())
        };
        let me = key(job_id, item_id);
        let progress = Progress::new();
        progress.unpacking.store(true, Ordering::Relaxed);
        {
            let mut runs = self.unpacking.runs.lock();
            // (Asked twice, once is enough.)
            if runs.contains_key(&me) {
                return Ok(());
            }
            runs.insert(me.clone(), Arc::clone(&progress));
        }
        let engine = Arc::clone(self);
        let (job_id, password) = (job_id.to_string(), password.filter(|p| !p.is_empty()));
        let run = me.clone();
        let spawned = self.spawn(async move {
            engine
                .unpack_left(&job_id, &item, &options, password, remember, &progress)
                .await;
            engine.unpacking.runs.lock().remove(&run);
            engine.save();
            engine.changed();
        });
        if spawned.is_none() {
            self.unpacking.runs.lock().remove(&me);
            return Err("could not start".into());
        }
        self.changed();
        Ok(())
    }

    /// Where an archive that was left packed is now: the organizer can have
    /// moved it, and then the library knows it by its content.
    fn present_place(&self, item: &Item, left: &Path) -> Option<PathBuf> {
        if left.is_file() {
            return Some(left.to_path_buf());
        }
        let (post, at, _) = self.store.file_record(item.hash()?)?;
        let at = PathBuf::from(at);
        (post == item.post.key() && at.is_file()).then_some(at)
    }

    async fn unpack_left(
        &self,
        job_id: &str,
        item: &Item,
        options: &JobOptions,
        password: Option<String>,
        remember: bool,
        progress: &Arc<Progress>,
    ) {
        for left in &item.unpack {
            if progress.stop_unpack.load(Ordering::Relaxed) {
                break;
            }
            let target = self.present_place(item, Path::new(&left.path));
            let set = target.as_deref().and_then(|at| {
                let set = self.set_of_item(job_id, item, at);
                set.map(|set| (at, set))
            });
            let Some((target, set)) = set else {
                // Deleted or moved since: said once, and forgotten when asked
                // again. (One saved without the ending of an archive is left
                // as it is.)
                let say = target.is_none() && left.why != LeftWhy::Gone;
                self.with_item(job_id, &item.id, |i| {
                    if say {
                        let same = i.unpack.iter_mut().filter(|l| l.path == left.path);
                        same.for_each(|l| (l.why, l.part) = (LeftWhy::Gone, None));
                    } else {
                        i.unpack.retain(|l| l.path != left.path);
                    }
                });
                self.state.lock().dirty.insert(job_id.to_string());
                continue;
            };
            let passwords = match &password {
                Some(typed) => vec![typed.clone()],
                None => self.passwords_for(item),
            };
            let want = self.want(item, passwords, progress, &self.shutdown);
            let result = match &set.missing {
                Some(missing) => Some(Err(Why::Missing(missing.clone()))),
                None => self.unpack_in_turn(&set, want, progress).await,
            };
            let Some(result) = result else {
                self.with_item(job_id, &item.id, |i| {
                    i.unpack.retain(|l| l.path != left.path);
                });
                continue;
            };
            // (The note on where it was before goes, too.)
            self.with_item(job_id, &item.id, |i| {
                i.unpack.retain(|l| l.path != left.path);
            });
            self.unpacked(job_id, &item.id, &set, target, &result, options);
            match (&password, &result) {
                (Some(typed), Ok(_)) if remember => {
                    if let Err(e) = self.add_password(typed) {
                        self.log.warn("Could not keep a password", Some(e));
                    }
                }
                (Some(_), Err(Why::Locked)) => self.with_item(job_id, &item.id, |i| {
                    let at = target.to_string_lossy();
                    let wrong = i.unpack.iter_mut().find(|l| l.path == at);
                    wrong
                        .into_iter()
                        .for_each(|l| l.why = LeftWhy::WrongPassword);
                }),
                _ => {}
            }
        }
    }

    /// Stops the unpacking for an item; what was downloaded stays.
    pub fn stop_unpacking(&self, job_id: &str, item_id: &str) {
        let me = key(job_id, item_id);
        let active = self
            .state
            .lock()
            .active
            .get(&me)
            .map(|a| Arc::clone(&a.progress));
        let running = active.or_else(|| self.unpacking.progress_of(&me));
        if let Some(progress) = running {
            progress.stop_unpack.store(true, Ordering::Relaxed);
        }
    }
}
