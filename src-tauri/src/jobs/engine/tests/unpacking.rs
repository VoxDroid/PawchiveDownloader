//! Unpacking what is downloaded: passwords, parts, pauses and notes.

use super::*;
use crate::jobs::model::{Left, LeftWhy};
use std::io::Write;

/// A ZIP with one file, locked with `password` when there is one.
fn zip_bytes(password: Option<&str>) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let mut options = zip::write::SimpleFileOptions::default();
    if let Some(p) = password {
        options = options.with_aes_encryption(zip::AesMode::Aes256, p);
    }
    w.start_file("in.txt", options).unwrap();
    w.write_all(b"inside").unwrap();
    w.finish().unwrap().into_inner()
}

fn archive_bytes(name: &str) -> Vec<u8> {
    let at = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/archives");
    std::fs::read(at.join(name)).unwrap()
}

/// A file item of the site's name `name`, served by the rig with `body`.
async fn served(rig: &Rig, name: &str, body: &[u8]) -> Item {
    rig.serve(&format!("/{name}"), body).await;
    let url = format!("https://n1.pawchive.pw/{name}");
    item(
        name,
        ItemKind::File {
            source: source(&url, name),
            hash: None,
            category: FileCategory::Archive,
        },
    )
}

/// A job that unpacks, with these items.
fn unpacking_job(rig: &Rig, items: Vec<Item>, how: &str) {
    queue(&rig.core, "j", items);
    let mut state = rig.core.engine.state.lock();
    state.jobs[0].options.extract_archives = how.into();
}

/// Downloads an item of the job and writes down what came of it.
async fn fetch(rig: &Rig, id: &str) {
    let done = run(&rig.core, "j", id).await;
    assert!(done.starts_with("done"), "{done}");
    let target = rig.out().join(item_of(&rig.core, "j", id).path);
    let mut state = rig.core.engine.state.lock();
    let item = find_item_mut(&mut state, "j", id).unwrap();
    item.status = ItemStatus::Done;
    item.target = item
        .target
        .take()
        .or(Some(target.to_string_lossy().into_owned()));
}

fn left_of(rig: &Rig, id: &str) -> Vec<(LeftWhy, Option<String>)> {
    let left = item_of(&rig.core, "j", id).unpack;
    left.into_iter().map(|l| (l.why, l.part)).collect()
}

async fn through(rig: &Rig) {
    tokio::time::timeout(Duration::from_secs(30), async {
        while rig.core.engine.is_unpacking() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

fn said(rig: &Rig, start: &str) -> usize {
    let log = rig.core.log.entries();
    log.iter().filter(|e| e.message.starts_with(start)).count()
}

#[tokio::test]
async fn a_locked_archive_waits_for_a_password_that_is_typed() {
    let rig = rig().await;
    let locked = served(&rig, "set.zip", &zip_bytes(Some("kitty"))).await;
    unpacking_job(&rig, vec![locked, file("a.png", None)], "keep");
    fetch(&rig, "set.zip").await;
    assert_eq!(left_of(&rig, "set.zip"), [(LeftWhy::Locked, None)]);
    let view = rig.core.engine.items("j");
    assert_eq!(view[0].left.as_ref().unwrap().why, LeftWhy::Locked);
    assert!(!view[0].unpacking);
    let job = rig.core.engine.job("j").unwrap();
    assert_eq!(compute_stats(&job.items).packed, 1);
    assert!(!rig.out().join("A/set").exists());

    let engine = &rig.core.engine;
    for unknown in [("j", "a.png"), ("j", "none"), ("none", "set.zip")] {
        let asked = engine.unpack_again(unknown.0, unknown.1, None, false);
        assert_eq!(asked, Err("not-found".into()));
    }
    let wrong = Some("wrong".to_string());
    engine.unpack_again("j", "set.zip", wrong, true).unwrap();
    through(&rig).await;
    assert_eq!(left_of(&rig, "set.zip"), [(LeftWhy::WrongPassword, None)]);
    assert!(engine.saved_passwords().is_empty());

    let right = Some("kitty".to_string());
    engine
        .unpack_again("j", "set.zip", right.clone(), true)
        .unwrap();
    // (Asked twice while it runs, once is enough.)
    engine.unpack_again("j", "set.zip", right, true).ok();
    through(&rig).await;
    assert!(left_of(&rig, "set.zip").is_empty());
    assert_eq!(engine.saved_passwords(), ["kitty"]);
    assert_eq!(
        std::fs::read(rig.out().join("A/set/in.txt")).unwrap(),
        b"inside"
    );
    // The password is nowhere but in its list.
    let log = serde_json::to_string(&rig.core.log.entries()).unwrap();
    let job = serde_json::to_string(&engine.job("j").unwrap()).unwrap();
    assert!(
        !log.contains("kitty") && !job.contains("kitty"),
        "{log} {job}"
    );
}

#[tokio::test]
async fn the_passwords_of_the_post_the_link_and_the_list_are_tried() {
    let rig = rig().await;
    let engine = &rig.core.engine;
    engine.add_password("mine").unwrap();
    engine.add_password("mine").unwrap();
    assert_eq!(engine.saved_passwords(), ["mine"]);
    let mut items = Vec::new();
    for (name, password) in [("post.zip", "posted"), ("own.zip", "mine")] {
        let mut i = served(&rig, name, &zip_bytes(Some(password))).await;
        i.passwords = vec!["posted".into()];
        items.push(i);
    }
    unpacking_job(&rig, items, "delete");
    for name in ["post.zip", "own.zip"] {
        fetch(&rig, name).await;
        assert!(left_of(&rig, name).is_empty(), "{name}");
        assert!(!rig.out().join("A").join(name).exists());
    }
    assert!(rig.out().join("A/post/in.txt").exists());
    assert!(rig.out().join("A/own/in.txt").exists());

    // One typed for a locked link is tried on its archives, and not saved.
    let mut linked = item(
        "Links",
        ItemKind::External {
            url: "https://mega.nz/#P!x".into(),
            host: crate::hosts::Host::Mega,
        },
    );
    linked.shared.unlocked = Some("https://mega.nz/file/a#b".into());
    engine.remember_link_password("https://mega.nz/file/a#b", "typed");
    linked.passwords = vec!["posted".into()];
    let tried = engine.passwords_for(&linked);
    assert_eq!(tried, ["posted", "typed", "mine"]);

    engine.remove_password("mine").unwrap();
    assert!(engine.saved_passwords().is_empty());
    assert_eq!(engine.add_password(""), Err("not-a-password".into()));
    assert!(engine.add_password(&"x".repeat(1001)).is_err());
    for n in 0..100 {
        engine.add_password(&format!("p{n}")).unwrap();
    }
    assert_eq!(
        engine.add_password("more"),
        Err("too-many-passwords".into())
    );
}

#[tokio::test]
async fn a_password_list_that_cannot_be_read_is_not_written_over() {
    let rig = rig().await;
    let engine = &rig.core.engine;
    engine.add_password("kept").unwrap();
    rig.core.store.break_reads("kv", true);
    assert!(engine.add_password("new").is_err());
    assert!(engine.remove_password("kept").is_err());
    rig.core.store.break_reads("kv", false);
    assert_eq!(engine.saved_passwords(), ["kept"]);
}

#[tokio::test]
async fn parts_from_several_files_of_a_post_are_unpacked_once() {
    let rig = rig().await;
    let mut items = Vec::new();
    for n in 1..=3 {
        let name = format!("split.part{n}.rar");
        let mut i = served(&rig, &name, &archive_bytes(&name)).await;
        // As the app names them: each with a number of its own.
        i.path = format!("A/0{n}_{name}");
        items.push(i);
    }
    unpacking_job(&rig, items, "delete");
    // The last first: the parts before it are missing.
    fetch(&rig, "split.part3.rar").await;
    let missing = Some("split.part1.rar".to_string());
    assert_eq!(
        left_of(&rig, "split.part3.rar"),
        [(LeftWhy::Missing, missing)]
    );
    fetch(&rig, "split.part1.rar").await;
    let missing = Some("split.part2.rar".to_string());
    assert_eq!(
        left_of(&rig, "split.part1.rar"),
        [(LeftWhy::Missing, missing)]
    );
    fetch(&rig, "split.part2.rar").await;
    for n in 1..=3 {
        assert!(left_of(&rig, &format!("split.part{n}.rar")).is_empty());
        assert!(!rig.out().join(format!("A/0{n}_split.part{n}.rar")).exists());
    }
    assert!(rig.out().join("A/split/hello.txt").exists());
    assert_eq!(said(&rig, "Unpacked "), 1);
}

/// Told to delete what was unpacked, 7z and RAR go to the Recycle Bin, and
/// stay where that does not take them.
#[tokio::test]
async fn what_the_recycle_bin_does_not_take_stays() {
    let rig = rig().await;
    let bytes = archive_bytes("copies.rar");
    let mut items = Vec::new();
    for name in ["gone.rar", "stuck.rar"] {
        items.push(served(&rig, name, &bytes).await);
    }
    unpacking_job(&rig, items, "delete");
    for (name, stays) in [("gone", false), ("stuck", true)] {
        fetch(&rig, &format!("{name}.rar")).await;
        assert!(rig.out().join("A").join(name).is_dir(), "{name}");
        let archive = rig.out().join(format!("A/{name}.rar"));
        assert_eq!(archive.exists(), stays, "{name}");
    }
}

#[tokio::test]
async fn parts_saved_under_other_names_are_known_by_the_site_names() {
    let rig = rig().await;
    let mut items = Vec::new();
    for n in 1..=3 {
        let name = format!("split.part{n}.rar");
        let mut i = served(&rig, &name, &archive_bytes(&name)).await;
        i.path = format!("A/{n}.rar");
        items.push(i);
    }
    unpacking_job(&rig, items, "delete");
    for n in 1..=3 {
        fetch(&rig, &format!("split.part{n}.rar")).await;
    }
    assert!(rig.out().join("A/1/hello.txt").exists());
    // One folder does not stand for all of them: they stay.
    assert!((1..=3).all(|n| rig.out().join(format!("A/{n}.rar")).exists()));
    // Asked again by another part, it is unpacked no more.
    let options = rig.core.engine.job("j").unwrap().options;
    let item = item_of(&rig.core, "j", "split.part2.rar");
    let target = rig.out().join("A/2.rar");
    unpack_saved(&rig.core, &target, &item, &options).await;
    assert_eq!(said(&rig, "Unpacked "), 1);
}

#[tokio::test]
async fn a_file_saved_without_the_ending_of_an_archive_stays_as_it_is() {
    let rig = rig().await;
    let mut i = served(&rig, "set.zip", &zip_bytes(None)).await;
    i.path = "A/1".into();
    unpacking_job(&rig, vec![i], "keep");
    fetch(&rig, "set.zip").await;
    assert!(left_of(&rig, "set.zip").is_empty());
    assert_eq!(std::fs::read_dir(rig.out().join("A")).unwrap().count(), 1);
}

/// An entry of the queue as if a transfer were at work on it.
fn at_work(core: &Core, id: &str, stop: Option<Stop>, progress: &Arc<Progress>) {
    let item = item_of(core, "j", id);
    let work = Work::of("j", &item, Lane::Regular);
    core.engine.state.lock().active.insert(
        key("j", id),
        Active {
            cancel: CancellationToken::new(),
            stop,
            progress: Arc::clone(progress),
            label: item.label,
            work,
        },
    );
}

#[tokio::test]
async fn a_pause_leaves_the_unpacking_for_later_and_a_stop_notes_it() {
    let rig = rig().await;
    let target = rig.out().join("A/set.zip");
    put(&target, &zip_bytes(None));
    unpacking_job(&rig, vec![file("set.zip", None)], "keep");
    let engine = &rig.core.engine;
    let options = engine.job("j").unwrap().options;
    let i = item_of(&rig.core, "j", "set.zip");
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    let run = |progress: Arc<Progress>| {
        let (i, options, cancel) = (i.clone(), options.clone(), cancelled.clone());
        let (engine, target) = (Arc::clone(engine), target.clone());
        async move {
            engine
                .maybe_extract("j", &target, &i, &options, &cancel, &progress)
                .await
        }
    };
    // Paused, or the app closing: the item waits and unpacks then.
    for stop in [None, Some(Stop::Pause)] {
        let progress = Progress::new();
        at_work(&rig.core, "set.zip", stop, &progress);
        let again = run(progress).await;
        assert!(matches!(again, Err(FetchError::Cancelled)), "{again:?}");
        assert!(left_of(&rig, "set.zip").is_empty());
    }
    // Cancelled: it is not run again, and says it is still packed.
    let progress = Progress::new();
    at_work(&rig.core, "set.zip", Some(Stop::Cancel), &progress);
    run(progress).await.unwrap();
    assert_eq!(left_of(&rig, "set.zip"), [(LeftWhy::Stopped, None)]);
    assert!(!rig.out().join("A/set").exists());

    // Stopped by hand, the download itself goes on.
    let progress = Progress::new();
    at_work(&rig.core, "set.zip", None, &progress);
    progress.unpacking.store(true, Ordering::Relaxed);
    progress.unpacked.store(3, Ordering::Relaxed);
    progress.unpack_total.store(6, Ordering::Relaxed);
    let view = &engine.items("j")[0];
    assert!(view.unpacking);
    assert_eq!((view.bytes, view.total_bytes), (3, 6));
    engine.stop_unpacking("j", "set.zip");
    engine.stop_unpacking("j", "none");
    assert!(progress.stop_unpack.load(Ordering::Relaxed));
    let options = engine.job("j").unwrap().options;
    let token = CancellationToken::new();
    engine
        .maybe_extract("j", &target, &i, &options, &token, &progress)
        .await
        .unwrap();
    assert_eq!(left_of(&rig, "set.zip"), [(LeftWhy::Stopped, None)]);
    assert!(!progress.unpacking.load(Ordering::Relaxed));
}

#[tokio::test]
async fn one_archive_is_unpacked_at_a_time_and_waiting_can_be_stopped() {
    let rig = rig().await;
    let target = rig.out().join("A/set.zip");
    put(&target, &zip_bytes(None));
    unpacking_job(&rig, vec![file("set.zip", None)], "keep");
    let engine = &rig.core.engine;
    let turn = engine.unpack_turn();
    let held = turn.lock().await;
    let mut left = item_of(&rig.core, "j", "set.zip");
    left.unpack = vec![Left {
        path: target.to_string_lossy().into_owned(),
        why: LeftWhy::Stopped,
        part: None,
    }];
    engine.state.lock().jobs[0].items[0] = left;
    engine.unpack_again("j", "set.zip", None, false).unwrap();
    assert!(engine.is_unpacking() && engine.items("j")[0].unpacking);
    // (By then it waits for its turn.)
    tokio::time::sleep(Duration::from_millis(200)).await;
    engine.stop_unpacking("j", "set.zip");
    through(&rig).await;
    assert_eq!(left_of(&rig, "set.zip"), [(LeftWhy::Stopped, None)]);
    // Stopped before it so much as looked at the archive.
    engine.unpack_again("j", "set.zip", None, false).unwrap();
    engine.stop_unpacking("j", "set.zip");
    through(&rig).await;
    assert_eq!(left_of(&rig, "set.zip"), [(LeftWhy::Stopped, None)]);
    drop(held);
    engine.unpack_again("j", "set.zip", None, false).unwrap();
    through(&rig).await;
    assert!(left_of(&rig, "set.zip").is_empty());
    assert!(rig.out().join("A/set/in.txt").exists());
}

#[tokio::test]
async fn what_is_left_packed_forgets_an_archive_that_is_gone() {
    let rig = rig().await;
    let missing = rig.out().join("A/x.part2.rar");
    put(&missing, &archive_bytes("split.part2.rar"));
    let mut i = file("x.part2.rar", None);
    i.status = ItemStatus::Done;
    i.unpack = vec![Left {
        path: missing.to_string_lossy().into_owned(),
        why: LeftWhy::Missing,
        part: Some("x.part1.rar".into()),
    }];
    unpacking_job(&rig, vec![i], "keep");
    let engine = &rig.core.engine;
    // Still missing: said again.
    engine
        .unpack_again("j", "x.part2.rar", None, false)
        .unwrap();
    through(&rig).await;
    let part = Some("x.part1.rar".to_string());
    assert_eq!(left_of(&rig, "x.part2.rar"), [(LeftWhy::Missing, part)]);
    std::fs::remove_file(&missing).unwrap();
    engine
        .unpack_again("j", "x.part2.rar", None, false)
        .unwrap();
    through(&rig).await;
    // Deleted since: said once, forgotten when asked again.
    assert_eq!(left_of(&rig, "x.part2.rar"), [(LeftWhy::Gone, None)]);
    engine
        .unpack_again("j", "x.part2.rar", None, false)
        .unwrap();
    through(&rig).await;
    assert!(left_of(&rig, "x.part2.rar").is_empty());
}

#[tokio::test]
async fn a_full_drive_and_damage_are_noted() {
    let rig = rig().await;
    let locked = served(&rig, "bad.zip", b"not a zip").await;
    unpacking_job(&rig, vec![locked], "keep");
    fetch(&rig, "bad.zip").await;
    assert_eq!(left_of(&rig, "bad.zip"), [(LeftWhy::Damaged, None)]);
    put(&rig.out().join("A/bad.zip"), &zip_bytes(None));
    rig.core.settings.write().min_free_space_mb = u32::MAX;
    let engine = &rig.core.engine;
    engine.unpack_again("j", "bad.zip", None, false).unwrap();
    through(&rig).await;
    assert_eq!(left_of(&rig, "bad.zip"), [(LeftWhy::NoRoom, None)]);
}

#[tokio::test]
async fn an_archive_of_a_link_that_was_not_unpacked_is_on_the_next_try() {
    let rig = rig().await;
    rig.serve("/a", &zip_bytes(None)).await;
    let mut options = options_of(&rig.core);
    options.extract_archives = "keep".into();
    rig.core.settings.write().extract_archives = "keep".into();
    let url = format!("{}/a", rig.server.uri());
    let done = save(&rig, vec![hosted("a.zip", &url)]).await;
    assert!(done.starts_with("done"), "{done}");
    let folder = common(&rig.out(), "a.zip");
    assert!(folder.join("a/in.txt").exists());
    std::fs::remove_dir_all(folder.join("a")).unwrap();
    save(&rig, vec![hosted("a.zip", &url)]).await;
    assert!(folder.join("a/in.txt").exists());
}

/// The folder a file of a link was saved in.
fn common(out: &Path, name: &str) -> PathBuf {
    let mut left = vec![out.to_path_buf()];
    while let Some(next) = left.pop() {
        if next.join(name).is_file() {
            return next;
        }
        let below = std::fs::read_dir(next).into_iter().flatten().flatten();
        left.extend(below.map(|e| e.path()).filter(|p| p.is_dir()));
    }
    panic!("{name} was not saved");
}

#[tokio::test]
async fn an_archive_unpacked_once_is_not_asked_for_again() {
    let rig = rig().await;
    let target = rig.out().join("A/set.zip");
    put(&target, &zip_bytes(None));
    let set = crate::jobs::extract::set_of(&target).unwrap();
    let engine = &rig.core.engine;
    let want = crate::jobs::extract::Want::default;
    let first = engine.unpack_in_turn(&set, want(), &Progress::new()).await;
    assert!(matches!(first, Some(Ok(_))), "{first:?}");
    // Its parts can be gone by the time the other asks.
    std::fs::remove_file(&target).unwrap();
    assert_eq!(
        engine.unpack_in_turn(&set, want(), &Progress::new()).await,
        None
    );
    // Without its folder it is unpacked anew (and fails: it is gone).
    std::fs::remove_dir_all(rig.out().join("A/set")).unwrap();
    let again = engine.unpack_in_turn(&set, want(), &Progress::new()).await;
    assert!(matches!(again, Some(Err(_))), "{again:?}");
}

/// A text saved in the very millisecond another download of it was queued was
/// saved since: it is not written a second time.
#[tokio::test]
async fn a_text_saved_as_its_second_download_is_queued_is_there() {
    let rig = rig().await;
    let text = item("t.txt", ItemKind::Text { text: "t".into() });
    let at = rig.out().join("A/t.txt");
    put(&at, b"t");
    unpacking_job(&rig, vec![text.clone()], "off");
    let engine = &rig.core.engine;
    let job = engine.job("j").unwrap();
    let work = same_work(&job.options, &text).unwrap();
    for (since, there) in [(0, true), (-1, false)] {
        let place = (job.created_at + since, at.clone());
        engine.state.lock().done.insert(work.clone(), place);
        assert_eq!(engine.is_there_by_now("j", &text, &job.options), there);
    }
}

/// Without the app's runtime nothing can run: it says so.
#[test]
fn unpacking_again_needs_the_app_running() {
    let dir = tempfile::tempdir().unwrap();
    let core = core_at(dir.path(), "http://127.0.0.1:9");
    let mut i = file("set.zip", None);
    i.unpack = vec![Left {
        path: "set.zip".into(),
        why: LeftWhy::Stopped,
        part: None,
    }];
    queue(&core, "j", vec![i]);
    let asked = core.engine.unpack_again("j", "set.zip", None, false);
    assert_eq!(asked, Err("could not start".into()));
    assert!(!core.engine.is_unpacking());
    // Nor does anything start while the app closes.
    core.engine.shutdown.cancel();
    core.engine.pump();
    assert!(core.engine.state.lock().active.is_empty());
}

/// An entry of a ZIP with a thumbnail beside it.
fn pictured(name: &str, full: &str, thumbnail: &str) -> ZipEntry {
    let url = |at: &str| format!("https://n1.pawchive.pw/{at}");
    let mut e = entry(name, Some(&url(full)));
    e.source.as_mut().unwrap().thumbnail = Some(url(thumbnail));
    e
}

#[tokio::test]
async fn a_thumbnail_takes_the_place_of_a_file_in_an_archive() {
    let rig = rig().await;
    rig.serve("/small", b"small picture").await;
    rig.on("/lost", ResponseTemplate::new(404)).await;
    rig.on("/busy", ResponseTemplate::new(503)).await;
    rig.on("/patreon/user/7/post/1", ResponseTemplate::new(404))
        .await;
    let mut gone = pictured("gone.png", "never", "small");
    gone.hash = Some(sha(b"gone"));
    let mut lost = pictured("lost-too.png", "never", "lost");
    lost.hash = Some(sha(b"gone too"));
    let entries = vec![
        pictured("a.png", "lost", "small"),
        pictured("b.png", "busy", "small"),
        gone,
        lost,
        pictured("c.png", "lost", "lost"),
    ];
    let now = now_ms();
    let item = zip("z.zip", entries);
    for hash in [sha(b"gone"), sha(b"gone too")] {
        let key = on_site(&item.post, &hash);
        rig.core
            .store
            .mark_gone(&key, now, now - GONE_FOR_MS)
            .unwrap();
    }
    queue(&rig.core, "j", vec![item]);
    rig.core.engine.state.lock().jobs[0]
        .options
        .thumbnail_fallback = true;
    let told = run(&rig.core, "j", "z.zip").await;
    // Only the one with neither is missing.
    assert!(told.contains("c.png") && !told.contains("a.png"), "{told}");
    let file = std::fs::File::open(rig.out().join("A/z.zip")).unwrap();
    let mut made = zip::ZipArchive::new(file).unwrap();
    let mut names: Vec<String> = made.file_names().map(|n| n.unwrap().into_owned()).collect();
    names.sort();
    assert_eq!(
        names,
        ["a_preview.png", "b_preview.png", "gone_preview.png"]
    );
    let mut small = String::new();
    std::io::Read::read_to_string(&mut made.by_name("a_preview.png").unwrap(), &mut small).unwrap();
    assert_eq!(small, "small picture");
    // And the item says so.
    let item = item_of(&rig.core, "j", "z.zip");
    assert!(item.fallback);
    let ItemKind::Zip { entries, .. } = &item.kind else {
        unreachable!()
    };
    assert!(entries[0].preview && entries[0].name == "a_preview.png");
}

#[tokio::test]
async fn cancelled_while_a_thumbnail_is_fetched_it_stops() {
    let rig = rig().await;
    let cancel = CancellationToken::new();
    cancel.cancel();
    let entry = pictured("a.png", "lost", "small");
    let staging = rig.out();
    let asked = rig
        .core
        .engine
        .thumbnail_entry(
            &entry,
            "https://n1.pawchive.pw/small",
            &staging,
            &Progress::new(),
            &cancel,
        )
        .await;
    assert!(matches!(asked, Err(FetchError::Cancelled)), "{asked:?}");
}

#[tokio::test]
async fn only_what_goes_to_a_full_drive_is_held_up() {
    let rig = rig().await;
    rig.serve("/x", b"picture").await;
    for (job, folder) in [("full", "one"), ("free", "two")] {
        let url = "https://n1.pawchive.pw/x";
        let mut i = file("x.png", None);
        if let ItemKind::File { source, .. } = &mut i.kind {
            source.url = Some(url.into());
        }
        queue(&rig.core, job, vec![i]);
        let mut state = rig.core.engine.state.lock();
        let job = state.jobs.iter_mut().find(|j| j.id == job).unwrap();
        job.options.download_dir = rig.dir.path().join(folder).to_string_lossy().into_owned();
    }
    let full = rig.core.engine.job("full").unwrap().options.download_dir;
    let engine = &rig.core.engine;
    let hold = |others| Hold::Disk {
        free: 1,
        need: 2,
        folder: full.clone(),
        full: vec![full.clone()],
        others,
    };
    engine.set_hold(Some(hold(false)));
    engine.pump();
    assert_eq!(engine.active_count(), 0);
    engine.set_hold(Some(hold(true)));
    engine.pump();
    assert_eq!(
        item_of(&rig.core, "full", "x.png").status,
        ItemStatus::Pending
    );
    assert_ne!(
        item_of(&rig.core, "free", "x.png").status,
        ItemStatus::Pending
    );
}

/// Pauses the download as soon as an archive of the rig is to be unpacked.
fn paused_when_unpacking(rig: &Rig, token: &CancellationToken) -> crate::seam::testing::Stepping {
    let token = token.clone();
    crate::seam::testing::at("extract", rig.out().display(), move |_| token.cancel())
}

/// Paused while it unpacks, a download waits and unpacks when it runs again:
/// one saved just now, and one of a link however it came to be here.
#[tokio::test]
async fn a_download_paused_while_it_unpacks_is_not_done() {
    let rig = rig().await;
    let i = served(&rig, "set.zip", &zip_bytes(None)).await;
    unpacking_job(&rig, vec![i], "keep");
    let token = CancellationToken::new();
    {
        let _step = paused_when_unpacking(&rig, &token);
        let done = run_with(&rig.core, "j", "set.zip", &token).await;
        assert!(token.is_cancelled() && !done.starts_with("done"), "{done}");
    }

    rig.serve("/a", &zip_bytes(None)).await;
    rig.core.settings.write().extract_archives = "keep".into();
    let url = format!("{}/a", rig.server.uri());
    // Fetched; recorded as saved; here for a link that does not know it yet.
    for (link, id) in [("x#k", "7"), ("x#k", "7"), ("y#k", "")] {
        let link = format!("https://mega.nz/folder/{link}");
        let token = CancellationToken::new();
        let _step = paused_when_unpacking(&rig, &token);
        let file = crate::hosts::HostFile {
            id: id.into(),
            ..hosted("a.zip", &url)
        };
        let done = save_from(&rig, &link, None, vec![file], &token).await;
        assert!(token.is_cancelled() && !done.starts_with("done"), "{done}");
    }

    // Saved in an earlier session, and the app closed before that was noted.
    let target = rig.out().join("A/old.zip");
    put(&target, &zip_bytes(None));
    let mut i = file("old.zip", None);
    i.target = Some(target.to_string_lossy().into_owned());
    rig.core.store.own(&target, &i.post.key()).unwrap();
    queue(&rig.core, "old", vec![i]);
    {
        let mut state = rig.core.engine.state.lock();
        state.jobs[1].options.extract_archives = "keep".into();
        state.jobs[1].options.conflict_action = ConflictAction::Skip;
    }
    let token = CancellationToken::new();
    let _step = paused_when_unpacking(&rig, &token);
    let done = run_with(&rig.core, "old", "old.zip", &token).await;
    assert!(token.is_cancelled() && !done.starts_with("done"), "{done}");

    // Another post has the very file: the copy is unpacked, too.
    let hash = sha(&zip_bytes(None));
    let now = now_ms();
    rig.core
        .store
        .record_file(&hash, "patreon:7:9", &target.to_string_lossy(), now)
        .unwrap();
    let mut copied = item(
        "new.zip",
        ItemKind::File {
            source: source("https://n1.pawchive.pw/new.zip", "new.zip"),
            hash: Some(hash.clone()),
            category: FileCategory::Archive,
        },
    );
    copied.post.post_id = "2".into();
    queue(&rig.core, "copy", vec![copied]);
    {
        let mut state = rig.core.engine.state.lock();
        state.jobs[2].options.extract_archives = "keep".into();
        state.jobs[2].options.complete_folders = true;
    }
    let token = CancellationToken::new();
    let _step = paused_when_unpacking(&rig, &token);
    let done = run_with(&rig.core, "copy", "new.zip", &token).await;
    assert!(token.is_cancelled() && !done.starts_with("done"), "{done}");
    assert!(rig.out().join("A/new.zip").exists());
}

#[tokio::test]
async fn the_password_list_and_notes_of_left_archives_keep_up() {
    let rig = rig().await;
    let engine = &rig.core.engine;
    rig.core.store.refuse("kv");
    assert!(engine.add_password("new").is_err());

    // Unpacked for another in the meantime, the note goes.
    let target = rig.out().join("A/set.zip");
    put(&target, &zip_bytes(None));
    let mut i = file("set.zip", None);
    i.status = ItemStatus::Done;
    i.unpack = vec![Left {
        path: target.to_string_lossy().into_owned(),
        why: LeftWhy::Stopped,
        part: None,
    }];
    unpacking_job(&rig, vec![i], "keep");
    let set = crate::jobs::extract::set_of(&target).unwrap();
    let want = crate::jobs::extract::Want::default();
    engine
        .unpack_in_turn(&set, want, &Progress::new())
        .await
        .unwrap()
        .unwrap();
    engine.unpack_again("j", "set.zip", None, false).unwrap();
    through(&rig).await;
    assert!(left_of(&rig, "set.zip").is_empty());

    // A password that opens it but cannot be kept: unpacked all the same.
    let locked = rig.out().join("A/shut.zip");
    put(&locked, &zip_bytes(Some("kitty")));
    let mut i = file("shut.zip", None);
    i.unpack = vec![Left {
        path: locked.to_string_lossy().into_owned(),
        why: LeftWhy::Locked,
        part: None,
    }];
    engine.state.lock().jobs[0].items[0] = i;
    let typed = Some("kitty".to_string());
    engine.unpack_again("j", "shut.zip", typed, true).unwrap();
    through(&rig).await;
    assert!(left_of(&rig, "shut.zip").is_empty());
    assert_eq!(said(&rig, "Could not keep a password"), 1);
}

#[tokio::test]
async fn a_file_of_the_wrong_size_and_a_pause_at_a_thumbnail_in_an_archive() {
    let rig = rig().await;
    rig.serve("/big", b"far too much").await;
    rig.on("/lost", ResponseTemplate::new(404)).await;
    let slow = ResponseTemplate::new(200).set_delay(Duration::from_secs(20));
    rig.on("/slow", slow).await;
    let mut item = zip("big.zip", vec![pictured("a.png", "big", "big")]);
    item.sizes = Some(crate::jobs::filter::Sizes { min: 0, max: 1 });
    let waits = zip("z.zip", vec![pictured("a.png", "lost", "slow")]);
    queue(&rig.core, "j", vec![item, waits]);
    rig.core.engine.state.lock().jobs[0]
        .options
        .thumbnail_fallback = true;
    run(&rig.core, "j", "big.zip").await;

    let token = CancellationToken::new();
    let pause = token.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        pause.cancel();
    });
    let done = run_with(&rig.core, "j", "z.zip", &token).await;
    assert!(!done.starts_with("done"), "{done}");
}

#[tokio::test]
async fn a_thumbnail_that_cannot_be_put_down_is_a_failure() {
    let rig = rig().await;
    rig.serve("/small", b"small picture").await;
    let entry = pictured("a.png", "lost", "small");
    let mut instead = entry.clone();
    instead.name = preview_path(&entry.name);
    instead.preview = true;
    let source = instead.source.as_mut().unwrap();
    source.url = source.thumbnail.take();
    let staging = rig.out();
    let taken = staged(&staging, &instead, "bin");
    put(&taken.join("in the way"), b"x");
    let asked = rig
        .core
        .engine
        .thumbnail_entry(
            &entry,
            "https://n1.pawchive.pw/small",
            &staging,
            &Progress::new(),
            &CancellationToken::new(),
        )
        .await;
    assert!(matches!(asked, Err(FetchError::Disk(_))), "{asked:?}");
}

#[tokio::test]
async fn an_archive_the_organizer_moved_is_still_unpacked() {
    let rig = rig().await;
    let old = rig.out().join("A/set.zip");
    let now = rig.out().join("B/set.zip");
    put(&now, &zip_bytes(Some("secret")));
    let mut i = file("set.zip", Some("abc"));
    i.status = ItemStatus::Done;
    let locked = Left {
        path: old.to_string_lossy().into_owned(),
        why: LeftWhy::Locked,
        part: None,
    };
    i.unpack = vec![locked];
    let post = i.post.key();
    unpacking_job(&rig, vec![i], "keep");
    let engine = &rig.core.engine;
    let again = |password: &str| {
        engine
            .unpack_again("j", "set.zip", Some(password.into()), true)
            .unwrap();
    };
    // Nobody knows where it is: said, not forgotten.
    again("secret");
    through(&rig).await;
    assert_eq!(left_of(&rig, "set.zip"), [(LeftWhy::Gone, None)]);
    let store = &rig.core.store;
    store
        .record_file("abc", &post, &now.to_string_lossy(), now_ms())
        .unwrap();
    again("wrong");
    through(&rig).await;
    assert_eq!(left_of(&rig, "set.zip"), [(LeftWhy::WrongPassword, None)]);
    again("secret");
    through(&rig).await;
    assert!(left_of(&rig, "set.zip").is_empty());
    assert!(rig.out().join("B/set/in.txt").exists());
    assert_eq!(engine.saved_passwords(), ["secret"]);
}

#[tokio::test]
async fn a_folder_that_cannot_be_written_is_not_the_archives_fault() {
    let rig = rig().await;
    put(&rig.out().join("A/set"), b"a file in the way");
    let i = served(&rig, "set.zip", &zip_bytes(None)).await;
    unpacking_job(&rig, vec![i], "keep");
    fetch(&rig, "set.zip").await;
    assert_eq!(left_of(&rig, "set.zip"), [(LeftWhy::NotWritten, None)]);
}

/// A pause while it unpacks keeps the download, also one that was to be
/// fetched whatever is there.
#[tokio::test]
async fn a_download_again_is_not_fetched_twice_because_of_a_pause() {
    let rig = rig().await;
    let mut i = served(&rig, "set.zip", &zip_bytes(None)).await;
    i.force = true;
    unpacking_job(&rig, vec![i], "keep");
    let token = CancellationToken::new();
    {
        let _step = paused_when_unpacking(&rig, &token);
        let done = run_with(&rig.core, "j", "set.zip", &token).await;
        assert!(!done.starts_with("done"), "{done}");
    }
    let asked = rig.server.received_requests().await.unwrap().len();
    let done = run(&rig.core, "j", "set.zip").await;
    assert!(done.starts_with("done"), "{done}");
    assert_eq!(rig.server.received_requests().await.unwrap().len(), asked);
    assert!(rig.out().join("A/set/in.txt").exists());
    assert_eq!(item_of(&rig.core, "j", "set.zip").to_unpack, None);
    // Deleted while it waited, it is fetched again.
    let gone = rig.out().join("A/gone.zip").to_string_lossy().into_owned();
    rig.core.engine.state.lock().jobs[0].items[0].to_unpack = Some(gone);
    let done = run(&rig.core, "j", "set.zip").await;
    assert!(done.starts_with("done"), "{done}");
    assert!(rig.server.received_requests().await.unwrap().len() > asked);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waiting_to_unpack_holds_up_no_download() {
    let rig = rig().await;
    let first = served(&rig, "set.zip", &zip_bytes(None)).await;
    let second = served(&rig, "other.zip", &zip_bytes(None)).await;
    unpacking_job(&rig, vec![first, second], "keep");
    rig.core.settings.write().concurrency = 1;
    let engine = &rig.core.engine;
    let turn = engine.unpack_turn();
    let held = turn.lock().await;
    let until = |done: &dyn Fn() -> bool| {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(30));
            engine.pump();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    tokio::task::block_in_place(|| {
        // Both are saved and wait, though one download at a time is allowed.
        until(&|| {
            let state = engine.state.lock();
            let waits = |a: &&Active| a.progress.queued.load(Ordering::Relaxed);
            state.active.values().filter(waits).count() == 2
        });
    });
    // Nor do they keep a connection.
    assert_eq!(engine.client.limiter.active_count(), 0);
    drop(held);
    tokio::task::block_in_place(|| until(&|| engine.active_count() == 0));
    assert!(rig.out().join("A/set/in.txt").exists());
    assert!(rig.out().join("A/other/in.txt").exists());
}
