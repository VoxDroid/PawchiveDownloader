//! Tools > Unpack archives: finds the archives in a folder or among chosen
//! files, and unpacks those the user picks.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use parking_lot::Mutex;
use serde::Serialize;

use crate::core::Core;
use crate::jobs::extract::{self, Set, Want, Why};
use crate::jobs::model::LeftWhy;
use crate::logs::Logger;

/// So many archives are listed; a folder can have more.
const LISTED: usize = if cfg!(test) { 20 } else { 2000 };
/// And so many files are looked at.
const LOOKED_AT: usize = if cfg!(test) { 100 } else { 500_000 };

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Idle,
    Looking,
    Ready,
    Working,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    #[default]
    Listed,
    Waiting,
    Unpacking,
    Done,
    Failed,
}

/// One archive, whole or in parts.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Archive {
    pub id: u32,
    pub name: String,
    pub path: String,
    /// Of all its parts.
    pub size: u64,
    pub parts: usize,
    pub locked: bool,
    pub damaged: bool,
    /// Its folder is there already.
    pub unpacked: bool,
    /// The part that is not there.
    pub missing: Option<String>,
    pub step: Step,
    pub why: Option<LeftWhy>,
    /// It was to go to the Recycle Bin and could not: it is where it was.
    pub kept: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub phase: Phase,
    pub archives: Vec<Archive>,
    /// Bytes written of the archive at work, and all it has (0: not known).
    pub done: u64,
    pub total: u64,
    /// There are more archives than are listed.
    pub more: bool,
}

#[derive(Default)]
pub struct Unpack {
    status: Arc<Mutex<Status>>,
    /// The parts of each listed archive.
    sets: Mutex<Vec<Set>>,
    stop: Arc<AtomicBool>,
}

fn archive_of(set: &Set, id: u32) -> Archive {
    let sizes = set.parts.iter().filter_map(|p| fs::metadata(p).ok());
    let info = match &set.missing {
        Some(_) => Default::default(),
        None => extract::look(set),
    };
    Archive {
        id,
        name: set.name(),
        path: set.parts[0].to_string_lossy().into_owned(),
        size: sizes.map(|m| m.len()).sum(),
        parts: set.parts.len(),
        locked: info.locked,
        damaged: info.damaged,
        unpacked: set.folder().is_dir(),
        missing: set.missing.clone(),
        ..Default::default()
    }
}

/// The archives among the files of one folder, or those of `only` among them.
fn sets_in(folder: &Path, only: Option<&[PathBuf]>) -> Vec<Set> {
    let Some(any) = only.and_then(|o| o.first()).cloned() else {
        let neighbors = extract::neighbors(&folder.join("x"));
        let paths: Vec<PathBuf> = neighbors.iter().map(|(_, p)| p.clone()).collect();
        return grouped(&neighbors, &paths);
    };
    grouped(&extract::neighbors(&any), only.unwrap_or_default())
}

fn grouped(neighbors: &[(String, PathBuf)], wanted: &[PathBuf]) -> Vec<Set> {
    let mut taken: HashSet<PathBuf> = HashSet::new();
    let mut sets = Vec::new();
    for path in wanted {
        if taken.contains(path) {
            continue;
        }
        let Some(set) = extract::set_in(path, neighbors) else {
            continue;
        };
        taken.extend(set.parts.iter().cloned());
        sets.push(set);
    }
    sets
}

impl Unpack {
    pub fn status(&self) -> Status {
        self.status.lock().clone()
    }

    /// Whether archives are being looked for or unpacked.
    pub fn busy(&self) -> bool {
        matches!(self.status.lock().phase, Phase::Looking | Phase::Working)
    }

    /// Stops what goes on; what was unpacked whole stays.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Claims the tool for a look; false when it is at work.
    pub fn begin_look(&self) -> bool {
        let mut status = self.status.lock();
        if matches!(status.phase, Phase::Looking | Phase::Working) {
            return false;
        }
        *status = Status {
            phase: Phase::Looking,
            ..Default::default()
        };
        self.sets.lock().clear();
        self.stop.store(false, Ordering::Relaxed);
        true
    }

    /// Lists the archives in these folders and among these files. Blocking.
    pub fn look(&self, paths: &[PathBuf]) {
        /// Also a look that broke off is over.
        struct Over<'a>(&'a Unpack);
        impl Drop for Over<'_> {
            fn drop(&mut self) {
                self.0.status.lock().phase = Phase::Ready;
            }
        }
        let _over = Over(self);
        let mut left = LOOKED_AT;
        let files: Vec<PathBuf> = paths.iter().filter(|p| p.is_file()).cloned().collect();
        let mut chosen: Vec<&Path> = files.iter().filter_map(|f| f.parent()).collect();
        chosen.sort_unstable();
        chosen.dedup();
        for folder in chosen {
            let of_it = files.iter().filter(|f| f.parent() == Some(folder));
            let of_it: Vec<PathBuf> = of_it.cloned().collect();
            self.add(sets_in(folder, Some(&of_it)));
        }
        let mut folders: Vec<PathBuf> = paths.iter().filter(|p| p.is_dir()).cloned().collect();
        // (In order of their names, and each folder before what is in it.)
        folders.reverse();
        while let Some(folder) = folders.pop() {
            if self.stop.load(Ordering::Relaxed) || left == 0 {
                break;
            }
            seam!("unpack-look", folder.display());
            let mut below = Vec::new();
            for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
                left = left.saturating_sub(1);
                // (Not the app's own, and no links: they can lead anywhere.)
                let hidden = entry.file_name().to_string_lossy().starts_with('.');
                if !hidden && entry.file_type().is_ok_and(|t| t.is_dir()) {
                    below.push(entry.path());
                }
            }
            below.sort_unstable();
            folders.extend(below.into_iter().rev());
            self.add(sets_in(&folder, None));
        }
        if left == 0 {
            self.status.lock().more = true;
        }
    }

    fn add(&self, found: Vec<Set>) {
        for set in found {
            if self.stop.load(Ordering::Relaxed) {
                return;
            }
            let id = {
                let mut status = self.status.lock();
                status.more |= status.archives.len() >= LISTED;
                if status.more {
                    return;
                }
                status.archives.len() as u32
            };
            let archive = archive_of(&set, id);
            self.sets.lock().push(set);
            self.status.lock().archives.push(archive);
        }
    }

    /// Claims the tool to unpack these; false when it is at work or has none
    /// of them.
    pub fn begin(&self, ids: &[u32]) -> bool {
        let mut status = self.status.lock();
        if status.phase != Phase::Ready {
            return false;
        }
        let mut any = false;
        for archive in &mut status.archives {
            if ids.contains(&archive.id) {
                any = true;
                (archive.step, archive.why, archive.kept) = (Step::Waiting, None, false);
            }
        }
        if any {
            status.phase = Phase::Working;
            self.stop.store(false, Ordering::Relaxed);
        }
        any
    }

    /// Unpacks what `begin` claimed, with the typed password and the user's
    /// own; `recycle` puts each unpacked archive in the Recycle Bin. Blocking.
    pub fn run(&self, core: &Core, typed: Option<String>, remember: bool, recycle: bool) {
        /// Also a run that broke off is over, and nothing waits any more.
        struct Over<'a>(&'a Unpack);
        impl Drop for Over<'_> {
            fn drop(&mut self) {
                let mut status = self.0.status.lock();
                for archive in &mut status.archives {
                    if matches!(archive.step, Step::Waiting | Step::Unpacking) {
                        archive.step = Step::Listed;
                    }
                }
                status.phase = Phase::Ready;
            }
        }
        let _over = Over(self);
        let typed = typed.filter(|p| !p.is_empty());
        let turn = core.engine.unpack_turn();
        let waiting: Vec<u32> = {
            let status = self.status.lock();
            let waiting = status.archives.iter().filter(|a| a.step == Step::Waiting);
            waiting.map(|a| a.id).collect()
        };
        for id in waiting {
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            let set = self.sets.lock()[id as usize].clone();
            self.change(id, |a| a.step = Step::Unpacking);
            let _turn = turn.blocking_lock();
            // (A part can have arrived since the look.)
            let set = extract::set_of(&set.parts[0]).unwrap_or(set);
            let result = self.unpack(core, &set, typed.as_deref(), remember);
            match result {
                Ok(folder) => {
                    core.log
                        .info(format!("Unpacked {} into {}", set.name(), folder.display()));
                    core.engine.saved(&folder);
                    let kept = recycle && !put_in_bin(&core.log, &set);
                    self.change(id, |a| {
                        (a.step, a.unpacked, a.kept, a.missing) = (Step::Done, true, kept, None);
                    });
                }
                Err(Why::Stopped) => break,
                Err(why) => {
                    let said = format!("Could not unpack {}", set.name());
                    core.log.warn(said, Some(why.to_string()));
                    self.change(id, |a| {
                        a.step = Step::Failed;
                        (a.why, a.missing) = match &why {
                            Why::Locked => (Some(LeftWhy::Locked), None),
                            Why::Missing(part) => (Some(LeftWhy::Missing), Some(part.clone())),
                            Why::NoRoom { .. } => (Some(LeftWhy::NoRoom), None),
                            Why::Disk(_) => (Some(LeftWhy::NotWritten), None),
                            _ => (Some(LeftWhy::Damaged), None),
                        };
                        if a.why == Some(LeftWhy::Locked) && typed.is_some() {
                            a.why = Some(LeftWhy::WrongPassword);
                        }
                    });
                }
            }
        }
    }

    fn change(&self, id: u32, f: impl FnOnce(&mut Archive)) {
        let mut status = self.status.lock();
        (status.done, status.total) = (0, 0);
        f(&mut status.archives[id as usize]);
    }

    fn unpack(
        &self,
        core: &Core,
        set: &Set,
        typed: Option<&str>,
        remember: bool,
    ) -> Result<PathBuf, Why> {
        let stop = Arc::clone(&self.stop);
        let status = Arc::clone(&self.status);
        let mut want = Want {
            passwords: core.engine.saved_passwords(),
            reserve: u64::from(core.settings().min_free_space_mb) * 1024 * 1024,
            stop: Arc::new(move || stop.load(Ordering::Relaxed)),
            progress: Arc::new(move |done, total| {
                let mut status = status.lock();
                (status.done, status.total) = (done, total);
            }),
            ..Want::default()
        };
        seam!("unpack-tool", set.parts[0].display());
        let Some(typed) = typed else {
            return extract::unpack(set, &want);
        };
        // The typed one alone first: only then is it known to be the one.
        let saved = std::mem::replace(&mut want.passwords, vec![typed.to_string()]);
        match extract::unpack(set, &want) {
            Err(Why::Locked) => {
                want.passwords = saved;
                extract::unpack(set, &want)
            }
            done => {
                if done.is_ok() && remember && extract::look(set).locked {
                    if let Err(e) = core.engine.add_password(typed) {
                        core.log.warn("Could not keep a password", Some(e));
                    }
                }
                done
            }
        }
    }
}

/// Puts the parts in the Recycle Bin. Never for good: where there is none,
/// they stay.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn put_in_bin(log: &Logger, set: &Set) -> bool {
    for part in &set.parts {
        seam!("recycle", part.display());
        #[cfg(not(test))]
        let done = trash::delete(part).map_err(|e| e.to_string());
        // (A test must not fill the Recycle Bin of the computer it runs on.)
        #[cfg(test)]
        let done = tests::into_bin(part);
        if let Err(e) = done {
            let said = format!("Could not put {} in the Recycle Bin", part.display());
            log.warn(said, Some(e));
            return false;
        }
    }
    true
}

/// Android has no Recycle Bin: the archive stays.
#[cfg(any(target_os = "android", target_os = "ios"))]
pub fn put_in_bin(_: &Logger, _: &Set) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::CoreOptions;

    /// The test's Recycle Bin: the file goes, unless its name says it cannot.
    pub(super) fn into_bin(path: &Path) -> Result<(), String> {
        if path.to_string_lossy().contains("stuck") {
            return Err("there is no Recycle Bin here".into());
        }
        fs::remove_file(path).map_err(|e| e.to_string())
    }

    fn core_at(dir: &Path) -> Arc<Core> {
        let core = Core::new(CoreOptions {
            data_dir: dir.join("data"),
            log_file: None,
            origin_override: Some("http://127.0.0.1:9".into()),
            in_memory: true,
            fast_timing: true,
        })
        .unwrap();
        core.settings.write().download_dir = dir.join("out").to_string_lossy().into_owned();
        core
    }

    fn fixture(name: &str, to: &Path) {
        let from = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/archives")
            .join(name);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(from, to).unwrap();
    }

    fn look_at(core: &Core, paths: &[PathBuf]) -> Status {
        assert!(core.unpack.begin_look());
        assert!(core.unpack.busy() && !core.unpack.begin_look());
        core.unpack.look(paths);
        core.unpack.status()
    }

    fn brief(status: &Status) -> Vec<(String, usize, &'static str)> {
        let of = |a: &Archive| {
            let what = if a.missing.is_some() {
                "missing"
            } else if a.damaged {
                "damaged"
            } else if a.locked {
                "locked"
            } else if a.unpacked {
                "unpacked"
            } else {
                "ready"
            };
            (a.name.clone(), a.parts, what)
        };
        status.archives.iter().map(of).collect()
    }

    /// A folder with a little of everything.
    fn shelf(dir: &Path) {
        for n in 1..=3 {
            let name = format!("split.part{n}.rar");
            fixture(&name, &dir.join("a").join(&name));
        }
        fixture("split.7z.001", &dir.join("a/short.7z.001"));
        fixture("enc.7z", &dir.join("b/enc.7z"));
        fixture("plain.7z", &dir.join("b/done.7z"));
        fs::create_dir(dir.join("b/done")).unwrap();
        fs::write(dir.join("b/bad.zip"), "junk").unwrap();
        fs::write(dir.join("b/notes.txt"), "no archive").unwrap();
        // The app's own, half unpacked.
        fixture("plain.7z", &dir.join(".unpacking-1-0.part/in.7z"));
        fixture("plain.7z", &dir.join("c.7z"));
    }

    #[test]
    fn the_archives_of_a_folder_are_listed_each_once() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path());
        let shelf_dir = dir.path().join("shelf");
        shelf(&shelf_dir);
        let status = look_at(&core, std::slice::from_ref(&shelf_dir));
        assert_eq!(status.phase, Phase::Ready);
        assert!(!status.more);
        assert_eq!(
            brief(&status),
            [
                ("c.7z".into(), 1, "ready"),
                ("short.7z.001".into(), 1, "missing"),
                ("split.part1.rar".into(), 3, "ready"),
                ("bad.zip".into(), 1, "damaged"),
                ("done.7z".into(), 1, "unpacked"),
                ("enc.7z".into(), 1, "locked"),
            ]
        );
        assert_eq!(status.archives[2].size, 2048 + 2048 + 1494);
        // Chosen files: a part stands for its set.
        let chosen = [
            shelf_dir.join("a/split.part2.rar"),
            shelf_dir.join("a/split.part3.rar"),
            shelf_dir.join("b/enc.7z"),
            shelf_dir.join("b/notes.txt"),
        ];
        let status = look_at(&core, &chosen);
        let names: Vec<_> = status.archives.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["split.part1.rar", "enc.7z"]);
        // Stopped, it lists no more; a look that broke off is over too.
        let _stop = crate::seam::testing::at("unpack-look", dir.path().display(), {
            let core = Arc::clone(&core);
            move |_| core.unpack.stop()
        });
        assert!(look_at(&core, std::slice::from_ref(&shelf_dir))
            .archives
            .is_empty());
        drop(_stop);
        let _fault = crate::seam::testing::at("unpack-look", dir.path().display(), |_| {
            panic!("broke off");
        });
        assert!(core.unpack.begin_look());
        let broke = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            core.unpack.look(std::slice::from_ref(&shelf_dir));
        }));
        assert!(broke.is_err());
        assert_eq!(core.unpack.status().phase, Phase::Ready);
    }

    #[test]
    fn only_so_many_are_listed() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path());
        let folder = dir.path().join("many");
        fs::create_dir(&folder).unwrap();
        for n in 0..=LISTED {
            fs::write(folder.join(format!("{n}.zip")), "junk").unwrap();
        }
        let status = look_at(&core, &[folder]);
        assert_eq!((status.archives.len(), status.more), (LISTED, true));
    }

    fn run(core: &Core, ids: &[u32], password: Option<&str>, remember: bool, recycle: bool) {
        assert!(core.unpack.begin(ids));
        let password = password.map(str::to_string);
        core.unpack.run(core, password, remember, recycle);
    }

    fn steps(core: &Core) -> Vec<(Step, Option<LeftWhy>)> {
        let status = core.unpack.status();
        status.archives.iter().map(|a| (a.step, a.why)).collect()
    }

    #[test]
    fn the_chosen_archives_are_unpacked_and_put_away() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path());
        let shelf_dir = dir.path().join("shelf");
        for (name, to) in [
            ("plain.7z", "a.7z"),
            ("enc.7z", "b.7z"),
            ("plain.rar", "stuck.rar"),
        ] {
            fixture(name, &shelf_dir.join(to));
        }
        fs::write(shelf_dir.join("c.zip"), "junk").unwrap();
        fixture("split.7z.001", &shelf_dir.join("d.7z.001"));
        assert!(!core.unpack.begin(&[0]), "nothing looked at yet");
        look_at(&core, std::slice::from_ref(&shelf_dir));
        assert!(!core.unpack.begin(&[99]));
        assert!(!core.unpack.busy());

        run(&core, &[0, 1, 2, 3, 4], None, false, false);
        assert_eq!(
            steps(&core),
            [
                (Step::Done, None),
                (Step::Failed, Some(LeftWhy::Locked)),
                (Step::Failed, Some(LeftWhy::Damaged)),
                (Step::Failed, Some(LeftWhy::Missing)),
                (Step::Done, None),
            ]
        );
        assert_eq!(core.unpack.status().phase, Phase::Ready);
        assert!(shelf_dir.join("a.7z").exists() && shelf_dir.join("a/hello.txt").exists());
        assert!(core.unpack.status().archives[0].unpacked);

        // A wrong password is said to be; the right one is kept when asked.
        run(&core, &[1], Some("nope"), true, false);
        assert_eq!(
            steps(&core)[1],
            (Step::Failed, Some(LeftWhy::WrongPassword))
        );
        assert!(core.engine.saved_passwords().is_empty());
        run(&core, &[1], Some("secret"), true, true);
        assert_eq!(steps(&core)[1], (Step::Done, None));
        assert_eq!(core.engine.saved_passwords(), ["secret"]);
        assert!(!shelf_dir.join("b.7z").exists() && shelf_dir.join("b/hello.txt").exists());

        // A typed one that is not it: the kept ones are tried too.
        run(&core, &[1], Some("nope"), false, false);
        // (Its file is in the Recycle Bin now.)
        assert_eq!(steps(&core)[1].0, Step::Failed);

        // Where there is no bin, the archive stays.
        run(&core, &[4], None, false, true);
        assert!(core.unpack.status().archives[4].kept);
        assert!(shelf_dir.join("stuck.rar").exists());

        // Not enough room for it.
        core.settings.write().min_free_space_mb = u32::MAX;
        run(&core, &[0], None, false, false);
        assert_eq!(steps(&core)[0], (Step::Failed, Some(LeftWhy::NoRoom)));
    }

    #[test]
    fn a_folder_that_cannot_be_written_is_said_as_that() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path());
        let archive = dir.path().join("out/a.7z");
        fixture("plain.7z", &archive);
        fs::write(dir.path().join("out/a"), "a file in the way").unwrap();
        look_at(&core, &[archive]);
        run(&core, &[0], None, false, false);
        assert_eq!(steps(&core), [(Step::Failed, Some(LeftWhy::NotWritten))]);
    }

    #[test]
    fn a_locked_one_takes_a_kept_password_and_a_typed_one_that_is_wrong_is_no_harm() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path());
        let archive = dir.path().join("b.7z");
        fixture("enc.7z", &archive);
        core.engine.add_password("secret").unwrap();
        look_at(&core, std::slice::from_ref(&archive));
        run(&core, &[0], Some("nope"), true, false);
        assert_eq!(steps(&core), [(Step::Done, None)]);
        assert_eq!(core.engine.saved_passwords(), ["secret"]);
        // One that is not locked is no reason to keep a password.
        let plain = dir.path().join("p.7z");
        fixture("plain.7z", &plain);
        look_at(&core, &[plain]);
        run(&core, &[0], Some("other"), true, false);
        assert_eq!(core.engine.saved_passwords(), ["secret"]);
        // A list that cannot be written to says so, and nothing more.
        core.engine.remove_password("secret").unwrap();
        look_at(&core, std::slice::from_ref(&archive));
        core.store.break_reads("kv", true);
        run(&core, &[0], Some("secret"), true, false);
        core.store.break_reads("kv", false);
        assert_eq!(steps(&core), [(Step::Done, None)]);
    }

    #[test]
    fn stopping_and_a_fault_leave_the_rest_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path());
        let shelf_dir = dir.path().join("shelf");
        for to in ["a.7z", "b.7z"] {
            fixture("plain.7z", &shelf_dir.join(to));
        }
        look_at(&core, std::slice::from_ref(&shelf_dir));
        {
            let _stop = crate::seam::testing::at("unpack-tool", dir.path().display(), {
                let core = Arc::clone(&core);
                move |_| core.unpack.stop()
            });
            run(&core, &[0, 1], None, false, false);
        }
        assert_eq!(steps(&core), [(Step::Listed, None), (Step::Listed, None)]);
        assert!(!shelf_dir.join("a").exists());
        {
            let _fault = crate::seam::testing::at("unpack-tool", dir.path().display(), |_| {
                panic!("broke off");
            });
            assert!(core.unpack.begin(&[0, 1]));
            let broke = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                core.unpack.run(&core, None, false, false);
            }));
            assert!(broke.is_err());
        }
        assert_eq!(steps(&core), [(Step::Listed, None), (Step::Listed, None)]);
        assert_eq!(core.unpack.status().phase, Phase::Ready);
    }

    #[test]
    fn a_folder_of_very_many_files_is_looked_at_only_so_far() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path());
        let full = dir.path().join("full");
        fs::create_dir(&full).unwrap();
        for n in 0..=LOOKED_AT {
            fs::write(full.join(n.to_string()), "").unwrap();
        }
        assert!(look_at(&core, &[full]).more);
    }

    #[test]
    fn stopped_before_the_first_nothing_is_unpacked() {
        let dir = tempfile::tempdir().unwrap();
        let core = core_at(dir.path());
        let archive = dir.path().join("in/plain.7z");
        fixture("plain.7z", &archive);
        look_at(&core, std::slice::from_ref(&archive));
        assert!(core.unpack.begin(&[0]));
        core.unpack.stop();
        core.unpack.run(&core, None, false, false);
        assert_eq!(steps(&core), [(Step::Listed, None)]);
        assert!(!dir.path().join("in/plain").exists());
    }
}
