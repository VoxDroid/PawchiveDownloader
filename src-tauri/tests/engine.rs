//! Drives the real download engine against a mock Pawchive server.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use pawchive_downloader_lib::core::{Core, CoreOptions};
use pawchive_downloader_lib::jobs::engine::JobAction;
use pawchive_downloader_lib::jobs::filter::{FilterScope, PostFilter};
use pawchive_downloader_lib::jobs::model::{
    ItemStatus, JobOverrides, JobRequest, JobStatus, JobSummary, PostRef, SkipReason,
};
use pawchive_downloader_lib::pawchive::urls::Site;
use pawchive_downloader_lib::settings::{
    ConflictAction, ContentFormat, DownloadMode, PreviewOnlyAction,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use wiremock::matchers::{header, method, path, path_regex, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

fn sha(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// A file Pawchive would store: content, hash path and API entry.
struct Fixture {
    bytes: Vec<u8>,
    hash: String,
    name: String,
}

impl Fixture {
    fn new(name: &str, size: usize, seed: u8) -> Self {
        let bytes: Vec<u8> = (0..size)
            .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
            .collect();
        Self {
            hash: sha(&bytes),
            bytes,
            name: name.into(),
        }
    }
    fn path(&self) -> String {
        format!(
            "/{}/{}/{}.bin",
            &self.hash[0..2],
            &self.hash[2..4],
            self.hash
        )
    }
    fn data_path(&self) -> String {
        format!("/data{}", self.path())
    }
    fn api(&self) -> Value {
        json!({ "name": self.name, "path": self.path(), "server": "https://n1.pawchive.pw" })
    }
}

struct Env {
    server: MockServer,
    core: Arc<Core>,
    dir: tempfile::TempDir,
}

async fn env() -> Env {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let core = Core::new(CoreOptions {
        data_dir: dir.path().join("data"),
        log_file: None,
        origin_override: Some(server.uri()),
        in_memory: true,
        fast_timing: true,
    })
    .unwrap();
    {
        let mut s = core.settings.write();
        s.download_dir = dir.path().join("out").to_string_lossy().into_owned();
        s.max_retries = 2;
        s.save_content = ContentFormat::Txt;
        s.concurrency = 3;
        // With fast timing the retry wait is in milliseconds, so the default
        // would put failed files back in the queue while a test inspects
        // them. The test for automatic retries turns them on itself.
        s.auto_retry_minutes = 0;
    }
    core.start();
    Env { server, core, dir }
}

impl Env {
    fn out(&self) -> PathBuf {
        self.dir.path().join("out")
    }

    async fn wait(&self, id: &str) -> JobSummary {
        for _ in 0..400 {
            let job = self
                .core
                .engine
                .summaries()
                .into_iter()
                .find(|j| j.id == id)
                .unwrap();
            if job.status.finished() {
                return job;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!(
            "job {id} did not finish: {:?}",
            self.core.engine.summaries()
        );
    }

    async fn mount_creator(&self, posts: Vec<Value>) {
        Mock::given(method("GET"))
            .and(path("/api/v1/patreon/user/7/profile"))
            .and(header("accept", "text/css"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"id": "7", "name": "Aster Vale", "service": "patreon"})),
            )
            .mount(&self.server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/v1/patreon/user/7/posts"))
            .and(query_param("o", "0"))
            .respond_with(ResponseTemplate::new(200).set_body_json(Value::Array(posts.clone())))
            .mount(&self.server)
            .await;
        for p in posts {
            let id = p["id"].as_str().unwrap().to_string();
            Mock::given(method("GET"))
                .and(path(format!("/api/v1/patreon/user/7/post/{id}")))
                .respond_with(ResponseTemplate::new(200).set_body_json(p))
                .mount(&self.server)
                .await;
        }
    }

    async fn serve(&self, file: &Fixture) {
        Mock::given(method("GET"))
            .and(path(file.data_path()))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(file.bytes.clone()))
            .mount(&self.server)
            .await;
    }
}

fn post(id: &str, title: &str, files: &[&Fixture]) -> Value {
    json!({
        "id": id, "user": "7", "service": "patreon", "title": title,
        "content": format!("<p>Body of {title}</p>"),
        "published": "2026-05-0{}T10:00:00".replace("{}", &id[id.len() - 1..]),
        "file": files.first().map(|f| f.api()).unwrap_or(json!({})),
        "attachments": files.iter().skip(1).map(|f| f.api()).collect::<Vec<_>>(),
    })
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                stack.push(e.path());
            } else {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_a_whole_creator_and_records_it() {
    let env = env().await;
    let a = Fixture::new("a.png", 3000, 1);
    let b = Fixture::new("b.png", 5000, 2);
    let c = Fixture::new("c.png", 700, 3);
    env.mount_creator(vec![
        post("101", "First", &[&a, &b]),
        post("102", "Second", &[&c, &a]),
    ])
    .await;
    for f in [&a, &b, &c] {
        env.serve(f).await;
    }
    let id = env.core.engine.create(JobRequest::Creator {
        service: "patreon".into(),
        creator_id: "7".into(),
        query: None,
        tag: None,
        post_ids: None,
        since: None,
        until: None,
        options: JobOverrides::default(),
    });
    let job = env.wait(&id).await;
    assert_eq!(job.status, JobStatus::Done, "{job:?}");
    assert_eq!(job.title, "Aster Vale");
    // a.png appears in both posts but is fetched once.
    assert_eq!(job.stats.skipped, 1);
    let files = files_under(&env.out());
    let names: Vec<String> = files
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names.iter().filter(|n| n.ends_with(".png")).count(),
        3,
        "{names:?}"
    );
    assert_eq!(names.iter().filter(|n| *n == "content.txt").count(), 2);
    let first = files.iter().find(|p| p.ends_with("01_a.png")).unwrap();
    assert!(first.to_string_lossy().contains("Aster Vale (patreon)"));
    assert_eq!(std::fs::read(first).unwrap(), a.bytes);
    // Remembered for next time, and written to the history.
    assert_eq!(
        env.core
            .store
            .known_hashes(&[a.hash.clone(), c.hash.clone()])
            .len(),
        2
    );
    let history = env.core.store.list_history();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].files.done, 5);
    assert_eq!(history[0].refs.len(), 2);

    // A second run skips everything already downloaded.
    let again = env.core.engine.create(JobRequest::Refs {
        picks: Default::default(),
        title: None,
        creator: None,
        refs: vec![PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: "101".into(),
        }],
        options: JobOverrides {
            save_content: Some(ContentFormat::None),
            ..Default::default()
        },
    });
    let job = env.wait(&again).await;
    assert_eq!(job.stats.skipped, 2);
    assert_eq!(job.stats.done, 0);
}

/// Serves the first half of a file, then the rest only to a Range request.
struct Resumable {
    bytes: Vec<u8>,
    calls: std::sync::atomic::AtomicUsize,
}

impl Respond for Resumable {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        match request.headers.get("range").and_then(|v| v.to_str().ok()) {
            Some(range) => {
                let start: usize = range
                    .trim_start_matches("bytes=")
                    .trim_end_matches('-')
                    .parse()
                    .unwrap();
                ResponseTemplate::new(206)
                    .insert_header(
                        "content-range",
                        format!(
                            "bytes {start}-{}/{}",
                            self.bytes.len() - 1,
                            self.bytes.len()
                        ),
                    )
                    .set_body_bytes(self.bytes[start..].to_vec())
            }
            None => ResponseTemplate::new(500),
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn resumes_a_part_file_with_a_range_request() {
    let env = env().await;
    let f = Fixture::new("big.bin", 20_000, 9);
    env.mount_creator(vec![post("103", "Big", &[&f])]).await;
    let responder = Resumable {
        bytes: f.bytes.clone(),
        calls: Default::default(),
    };
    Mock::given(method("GET"))
        .and(path(f.data_path()))
        .respond_with(responder)
        .mount(&env.server)
        .await;
    // Half of the file is already on disk from an earlier session.
    let target_dir = env
        .out()
        .join("Pawchive/Aster Vale (patreon)/2026-05-03 Big [103]");
    std::fs::create_dir_all(&target_dir).unwrap();
    std::fs::write(target_dir.join("1_big.bin.part"), &f.bytes[..8_000]).unwrap();
    {
        let mut s = env.core.settings.write();
        s.file_template = "{index}_{filename}".into();
        s.save_content = ContentFormat::None;
        s.conflict_action = pawchive_downloader_lib::settings::ConflictAction::Overwrite;
    }
    let id = env.core.engine.create(JobRequest::Refs {
        picks: Default::default(),
        title: None,
        creator: None,
        refs: vec![PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: "103".into(),
        }],
        options: JobOverrides::default(),
    });
    let job = env.wait(&id).await;
    assert_eq!(
        job.status,
        JobStatus::Done,
        "{:?}",
        env.core.engine.items(&id)
    );
    let saved = std::fs::read(target_dir.join("1_big.bin")).unwrap();
    assert_eq!(saved, f.bytes);
    assert!(!target_dir.join("1_big.bin.part").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn waits_out_rate_limits_and_rejects_bad_checksums() {
    let env = env().await;
    let ok = Fixture::new("ok.bin", 1000, 4);
    let bad = Fixture::new("bad.bin", 1000, 5);
    env.mount_creator(vec![post("104", "Mixed", &[&ok, &bad])])
        .await;
    // The first request for ok.bin is rate limited.
    Mock::given(method("GET"))
        .and(path(ok.data_path()))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .up_to_n_times(1)
        .mount(&env.server)
        .await;
    env.serve(&ok).await;
    // bad.bin never matches its checksum.
    Mock::given(method("GET"))
        .and(path(bad.data_path()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 1000]))
        .mount(&env.server)
        .await;
    let id = env.core.engine.create(JobRequest::Refs {
        picks: Default::default(),
        title: Some("Mixed".into()),
        creator: None,
        refs: vec![PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: "104".into(),
        }],
        options: JobOverrides {
            save_content: Some(ContentFormat::None),
            ..Default::default()
        },
    });
    let job = env.wait(&id).await;
    assert_eq!(job.status, JobStatus::Failed);
    assert_eq!(job.stats.done, 1);
    assert_eq!(job.stats.failed, 1);
    let items = env.core.engine.items(&id);
    let failed = items
        .iter()
        .find(|i| i.status == ItemStatus::Failed)
        .unwrap();
    assert!(
        failed.error.as_deref().unwrap().contains("checksum"),
        "{failed:?}"
    );
    assert_eq!(failed.attempts, 2);
    // Retrying the job after fixing the server succeeds.
    env.server.reset().await;
    env.mount_creator(vec![post("104", "Mixed", &[&ok, &bad])])
        .await;
    env.serve(&bad).await;
    env.core.engine.act(&id, JobAction::Retry);
    let job = env.wait(&id).await;
    assert_eq!(job.status, JobStatus::Done);
}

#[tokio::test(flavor = "multi_thread")]
async fn fetches_preview_only_files_through_relay_links() {
    let env = env().await;
    let full = Fixture::new("clip.mp4", 4000, 6);
    let raw = json!({
        "id": "105", "user": "7", "service": "patreon", "title": "Preview",
        "attachments": [{ "name": "clip.mp4", "path": full.path(), "preview_only": true }]
    });
    env.mount_creator(vec![raw]).await;
    let html = format!(
        r#"<html><body><a href="https://t4.pawchive.pw/f/abc/clip.mp4?e=9999999999&amp;s=sig" download="clip.mp4"><img src="/thumbnail/data{}"></a></body></html>"#,
        full.path().replace(".bin", ".mp4")
    );
    Mock::given(method("GET"))
        .and(path("/patreon/user/7/post/105"))
        .respond_with(ResponseTemplate::new(200).set_body_string(html))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/f/abc/clip.mp4"))
        .and(query_param("s", "sig"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(full.bytes.clone()))
        .mount(&env.server)
        .await;
    {
        let mut s = env.core.settings.write();
        s.preview_only = PreviewOnlyAction::Relay;
        s.verify_hashes = true;
    }
    let id = env.core.engine.create(JobRequest::Refs {
        picks: Default::default(),
        title: None,
        creator: None,
        refs: vec![PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: "105".into(),
        }],
        options: JobOverrides {
            save_content: Some(ContentFormat::None),
            ..Default::default()
        },
    });
    let job = env.wait(&id).await;
    assert_eq!(
        job.status,
        JobStatus::Done,
        "{:?}",
        env.core.engine.items(&id)
    );
    let saved = files_under(&env.out());
    assert_eq!(saved.len(), 1);
    assert_eq!(std::fs::read(&saved[0]).unwrap(), full.bytes);

    // An older version that has it in full is not asked for it then, not even
    // where files are downloaded again.
    let mut old = post("105", "Preview", &[&full]);
    old["revision_id"] = json!(1);
    Mock::given(path("/api/v1/patreon/user/7/post/105/revisions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([old])))
        .mount(&env.server)
        .await;
    env.serve(&full).await;
    env.core.settings.write().concurrency = 1;
    // (First it is there already, then it is fetched anew.)
    for there in [true, false] {
        if !there {
            std::fs::remove_file(&saved[0]).unwrap();
        }
        let id = env.core.engine.create(refs_request(
            "105",
            JobOverrides {
                save_older: Some(true),
                skip_downloaded: Some(false),
                ..no_text()
            },
        ));
        env.wait(&id).await;
        assert_eq!(std::fs::read(&saved[0]).unwrap(), full.bytes);
        let names = saved_names(&env);
        let of_old = |n: &&String| n.contains("/Older versions/");
        let of_old: Vec<_> = names.iter().filter(of_old).collect();
        assert_eq!(of_old.len(), 1, "{names:?}");
        assert!(of_old[0].ends_with("/versions.txt"));
    }
}

/// Only looking for a link is limited to one at a time. Once it is found the
/// download counts as one that is soon gone, however long it takes, and the
/// next lookup starts beside it, also for archives.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_download_of_a_found_link_does_not_hold_up_the_next_lookup() {
    for mode in [DownloadMode::Individual, DownloadMode::Zip] {
        let env = env().await;
        env.core.settings.write().concurrency = 3;
        let long: Vec<_> = (0..2)
            .map(|n| Fixture::new(&format!("long{n}.mp4"), 64, n))
            .collect();
        let ready: Vec<_> = (0..40)
            .map(|n| Fixture::new(&format!("{n}.png"), 64, 100 + n))
            .collect();
        let slowly = |file: &Fixture, ms: u64| {
            ResponseTemplate::new(200)
                .set_body_bytes(file.bytes.clone())
                .set_delay(Duration::from_millis(ms))
        };
        let mut posts = Vec::new();
        for (n, file) in long.iter().enumerate() {
            let at = format!("/f/{n}/{}", file.name);
            let link = format!("https://t4.pawchive.pw{at}?e=9999999999&amp;s=x");
            let page = format!("<a href=\"{link}\" download=\"{}\">x</a>", file.name);
            Mock::given(path(format!("/patreon/user/7/post/{n}")))
                .respond_with(ResponseTemplate::new(200).set_body_string(page))
                .mount(&env.server)
                .await;
            Mock::given(path(at))
                .respond_with(slowly(file, 60_000))
                .mount(&env.server)
                .await;
            posts.push(json!({
                "id": n.to_string(), "user": "7", "service": "patreon", "title": file.name,
                "attachments": [{ "name": file.name, "path": file.path(), "preview_only": true }],
            }));
        }
        for (n, file) in ready.iter().enumerate() {
            Mock::given(path(file.data_path()))
                .respond_with(slowly(file, 100))
                .mount(&env.server)
                .await;
            posts.push(post(&format!("{}", 100 + n), &file.name, &[file]));
        }
        // (The ready ones come first: they have the places when it begins.)
        posts.reverse();
        env.mount_creator(posts).await;
        let id = env.core.engine.create(creator_request(JobOverrides {
            mode: Some(mode),
            ..no_text()
        }));
        let both = async {
            loop {
                let items = env.core.engine.items(&id);
                let is = |status: ItemStatus| items.iter().filter(|i| i.status == status).count();
                let requests = env.server.received_requests().await.unwrap();
                let begun = |n: usize| {
                    let start = format!("/f/{n}/");
                    requests.iter().any(|r| r.url.path().starts_with(&start))
                };
                if begun(0) && begun(1) {
                    return is(ItemStatus::Pending);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let waiting = tokio::time::timeout(Duration::from_secs(20), both).await;
        let waiting = waiting.expect("both are being downloaded");
        assert!(waiting > 0, "while other files still wait");
        env.core.shutdown();
    }
}

/// Two post-page lookups used to take both slots, delaying the direct file
/// until at least one lookup came back. Keep the page waiting for this test.
#[tokio::test(flavor = "multi_thread")]
async fn fair_queue_finishes_a_file_during_a_slow_relay_lookup() {
    let env = env().await;
    {
        let mut s = env.core.settings.write();
        s.concurrency = 2;
        s.preview_only = PreviewOnlyAction::Relay;
        s.verify_hashes = true;
    }
    let a = Fixture::new("a.mp4", 512, 4);
    let b = Fixture::new("b.mp4", 512, 5);
    let direct = Fixture::new("ready.png", 1024, 6);
    env.mount_creator(vec![json!({
        "id": "105", "user": "7", "service": "patreon", "title": "Mixed",
        "attachments": [
            { "name": a.name, "path": a.path(), "preview_only": true },
            { "name": b.name, "path": b.path(), "preview_only": true },
            direct.api()
        ]
    })])
    .await;
    let page = "/patreon/user/7/post/105";
    Mock::given(path(page))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(90)))
        .mount(&env.server)
        .await;
    env.serve(&direct).await;
    let engine = &env.core.engine;
    let id = engine.create(refs_request("105", no_text()));
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let requests = env.server.received_requests().await.unwrap();
            let looking = requests.iter().any(|r| r.url.path() == page);
            let items = engine.items(&id);
            // With the direct file saved, both slots now belong to the
            // outstanding lookups. The scheduler may need a turn to refill.
            let active = items
                .iter()
                .filter(|i| i.status == ItemStatus::Active)
                .count();
            if looking && active == 2 && items.iter().any(|i| i.status == ItemStatus::Done) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("direct transfer completed while a lookup was waiting");
    let files = files_under(&env.out());
    assert_eq!(files.len(), 1);
    assert_eq!(std::fs::read(&files[0]).unwrap(), direct.bytes);
    env.core.shutdown();
}

#[tokio::test(flavor = "multi_thread")]
async fn writes_one_zip_archive_per_post() {
    let env = env().await;
    let a = Fixture::new("a.png", 2000, 7);
    let b = Fixture::new("b.txt", 300, 8);
    env.mount_creator(vec![post("106", "Zipped", &[&a, &b])])
        .await;
    env.serve(&a).await;
    env.serve(&b).await;
    let id = env.core.engine.create(JobRequest::Refs {
        picks: Default::default(),
        title: None,
        creator: None,
        refs: vec![PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: "106".into(),
        }],
        options: JobOverrides {
            mode: Some(DownloadMode::Zip),
            ..Default::default()
        },
    });
    let job = env.wait(&id).await;
    assert_eq!(
        job.status,
        JobStatus::Done,
        "{:?}",
        env.core.engine.items(&id)
    );
    let saved = files_under(&env.out());
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert!(saved[0]
        .to_string_lossy()
        .ends_with("Aster Vale - 2026-05-06 Zipped [106].zip"));
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&saved[0]).unwrap()).unwrap();
    let names: Vec<String> = (0..zip.len())
        .map(|i| zip.by_index(i).unwrap().name().unwrap().to_string())
        .collect();
    assert_eq!(names, ["01_a.png", "02_b.txt", "content.txt"]);
    // The staging folder is gone.
    assert!(!env.out().join(".pawchive-staging").join(&id).exists());
    assert!(!env.out().join(".pawchive-staging").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn pauses_resumes_and_cancels() {
    let env = env().await;
    let slow = Fixture::new("slow.bin", 2000, 10);
    env.mount_creator(vec![post("107", "Slow", &[&slow])]).await;
    Mock::given(method("GET"))
        .and(path(slow.data_path()))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(400))
                .set_body_bytes(slow.bytes.clone()),
        )
        .mount(&env.server)
        .await;
    let request = || JobRequest::Refs {
        picks: Default::default(),
        title: None,
        creator: None,
        refs: vec![PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: "107".into(),
        }],
        options: JobOverrides {
            save_content: Some(ContentFormat::None),
            skip_downloaded: Some(false),
            ..Default::default()
        },
    };
    let id = env.core.engine.create(request());
    tokio::time::sleep(Duration::from_millis(150)).await;
    env.core.engine.act(&id, JobAction::Pause);
    tokio::time::sleep(Duration::from_millis(600)).await;
    let paused = env
        .core
        .engine
        .summaries()
        .into_iter()
        .find(|j| j.id == id)
        .unwrap();
    assert_eq!(paused.status, JobStatus::Paused);
    assert_eq!(paused.stats.done, 0);
    env.core.engine.act(&id, JobAction::Resume);
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);

    // The file is on disk now; a second copy is what gets cancelled.
    env.core.settings.write().conflict_action =
        pawchive_downloader_lib::settings::ConflictAction::Uniquify;
    let second = env.core.engine.create(request());
    tokio::time::sleep(Duration::from_millis(100)).await;
    env.core.engine.act(&second, JobAction::Cancel);
    let job = env.wait(&second).await;
    assert_eq!(job.status, JobStatus::Cancelled);
    env.core.engine.act(&second, JobAction::Remove);
    assert!(env.core.engine.summaries().iter().all(|j| j.id != second));
    // Nothing half-written is left behind.
    assert!(files_under(&env.out())
        .iter()
        .all(|p| !p.to_string_lossy().ends_with(".part")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_zip_leaves_no_staging_folder() {
    let env = env().await;
    let here = Fixture::new("here.png", 500, 61);
    let slow = Fixture::new("slow.bin", 2000, 62);
    env.mount_creator(vec![post("109", "Stopped", &[&here, &slow])])
        .await;
    env.serve(&here).await;
    Mock::given(method("GET"))
        .and(path(slow.data_path()))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(5))
                .set_body_bytes(slow.bytes.clone()),
        )
        .mount(&env.server)
        .await;
    env.core.settings.write().concurrency = 1;
    let options = JobOverrides {
        mode: Some(DownloadMode::Zip),
        ..no_text()
    };
    let id = env.core.engine.create(refs_request("109", options));
    let staging = env.out().join(".pawchive-staging");
    for _ in 0..200 {
        if !files_under(&staging).is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!files_under(&staging).is_empty(), "nothing was fetched");
    env.core.engine.act(&id, JobAction::Cancel);
    assert_eq!(env.wait(&id).await.status, JobStatus::Cancelled);
    for _ in 0..200 {
        if !staging.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(!staging.exists(), "{:?}", files_under(&env.out()));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_watchlist_finds_new_posts() {
    let env = env().await;
    let a = Fixture::new("a.png", 100, 11);
    env.mount_creator(vec![post("108", "Old", &[&a])]).await;
    assert!(env
        .core
        .watcher
        .add("patreon", "7", None, "Aster Vale")
        .unwrap());
    let cancel = tokio_util::sync::CancellationToken::new();
    // The first check records a baseline.
    assert_eq!(env.core.watcher.check(None, &cancel).await.found, 0);
    env.server.reset().await;
    env.mount_creator(vec![post("109", "New", &[&a]), post("108", "Old", &[&a])])
        .await;
    let report = env.core.watcher.check(None, &cancel).await;
    assert_eq!(report.found, 1);
    assert_eq!(env.core.watcher.new_count(), 1);
    assert_eq!(env.core.watcher.list()[0].new_posts[0].id, "109");
}

// ------------------------------------------------------------- hardening

fn creator_request(options: JobOverrides) -> JobRequest {
    JobRequest::Creator {
        service: "patreon".into(),
        creator_id: "7".into(),
        query: None,
        tag: None,
        post_ids: None,
        since: None,
        until: None,
        options,
    }
}

fn refs_request(post_id: &str, options: JobOverrides) -> JobRequest {
    JobRequest::Refs {
        picks: Default::default(),
        title: None,
        creator: None,
        refs: vec![PostRef {
            service: "patreon".into(),
            creator_id: "7".into(),
            post_id: post_id.into(),
        }],
        options,
    }
}

fn no_text() -> JobOverrides {
    JobOverrides {
        save_content: Some(ContentFormat::None),
        ..Default::default()
    }
}

/// Regression: Tauri runs synchronous commands (and tray menu events) on the
/// main thread, which has no Tokio runtime. Creating or resuming a job that
/// needs a lookup there used to panic and close the app.
#[tokio::test(flavor = "multi_thread")]
async fn creates_and_resumes_jobs_from_threads_without_a_runtime() {
    let env = env().await;
    let a = Fixture::new("a.png", 500, 21);
    env.mount_creator(vec![post("201", "One", &[&a])]).await;
    env.serve(&a).await;
    let engine = Arc::clone(&env.core.engine);
    let id = std::thread::spawn(move || {
        assert!(tokio::runtime::Handle::try_current().is_err());
        let id = engine.create(creator_request(JobOverrides::default()));
        engine.act(&id, JobAction::Pause);
        engine.act(&id, JobAction::Resume);
        engine.act_all(JobAction::Pause);
        engine.act_all(JobAction::Resume);
        id
    })
    .join()
    .expect("no panic outside the runtime");
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
}

#[tokio::test(flavor = "multi_thread")]
async fn does_not_queue_the_same_download_twice() {
    let env = env().await;
    let a = Fixture::new("a.png", 500, 22);
    env.mount_creator(vec![post("202", "Twice", &[&a])]).await;
    Mock::given(method("GET"))
        .and(path(a.data_path()))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(300))
                .set_body_bytes(a.bytes.clone()),
        )
        .mount(&env.server)
        .await;
    let (first, dup1) = env
        .core
        .engine
        .create_checked(creator_request(JobOverrides::default()));
    let (second, dup2) = env
        .core
        .engine
        .create_checked(creator_request(JobOverrides::default()));
    assert!(!dup1 && dup2);
    assert_eq!(first, second);
    // Different options are a different download.
    let (zip, dup3) = env
        .core
        .engine
        .create_checked(creator_request(JobOverrides {
            mode: Some(DownloadMode::Zip),
            ..Default::default()
        }));
    assert!(!dup3);
    env.wait(&first).await;
    env.wait(&zip).await;
    // Once finished, the same request may be queued again.
    let (_, dup4) = env
        .core
        .engine
        .create_checked(creator_request(JobOverrides::default()));
    assert!(!dup4);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_with_the_same_name_never_share_a_target() {
    let env = env().await;
    let files: Vec<Fixture> = (0..6)
        .map(|i| Fixture::new("same.bin", 3000 + i * 10, 30 + i as u8))
        .collect();
    let refs: Vec<&Fixture> = files.iter().collect();
    env.mount_creator(vec![post("203", "Same", &refs)]).await;
    for f in &files {
        Mock::given(method("GET"))
            .and(path(f.data_path()))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(100))
                    .set_body_bytes(f.bytes.clone()),
            )
            .mount(&env.server)
            .await;
    }
    {
        let mut s = env.core.settings.write();
        s.file_template = "{filename}".into();
        s.conflict_action = pawchive_downloader_lib::settings::ConflictAction::Overwrite;
        s.concurrency = 5;
        s.skip_downloaded = false;
    }
    let id = env.core.engine.create(refs_request("203", no_text()));
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    // Six different files with one name, written at the same time: with
    // "replace" none may overwrite another that is still being written.
    let saved = files_under(&env.out());
    let mut contents: Vec<Vec<u8>> = saved.iter().map(|p| std::fs::read(p).unwrap()).collect();
    contents.sort();
    contents.dedup();
    for f in &files {
        assert!(contents.contains(&f.bytes) || saved.len() < 6);
    }
    for p in &saved {
        let bytes = std::fs::read(p).unwrap();
        assert!(files.iter().any(|f| f.bytes == bytes), "mixed file {p:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn never_saves_an_error_page_as_a_file() {
    let env = env().await;
    let page = Fixture::new("page.html", 200, 40);
    let no_hash = json!({ "name": "nohash.jpg", "path": "/aa/bb/nohash.jpg", "server": "https://n1.pawchive.pw" });
    let raw = json!({
        "id": "204", "user": "7", "service": "patreon", "title": "Pages",
        "file": page.api(), "attachments": [no_hash]
    });
    env.mount_creator(vec![raw]).await;
    // A real HTML attachment is fine...
    Mock::given(method("GET"))
        .and(path(page.data_path()))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/html; charset=utf-8")
                .set_body_bytes(page.bytes.clone()),
        )
        .mount(&env.server)
        .await;
    // ...but an image answered with a web page is not.
    Mock::given(method("GET"))
        .and(path("/data/aa/bb/nohash.jpg"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_raw("<html>Please sign in</html>", "text/html; charset=utf-8"),
        )
        .mount(&env.server)
        .await;
    let id = env.core.engine.create(refs_request("204", no_text()));
    let job = env.wait(&id).await;
    assert_eq!((job.stats.done, job.stats.failed), (1, 1));
    let items = env.core.engine.items(&id);
    let failed = items
        .iter()
        .find(|i| i.status == ItemStatus::Failed)
        .unwrap();
    assert!(failed.error.as_deref().unwrap().contains("web page"));
    let saved = files_under(&env.out());
    assert_eq!(saved.len(), 1);
    assert!(saved[0].to_string_lossy().ends_with("page.html"));
}

#[tokio::test(flavor = "multi_thread")]
async fn stress_a_large_creator_with_flaky_servers() {
    let env = env().await;
    // 120 posts on three pages, three files each, every file failing once.
    let mut posts = Vec::new();
    let mut fixtures = Vec::new();
    for n in 0..120u32 {
        let files: Vec<Fixture> = (0..3u32)
            .map(|i| {
                Fixture::new(
                    &format!("f{i}.bin"),
                    400 + ((n * 7 + i) % 300) as usize,
                    (n * 3 + i) as u8,
                )
            })
            .collect();
        posts.push(post(
            &format!("3{n:03}"),
            &format!("Post {n}"),
            &files.iter().collect::<Vec<_>>(),
        ));
        fixtures.extend(files);
    }
    Mock::given(method("GET"))
        .and(path("/api/v1/patreon/user/7/profile"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"id": "7", "name": "Aster Vale", "service": "patreon"})),
        )
        .mount(&env.server)
        .await;
    for (page, chunk) in posts.chunks(50).enumerate() {
        Mock::given(method("GET"))
            .and(path("/api/v1/patreon/user/7/posts"))
            .and(query_param("o", (page * 50).to_string()))
            .respond_with(ResponseTemplate::new(200).set_body_json(Value::Array(chunk.to_vec())))
            .mount(&env.server)
            .await;
    }
    let mut seen = std::collections::HashSet::new();
    for f in &fixtures {
        if !seen.insert(f.hash.clone()) {
            continue;
        }
        Mock::given(method("GET"))
            .and(path(f.data_path()))
            .respond_with(ResponseTemplate::new(503))
            .up_to_n_times(1)
            .mount(&env.server)
            .await;
        env.serve(f).await;
    }
    {
        let mut s = env.core.settings.write();
        s.concurrency = 5;
        s.save_content = ContentFormat::None;
    }
    let id = env
        .core
        .engine
        .create(creator_request(JobOverrides::default()));
    let mut job = None;
    for _ in 0..2400 {
        let j = env
            .core
            .engine
            .summaries()
            .into_iter()
            .find(|j| j.id == id)
            .unwrap();
        if j.status.finished() {
            job = Some(j);
            break;
        }
        // The queue is saved while it runs.
        env.core.engine.save();
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let job = job.expect("finished");
    assert_eq!(job.status, JobStatus::Done, "{:?}", job.stats);
    assert_eq!(job.post_count, 120);
    assert_eq!(job.stats.done + job.stats.skipped, 360);
    assert_eq!(files_under(&env.out()).len(), seen.len());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restarted_app_finishes_the_queue() {
    let probe = env().await;
    let data = probe.dir.path().join("lib");
    let out = probe.dir.path().join("restart-out");
    let make = || {
        let core = Core::new(CoreOptions {
            data_dir: data.clone(),
            log_file: None,
            origin_override: Some(probe.server.uri()),
            in_memory: false,
            fast_timing: true,
        })
        .unwrap();
        {
            let mut s = core.settings.write();
            s.download_dir = out.to_string_lossy().into_owned();
            s.save_content = ContentFormat::None;
            s.concurrency = 1;
        }
        core
    };
    let files: Vec<Fixture> = (0..4u8)
        .map(|i| Fixture::new(&format!("r{i}.bin"), 2000, 50 + i))
        .collect();
    probe
        .mount_creator(vec![post(
            "205",
            "Restart",
            &files.iter().collect::<Vec<_>>(),
        )])
        .await;
    for f in &files {
        Mock::given(method("GET"))
            .and(path(f.data_path()))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(250))
                    .set_body_bytes(f.bytes.clone()),
            )
            .mount(&probe.server)
            .await;
    }
    let first = make();
    first.start();
    let id = first
        .engine
        .create(creator_request(JobOverrides::default()));
    tokio::time::sleep(Duration::from_millis(600)).await;
    // The app closes in the middle of the job.
    first.shutdown();
    // A real restart is a new process; here both run in one, so let the
    // first one's cancelled transfers stop before the second takes over the
    // same .part files.
    for _ in 0..200 {
        if first.engine.active_count() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(first.engine.active_count(), 0, "transfers stop on shutdown");
    let done_before = first
        .engine
        .items(&id)
        .iter()
        .filter(|i| i.status == ItemStatus::Done)
        .count();
    assert!(done_before < 4, "the job should still be running");
    // A new start picks the queue up and finishes it.
    let second = make();
    second.start();
    let mut finished = false;
    for _ in 0..400 {
        if let Some(j) = second.engine.summaries().into_iter().find(|j| j.id == id) {
            if j.status == JobStatus::Done {
                finished = true;
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        finished,
        "{:?}
{:?}",
        second.engine.summaries(),
        second.engine.items(&id)
    );
    let saved = files_under(&out);
    assert_eq!(saved.len(), 4, "{saved:?}");
    assert!(saved
        .iter()
        .all(|p| !p.to_string_lossy().ends_with(".part")));
}

#[tokio::test(flavor = "multi_thread")]
async fn hostile_names_stay_inside_the_download_folder() {
    let env = env().await;
    let a = Fixture::new("../../escape.png", 100, 60);
    let b = Fixture::new("CON.txt", 100, 61);
    let c = Fixture::new("evil\u{202e}gnp.exe", 100, 62);
    let d = Fixture::new(&format!("{}.jpg", "\u{540d}".repeat(300)), 100, 63);
    let title = format!("..\\..\\{}<>:\"|?*", "\u{9577}".repeat(200));
    let raw = json!({
        "id": "206", "user": "7", "service": "patreon", "title": title,
        "file": a.api(), "attachments": [b.api(), c.api(), d.api()]
    });
    env.mount_creator(vec![raw]).await;
    for f in [&a, &b, &c, &d] {
        env.serve(f).await;
    }
    let id = env
        .core
        .engine
        .create(refs_request("206", JobOverrides::default()));
    assert_eq!(
        env.wait(&id).await.status,
        JobStatus::Done,
        "{:?}",
        env.core.engine.items(&id)
    );
    let out = env.out();
    let saved = files_under(&out);
    assert_eq!(saved.len(), 4);
    for p in saved {
        assert!(p.starts_with(&out), "{p:?}");
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        assert!(!name.contains('\u{202e}'));
        assert!(!name.eq_ignore_ascii_case("CON.txt"));
        assert!(name.chars().count() <= 120, "{name}");
        // Linux and macOS allow 255 bytes per name.
        for part in p.strip_prefix(&out).unwrap().components() {
            assert!(part.as_os_str().len() <= 200, "{part:?}");
        }
    }
    assert!(!env.dir.path().join("escape.png").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn filters_posts_and_files_and_limits_a_scan() {
    let env = env().await;
    let a = Fixture::new("page1.png", 300, 70);
    let b = Fixture::new("source.psd", 300, 71);
    let c = Fixture::new("page2.png", 300, 72);
    let d = Fixture::new("extra.png", 300, 73);
    let e = Fixture::new("sketch.png", 300, 74);
    // Newest first, as the API lists them.
    env.mount_creator(vec![
        post("305", "Comic chapter 3", &[&a, &b]),
        post("304", "Comic chapter 2 WIP", &[&c]),
        post("303", "Comic chapter 1", &[&d]),
        post("302", "Comic chapter 0", &[&e]),
        post("301", "Sketch dump", &[&e]),
    ])
    .await;
    for f in [&a, &b, &c, &d, &e] {
        env.serve(f).await;
    }
    let filter = pawchive_downloader_lib::jobs::filter::PostFilter {
        keywords: vec!["comic".into()],
        skip_words: vec![r"/\bwip\b/".into()],
        skip_extensions: vec!["psd".into()],
        max_posts: 2,
        ..Default::default()
    };
    let id = env.core.engine.create(creator_request(JobOverrides {
        filter: Some(filter),
        ..no_text()
    }));
    let job = env.wait(&id).await;
    assert_eq!(job.status, JobStatus::Done);
    assert_eq!(job.post_count, 2);
    let names: Vec<String> = files_under(&env.out())
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(names.iter().any(|n| n.ends_with("page1.png")));
    assert!(names.iter().any(|n| n.ends_with("extra.png")));
}

#[tokio::test(flavor = "multi_thread")]
async fn saves_comments_announcements_and_outside_links() {
    let env = env().await;
    let a = Fixture::new("a.png", 200, 80);
    let mut with_links = post("402", "Pack", &[&a]);
    with_links["content"] = json!(
        "<p>Full set <a href=\"https://mega.nz/folder/abc#k\">here</a></p><p>Password: kitty</p>"
    );
    env.mount_creator(vec![with_links, post("401", "Quiet", &[])])
        .await;
    env.serve(&a).await;
    Mock::given(method("GET"))
        .and(path("/api/v1/patreon/user/7/post/402/comments"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "1", "parent_id": null, "commenter_name": "Ann", "content": "Lovely", "published": "2026-05-02T10:00:00"},
            {"id": "2", "parent_id": "1", "commenter_name": "Bo", "content": "Agreed", "published": "2026-05-02T11:00:00"}
        ])))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/patreon/user/7/post/401/comments"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!([])))
        .mount(&env.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/api/v1/patreon/user/7/announcements"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"content": "New set on Friday", "added": "2026-05-01T00:00:00"}
        ])))
        .mount(&env.server)
        .await;
    let id = env.core.engine.create(creator_request(JobOverrides {
        save_comments: Some(true),
        save_announcements: Some(true),
        ..no_text()
    }));
    let job = env.wait(&id).await;
    assert_eq!(
        job.status,
        JobStatus::Done,
        "{:?}",
        env.core.engine.items(&id)
    );
    let items = env.core.engine.items(&id);
    let empty = items.iter().find(|i| i.id == "401:comments").unwrap();
    assert_eq!(empty.status, ItemStatus::Skipped);
    let read = |suffix: &str| {
        let file = files_under(&env.out())
            .into_iter()
            .find(|p| p.to_string_lossy().ends_with(suffix))
            .unwrap_or_else(|| panic!("no {suffix}"));
        std::fs::read_to_string(file).unwrap()
    };
    let comments = read("comments.txt");
    assert!(
        comments.contains("Ann") && comments.contains("    Agreed"),
        "{comments}"
    );
    let links = read("links.txt");
    assert!(
        links.contains("https://mega.nz/folder/abc#k") && links.contains("kitty"),
        "{links}"
    );
    assert!(read("announcements.txt").contains("New set on Friday"));
    let folder = files_under(&env.out())
        .into_iter()
        .find(|p| p.ends_with("announcements.txt"))
        .unwrap();
    assert!(folder.parent().unwrap().ends_with("Aster Vale (patreon)"));
}

#[tokio::test(flavor = "multi_thread")]
async fn searches_the_creator_list_and_keeps_it_on_disk() {
    use pawchive_downloader_lib::pawchive::directory::Sort;
    let env = env().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/creators"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "7", "name": "Aster Vale", "service": "patreon", "favorited": 40, "updated": 1794960000},
            {"id": "8", "name": "Vale Studio", "service": "fanbox", "favorited": 90, "updated": 1794000000}
        ])))
        .expect(1)
        .mount(&env.server)
        .await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let dir = env
        .core
        .directory(pawchive_downloader_lib::pawchive::urls::Site::Pawchive);
    dir.ensure(&env.core.client, 1_000, false, &cancel)
        .await
        .unwrap();
    // Fresh for a day: no second request.
    dir.ensure(&env.core.client, 2_000, false, &cancel)
        .await
        .unwrap();
    let found = dir.search("vale", None, Sort::Relevance, 10);
    assert_eq!(found.total, 2);
    assert_eq!(found.creators[0].name, "Vale Studio");
    assert_eq!(found.creators[1].updated, 1_794_960_000_000);
    // A new app start reads the saved list instead of the site.
    let again =
        pawchive_downloader_lib::pawchive::directory::Directory::new(env.dir.path().join("data"));
    again
        .ensure(&env.core.client, 3_000, false, &cancel)
        .await
        .unwrap();
    assert_eq!(again.search("aster", None, Sort::Relevance, 10).total, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn holds_downloads_for_a_full_disk_and_outside_the_window() {
    use pawchive_downloader_lib::jobs::engine::Hold;
    let env = env().await;
    let a = Fixture::new("a.png", 300, 90);
    env.mount_creator(vec![post("501", "One", &[&a])]).await;
    env.serve(&a).await;
    env.core.settings.write().min_free_space_mb = u32::MAX;
    let mut held = None;
    for _ in 0..200 {
        held = env.core.engine.hold();
        if held.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(matches!(held, Some(Hold::Disk { .. })), "{held:?}");
    let id = env.core.engine.create(refs_request("501", no_text()));
    tokio::time::sleep(Duration::from_millis(100)).await;
    let job = env
        .core
        .engine
        .summaries()
        .into_iter()
        .find(|j| j.id == id)
        .unwrap();
    assert_eq!(job.stats.done, 0, "nothing starts while held");

    // A closed download window holds too.
    let now = chrono::Local::now();
    {
        let mut s = env.core.settings.write();
        s.min_free_space_mb = 0;
        s.schedule_enabled = true;
        s.schedule_start = (now + chrono::Duration::hours(2))
            .format("%H:%M")
            .to_string();
        s.schedule_end = (now + chrono::Duration::hours(3))
            .format("%H:%M")
            .to_string();
    }
    for _ in 0..200 {
        if matches!(env.core.engine.hold(), Some(Hold::Schedule { .. })) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(matches!(
        env.core.engine.hold(),
        Some(Hold::Schedule { .. })
    ));
    env.core.settings.write().schedule_enabled = false;
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    assert_eq!(env.core.engine.hold(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_the_when_done_action_after_the_queue_empties() {
    use pawchive_downloader_lib::power::WhenDone;
    use std::sync::atomic::{AtomicBool, Ordering};
    let env = env().await;
    let a = Fixture::new("a.png", 300, 91);
    env.mount_creator(vec![post("502", "One", &[&a])]).await;
    env.serve(&a).await;
    let quit = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&quit);
    env.core
        .set_on_quit(Arc::new(move || flag.store(true, Ordering::SeqCst)));
    env.core.set_when_done(WhenDone::Quit);
    let id = env.core.engine.create(refs_request("502", no_text()));
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    for _ in 0..300 {
        if quit.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(quit.load(Ordering::SeqCst), "the app was asked to quit");
    assert_eq!(env.core.queue_status().when_done, WhenDone::Nothing);
}

#[tokio::test(flavor = "multi_thread")]
async fn waits_with_the_when_done_action_for_downloads_queued_meanwhile() {
    use pawchive_downloader_lib::power::WhenDone;
    use std::sync::atomic::{AtomicBool, Ordering};
    let env = env().await;
    let a = Fixture::new("a.png", 300, 92);
    let b = Fixture::new("b.png", 300, 93);
    env.mount_creator(vec![post("511", "One", &[&a]), post("512", "Two", &[&b])])
        .await;
    env.serve(&a).await;
    // The second download is slow: it is still running when the countdown
    // of the first would have ended.
    Mock::given(method("GET"))
        .and(path(b.data_path()))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(b.bytes.clone())
                .set_delay(Duration::from_millis(1200)),
        )
        .mount(&env.server)
        .await;
    let quit = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&quit);
    env.core
        .set_on_quit(Arc::new(move || flag.store(true, Ordering::SeqCst)));
    env.core.set_when_done(WhenDone::Quit);
    let first = env.core.engine.create(refs_request("511", no_text()));
    assert_eq!(env.wait(&first).await.status, JobStatus::Done);
    // The countdown runs: another download is queued, as the watchlist or
    // the browser would.
    for _ in 0..100 {
        if env.core.queue_status().action_at.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        env.core.queue_status().action_at.is_some(),
        "countdown started"
    );
    let second = env.core.engine.create(refs_request("512", no_text()));
    // Long past the countdown, the app is still running and downloading.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        !quit.load(Ordering::SeqCst),
        "quit in the middle of a download"
    );
    assert_eq!(
        env.core.queue_status().when_done,
        WhenDone::Quit,
        "still chosen"
    );
    // Once that one is done too, the action runs.
    assert_eq!(env.wait(&second).await.status, JobStatus::Done);
    for _ in 0..300 {
        if quit.load(Ordering::SeqCst) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        quit.load(Ordering::SeqCst),
        "the app was asked to quit at the end"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn finds_and_restores_deleted_files() {
    use pawchive_downloader_lib::library;
    let env = env().await;
    let a = Fixture::new("keep.png", 300, 100);
    let b = Fixture::new("lost.png", 300, 101);
    env.mount_creator(vec![post("601", "Set", &[&a, &b])]).await;
    env.serve(&a).await;
    env.serve(&b).await;
    let id = env.core.engine.create(refs_request("601", no_text()));
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    let lost = files_under(&env.out())
        .into_iter()
        .find(|p| p.to_string_lossy().ends_with("lost.png"))
        .unwrap();
    std::fs::remove_file(&lost).unwrap();
    let report = library::check(&env.core.store.list_known_files(), &[]);
    assert_eq!((report.checked, report.missing_files), (2, 1));
    assert_eq!(report.posts[0].post, "patreon:7:601");
    library::forget(&env.core.store, &report.posts).unwrap();
    let again = env.core.engine.create(refs_request("601", no_text()));
    let job = env.wait(&again).await;
    assert_eq!(job.status, JobStatus::Done);
    assert_eq!(
        (job.stats.done, job.stats.skipped),
        (1, 1),
        "only the lost file again"
    );
    assert!(lost.exists());
    assert_eq!(
        library::check(&env.core.store.list_known_files(), &[]).missing_files,
        0
    );
}

/// Deleting downloaded files used to leave them "downloaded" for good: the
/// library remembered them and skipped them until it was cleared by hand.
#[tokio::test(flavor = "multi_thread")]
async fn deleted_files_download_again_by_themselves() {
    let env = env().await;
    let a = Fixture::new("kept.png", 300, 110);
    let b = Fixture::new("gone.png", 300, 111);
    env.mount_creator(vec![post("611", "Pair", &[&a, &b])])
        .await;
    env.serve(&a).await;
    env.serve(&b).await;
    let id = env.core.engine.create(refs_request("611", no_text()));
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    let gone = files_under(&env.out())
        .into_iter()
        .find(|p| p.to_string_lossy().ends_with("gone.png"))
        .unwrap();
    std::fs::remove_file(&gone).unwrap();

    // No repair by hand: the missing file is fetched again, the other kept.
    let again = env.core.engine.create(refs_request("611", no_text()));
    let job = env.wait(&again).await;
    assert_eq!(job.status, JobStatus::Done);
    assert_eq!(
        (job.stats.done, job.stats.skipped, job.stats.already),
        (1, 1, 1)
    );
    assert_eq!(std::fs::read(&gone).unwrap(), b.bytes);

    // All there: nothing is fetched and both count as already downloaded.
    let third = env.core.engine.create(refs_request("611", no_text()));
    let job = env.wait(&third).await;
    assert_eq!((job.stats.done, job.stats.already), (0, 2));

    // Download again on request replaces them instead of adding copies.
    std::fs::write(&gone, b"damaged").unwrap();
    env.core.engine.act(&third, JobAction::Redownload);
    let job = env.wait(&third).await;
    assert_eq!(job.status, JobStatus::Done);
    assert_eq!((job.stats.done, job.stats.already), (2, 0));
    assert_eq!(std::fs::read(&gone).unwrap(), b.bytes);
    let pngs = files_under(&env.out())
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "png"))
        .count();
    assert_eq!(pngs, 2, "replaced, not numbered");
}

/// Skip is the default for a name that is already taken: a file on disk the
/// library forgot is not saved a second time as "name (1)".
#[tokio::test(flavor = "multi_thread")]
async fn a_file_already_in_the_folder_is_skipped_not_copied() {
    let env = env().await;
    let a = Fixture::new("here.png", 300, 120);
    env.mount_creator(vec![post("621", "Here", &[&a])]).await;
    env.serve(&a).await;
    let id = env.core.engine.create(refs_request("621", no_text()));
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    env.core.store.forget_known().unwrap();
    let again = env.core.engine.create(refs_request("621", no_text()));
    let job = env.wait(&again).await;
    assert_eq!(job.status, JobStatus::Done);
    assert_eq!((job.stats.done, job.stats.already), (0, 1));
    assert_eq!(files_under(&env.out()).len(), 1);
    // It is the same file (same content), so the library knows it again and
    // the Library page shows it.
    let files = env.core.store.list_known_files_with_time();
    let g = pawchive_downloader_lib::gallery::build(&files, &[], &[], &[], |p| {
        std::fs::metadata(p).ok().map(|m| m.len())
    });
    assert_eq!(g.images, 1, "a file already on disk shows in the Library");
    assert!(!env
        .core
        .store
        .known_hashes(std::slice::from_ref(&a.hash))
        .is_empty());
}

/// With complete folders, a file two posts have is fetched once and is in
/// the folders of both.
#[tokio::test(flavor = "multi_thread")]
async fn a_post_gets_a_copy_of_a_file_another_post_has() {
    let env = env().await;
    env.core.settings.write().complete_folders = true;
    let both = Fixture::new("both.png", 900, 130);
    let set = Fixture::new("set.zip", 700, 131);
    let own = Fixture::new("own.png", 500, 132);
    env.mount_creator(vec![
        post("701", "One", &[&both, &set]),
        post("702", "Two", &[&both, &set, &own]),
        post("703", "Three", &[&both]),
        post("704", "Four", &[&both]),
    ])
    .await;
    for file in [&both, &set, &own] {
        env.serve(file).await;
    }
    let get = |posts: &[&str], options: JobOverrides| {
        let mut request = refs_request("", options);
        if let JobRequest::Refs { refs, .. } = &mut request {
            let first = refs.remove(0);
            refs.extend(posts.iter().map(|id| PostRef {
                post_id: id.to_string(),
                ..first.clone()
            }));
        }
        env.core.engine.create(request)
    };
    let fetched = || async {
        let all = env.server.received_requests().await.unwrap();
        let files = all.iter().filter(|r| r.url.path().starts_with("/data"));
        files.count()
    };
    let job = env.wait(&get(&["701", "702"], no_text())).await;
    assert_eq!((job.status, job.stats.done), (JobStatus::Done, 5));
    assert_eq!(files_under(&env.out()).len(), 5);
    assert_eq!(fetched().await, 3);
    // The library shows it once, where it was saved first.
    assert_eq!(env.core.store.list_known_files().len(), 3);

    // Both posts are complete now. A copy that was deleted comes back, and
    // not from the site.
    let job = env.wait(&get(&["702", "701"], no_text())).await;
    assert_eq!((job.stats.done, job.stats.already), (0, 5));
    let copy = files_under(&env.out())
        .into_iter()
        .find(|f| {
            !env.core
                .store
                .list_known_files()
                .iter()
                .any(|k| Path::new(&k.path) == f)
        })
        .unwrap();
    std::fs::remove_file(&copy).unwrap();
    let job = env.wait(&get(&["701", "702"], no_text())).await;
    assert_eq!((job.stats.done, job.stats.already), (1, 4));
    assert!(copy.exists());

    // Even when the site does not have it any more, and in archives.
    let now = chrono::Utc::now().timestamp_millis();
    env.core
        .store
        .mark_gone(&format!("pawchive:{}", both.hash), now, 0)
        .unwrap();
    let job = env.wait(&get(&["703"], no_text())).await;
    assert_eq!(job.stats.done, 1);
    let zip = JobOverrides {
        mode: Some(DownloadMode::Zip),
        ..no_text()
    };
    let job = env.wait(&get(&["704"], zip)).await;
    assert_eq!(job.stats.done, 1);
    let archive = files_under(&env.out())
        .into_iter()
        .find(|f| f.to_string_lossy().ends_with("[704].zip"))
        .unwrap();
    let archive = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
    assert_eq!(archive.len(), 1);
    assert_eq!(fetched().await, 3);
}

/// A Discord server: its channels are not in the order of their dates, so
/// "since" looks at all of them, and each message is what the list says.
#[tokio::test(flavor = "multi_thread")]
async fn downloads_a_discord_server_and_only_the_new_messages() {
    let env = env().await;
    let [old, new, late] = [140, 141, 142].map(|n| Fixture::new("pic.png", 400, n));
    let message = |id: &str, day: &str, file: &Fixture| {
        json!({
            "id": id, "content": format!("Picture {id}"), "embeds": [],
            "published": format!("2026-05-{day}T10:00:00"), "attachments": [
                { "name": file.name, "path": file.path() },
            ],
        })
    };
    let answers = [
        (
            "/api/v1/discord/server/9",
            json!({ "id": "9", "name": "Den", "channels": [
                { "id": "11", "name": "art", "post_count": 1 },
                { "id": "12", "name": "wips", "post_count": 2 },
            ]}),
        ),
        (
            "/api/v1/discord/channel/11",
            json!([message("1001", "01", &old)]),
        ),
        (
            "/api/v1/discord/channel/12",
            json!([message("2001", "08", &new), message("2002", "09", &late)]),
        ),
    ];
    for (at, body) in answers {
        Mock::given(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&env.server)
            .await;
    }
    for file in [&old, &new, &late] {
        env.serve(file).await;
    }
    let request = |since: Option<&str>| JobRequest::Creator {
        service: "discord@kemono".into(),
        creator_id: "9".into(),
        query: None,
        tag: None,
        post_ids: None,
        since: since.map(str::to_string),
        until: None,
        options: JobOverrides::default(),
    };
    let id = env.core.engine.create(request(Some("2026-05-05T00:00:00")));
    let job = env.wait(&id).await;
    // (With the text of each.)
    assert_eq!((job.status, job.stats.done), (JobStatus::Done, 4));
    let id = env.core.engine.create(request(None));
    let job = env.wait(&id).await;
    assert_eq!((job.status, job.stats.already), (JobStatus::Done, 2));
    let names: Vec<String> = files_under(&env.out())
        .iter()
        .map(|f| f.to_string_lossy().replace('\\', "/"))
        .collect();
    let has = |part: &str| {
        names
            .iter()
            .any(|n| n.contains(part) && n.ends_with(".png"))
    };
    assert!(has("Den") && has("Picture 1001 [11-1001]"), "{names:?}");
    // One server and two channels: no message was asked for by itself.
    let asked = env.server.received_requests().await.unwrap();
    let api = asked.iter().filter(|r| r.url.path().starts_with("/api"));
    assert_eq!(api.count(), 3);
}

/// A different file under the same name is skipped too, but never taken for
/// the one the post has.
#[tokio::test(flavor = "multi_thread")]
async fn a_different_file_with_the_same_name_is_not_recorded() {
    let env = env().await;
    let a = Fixture::new("same.png", 300, 125);
    env.mount_creator(vec![post("622", "Same", &[&a])]).await;
    env.serve(&a).await;
    let id = env.core.engine.create(refs_request("622", no_text()));
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    let saved = files_under(&env.out()).pop().unwrap();
    std::fs::write(&saved, b"something else entirely").unwrap();
    env.core.store.forget_known().unwrap();
    let again = env.core.engine.create(refs_request("622", no_text()));
    let job = env.wait(&again).await;
    assert_eq!((job.stats.done, job.stats.skipped), (0, 1));
    assert!(env
        .core
        .store
        .known_hashes(std::slice::from_ref(&a.hash))
        .is_empty());
}

/// Files in the download folder that the library has no record of (another
/// install, a cleared history...) still show in the Library, under the right
/// post and creator, read from the folder names.
#[tokio::test(flavor = "multi_thread")]
async fn the_library_shows_files_found_in_the_download_folder() {
    use pawchive_downloader_lib::gallery;
    let env = env().await;
    let a = Fixture::new("found.png", 300, 140);
    let b = Fixture::new("also.png", 300, 141);
    env.mount_creator(vec![post("641", "Found Set", &[&a, &b])])
        .await;
    env.serve(&a).await;
    env.serve(&b).await;
    let id = env.core.engine.create(refs_request("641", no_text()));
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    // Nothing recorded and no history: as on a fresh install.
    env.core.store.forget_known().unwrap();
    env.core.store.clear_history(true).unwrap();
    let found = gallery::scan(&gallery::roots(vec![env.out()]));
    assert_eq!(found.len(), 2);
    let known = vec![(
        "patreon".to_string(),
        "7".to_string(),
        "Aster Vale".to_string(),
    )];
    let g = gallery::build(&[], &[], &known, &found, |_| None);
    assert_eq!((g.images, g.posts.len(), g.found.len()), (2, 1, 2));
    let p = &g.posts[0];
    assert_eq!(p.title, "Found Set");
    assert_eq!(
        (
            p.service.as_str(),
            p.creator_id.as_str(),
            p.post_id.as_str()
        ),
        ("patreon", "7", "641")
    );
    assert_eq!(p.creator_name, "Aster Vale");
    assert_eq!(p.key, "patreon:7:641");
    // Without anything known about the creator it still groups, by folder.
    let g = gallery::build(&[], &[], &[], &found, |_| None);
    assert_eq!(g.posts[0].creator_name, "Aster Vale");
    assert_eq!(g.posts[0].creator_id, "");
    assert_eq!(g.creators.len(), 1);
}

/// What the Library shows comes straight from what was downloaded.
#[tokio::test(flavor = "multi_thread")]
async fn downloaded_images_and_videos_appear_in_the_library() {
    use pawchive_downloader_lib::gallery::{self, MediaKind};
    let env = env().await;
    let pic = Fixture::new("page.png", 400, 130);
    let clip = Fixture::new("clip.mp4", 900, 131);
    let doc = Fixture::new("notes.pdf", 300, 132);
    env.mount_creator(vec![post("631", "Ink Set", &[&pic, &clip, &doc])])
        .await;
    for f in [&pic, &clip, &doc] {
        env.serve(f).await;
    }
    let id = env.core.engine.create(refs_request("631", no_text()));
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    let files = env.core.store.list_known_files_with_time();
    let history = env.core.store.list_history();
    let g = gallery::build(&files, &history, &[], &[], |p| {
        std::fs::metadata(p).ok().map(|m| m.len())
    });
    assert_eq!((g.images, g.videos), (1, 1), "the PDF is not media");
    assert_eq!(g.posts.len(), 1);
    assert_eq!(g.posts[0].title, "Ink Set");
    assert_eq!(g.posts[0].creator_name, "Aster Vale");
    let video = g.posts[0]
        .files
        .iter()
        .find(|f| f.kind == MediaKind::Video)
        .unwrap();
    // The protocol finds the file by its hash and hands out pieces of it.
    let path = env.core.store.path_of(&video.hash).unwrap();
    let part = gallery::serve_file(
        &pawchive_downloader_lib::inside::Media::file(&path),
        Some("bytes=0-99"),
    );
    assert_eq!(part.status, 206);
    assert_eq!(part.body, clip.bytes[..100]);
}

#[tokio::test(flavor = "multi_thread")]
async fn watchlist_downloads_can_filter_posts() {
    let env = env().await;
    let a = Fixture::new("a.png", 300, 102);
    let b = Fixture::new("b.png", 300, 103);
    env.mount_creator(vec![
        post("701", "Final art", &[&a]),
        post("702", "Rough WIP", &[&b]),
    ])
    .await;
    env.serve(&a).await;
    env.serve(&b).await;
    let filter = pawchive_downloader_lib::jobs::filter::PostFilter {
        skip_words: vec!["wip".into()],
        ..Default::default()
    };
    let id = env.core.engine.create(JobRequest::Refs {
        picks: Default::default(),
        title: None,
        creator: None,
        refs: ["701", "702"]
            .iter()
            .map(|p| PostRef {
                service: "patreon".into(),
                creator_id: "7".into(),
                post_id: (*p).into(),
            })
            .collect(),
        options: JobOverrides {
            filter: Some(filter),
            apply_post_filter: Some(true),
            ..no_text()
        },
    });
    let job = env.wait(&id).await;
    assert_eq!(job.status, JobStatus::Done);
    assert_eq!(job.post_count, 1);
    assert_eq!(files_under(&env.out()).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_down_media_server_falls_back_to_the_thumbnail_at_once() {
    use pawchive_downloader_lib::jobs::model::SelectedPost;
    use pawchive_downloader_lib::pawchive::types::{FileCategory, FileRole, Post, PostFile};
    let env = env().await;
    // The site answers; its media server (port 1) refuses every connection.
    let dead = "https://127.0.0.1:1";
    env.core.client.note_site_ok(&env.server.uri());
    Mock::given(method("GET"))
        .and(path("/thumb.png"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"thumbnail".to_vec()))
        .mount(&env.server)
        .await;
    let file = |i: u32| PostFile {
        index: i,
        role: FileRole::Attachment,
        name: format!("full{i}.png"),
        ext: "png".into(),
        hash: None,
        path: format!("/x/{i}.png"),
        url: Some(format!("{dead}/data/x/{i}.png")),
        thumbnail_url: Some(format!("{}/thumb.png", env.server.uri())),
        preview_only: false,
        temp_url: None,
        category: FileCategory::Image,
    };
    let post = Post {
        id: "801".into(),
        service: "patreon@kemono".into(),
        creator_id: "7".into(),
        title: "Down".into(),
        content_html: String::new(),
        published: None,
        added: None,
        edited: None,
        tags: vec![],
        files: vec![file(1), file(2)],
        url: "https://kemono.cr/patreon/user/7/post/801".into(),
        next_id: None,
        prev_id: None,
        incomplete: false,
        links: vec![],
        passwords: vec![],
        embed: None,
    };
    env.core.settings.write().thumbnail_fallback = true;
    let started = std::time::Instant::now();
    let id = env.core.engine.create(JobRequest::Posts {
        title: None,
        creator: None,
        posts: vec![SelectedPost {
            post,
            file_indexes: None,
        }],
        options: no_text(),
    });
    let job = env.wait(&id).await;
    assert_eq!(
        job.status,
        JobStatus::Done,
        "{:?}",
        env.core.engine.items(&id)
    );
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "no waiting for the network"
    );
    let items = env.core.engine.items(&id);
    assert!(items.iter().all(|i| i.fallback), "{items:?}");
    assert_eq!(env.core.queue_status().down_sites, ["127.0.0.1:1"]);
    let saved = files_under(&env.out());
    assert_eq!(saved.len(), 2);
    assert!(saved
        .iter()
        .all(|p| p.to_string_lossy().ends_with("_preview.png")));
    // The folder template names the site.
    assert!(saved[0].to_string_lossy().contains("Kemono"));
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_files_are_tried_again_later() {
    let env = env().await;
    let a = Fixture::new("late.png", 300, 110);
    env.mount_creator(vec![post("901", "Late", &[&a])]).await;
    // The file fails until the server is fixed.
    Mock::given(method("GET"))
        .and(path(a.data_path()))
        .respond_with(ResponseTemplate::new(403))
        .up_to_n_times(2)
        .with_priority(1)
        .mount(&env.server)
        .await;
    env.serve(&a).await;
    env.core.settings.write().auto_retry_minutes = 0;
    let id = env.core.engine.create(refs_request("901", no_text()));
    let job = env.wait(&id).await;
    assert_eq!(job.stats.failed, 1);
    // Automatic retries come back once the wait is over (milliseconds here).
    env.core.settings.write().auto_retry_minutes = 15;
    let mut done = false;
    for _ in 0..400 {
        let j = env
            .core
            .engine
            .summaries()
            .into_iter()
            .find(|j| j.id == id)
            .unwrap();
        if j.status == JobStatus::Done && j.stats.done == 1 {
            done = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(done, "{:?}", env.core.engine.items(&id));
}

#[tokio::test(flavor = "multi_thread")]
async fn downloads_outside_links_and_unpacks_them_with_the_post_password() {
    use pawchive_downloader_lib::jobs::model::SelectedPost;
    use pawchive_downloader_lib::pawchive::types::Post;
    use std::io::Write;
    let env = env().await;
    // A password-protected archive on an outside host.
    let mut zip_bytes = Vec::new();
    {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut zip_bytes));
        let opts = zip::write::SimpleFileOptions::default()
            .with_aes_encryption(zip::AesMode::Aes256, "kitty");
        w.start_file("art/page.txt", opts).unwrap();
        w.write_all(b"full resolution").unwrap();
        w.finish().unwrap();
    }
    Mock::given(method("GET"))
        .and(path("/share/pack.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_raw(zip_bytes.clone(), "application/zip"))
        .mount(&env.server)
        .await;
    {
        let mut s = env.core.settings.write();
        s.download_outside_links = true;
        s.extract_archives = "delete".into();
    }
    let post = Post {
        id: "951".into(),
        service: "patreon".into(),
        creator_id: "7".into(),
        title: "Pack".into(),
        content_html: String::new(),
        published: None,
        added: None,
        edited: None,
        tags: vec![],
        files: vec![],
        url: "https://pawchive.pw/patreon/user/7/post/951".into(),
        next_id: None,
        prev_id: None,
        incomplete: false,
        links: vec![format!("{}/share/pack.zip", env.server.uri())],
        passwords: vec!["wrong".into(), "kitty".into()],
        embed: None,
    };
    let id = env.core.engine.create(JobRequest::Posts {
        title: None,
        creator: None,
        posts: vec![SelectedPost {
            post,
            file_indexes: None,
        }],
        options: no_text(),
    });
    let job = env.wait(&id).await;
    assert_eq!(
        job.status,
        JobStatus::Done,
        "{:?}",
        env.core.engine.items(&id)
    );
    let saved = files_under(&env.out());
    let page = saved
        .iter()
        .find(|p| p.ends_with("page.txt"))
        .unwrap_or_else(|| panic!("{saved:?}"));
    assert_eq!(std::fs::read(page).unwrap(), b"full resolution");
    assert!(page.to_string_lossy().contains("Links"));
    assert!(
        saved.iter().all(|p| !p.to_string_lossy().ends_with(".zip")),
        "the ZIP is removed"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paired_browser_extension_can_queue_downloads() {
    let env = env().await;
    let a = Fixture::new("from-browser.png", 300, 120);
    env.mount_creator(vec![post("991", "Sent", &[&a])]).await;
    env.serve(&a).await;
    env.core.settings.write().bridge_enabled = true;
    let mut port = None;
    for _ in 0..200 {
        port = env.core.bridge.status(&env.core).port;
        if port.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let base = format!("http://127.0.0.1:{}", port.expect("the bridge listens"));
    let http = reqwest::Client::new();
    let ext = "chrome-extension://abcdefghijklmnop";

    // A web page may not use it.
    let evil = http
        .get(format!("{base}/v1/hello"))
        .header("Origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(evil.status(), 403);
    let hello: Value = http
        .get(format!("{base}/v1/hello"))
        .header("Origin", ext)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(hello["paired"], false);

    // Pairing needs the code shown in the app, once.
    let wrong = http
        .post(format!("{base}/v1/pair"))
        .header("Origin", ext)
        .json(&json!({"code": "000000x", "name": "Test"}))
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status(), 401);
    let (code, _) = env.core.bridge.start_pairing();
    let token = http
        .post(format!("{base}/v1/pair"))
        .header("Origin", ext)
        .json(&json!({"code": code, "name": "Chrome"}))
        .send()
        .await
        .unwrap()
        .json::<Value>()
        .await
        .unwrap()["token"]
        .as_str()
        .unwrap()
        .to_string();
    let again = http
        .post(format!("{base}/v1/pair"))
        .header("Origin", ext)
        .json(&json!({"code": code}))
        .send()
        .await
        .unwrap();
    assert_eq!(again.status(), 401, "a code works once");

    // Without the token nothing is queued; with it the job runs.
    let request = json!({"kind": "refs", "refs": [{"service": "patreon", "creatorId": "7", "postId": "991"}]});
    let anonymous = http
        .post(format!("{base}/v1/jobs"))
        .header("Origin", ext)
        .json(&request)
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status(), 401);
    let created: Value = http
        .post(format!("{base}/v1/jobs"))
        .header("Origin", ext)
        .bearer_auth(&token)
        .json(&request)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let id = created["jobId"].as_str().unwrap().to_string();
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    let jobs: Value = http
        .get(format!("{base}/v1/jobs"))
        .header("Origin", ext)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(jobs[0]["id"], id);
    let status = env.core.bridge.status(&env.core);
    assert_eq!(status.pairings.len(), 1);
    assert_eq!(status.pairings[0].name, "Chrome");
    assert!(
        status.pairings[0].last_used_at.is_some(),
        "the app sees when the browser last checked in"
    );

    // A code can be taken away before it runs out.
    env.core.bridge.start_pairing();
    env.core.bridge.cancel_pairing();
    assert_eq!(env.core.bridge.status(&env.core).code, None);

    // Unpairing in the extension removes the pairing in the app as well.
    let anonymous = http
        .post(format!("{base}/v1/unpair"))
        .header("Origin", ext)
        .send()
        .await
        .unwrap();
    assert_eq!(anonymous.status(), 401);
    let unpaired = http
        .post(format!("{base}/v1/unpair"))
        .header("Origin", ext)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(unpaired.status(), 200);
    assert!(env.core.bridge.status(&env.core).pairings.is_empty());
    let after = http
        .post(format!("{base}/v1/jobs"))
        .header("Origin", ext)
        .bearer_auth(&token)
        .json(&request)
        .send()
        .await
        .unwrap();
    assert_eq!(after.status(), 401, "the old token no longer works");
}

/// Issue 27, end to end through the engine against the real Mega: the
/// shared folder's file from the report (5.88 MB, named by its handle and
/// still encrypted in 2.1.1) is saved under its real name, decrypted and
/// checked. Run by hand: cargo test --test engine live_ -- --ignored
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn live_downloads_a_mega_file_from_a_shared_folder() {
    use pawchive_downloader_lib::jobs::model::SelectedPost;
    use pawchive_downloader_lib::pawchive::links::file_host_links;
    use pawchive_downloader_lib::pawchive::types::Post;
    let env = env().await;
    env.core.settings.write().download_outside_links = true;
    // As the post writes it; the link points at the one file of the folder.
    let html = r#"<p><a href="https://mega.nz/folder/KotgSDaY#9ELgROMHalKV81hwrtjixg/file/CxclUJwQ">mega</a></p>"#;
    let post = Post {
        id: "173259465".into(),
        service: "patreon".into(),
        creator_id: "11521197".into(),
        title: "Issue 27".into(),
        content_html: html.into(),
        published: None,
        added: None,
        edited: None,
        tags: vec![],
        files: vec![],
        url: "https://pawchive.pw/patreon/user/11521197/post/173259465".into(),
        next_id: None,
        prev_id: None,
        incomplete: false,
        links: file_host_links(html),
        passwords: vec![],
        embed: None,
    };
    let id = env.core.engine.create(JobRequest::Posts {
        title: None,
        creator: None,
        posts: vec![SelectedPost {
            post,
            file_indexes: None,
        }],
        options: no_text(),
    });
    let mut job = None;
    for _ in 0..1200 {
        let j = env
            .core
            .engine
            .summaries()
            .into_iter()
            .find(|j| j.id == id)
            .unwrap();
        if j.status.finished() {
            job = Some(j);
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    let job = job.expect("finished within five minutes");
    assert_eq!(
        job.status,
        JobStatus::Done,
        "{:?}",
        env.core.engine.items(&id)
    );
    let saved = files_under(&env.out());
    println!("{saved:#?}");
    let png = saved
        .iter()
        .find(|p| p.to_string_lossy().ends_with(".png"))
        .unwrap_or_else(|| panic!("{saved:?}"));
    assert!(png.to_string_lossy().contains("仆人服装设计"));
    let bytes = std::fs::read(png).unwrap();
    assert_eq!(bytes.len(), 6_167_985);
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    // Nothing left behind: no encrypted part, no half-decrypted file.
    assert!(saved
        .iter()
        .all(|p| !p.to_string_lossy().ends_with(".part")));
    // To look at the picture: KEEP_MEGA_FILE=<path>.
    if let Ok(keep) = std::env::var("KEEP_MEGA_FILE") {
        std::fs::copy(png, keep).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_post_listed_twice_or_a_broken_entry_does_not_break_a_creator() {
    let env = env().await;
    let a = Fixture::new("a.png", 700, 61);
    let b = Fixture::new("b.png", 800, 62);
    let one = post("301", "One", &[&a]);
    let two = post("302", "Two", &[&b]);
    env.mount_creator(vec![one.clone(), two.clone()]).await;
    // The listing itself repeats a post and carries junk.
    Mock::given(method("GET"))
        .and(path("/api/v1/patreon/user/7/posts"))
        .and(query_param("o", "0"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            one,
            { "junk": true },
            two,
            one,
            { "id": "../../x", "user": "7", "service": "patreon" },
        ])))
        .with_priority(1)
        .mount(&env.server)
        .await;
    env.serve(&a).await;
    env.serve(&b).await;
    let id = env.core.engine.create(creator_request(no_text()));
    let job = env.wait(&id).await;
    assert_eq!(job.status, JobStatus::Done, "{job:?}");
    let saved = files_under(&env.out());
    assert_eq!(saved.len(), 2, "{saved:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_download_asked_for_at_once_from_many_places_is_queued_once() {
    let env = env().await;
    let a = Fixture::new("a.png", 500, 63);
    env.mount_creator(vec![post("303", "Race", &[&a])]).await;
    // A slow file keeps the first job running while the others arrive, so a
    // thread that starts late can't find it already finished and queue a new one.
    Mock::given(method("GET"))
        .and(path(a.data_path()))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(1500))
                .set_body_bytes(a.bytes.clone()),
        )
        .mount(&env.server)
        .await;
    let start = Arc::new(std::sync::Barrier::new(8));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let engine = Arc::clone(&env.core.engine);
            let start = Arc::clone(&start);
            std::thread::spawn(move || {
                start.wait();
                engine.create_checked(creator_request(no_text()))
            })
        })
        .collect();
    let results: Vec<(String, bool)> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert_eq!(
        results.iter().filter(|(_, dup)| !dup).count(),
        1,
        "{results:?}"
    );
    assert!(results.iter().all(|(id, _)| id == &results[0].0));
    env.wait(&results[0].0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn organizes_files_from_another_downloader_and_undoes_it() {
    use pawchive_downloader_lib::organize::{CreatorRef, Organizer, Phase};
    let env = env().await;
    let a = Fixture::new("forest.png", 900, 71);
    let b = Fixture::new("sea.png", 950, 72);
    env.mount_creator(vec![
        post("401", "Forest", &[&a]),
        post("402", "Sea", &[&b]),
    ])
    .await;
    // KemonoDownloader's layout, with a description next to the image.
    let old = env.dir.path().join("old/7_Aster Vale");
    for (folder, f) in [("401_Forest", &a), ("402_Sea", &b)] {
        std::fs::create_dir_all(old.join(folder)).unwrap();
        std::fs::write(old.join(folder).join(format!("1_{}", f.name)), &f.bytes).unwrap();
    }
    std::fs::write(old.join("401_Forest/description.txt"), "hi").unwrap();
    let source = Some(env.dir.path().join("old").to_string_lossy().into_owned());
    let core = &env.core;
    let wait = |phase: Phase| async move {
        for _ in 0..400 {
            let s = core.organizer.status(&core.data_dir);
            if s.phase == phase {
                return s;
            }
            assert!(
                !matches!(s.phase, Phase::Failed | Phase::Cancelled),
                "{s:?}"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!(
            "never {phase:?}: {:?}",
            core.organizer.status(&core.data_dir)
        );
    };

    let creators = vec![CreatorRef {
        service: "patreon".into(),
        id: "7".into(),
        name: String::new(),
    }];
    tokio::spawn(Organizer::start_scan(core, source.clone(), creators.clone()).unwrap());
    // A second scan while one runs is refused.
    assert!(Organizer::start_scan(core, source.clone(), creators.clone()).is_err());
    wait(Phase::Ready).await;
    let preview = core.organizer.preview().unwrap();
    assert_eq!(preview.moves.len(), 3, "{preview:#?}");
    assert_eq!(preview.unknown, 0);
    assert!(preview
        .moves
        .iter()
        .any(|m| m.companion && m.to.ends_with("description.txt")));

    tokio::spawn(Organizer::start_apply(core).unwrap());
    let done = wait(Phase::Done).await;
    assert_eq!(done.report.as_ref().unwrap().moved, 3);
    let moved = files_under(&env.out());
    assert_eq!(moved.len(), 3, "{moved:?}");
    assert!(moved.iter().any(|p| p.ends_with("01_forest.png")));
    // The old folders are gone, and the app knows the files now.
    assert!(!old.exists());
    assert!(core
        .store
        .path_of(&a.hash)
        .unwrap()
        .ends_with("01_forest.png"));
    assert_eq!(done.undo.as_ref().unwrap().files, 3);
    let posts = vec!["patreon:7:401".to_string(), "patreon:7:402".to_string()];
    assert_eq!(core.store.known_posts(&posts).len(), 2);

    // A second look finds everything in place.
    tokio::spawn(Organizer::start_scan(core, None, creators.clone()).unwrap());
    wait(Phase::Ready).await;
    let again = core.organizer.preview().unwrap();
    assert!(again.moves.is_empty(), "{again:#?}");
    assert_eq!(again.in_place, 2);

    tokio::spawn(Organizer::start_undo(core).unwrap());
    let undone = wait(Phase::Done).await;
    let report = undone.report.as_ref().unwrap();
    assert_eq!(report.moved, 3);
    assert!(report.undo && report.failed.is_empty());
    assert!(old.join("401_Forest/1_forest.png").exists());
    assert!(old.join("401_Forest/description.txt").exists());
    assert!(files_under(&env.out()).is_empty());
    assert!(undone.undo.is_none());
    // The app's records are as they were: it never had these files.
    assert_eq!(core.store.path_of(&a.hash), None);
    assert!(core.store.known_posts(&posts).is_empty());
}

/// Waits for the organizer to reach a phase.
async fn organizer_at(
    core: &pawchive_downloader_lib::core::Core,
    phase: pawchive_downloader_lib::organize::Phase,
) -> pawchive_downloader_lib::organize::Status {
    use pawchive_downloader_lib::organize::Phase;
    for _ in 0..400 {
        let s = core.organizer.status(&core.data_dir);
        if s.phase == phase {
            return s;
        }
        assert!(
            !matches!(s.phase, Phase::Failed | Phase::Cancelled),
            "{s:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!(
        "never {phase:?}: {:?}",
        core.organizer.status(&core.data_dir)
    );
}

/// Two posts' files in KemonoDownloader's layout under `old/`.
async fn old_layout(env: &Env) -> (Fixture, Fixture, PathBuf) {
    let a = Fixture::new("forest.png", 900, 71);
    let b = Fixture::new("sea.png", 950, 72);
    env.mount_creator(vec![
        post("401", "Forest", &[&a]),
        post("402", "Sea", &[&b]),
    ])
    .await;
    let old = env.dir.path().join("old/7_Aster Vale");
    for (folder, f) in [("401_Forest", &a), ("402_Sea", &b)] {
        std::fs::create_dir_all(old.join(folder)).unwrap();
        std::fs::write(old.join(folder).join(format!("1_{}", f.name)), &f.bytes).unwrap();
    }
    (a, b, old)
}

fn aster() -> Vec<pawchive_downloader_lib::organize::CreatorRef> {
    vec![pawchive_downloader_lib::organize::CreatorRef {
        service: "patreon".into(),
        id: "7".into(),
        name: String::new(),
    }]
}

/// A download folder brought from another device: once its files are
/// remembered, they are not fetched again.
#[tokio::test(flavor = "multi_thread")]
async fn files_brought_along_are_not_downloaded_again() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    let env = env().await;
    let a = Fixture::new("forest.png", 900, 71);
    let b = Fixture::new("sea.png", 950, 72);
    env.mount_creator(vec![
        post("401", "Forest", &[&a]),
        post("402", "Sea", &[&b]),
    ])
    .await;
    env.serve(&b).await;
    let core = &env.core;
    // Only one of the two was copied, under a name of its own.
    let there = env.out().join("kept/mine.png");
    std::fs::create_dir_all(there.parent().unwrap()).unwrap();
    std::fs::write(&there, &a.bytes).unwrap();
    tokio::spawn(Organizer::start_scan(core, None, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    tokio::spawn(Organizer::start_remember(core).unwrap());
    let done = organizer_at(core, Phase::Done).await;
    let remembered = done.report.unwrap().remembered;
    assert_eq!((remembered.files, remembered.posts), (1, 1));

    let creator = || JobRequest::Creator {
        service: "patreon".into(),
        creator_id: "7".into(),
        query: None,
        tag: None,
        post_ids: None,
        since: None,
        until: None,
        options: JobOverrides::default(),
    };
    let job = env.wait(&env.core.engine.create(creator())).await;
    assert_eq!(job.status, JobStatus::Done, "{job:?}");
    // The one that was there is skipped (the site never served it here).
    assert_eq!(job.stats.skipped, 1, "{job:?}");
    let pictures = |root: &Path| {
        let files = files_under(root);
        files
            .iter()
            .filter(|p| p.extension().is_some_and(|e| e == "png"))
            .count()
    };
    assert_eq!(pictures(&env.out()), 2);
    assert!(there.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_leaves_changed_files_and_can_be_tried_again() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    let env = env().await;
    let (_a, _b, old) = old_layout(&env).await;
    let core = &env.core;
    let source = Some(env.dir.path().join("old").to_string_lossy().into_owned());
    tokio::spawn(Organizer::start_scan(core, source, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    tokio::spawn(Organizer::start_apply(core).unwrap());
    organizer_at(core, Phase::Done).await;
    let moved = files_under(&env.out());
    let forest = moved.iter().find(|p| p.ends_with("01_forest.png")).unwrap();
    // Changed since: undo leaves it alone.
    std::fs::write(forest, b"edited").unwrap();
    // Something else is in the sea file's old place now.
    let sea_was = old.join("402_Sea/1_sea.png");
    std::fs::create_dir_all(sea_was.parent().unwrap()).unwrap();
    std::fs::write(&sea_was, b"new file").unwrap();

    tokio::spawn(Organizer::start_undo(core).unwrap());
    let first = organizer_at(core, Phase::Done).await;
    let report = first.report.unwrap();
    assert_eq!(report.moved, 0, "{report:?}");
    assert_eq!(report.failed.len(), 2);
    assert_eq!(std::fs::read(forest).unwrap(), b"edited");
    assert_eq!(std::fs::read(&sea_was).unwrap(), b"new file");
    // The sea file can still go back; the edited one is given up.
    assert_eq!(first.undo.unwrap().files, 1);

    std::fs::remove_file(&sea_was).unwrap();
    tokio::spawn(Organizer::start_undo(core).unwrap());
    let second = organizer_at(core, Phase::Done).await;
    assert_eq!(second.report.unwrap().moved, 1);
    assert!(sea_was.exists());
    assert!(second.undo.is_none());
    assert!(Organizer::start_undo(core).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_made_before_the_names_changed_is_not_carried_out() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    let env = env().await;
    let (_a, _b, old) = old_layout(&env).await;
    let core = &env.core;
    let source = Some(env.dir.path().join("old").to_string_lossy().into_owned());
    tokio::spawn(Organizer::start_scan(core, source, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    core.settings.write().file_template = "{filename}".into();
    assert_eq!(
        Organizer::start_apply(core).err().as_deref(),
        Some("stale-plan")
    );
    assert_eq!(core.organizer.status(&core.data_dir).phase, Phase::Idle);
    assert!(core.organizer.preview().is_none());
    assert!(old.join("401_Forest/1_forest.png").exists());
    assert!(files_under(&env.out()).is_empty());
    // Dropping a plan by hand works the same way.
    tokio::spawn(
        Organizer::start_scan(
            core,
            Some(env.dir.path().join("old").to_string_lossy().into_owned()),
            aster(),
        )
        .unwrap(),
    );
    organizer_at(core, Phase::Ready).await;
    core.organizer.cancel();
    assert!(core.organizer.preview().is_none());
    assert_eq!(
        Organizer::start_apply(core).err().as_deref(),
        Some("no-plan")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn names_holding_the_day_keep_each_files_own_day() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    let env = env().await;
    let (_a, _b, old) = old_layout(&env).await;
    core_template(&env.core, "{date}_{filename}");
    // Saved on 1 March 2024 (noon UTC, so that day or the next anywhere).
    let saved = std::time::UNIX_EPOCH + Duration::from_secs(1_709_294_400);
    for f in ["401_Forest/1_forest.png", "402_Sea/1_sea.png"] {
        std::fs::File::options()
            .write(true)
            .open(old.join(f))
            .unwrap()
            .set_modified(saved)
            .unwrap();
    }
    let core = &env.core;
    let source = Some(env.dir.path().join("old").to_string_lossy().into_owned());
    tokio::spawn(Organizer::start_scan(core, source, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    tokio::spawn(Organizer::start_apply(core).unwrap());
    organizer_at(core, Phase::Done).await;
    let moved = files_under(&env.out());
    assert_eq!(moved.len(), 2);
    for p in &moved {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("2024-03-0"), "{name}");
    }
    // A copy saved another day is a copy of a file in its place, not one
    // for that day's folder.
    let copy = env.dir.path().join("old/copies/forest.png");
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    std::fs::copy(
        moved
            .iter()
            .find(|p| p.to_string_lossy().ends_with("forest.png"))
            .unwrap(),
        &copy,
    )
    .unwrap();
    std::fs::File::options()
        .write(true)
        .open(&copy)
        .unwrap()
        .set_modified(saved + Duration::from_secs(9 * 86_400))
        .unwrap();
    tokio::spawn(
        Organizer::start_scan(
            core,
            Some(env.dir.path().join("old").to_string_lossy().into_owned()),
            aster(),
        )
        .unwrap(),
    );
    organizer_at(core, Phase::Ready).await;
    let copies = core.organizer.preview().unwrap();
    assert!(copies.moves.is_empty(), "{copies:#?}");
    std::fs::remove_file(&copy).unwrap();
    // The next day's look leaves them where they are.
    tokio::spawn(Organizer::start_scan(core, None, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    let again = core.organizer.preview().unwrap();
    assert!(again.moves.is_empty(), "{again:#?}");
    assert_eq!(again.in_place, 2);
    // A name holding another day (the download began days before the
    // file was saved) is the file's place too.
    for p in &moved {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        let other = format!("2023-12-31{}", &name["2024-03-01".len()..]);
        std::fs::rename(p, p.with_file_name(other)).unwrap();
    }
    tokio::spawn(Organizer::start_scan(core, None, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    let shifted = core.organizer.preview().unwrap();
    assert!(shifted.moves.is_empty(), "{shifted:#?}");
    assert_eq!(shifted.in_place, 2);
    // Another name is not.
    let first = files_under(&env.out())[0].clone();
    std::fs::rename(&first, first.with_file_name("2023-12-31_moved.png")).unwrap();
    tokio::spawn(Organizer::start_scan(core, None, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    let renamed = core.organizer.preview().unwrap();
    assert_eq!(renamed.moves.len(), 1, "{renamed:#?}");
    assert!(renamed.moves[0].to.contains("2024-03-0"), "{renamed:#?}");
}

fn core_template(core: &pawchive_downloader_lib::core::Core, template: &str) {
    core.settings.write().file_template = template.into();
}

#[tokio::test(flavor = "multi_thread")]
async fn finds_the_creators_of_folders_by_their_names() {
    use pawchive_downloader_lib::organize::Organizer;
    let env = env().await;
    Mock::given(method("GET"))
        .and(path("/api/v1/creators"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id": "7", "name": "Aster Vale", "service": "patreon", "favorited": 40, "updated": 1794960000},
            {"id": "8", "name": "Moss and Marrow", "service": "fanbox", "favorited": 90, "updated": 1794000000}
        ])))
        .mount(&env.server)
        .await;
    let root = env.dir.path().join("old");
    for rel in [
        "7_Aster Vale/401_Forest/1_a.png",
        "7_Aster Vale/402_Sea/1_b.png",
        "Pawchive/Moss and Marrow (fanbox)/2026-01-01 Hi [5]/01_c.png",
        "999_Nobody/1_x/d.png",
        "loose.txt",
    ] {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"x").unwrap();
    }
    let found = Organizer::find(&env.core, Some(root.to_string_lossy().into_owned()))
        .await
        .unwrap();
    assert_eq!(found.files, 5);
    let creators: Vec<(String, String, String, u32)> = found
        .creators
        .iter()
        .map(|c| (c.service.clone(), c.id.clone(), c.name.clone(), c.files))
        .collect();
    assert_eq!(
        creators,
        vec![
            ("patreon".into(), "7".into(), "Aster Vale".into(), 2),
            ("fanbox".into(), "8".into(), "Moss and Marrow".into(), 1),
        ]
    );
    assert_eq!(found.unmatched, vec!["999_Nobody".to_string()]);
}

/// Organizes the old layout once and returns where the forest and sea files
/// went.
async fn organized(env: &Env) -> (PathBuf, PathBuf) {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    let core = &env.core;
    let source = Some(env.dir.path().join("old").to_string_lossy().into_owned());
    tokio::spawn(Organizer::start_scan(core, source, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    tokio::spawn(Organizer::start_apply(core).unwrap());
    let done = organizer_at(core, Phase::Done).await;
    assert_eq!(done.report.unwrap().moved, 2);
    let moved = files_under(&env.out());
    let at = |name: &str| moved.iter().find(|p| p.ends_with(name)).unwrap().clone();
    (at("01_forest.png"), at("01_sea.png"))
}

/// Swaps two files' contents by renaming them.
fn trade(a: &Path, b: &Path) {
    let aside = a.with_extension("trading");
    std::fs::rename(a, &aside).unwrap();
    std::fs::rename(b, a).unwrap();
    std::fs::rename(&aside, b).unwrap();
}

fn names_under(dir: &Path) -> Vec<String> {
    files_under(dir)
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// Organizes the traded files back into their places.
async fn untrade(env: &Env, forest: &Path, sea: &Path) {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    let core = &env.core;
    trade(forest, sea);
    tokio::spawn(Organizer::start_scan(core, None, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    let preview = core.organizer.preview().unwrap();
    assert_eq!(preview.moves.len(), 2, "{preview:#?}");
    tokio::spawn(Organizer::start_apply(core).unwrap());
    let done = organizer_at(core, Phase::Done).await;
    let report = done.report.unwrap();
    assert_eq!(report.moved, 2, "{report:?}");
    assert!(report.failed.is_empty(), "{report:?}");
    assert_eq!(
        files_under(&env.out()).len(),
        2,
        "{:?}",
        names_under(&env.out())
    );
    assert_eq!(done.undo.unwrap().files, 2);
}

/// Where the last run stepped a file aside.
fn step_aside(core: &pawchive_downloader_lib::core::Core) -> PathBuf {
    let dir = core.data_dir.join("organize");
    let log = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
        .max()
        .unwrap();
    std::fs::read_to_string(log)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .find(|v| v["hop"] == true && v["back"] != true)
        .map(|v| PathBuf::from(v["to"].as_str().unwrap()))
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn files_trading_places_are_swapped_and_undone_after_a_failed_try() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    let env = env().await;
    let (a, b, _old) = old_layout(&env).await;
    let core = &env.core;
    let (forest, sea) = organized(&env).await;
    untrade(&env, &forest, &sea).await;
    assert_eq!(std::fs::read(&forest).unwrap(), a.bytes);
    assert_eq!(std::fs::read(&sea).unwrap(), b.bytes);

    // Something has the name a file stepped aside to: nothing moves, and
    // nothing is left half way.
    let aside = step_aside(core);
    std::fs::write(&aside, b"in the way").unwrap();
    tokio::spawn(Organizer::start_undo(core).unwrap());
    let first = organizer_at(core, Phase::Done).await;
    let report = first.report.unwrap();
    assert_eq!(report.moved, 0, "{report:?}");
    assert_eq!(report.failed.len(), 2, "{report:?}");
    assert_eq!(std::fs::read(&forest).unwrap(), a.bytes);
    assert_eq!(std::fs::read(&sea).unwrap(), b.bytes);
    assert_eq!(first.undo.unwrap().files, 2);

    // Once it is free, the whole run goes back, step aside included.
    std::fs::remove_file(&aside).unwrap();
    tokio::spawn(Organizer::start_undo(core).unwrap());
    let second = organizer_at(core, Phase::Done).await;
    let report = second.report.unwrap();
    assert_eq!(report.moved, 2, "{report:?}");
    assert!(report.failed.is_empty(), "{report:?}");
    assert_eq!(std::fs::read(&forest).unwrap(), b.bytes);
    assert_eq!(std::fs::read(&sea).unwrap(), a.bytes);
    assert_eq!(
        files_under(&env.out()).len(),
        2,
        "{:?}",
        names_under(&env.out())
    );
    // The run before is next.
    assert_eq!(second.undo.unwrap().files, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn undoing_a_swap_with_a_changed_file_leaves_nothing_half_way() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    let env = env().await;
    let (_a, b, _old) = old_layout(&env).await;
    let core = &env.core;
    let (forest, sea) = organized(&env).await;
    untrade(&env, &forest, &sea).await;
    std::fs::write(&forest, b"edited").unwrap();
    tokio::spawn(Organizer::start_undo(core).unwrap());
    let done = organizer_at(core, Phase::Done).await;
    let report = done.report.unwrap();
    assert_eq!(report.moved, 0, "{report:?}");
    assert_eq!(report.failed.len(), 2, "{report:?}");
    assert_eq!(std::fs::read(&forest).unwrap(), b"edited");
    assert_eq!(std::fs::read(&sea).unwrap(), b.bytes);
    assert_eq!(
        files_under(&env.out()).len(),
        2,
        "{:?}",
        names_under(&env.out())
    );
    // The edited file is given up; the other one still waits for its name.
    assert_eq!(done.undo.unwrap().files, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_stepped_aside_goes_back_when_the_swap_fails() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    // Either file changes after the look: the one stepped aside, or the
    // one meant to take its name.
    for changed_forest in [true, false] {
        let env = env().await;
        let (a, b, _old) = old_layout(&env).await;
        let core = &env.core;
        let (forest, sea) = organized(&env).await;
        let logs = || {
            std::fs::read_dir(core.data_dir.join("organize"))
                .unwrap()
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
                .count()
        };
        let runs = logs();
        trade(&forest, &sea);
        tokio::spawn(Organizer::start_scan(core, None, aster()).unwrap());
        organizer_at(core, Phase::Ready).await;
        let changed = if changed_forest { &forest } else { &sea };
        std::fs::write(changed, b"changed since").unwrap();
        tokio::spawn(Organizer::start_apply(core).unwrap());
        let done = organizer_at(core, Phase::Done).await;
        let report = done.report.unwrap();
        assert_eq!(report.moved, 0, "{report:?}");
        assert_eq!(report.failed.len(), 2, "{report:?}");
        // Nothing is left under a name of the app's own.
        let (at_forest, at_sea) = if changed_forest {
            (b"changed since".to_vec(), a.bytes.clone())
        } else {
            (b.bytes.clone(), b"changed since".to_vec())
        };
        assert_eq!(std::fs::read(&forest).unwrap(), at_forest);
        assert_eq!(std::fs::read(&sea).unwrap(), at_sea);
        assert_eq!(
            files_under(&env.out()).len(),
            2,
            "{:?}",
            names_under(&env.out())
        );
        // A run that changed nothing leaves no log; the one before can
        // still be undone.
        assert_eq!(logs(), runs);
        assert_eq!(done.undo.unwrap().files, 2);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_removes_only_the_folders_the_run_made() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    let env = env().await;
    let (_a, _b, old) = old_layout(&env).await;
    let core = &env.core;
    let keep = env.out().join("keep");
    std::fs::create_dir_all(&keep).unwrap();
    let (forest, _sea) = organized(&env).await;
    // No download may start while files move; afterwards they may again.
    assert_eq!(core.engine.hold(), None);
    let creator = env.out().join(
        forest
            .strip_prefix(env.out())
            .unwrap()
            .components()
            .next()
            .unwrap(),
    );
    let undoing = Organizer::start_undo(core).unwrap();
    assert_eq!(
        core.engine.hold(),
        Some(pawchive_downloader_lib::jobs::engine::Hold::Organizing)
    );
    // A second click meanwhile changes nothing.
    assert_eq!(Organizer::start_undo(core).err().as_deref(), Some("busy"));
    assert_eq!(Organizer::start_apply(core).err().as_deref(), Some("busy"));
    assert_eq!(
        core.engine.hold(),
        Some(pawchive_downloader_lib::jobs::engine::Hold::Organizing)
    );
    tokio::spawn(undoing);
    organizer_at(core, Phase::Done).await;
    assert_eq!(core.engine.hold(), None);
    assert!(keep.is_dir());
    assert!(!creator.exists());
    assert!(old.join("401_Forest/1_forest.png").exists());

    // A folder there before the run stays, empty or not.
    std::fs::create_dir_all(&creator).unwrap();
    organized(&env).await;
    tokio::spawn(Organizer::start_undo(core).unwrap());
    organizer_at(core, Phase::Done).await;
    assert!(creator.is_dir());
    assert_eq!(std::fs::read_dir(&creator).unwrap().count(), 0);
    assert!(keep.is_dir());
}

#[tokio::test(flavor = "multi_thread")]
async fn files_are_not_moved_while_downloads_run() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    let env = env().await;
    let (_a, _b, old) = old_layout(&env).await;
    let core = &env.core;
    let source = Some(env.dir.path().join("old").to_string_lossy().into_owned());
    tokio::spawn(Organizer::start_scan(core, source, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    // A download comes in after the look.
    let id = core.engine.create(JobRequest::Creator {
        service: "patreon".into(),
        creator_id: "7".into(),
        query: None,
        tag: None,
        post_ids: None,
        since: None,
        until: None,
        options: JobOverrides::default(),
    });
    core.engine.act(&id, JobAction::Pause);
    core.engine.act(&id, JobAction::Resume);
    assert_eq!(
        Organizer::start_apply(core).err().as_deref(),
        Some("downloads-running")
    );
    // Nothing held, nothing moved, and the plan is still there.
    assert_eq!(core.engine.hold(), None);
    assert!(old.join("401_Forest/1_forest.png").exists());
    assert!(core.organizer.preview().is_some());
    env.wait(&id).await;
    tokio::spawn(Organizer::start_apply(core).unwrap());
    organizer_at(core, Phase::Done).await;
    assert_eq!(core.engine.hold(), None);
}

/// Three posts' files, organized, then turned round so each is in the
/// next one's place: a circle of three for the organizer.
async fn three_in_a_circle(env: &Env) -> (Vec<Fixture>, Vec<PathBuf>) {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    let files = vec![
        Fixture::new("forest.png", 900, 71),
        Fixture::new("sea.png", 950, 72),
        Fixture::new("hill.png", 990, 73),
    ];
    env.mount_creator(vec![
        post("401", "Forest", &[&files[0]]),
        post("402", "Sea", &[&files[1]]),
        post("403", "Hill", &[&files[2]]),
    ])
    .await;
    let old = env.dir.path().join("old/7_Aster Vale");
    for (n, f) in files.iter().enumerate() {
        let dir = old.join(format!("40{}_{}", n + 1, f.name));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(&f.name), &f.bytes).unwrap();
    }
    let core = &env.core;
    let source = Some(env.dir.path().join("old").to_string_lossy().into_owned());
    tokio::spawn(Organizer::start_scan(core, source, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    tokio::spawn(Organizer::start_apply(core).unwrap());
    organizer_at(core, Phase::Done).await;
    let moved = files_under(&env.out());
    let places: Vec<PathBuf> = files
        .iter()
        .map(|f| {
            moved
                .iter()
                .find(|p| p.to_string_lossy().ends_with(&f.name))
                .unwrap()
                .clone()
        })
        .collect();
    // 0 -> 1's place, 1 -> 2's, 2 -> 0's.
    let aside: Vec<PathBuf> = places.iter().map(|p| p.with_extension("turning")).collect();
    for (p, a) in places.iter().zip(&aside) {
        std::fs::rename(p, a).unwrap();
    }
    for n in 0..3 {
        std::fs::rename(&aside[n], &places[(n + 1) % 3]).unwrap();
    }
    (files, places)
}

/// Every file under the folder: none under a name of the organizer's own,
/// and the contents there.
fn contents_under(dir: &Path) -> Vec<Vec<u8>> {
    let all = files_under(dir);
    assert!(
        all.iter()
            .all(|p| !p.to_string_lossy().contains("organize")),
        "{all:?}"
    );
    let mut out: Vec<Vec<u8>> = all.iter().map(|p| std::fs::read(p).unwrap()).collect();
    out.sort();
    out
}

#[tokio::test(flavor = "multi_thread")]
async fn a_circle_of_three_with_a_file_that_fails_leaves_nothing_aside() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    for victim in 0..3 {
        let env = env().await;
        let (files, places) = three_in_a_circle(&env).await;
        let core = &env.core;
        tokio::spawn(Organizer::start_scan(core, None, aster()).unwrap());
        organizer_at(core, Phase::Ready).await;
        let preview = core.organizer.preview().unwrap();
        assert_eq!(preview.moves.len(), 3, "{preview:#?}");
        // One file changes after the look.
        std::fs::write(&places[(victim + 1) % 3], b"changed since").unwrap();
        tokio::spawn(Organizer::start_apply(core).unwrap());
        let done = organizer_at(core, Phase::Done).await;
        let report = done.report.unwrap();
        assert!(!report.failed.is_empty(), "{report:?}");
        let mut want: Vec<Vec<u8>> = files
            .iter()
            .enumerate()
            .filter(|(n, _)| *n != victim)
            .map(|(_, f)| f.bytes.clone())
            .collect();
        want.push(b"changed since".to_vec());
        want.sort();
        assert_eq!(
            contents_under(&env.out()),
            want,
            "victim {victim}: {report:?}"
        );
        // Whatever moved can be undone, and that too leaves nothing aside.
        if let Some(undo) = done.undo {
            assert!(undo.files > 0);
            tokio::spawn(Organizer::start_undo(core).unwrap());
            organizer_at(core, Phase::Done).await;
            assert_eq!(contents_under(&env.out()), want, "victim {victim}");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn undoing_a_circle_of_three_with_a_changed_file_leaves_nothing_aside() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    for victim in 0..3 {
        let env = env().await;
        let (files, places) = three_in_a_circle(&env).await;
        let core = &env.core;
        tokio::spawn(Organizer::start_scan(core, None, aster()).unwrap());
        organizer_at(core, Phase::Ready).await;
        tokio::spawn(Organizer::start_apply(core).unwrap());
        let done = organizer_at(core, Phase::Done).await;
        assert_eq!(done.report.unwrap().moved, 3);
        for (f, p) in files.iter().zip(&places) {
            assert_eq!(std::fs::read(p).unwrap(), f.bytes);
        }
        std::fs::write(&places[victim], b"edited").unwrap();
        let mut want: Vec<Vec<u8>> = files
            .iter()
            .enumerate()
            .filter(|(n, _)| *n != victim)
            .map(|(_, f)| f.bytes.clone())
            .collect();
        want.push(b"edited".to_vec());
        want.sort();
        // Undo, and once more if it says it can.
        for _ in 0..2 {
            let Ok(undoing) = Organizer::start_undo(core) else {
                break;
            };
            tokio::spawn(undoing);
            organizer_at(core, Phase::Done).await;
            assert_eq!(contents_under(&env.out()), want, "victim {victim}");
        }
    }
}

/// Many files at once (ORGANIZE_STRESS_FILES, 20 000 by default): how long
/// each step takes, and that everything still adds up. Not run by default.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn organizes_a_big_library() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    use std::time::Instant;
    let total: usize = std::env::var("ORGANIZE_STRESS_FILES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20_000);
    let per_post = 5;
    let env = env().await;
    let files: Vec<Fixture> = (0..total)
        .map(|n| {
            let bytes = format!("content of file {n} {}", "x".repeat(n % 97)).into_bytes();
            Fixture {
                hash: sha(&bytes),
                bytes,
                name: format!("image_{n}.png"),
            }
        })
        .collect();
    let posts: Vec<Value> = files
        .chunks(per_post)
        .enumerate()
        .map(|(p, chunk)| {
            let refs: Vec<&Fixture> = chunk.iter().collect();
            let mut v = post(&format!("{}", 10_000 + p), &format!("Post {p}"), &refs);
            v["published"] = json!(format!("2025-{:02}-{:02}T10:00:00", p % 12 + 1, p % 28 + 1));
            v
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/api/v1/patreon/user/7/profile"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"id": "7", "name": "Aster Vale", "service": "patreon"})),
        )
        .mount(&env.server)
        .await;
    for (page, chunk) in posts.chunks(50).enumerate() {
        Mock::given(method("GET"))
            .and(path("/api/v1/patreon/user/7/posts"))
            .and(query_param("o", (page * 50).to_string()))
            .respond_with(ResponseTemplate::new(200).set_body_json(Value::Array(chunk.to_vec())))
            .mount(&env.server)
            .await;
    }
    // The page after the last, empty.
    Mock::given(method("GET"))
        .and(path("/api/v1/patreon/user/7/posts"))
        .and(query_param(
            "o",
            (posts.len().div_ceil(50) * 50).to_string(),
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([])))
        .mount(&env.server)
        .await;
    let old = env.dir.path().join("old/7_Aster Vale");
    for (p, chunk) in files.chunks(per_post).enumerate() {
        let dir = old.join(format!("{}_Post {p}", 10_000 + p));
        std::fs::create_dir_all(&dir).unwrap();
        for (n, f) in chunk.iter().enumerate() {
            std::fs::write(dir.join(format!("{}_{}", n + 1, f.name)), &f.bytes).unwrap();
        }
        if p % 10 == 0 {
            std::fs::write(dir.join("description.txt"), format!("post {p}")).unwrap();
        }
    }
    let notes = posts.len().div_ceil(10);
    let core = &env.core;
    let source = Some(env.dir.path().join("old").to_string_lossy().into_owned());

    let t = Instant::now();
    tokio::spawn(Organizer::start_scan(core, source.clone(), aster()).unwrap());
    wait_long(core, Phase::Ready).await;
    let preview = core.organizer.preview().unwrap();
    let json = serde_json::to_string(&preview).unwrap();
    eprintln!(
        "scan: {:?}, {} moves, preview {} KB",
        t.elapsed(),
        preview.moves.len(),
        json.len() / 1024
    );
    assert_eq!(preview.moves.len(), total + notes);

    let t = Instant::now();
    tokio::spawn(Organizer::start_apply(core).unwrap());
    let done = wait_long(core, Phase::Done).await;
    eprintln!("apply: {:?}", t.elapsed());
    let report = done.report.unwrap();
    assert_eq!(
        report.moved as usize,
        total + notes,
        "{:?}",
        &report.failed[..report.failed.len().min(5)]
    );
    assert_eq!(done.undo.unwrap().files as usize, total + notes);
    assert!(!old.exists());

    let t = Instant::now();
    for _ in 0..100 {
        core.organizer.status(&core.data_dir);
    }
    eprintln!("100 status polls: {:?}", t.elapsed());
    assert!(t.elapsed() < Duration::from_secs(2));

    let t = Instant::now();
    tokio::spawn(Organizer::start_scan(core, None, aster()).unwrap());
    wait_long(core, Phase::Ready).await;
    let again = core.organizer.preview().unwrap();
    eprintln!("second scan: {:?}", t.elapsed());
    assert!(again.moves.is_empty(), "{} moves", again.moves.len());
    assert_eq!(again.in_place as usize, total);

    let t = Instant::now();
    tokio::spawn(Organizer::start_undo(core).unwrap());
    let undone = wait_long(core, Phase::Done).await;
    eprintln!("undo: {:?}", t.elapsed());
    let report = undone.report.unwrap();
    assert_eq!(report.moved as usize, total + notes);
    assert!(report.failed.is_empty());
    assert!(files_under(&env.out()).is_empty());
    assert_eq!(files_under(&old).len(), total + notes);
}

/// Waits for the organizer to reach a phase, for as long as it takes.
async fn wait_long(
    core: &pawchive_downloader_lib::core::Core,
    phase: pawchive_downloader_lib::organize::Phase,
) -> pawchive_downloader_lib::organize::Status {
    use pawchive_downloader_lib::organize::Phase;
    loop {
        let s = core.organizer.status(&core.data_dir);
        if s.phase == phase {
            return s;
        }
        assert!(
            !matches!(s.phase, Phase::Failed | Phase::Cancelled),
            "{s:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_cut_short_by_closing_the_app_can_be_undone() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    let env = env().await;
    let (a, b, _old) = old_layout(&env).await;
    let core = &env.core;
    let (forest, sea) = organized(&env).await;
    // The app closed just after it stepped a file aside to swap two: the
    // file is under the app's own name, and the log says so.
    let aside = PathBuf::from(format!("{}.organize-swap", forest.display()));
    std::fs::rename(&forest, &aside).unwrap();
    let meta = std::fs::metadata(&aside).unwrap();
    let modified = meta
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let log = core.data_dir.join("organize").join(format!(
        "{}.jsonl",
        chrono::Utc::now().timestamp_millis() + 1000
    ));
    let lines = [
        json!({"roots": [env.out()]}),
        json!({"from": forest, "to": aside, "hop": true, "size": meta.len(), "modified": modified}),
    ];
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(&log, text).unwrap();
    // A copy to another drive was cut short too.
    let part = sea.with_file_name("01_sea.png.organize.part");
    std::fs::write(&part, b"half").unwrap();

    let status = core.organizer.status(&core.data_dir);
    assert_eq!(status.undo.unwrap().files, 1);
    tokio::spawn(Organizer::start_undo(core).unwrap());
    let done = organizer_at(core, Phase::Done).await;
    assert_eq!(done.report.unwrap().moved, 1);
    assert_eq!(std::fs::read(&forest).unwrap(), a.bytes);
    assert!(!aside.exists());
    // The run before is next, and a new run clears the half copy away.
    assert_eq!(done.undo.unwrap().files, 2);
    std::fs::remove_file(&sea).unwrap();
    std::fs::create_dir_all(env.dir.path().join("old")).unwrap();
    std::fs::write(env.dir.path().join("old/sea.png"), &b.bytes).unwrap();
    let source = Some(env.dir.path().join("old").to_string_lossy().into_owned());
    tokio::spawn(Organizer::start_scan(core, source, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    tokio::spawn(Organizer::start_apply(core).unwrap());
    organizer_at(core, Phase::Done).await;
    assert!(!part.exists());
    assert_eq!(std::fs::read(&sea).unwrap(), b.bytes);
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_around_or_inside_the_download_folder_are_organized() {
    use pawchive_downloader_lib::organize::{Organizer, Phase};
    // Around: the folder holds the download folder (and the app's data).
    let env = env().await;
    let (a, b, _old) = old_layout(&env).await;
    let core = &env.core;
    let around = Some(env.dir.path().to_string_lossy().into_owned());
    tokio::spawn(Organizer::start_scan(core, around.clone(), aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    let preview = core.organizer.preview().unwrap();
    assert_eq!(preview.moves.len(), 2, "{preview:#?}");
    assert!(preview.moves.iter().all(|m| !m.from.contains("organize")));
    tokio::spawn(Organizer::start_apply(core).unwrap());
    organizer_at(core, Phase::Done).await;
    tokio::spawn(Organizer::start_scan(core, around, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    let again = core.organizer.preview().unwrap();
    assert!(again.moves.is_empty(), "{again:#?}");
    assert_eq!(again.in_place, 2);
    assert_eq!(
        contents_under(&env.out()),
        vec![a.bytes.clone(), b.bytes.clone()]
    );

    // Inside: an old folder kept within the download folder.
    let env = env_fresh().await;
    let (a, b, old) = old_layout(&env).await;
    let inside = env.out().join("from the old app");
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::rename(old.parent().unwrap(), inside.join("old")).unwrap();
    let core = &env.core;
    let source = Some(inside.to_string_lossy().into_owned());
    tokio::spawn(Organizer::start_scan(core, source, aster()).unwrap());
    organizer_at(core, Phase::Ready).await;
    assert_eq!(core.organizer.preview().unwrap().moves.len(), 2);
    tokio::spawn(Organizer::start_apply(core).unwrap());
    organizer_at(core, Phase::Done).await;
    assert_eq!(contents_under(&env.out()), vec![a.bytes, b.bytes]);
    // The folder asked for stays; what it held is gone.
    assert!(inside.is_dir());
    assert_eq!(std::fs::read_dir(&inside).unwrap().count(), 0);
}

/// A new test setup, for a test whose `env` names one already.
async fn env_fresh() -> Env {
    env().await
}

// ------------------------------------------------------------- 2.5.0

fn older_options() -> JobOverrides {
    JobOverrides {
        save_older: Some(true),
        ..Default::default()
    }
}

/// The names under the download folder, with `/` between folders.
fn saved_names(env: &Env) -> Vec<String> {
    let out = env.out();
    let mut names: Vec<String> = files_under(&out)
        .iter()
        .map(|p| {
            p.strip_prefix(&out)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    names.sort();
    names
}

fn date_of(path: &Path) -> i64 {
    let at = std::fs::metadata(path).unwrap().modified().unwrap();
    at.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tag_downloads_only_the_posts_with_it() {
    let env = env().await;
    let tagged = |id: &str, tags: Value| {
        let mut p = post(id, id, &[]);
        p["tags"] = tags;
        p
    };
    // This site does not know the parameter and sends every post.
    env.mount_creator(vec![
        tagged("101", json!(["Fan Art", "wip"])),
        tagged("102", json!(["wip"])),
        tagged("103", json!(["fan art"])),
    ])
    .await;
    let with_tag = |tag: &str| {
        let mut request = creator_request(JobOverrides::default());
        if let JobRequest::Creator { tag: t, .. } = &mut request {
            *t = Some(tag.into());
        }
        env.core.engine.create(request)
    };
    let job = env.wait(&with_tag("fan art")).await;
    assert_eq!((job.status, job.post_count), (JobStatus::Done, 2));
    assert_eq!(job.subtitle, "#fan art");
    assert_eq!(saved_names(&env).len(), 2);
    let asked = env.server.received_requests().await.unwrap();
    assert!(asked
        .iter()
        .any(|r| r.url.query() == Some("o=0&tag=fan%20art")));
    // Nothing has this tag.
    assert_eq!(env.wait(&with_tag("cat")).await.status, JobStatus::Failed);

    // A listing without tags: each post is read to find out.
    env.server.reset().await;
    Mock::given(path("/api/v1/patreon/user/7/profile"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&env.server)
        .await;
    let posts = [
        ("201", json!(["cat"])),
        ("202", json!(["dog"])),
        ("203", json!(null)),
    ];
    let listed = posts.iter().map(|(id, _)| tagged(id, json!(null)));
    Mock::given(path("/api/v1/patreon/user/7/posts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(listed.collect::<Vec<_>>()))
        .mount(&env.server)
        .await;
    for (id, tags) in posts {
        Mock::given(path(format!("/api/v1/patreon/user/7/post/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(tagged(id, tags)))
            .mount(&env.server)
            .await;
    }
    env.core.settings.write().save_content = ContentFormat::Txt;
    let job = env.wait(&with_tag("Cat")).await;
    assert_eq!((job.status, job.post_count), (JobStatus::Done, 1));

    // A post that is gone is left out. One that cannot be read now may have
    // the tag: that is an error, never a guess.
    env.server.reset().await;
    Mock::given(path("/api/v1/patreon/user/7/profile"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&env.server)
        .await;
    let list = json!([tagged("201", json!(null)), tagged("204", json!(null))]);
    Mock::given(path("/api/v1/patreon/user/7/posts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(list))
        .mount(&env.server)
        .await;
    Mock::given(path("/api/v1/patreon/user/7/post/201"))
        .respond_with(ResponseTemplate::new(200).set_body_json(tagged("201", json!(["cat"]))))
        .mount(&env.server)
        .await;
    let job = env.wait(&with_tag("cat")).await;
    assert_eq!((job.status, job.post_count), (JobStatus::Done, 1));
    Mock::given(path("/api/v1/patreon/user/7/post/204"))
        .respond_with(ResponseTemplate::new(403))
        .with_priority(1)
        .mount(&env.server)
        .await;
    let job = env.wait(&with_tag("cat")).await;
    assert_eq!(job.post_count, 1);
    assert!(job.error.is_some(), "{job:?}");
}

/// A site that ignores the tag can send a page without a single post that has
/// it: the scan goes on, also with a date to stop at.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_without_the_tag_does_not_end_the_search() {
    let env = env().await;
    let page = |from: u32, tag: &str| -> Vec<Value> {
        (from..from + 50)
            .map(|id| {
                let mut p = post(&id.to_string(), "T", &[]);
                // (Written like this in Pawchive's lists.)
                p["tags"] = json!(format!("{{\"{tag}\",other}}"));
                p
            })
            .collect()
    };
    Mock::given(path("/api/v1/patreon/user/7/profile"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&env.server)
        .await;
    for (offset, posts) in [
        ("0", page(500, "dog")),
        ("50", page(400, "cat")[..3].to_vec()),
    ] {
        Mock::given(path("/api/v1/patreon/user/7/posts"))
            .and(query_param("o", offset))
            .respond_with(ResponseTemplate::new(200).set_body_json(posts))
            .mount(&env.server)
            .await;
    }
    let mut request = creator_request(no_text());
    if let JobRequest::Creator { tag, since, .. } = &mut request {
        *tag = Some("cat".into());
        *since = Some("2020-01-01T00:00:00".into());
    }
    let id = env.core.engine.create(request);
    assert_eq!(env.wait(&id).await.post_count, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_of_an_unwanted_size_are_left_out() {
    let env = env().await;
    let small = Fixture::new("small.png", 900, 1);
    let right = Fixture::new("right.png", 3000, 2);
    let large = Fixture::new("large.png", 9000, 3);
    let all = [&small, &right, &large];
    env.mount_creator(vec![
        post("101", "Sizes", &all),
        post("102", "Small", &[&small]),
    ])
    .await;
    for f in all {
        env.serve(f).await;
    }
    let options = |mode| JobOverrides {
        mode: Some(mode),
        skip_downloaded: Some(false),
        filter: Some(pawchive_downloader_lib::jobs::filter::PostFilter {
            min_size_kb: 1,
            max_size_kb: 5,
            ..Default::default()
        }),
        ..Default::default()
    };
    let create = |id: &str, mode| env.core.engine.create(refs_request(id, options(mode)));
    let id = create("101", DownloadMode::Individual);
    let job = env.wait(&id).await;
    assert_eq!(
        (job.status, job.stats.done, job.stats.skipped),
        (JobStatus::Done, 2, 2)
    );
    let names = saved_names(&env);
    assert!(
        names.iter().any(|n| n.ends_with("02_right.png")),
        "{names:?}"
    );
    // Not even a part of the others.
    assert_eq!(names.len(), 2, "{names:?}");

    // In an archive they are not missing, just not in it.
    let job = env.wait(&create("101", DownloadMode::Zip)).await;
    assert_eq!(
        (job.status, job.stats.done),
        (JobStatus::Done, 1),
        "{job:?}"
    );
    let archive = files_under(&env.out());
    let archive = archive
        .iter()
        .find(|p| p.extension().unwrap() == "zip")
        .unwrap();
    let zip = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
    assert_eq!(zip.len(), 2);
    // What an archive lacks for its size is not "there already".
    let job = env.wait(&create("101", DownloadMode::Zip)).await;
    assert_eq!((job.status, job.stats.skipped), (JobStatus::Done, 1));
    let items = env.core.engine.job(&job.id).unwrap().items;
    assert_eq!(items[0].skip_reason, Some(SkipReason::Size));
    // Without a file or a text left there is no archive.
    let mut only_files = options(DownloadMode::Zip);
    only_files.save_content = Some(ContentFormat::None);
    let id = env.core.engine.create(refs_request("102", only_files));
    let job = env.wait(&id).await;
    assert_eq!(
        (job.status, job.stats.skipped),
        (JobStatus::Done, 1),
        "{job:?}"
    );
    let zips = saved_names(&env)
        .iter()
        .filter(|n| n.ends_with(".zip"))
        .count();
    assert_eq!(zips, 1);
    // A text is saved also when no file is.
    let job = env.wait(&create("102", DownloadMode::Zip)).await;
    assert_eq!((job.status, job.stats.done), (JobStatus::Done, 1));

    // Files picked by hand are wanted at any size.
    let full: Value = post("102", "Small", &[&small]);
    let picked = serde_json::from_value(full).unwrap();
    let picked = pawchive_downloader_lib::pawchive::normalize::normalize_post(picked);
    let id = env.core.engine.create(JobRequest::Posts {
        title: None,
        creator: None,
        posts: vec![pawchive_downloader_lib::jobs::model::SelectedPost {
            post: picked,
            file_indexes: Some(vec![1]),
        }],
        options: options(DownloadMode::Individual),
    });
    env.wait(&id).await;
    assert!(saved_names(&env)
        .iter()
        .any(|n| n.ends_with("01_small.png")));
}

#[tokio::test(flavor = "multi_thread")]
async fn files_get_the_date_of_their_post_when_asked() {
    let env = env().await;
    let a = Fixture::new("a.png", 300, 1);
    env.mount_creator(vec![post("101", "Dated", &[&a])]).await;
    env.serve(&a).await;
    let run = |mode| {
        env.core.engine.create(refs_request(
            "101",
            JobOverrides {
                mode: Some(mode),
                skip_downloaded: Some(false),
                ..Default::default()
            },
        ))
    };
    // 2026-05-01T10:00:00, the site's times being UTC.
    let posted = 1_777_629_600;
    env.wait(&run(DownloadMode::Individual)).await;
    for file in files_under(&env.out()) {
        assert!(date_of(&file) > posted + 1000);
        std::fs::remove_file(file).unwrap();
    }
    env.core.settings.write().post_dates = true;
    env.wait(&run(DownloadMode::Individual)).await;
    env.wait(&run(DownloadMode::Zip)).await;
    let files = files_under(&env.out());
    assert_eq!(files.len(), 3);
    for file in files {
        assert_eq!(date_of(&file), posted, "{}", file.display());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn older_versions_bring_what_an_edit_took_away() {
    let env = env().await;
    let kept = Fixture::new("kept.png", 300, 1);
    let gone = Fixture::new("gone.png", 400, 2);
    let first = Fixture::new("gone.png", 500, 3);
    for f in [&kept, &gone, &first] {
        env.serve(f).await;
    }
    let mut now = post("101", "Now", &[&kept]);
    now["edited"] = json!("2026-06-01T00:00:00");
    let never_edited = {
        let mut p = post("102", "Never edited", &[&kept]);
        p["edited"] = p["published"].clone();
        p
    };
    env.mount_creator(vec![now, never_edited]).await;
    let version = |id: Value, edited: &str, title: &str, files: &[&Fixture]| {
        let mut p = post("101", title, files);
        p["edited"] = json!(edited);
        p["revision_id"] = id;
        p
    };
    let older = json!([
        // The same text as now, and a file that is gone since.
        version(json!(12), "2026-05-20T00:00:00", "Now", &[&kept, &gone]),
        version(json!("11"), "2026-05-10T00:00:00", "First", &[&gone, &first]),
        { "id": "101", "user": "7", "service": "patreon", "title": "no number" },
        { "revision_id": "../x", "id": "101", "user": "7", "service": "patreon" },
        { "revision_id": 5 },
        { "revision_id": null, "id": "101", "user": "7", "service": "patreon" },
    ]);
    Mock::given(path("/api/v1/patreon/user/7/post/101/revisions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(older))
        .mount(&env.server)
        .await;
    let run = |id: &str, options| env.core.engine.create(refs_request(id, options));
    let id = run("101", older_options());
    let job = env.wait(&id).await;
    assert_eq!(
        job.status,
        JobStatus::Done,
        "{:?}",
        env.core.engine.items(&id)
    );
    let base = "/2026-05-01 Now [101]";
    let names = saved_names(&env);
    let tails: Vec<&str> = names
        .iter()
        .map(|n| n.split_once(base).expect(n).1)
        .collect();
    assert_eq!(
        tails,
        [
            "/01_kept.png",
            "/Older versions/2026-05-10 (11)/02_gone.png",
            "/Older versions/2026-05-10 (11)/content.txt",
            "/Older versions/2026-05-20 (12)/02_gone.png",
            "/Older versions/versions.txt",
            "/content.txt",
        ]
    );
    let read = |tail: &str| {
        let at = names.iter().find(|n| n.ends_with(tail)).unwrap();
        std::fs::read(env.out().join(at)).unwrap()
    };
    assert_eq!(read("(11)/02_gone.png"), first.bytes);
    assert_eq!(read("(12)/02_gone.png"), gone.bytes);
    let list = String::from_utf8(read("versions.txt")).unwrap();
    assert!(list.contains("Older versions of this post: 2"), "{list}");
    assert!(
        list.contains("- gone.png (also in a newer version)"),
        "{list}"
    );

    // Again, there is nothing new to add.
    let job = env.wait(&run("101", older_options())).await;
    assert_eq!((job.status, job.stats.failed), (JobStatus::Done, 0));
    assert_eq!(saved_names(&env), names);

    // The site is not even asked about a post never edited, and one without
    // older versions is no failure.
    let job = env.wait(&run("102", older_options())).await;
    assert_eq!(job.status, JobStatus::Done);
    let asked = env.server.received_requests().await.unwrap();
    let asked = |id: &str| {
        let end = format!("/post/{id}/revisions");
        asked
            .iter()
            .filter(|r| r.url.path().ends_with(&end))
            .count()
    };
    assert_eq!((asked("101"), asked("102")), (2, 0));
}

/// The site can have a file only as a preview now, and in full in an older
/// version: seen on Pawchive, under the same checksum.
#[tokio::test(flavor = "multi_thread")]
async fn an_older_version_brings_the_full_file_of_a_preview() {
    let env = env().await;
    let full = Fixture::new("full.png", 900, 1);
    env.serve(&full).await;
    let mut now = post("101", "Now", &[&full]);
    now["file"]["preview_only"] = json!(true);
    env.mount_creator(vec![now.clone()]).await;
    let old = |id: u32, preview: bool| {
        let mut p = post("101", "Now", &[&full]);
        p["revision_id"] = json!(id);
        if preview {
            p["file"]["preview_only"] = json!(true);
        }
        p
    };
    // The one between is a preview, too: nothing to gain there.
    Mock::given(path("/api/v1/patreon/user/7/post/101/revisions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            old(9, true),
            old(8, false),
            old(7, true)
        ])))
        .mount(&env.server)
        .await;
    {
        let mut s = env.core.settings.write();
        s.save_content = ContentFormat::None;
        s.preview_only = PreviewOnlyAction::Skip;
    }
    let run = || env.core.engine.create(refs_request("101", older_options()));
    env.wait(&run()).await;
    let names = saved_names(&env);
    let pictures: Vec<_> = names.iter().filter(|n| n.ends_with(".png")).collect();
    assert_eq!(pictures.len(), 1, "{names:?}");
    assert!(pictures[0].contains("/Older versions/2026-05-01 (8)/"));
    assert_eq!(
        std::fs::read(env.out().join(pictures[0])).unwrap(),
        full.bytes
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn older_versions_lie_beside_an_archive_and_in_shared_folders() {
    let env = env().await;
    let a = Fixture::new("a.png", 300, 1);
    let b = Fixture::new("b.png", 400, 2);
    env.serve(&a).await;
    env.serve(&b).await;
    env.mount_creator(vec![post("101", "Now", &[&a]), post("103", "Plain", &[])])
        .await;
    let mut old = post("101", "Old", &[&b]);
    old["revision_id"] = json!(3);
    Mock::given(path("/api/v1/patreon/user/7/post/101/revisions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([old])))
        .mount(&env.server)
        .await;
    env.core.settings.write().save_content = ContentFormat::None;
    let run = |id: &str, mode| {
        env.core.engine.create(refs_request(
            id,
            JobOverrides {
                mode: Some(mode),
                skip_downloaded: Some(false),
                ..older_options()
            },
        ))
    };
    env.wait(&run("101", DownloadMode::Zip)).await;
    let ends = |tail: &str| saved_names(&env).iter().any(|n| n.ends_with(tail));
    assert!(
        ends("Now [101] - older versions/2026-05-01 (3)/01_b.png"),
        "{:?}",
        saved_names(&env)
    );
    env.core.settings.write().folder_template = "{creator}".into();
    env.wait(&run("101", DownloadMode::Individual)).await;
    assert!(ends(
        "Aster Vale/101_older versions/2026-05-01 (3)/01_b.png"
    ));
    // The site answers 404 where it has none.
    let job = env.wait(&run("103", DownloadMode::Individual)).await;
    assert_eq!((job.status, job.stats.skipped), (JobStatus::Done, 1));
    // The site does not answer: that is a failure, and can be tried again.
    env.server.reset().await;
    env.mount_creator(vec![post("104", "Down", &[])]).await;
    Mock::given(path("/api/v1/patreon/user/7/post/104/revisions"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&env.server)
        .await;
    let job = env.wait(&run("104", DownloadMode::Individual)).await;
    assert_eq!((job.status, job.stats.failed), (JobStatus::Failed, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn posts_that_are_only_a_video_from_elsewhere_keep_its_link() {
    let env = env().await;
    let mut p = post("101", "Film", &[]);
    p["content"] = json!("");
    p["embed"] = json!({ "url": "https://vimeo.com/1", "subject": "A <b>" });
    env.mount_creator(vec![p]).await;
    let id = env.core.engine.create(refs_request(
        "101",
        JobOverrides {
            save_content: Some(ContentFormat::Both),
            save_metadata: Some(true),
            ..Default::default()
        },
    ));
    env.wait(&id).await;
    let read = |name: &str| {
        let files = files_under(&env.out());
        std::fs::read_to_string(files.iter().find(|f| f.ends_with(name)).expect(name)).unwrap()
    };
    assert!(read("content.txt").contains("Embedded: https://vimeo.com/1 (A <b>)"));
    assert!(read("content.html").contains("<a href=\"https://vimeo.com/1\">A &lt;b&gt;</a>"));
    assert!(read("links.txt").contains("https://vimeo.com/1"));
    assert!(read("post.json").contains("\"url\": \"https://vimeo.com/1\""));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_watchlist_finds_posts_the_site_added_late() {
    let env = env().await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let posts = |ids: std::ops::Range<u32>, added: &str| -> Vec<Value> {
        ids.map(|id| {
            json!({ "id": id.to_string(), "user": "7", "service": "patreon",
                    "title": id.to_string(), "added": added })
        })
        .collect()
    };
    let old = "2026-01-01T00:00:00";
    let server = &env.server;
    let mount = |updated: Option<&'static str>, pages: Vec<ResponseTemplate>| async move {
        server.reset().await;
        Mock::given(path("/api/v1/patreon/user/7/profile"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({ "id": "7", "name": "Aster", "service": "patreon", "updated": updated }),
            ))
            .mount(server)
            .await;
        for (n, page) in pages.into_iter().enumerate() {
            Mock::given(path("/api/v1/patreon/user/7/posts"))
                .and(query_param("o", (n * 50).to_string()))
                .respond_with(page)
                .mount(server)
                .await;
        }
    };
    let ok = |posts: Vec<Value>| ResponseTemplate::new(200).set_body_json(posts);
    let check = || async { env.core.watcher.check(None, &cancel).await };
    let entry = || env.core.watcher.list().remove(0);
    let asked = || async { env.server.received_requests().await.unwrap().len() };
    env.core.watcher.add("patreon", "7", None, "Aster").unwrap();
    // The site is asked about late posts once a day.
    let a_day_later = || {
        env.core
            .watcher
            .update(|e| e[0].asked_at = Some(1))
            .unwrap()
    };

    // The first look only notes when the site last had news.
    mount(Some("2026-02-01T00:00:00"), vec![ok(posts(100..150, old))]).await;
    assert_eq!(check().await.found, 0);
    assert_eq!(entry().updated_seen.as_deref(), Some("2026-02-01T00:00:00"));
    // Asked lately: only the newest page is read.
    assert_eq!(check().await.found, 0);
    assert_eq!(asked().await, 3);
    // No news since: no older page is read.
    a_day_later();
    assert_eq!(check().await.found, 0);
    assert_eq!(asked().await, 5);
    a_day_later();

    // News, but none on the first page. The site fails on the way: what the
    // look goes by stays, so the next one does it again.
    let late = "2026-02-02T05:00:00";
    let news = Some("2026-02-02T05:00:00");
    let second = || {
        let mut page = posts(200..248, old);
        page.extend(posts(300..302, late));
        ok(page)
    };
    let down = ResponseTemplate::new(404);
    mount(news, vec![ok(posts(100..150, old)), second(), down]).await;
    let report = check().await;
    assert_eq!((report.found, report.failed), (0, 0));
    assert_eq!(entry().updated_seen.as_deref(), Some("2026-02-01T00:00:00"));
    assert_eq!(entry().error, None);

    // Posts found late are new, and looked for down to the last page.
    let third = ok(posts(302..303, late));
    mount(news, vec![ok(posts(100..150, old)), second(), third]).await;
    assert_eq!(check().await.found, 3);
    let ids: Vec<String> = entry().new_posts.into_iter().map(|p| p.id).collect();
    assert_eq!(ids, ["300", "301", "302"]);
    assert_eq!(entry().updated_seen.as_deref(), news);
    assert_eq!(asked().await, 4);

    // The next news within a day waits, and is not forgotten.
    let more = Some("2026-02-02T09:00:00");
    let fourth = || ok(posts(400..401, "2026-02-02T08:00:00"));
    mount(more, vec![ok(posts(100..150, old)), fourth()]).await;
    assert_eq!(check().await.found, 0);
    assert_eq!(entry().updated_seen.as_deref(), news);
    env.core
        .watcher
        .update(|e| e[0].late_checked_at = Some(1))
        .unwrap();
    a_day_later();
    assert_eq!(check().await.found, 1);

    // A site that does not say when it had news, or not a full page.
    mount(None, vec![ok(posts(100..150, old))]).await;
    assert_eq!(check().await.found, 0);
    mount(Some("2027-01-01T00:00:00"), vec![ok(posts(100..149, old))]).await;
    assert_eq!(check().await.found, 0);
    assert_eq!(asked().await, 1);
    // Never more than four older pages.
    env.core
        .watcher
        .update(|e| e[0].late_checked_at = None)
        .unwrap();
    a_day_later();
    let first = [ok(posts(100..150, old))].into_iter();
    let pages = first.chain((1..7).map(|n| ok(posts(1000 + n * 50..1050 + n * 50, old))));
    mount(Some("2027-01-01T00:00:00"), pages.collect()).await;
    check().await;
    assert_eq!(asked().await, 6);
    // Without the creator's page the new posts still count.
    env.server.reset().await;
    Mock::given(path("/api/v1/patreon/user/7/posts"))
        .respond_with(ok(posts(5000..5050, old)))
        .mount(&env.server)
        .await;
    let report = check().await;
    assert_eq!((report.found, report.failed), (50, 0));
}

/// Following a tag looks at that tag's posts only, next to following the
/// creator as a whole.
#[tokio::test(flavor = "multi_thread")]
async fn the_watchlist_follows_a_tag() {
    let env = env().await;
    let cancel = tokio_util::sync::CancellationToken::new();
    let post = |id: u32, tag: &str| {
        json!({ "id": id.to_string(), "user": "7", "service": "patreon", "title": "T",
                "tags": format!("{{\"{tag}\"}}"), "added": "2026-02-02T00:00:00" })
    };
    let server = &env.server;
    let mount = |all: Vec<Value>, first: Vec<Value>, second: Vec<Value>| async move {
        server.reset().await;
        let ok = |body: Value| ResponseTemplate::new(200).set_body_json(body);
        for (offset, page) in [("0", first), ("50", second)] {
            Mock::given(path("/api/v1/patreon/user/7/posts"))
                .and(query_param("tag", "Fan Art"))
                .and(query_param("o", offset))
                .respond_with(ok(json!(page)))
                .mount(server)
                .await;
        }
        Mock::given(path("/api/v1/patreon/user/7/posts"))
            .and(query_param_is_missing("tag"))
            .respond_with(ok(json!(all)))
            .mount(server)
            .await;
        Mock::given(path("/api/v1/patreon/user/7/profile"))
            .respond_with(ok(
                json!({ "id": "7", "name": "Aster", "service": "patreon",
                        "updated": "2026-02-02T00:00:00" }),
            ))
            .mount(server)
            .await;
    };
    let watcher = &env.core.watcher;
    let add = |tag| watcher.add("patreon", "7", tag, "Aster").unwrap();
    assert!(add(Some("Fan Art")));
    // However it is written, it is the same tag.
    assert!(!add(Some("fan art")));
    assert!(add(None));
    let list = watcher.list();
    assert_eq!(list[0].key, "patreon:7?fan art");
    assert_eq!(list[1].key, "patreon:7");
    assert_eq!(list[0].title(), "Aster #Fan Art");

    // Nothing has the tag yet; then a post comes with it, one without.
    mount(vec![post(1, "Wip")], vec![], vec![]).await;
    assert_eq!(watcher.check(None, &cancel).await.found, 0);
    let all = vec![post(3, "Wip"), post(2, "fan art"), post(1, "Wip")];
    mount(all, vec![post(2, "fan art")], vec![]).await;
    assert_eq!(watcher.check(None, &cancel).await.found, 3);
    let list = watcher.list();
    assert_eq!((list[0].new_posts.len(), list[1].new_posts.len()), (1, 2));

    // Late posts are looked for under the tag, too.
    watcher
        .update(|e| e[0].updated_seen = Some("2026-01-01T00:00:00".into()))
        .unwrap();
    let page = (100..150).map(|id| post(id, "Fan Art")).collect();
    mount(vec![], page, vec![post(9, "Fan Art")]).await;
    let only = Some(vec!["patreon:7?fan art".to_string()]);
    assert_eq!(watcher.check(only, &cancel).await.found, 51);

    // The download is named after the tag, its folder after the creator.
    let entry = watcher.list().remove(0);
    let id = watcher.queue(&entry, vec!["2".into()], false).unwrap();
    let job = env.wait(&id).await;
    assert_eq!(job.title, "Aster #Fan Art (1 new)");
}

/// A few posts the site added late are downloaded like other new ones; all a
/// creator ever posted, taken in at once, is only shown.
#[tokio::test(flavor = "multi_thread")]
async fn a_whole_back_catalogue_is_not_downloaded_unasked() {
    let env = env().await;
    let cancel = tokio_util::sync::CancellationToken::new();
    for (late, waiting, jobs) in [(25, 0, 1), (26, 26, 1)] {
        env.server.reset().await;
        let posts = |ids: std::ops::Range<u32>, added: &str| -> Vec<Value> {
            ids.map(|id| {
                json!({ "id": id.to_string(), "user": "7", "service": "patreon",
                        "title": "T", "added": added })
            })
            .collect()
        };
        let pages = [
            ("0", posts(100..150, "2026-01-01T00:00:00")),
            ("50", posts(late * 1000..late * 1001, "2026-02-02T00:00:00")),
        ];
        for (offset, page) in pages {
            Mock::given(path("/api/v1/patreon/user/7/posts"))
                .and(query_param("o", offset))
                .respond_with(ResponseTemplate::new(200).set_body_json(page))
                .mount(&env.server)
                .await;
        }
        Mock::given(path("/api/v1/patreon/user/7/profile"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "7",
                "name": "A", "service": "patreon", "updated": "2026-02-02T00:00:00" })))
            .mount(&env.server)
            .await;
        env.core.watcher.add("patreon", "7", None, "Aster").unwrap();
        env.core
            .watcher
            .update(|e| {
                e[0].seen_ids = (100..150).map(|id| id.to_string()).collect();
                e[0].last_checked_at = Some(1);
                e[0].updated_seen = Some("2026-01-01T00:00:00".into());
                e[0].late_checked_at = None;
                e[0].asked_at = None;
                e[0].auto_download = true;
            })
            .unwrap();
        assert_eq!(env.core.watcher.check(None, &cancel).await.found, late);
        assert_eq!(env.core.watcher.new_count(), waiting);
        assert_eq!(env.core.engine.summaries().len(), jobs);
    }
}

/// The app's half of a test with the browser extension's own code: its
/// `tests/unit/bridge-contract.test.ts`, run at the same time with the same
/// folder in `BRIDGE_CONTRACT_DIR`.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn ext_contract() {
    let dir = PathBuf::from(std::env::var("BRIDGE_CONTRACT_DIR").unwrap());
    let env = env().await;
    let a = Fixture::new("a.png", 900, 1);
    let b = Fixture::new("b.png", 800, 2);
    env.serve(&a).await;
    env.serve(&b).await;
    let mut first = post("991", "First", &[&a, &b]);
    first["embed"] = json!({ "url": "https://vimeo.com/1", "subject": "Film" });
    let mut second = post("992", "Second", &[&b]);
    second["tags"] = json!("{wip,\"two words\"}");
    let posts = vec![first, second];
    env.mount_creator(posts.clone()).await;
    env.core.settings.write().bridge_enabled = true;
    let mut port = None;
    while port.is_none() {
        tokio::time::sleep(Duration::from_millis(50)).await;
        port = env.core.bridge.status(&env.core).port;
    }
    let (code, _) = env.core.bridge.start_pairing();
    let write = |name: &str, value: Value| {
        let part = dir.join(format!("{name}.part"));
        std::fs::write(&part, value.to_string()).unwrap();
        std::fs::rename(part, dir.join(name)).unwrap();
    };
    write(
        "ready.json",
        json!({ "port": port, "code": code, "posts": posts }),
    );
    let done = dir.join("done.json");
    for _ in 0..1200 {
        if done.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let done: Value = serde_json::from_slice(&std::fs::read(done).unwrap()).unwrap();
    let mut jobs = Vec::new();
    for id in done["jobIds"].as_array().unwrap() {
        let job = env.wait(id.as_str().unwrap()).await;
        jobs.push(json!({
            "title": job.title, "status": job.status,
            "done": job.stats.done, "failed": job.stats.failed, "skipped": job.stats.skipped,
        }));
    }
    let texts: Vec<String> = files_under(&env.out())
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .map(|p| std::fs::read_to_string(p).unwrap())
        .collect();
    let status = env.core.bridge.status(&env.core);
    let pairings: Vec<_> = status.pairings.iter().map(|p| p.name.clone()).collect();
    write(
        "verified.json",
        json!({
            "jobs": jobs, "files": saved_names(&env), "texts": texts,
            "watched": env.core.watcher.list().iter().map(|w| w.title()).collect::<Vec<_>>(),
            "favorites": env.core.store.list_favorites(),
            "pairings": pairings,
        }),
    );
}

/// A creator whose list and files are answered from what is in here, and how
/// often each was asked for.
#[derive(Default, Clone)]
struct Shelf {
    posts: Arc<std::sync::Mutex<Vec<Value>>>,
    files: Arc<std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>>,
    asked: Arc<std::sync::Mutex<Vec<String>>>,
}

impl Shelf {
    async fn on(env: &Env) -> Self {
        let shelf = Self::default();
        env.mount_creator(vec![]).await;
        env.server.reset().await;
        let of = shelf.clone();
        Mock::given(method("GET"))
            .respond_with(move |r: &Request| of.answer(r))
            .mount(&env.server)
            .await;
        shelf
    }

    fn answer(&self, r: &Request) -> ResponseTemplate {
        let at = r.url.path().to_string();
        self.asked.lock().unwrap().push(at.clone());
        let posts = self.posts.lock().unwrap();
        let ok = ResponseTemplate::new(200);
        if at.ends_with("/profile") {
            let (id, name) = match at.contains("/user/8/") {
                true => ("8", "Bram Oak"),
                false => ("7", "Aster Vale"),
            };
            return ok.set_body_json(json!({"id": id, "name": name, "service": "patreon"}));
        }
        if at.ends_with("/posts") {
            let from = r.url.query_pairs().find(|(k, _)| k == "o");
            let from: usize = from.unwrap().1.parse().unwrap();
            let mut page: Vec<_> = posts.iter().skip(from).take(50).cloned().collect();
            // Of a post with an excerpt the list has no more than that.
            for post in page.iter_mut().filter(|p| p["substring"].is_string()) {
                post.as_object_mut().unwrap().remove("content");
            }
            return ok.set_body_json(page);
        }
        let id = at.rsplit('/').next().unwrap();
        if let Some(post) = posts.iter().find(|p| p["id"] == id) {
            return ok.set_body_json(post);
        }
        match self.files.lock().unwrap().get(&at) {
            Some(bytes) => ok.set_body_bytes(bytes.clone()),
            None => ResponseTemplate::new(404),
        }
    }

    /// Puts a post with one file at a place in the list; `day` dates it.
    fn put(&self, at: usize, id: u32, day: u32, served: bool) -> Fixture {
        let file = Fixture::new(&format!("{id}.bin"), 20 + id as usize, id as u8);
        let mut post = post(&id.to_string(), &format!("Post {id}"), &[&file]);
        post["published"] = json!(format!(
            "20{:02}-{:02}-{:02}T10:00:00",
            10 + day / 336,
            1 + day / 28 % 12,
            1 + day % 28
        ));
        self.posts.lock().unwrap().insert(at, post);
        if served {
            let mut files = self.files.lock().unwrap();
            files.insert(file.data_path(), file.bytes.clone());
        }
        file
    }

    /// How many requests went to addresses with this in them, since the last
    /// time.
    fn asked_for(&self, what: &str) -> usize {
        let asked = std::mem::take(&mut *self.asked.lock().unwrap());
        asked.iter().filter(|a| a.contains(what)).count()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scan_ends_where_all_is_downloaded_when_asked() {
    let env = env().await;
    let shelf = Shelf::on(&env).await;
    for n in 0..110 {
        shelf.put(0, 1000 + n, 100 + n, true);
    }
    env.core.settings.write().stop_at_known = true;
    let scan = async |options: JobOverrides| {
        let id = env.core.engine.create(creator_request(options));
        let job = env.wait(&id).await;
        (job.status, job.stats.done, shelf.asked_for("/posts"))
    };
    // The first time there is nothing to rely on.
    assert_eq!(scan(no_text()).await, (JobStatus::Done, 110, 3));
    // Then only the new posts are looked at, and a few more: one the site got
    // late is found, and one whose file was deleted.
    shelf.put(0, 1200, 300, true);
    shelf.put(6, 1201, 101, true);
    let there = saved_names(&env);
    let deleted = there.iter().find(|n| n.contains("[1100]")).unwrap();
    std::fs::remove_file(env.out().join(deleted)).unwrap();
    assert_eq!(scan(no_text()).await, (JobStatus::Done, 3, 1));
    assert_eq!(scan(no_text()).await, (JobStatus::Done, 0, 1));

    // Nothing is taken as complete that was not all downloaded: this one
    // cannot be had, so the next time it is looked for again.
    let lost = shelf.put(0, 1300, 400, false);
    assert_eq!(scan(no_text()).await, (JobStatus::Failed, 0, 1));
    let mark: Vec<Value> = ["whole:[\"patreon\",\"7\",null,null]"]
        .iter()
        .filter_map(|k| env.core.store.get_raw(k))
        .collect();
    assert_eq!(mark[0]["newest"], json!("2010-11-21T10:00:00"));
    let bytes = lost.bytes.clone();
    shelf.files.lock().unwrap().insert(lost.data_path(), bytes);
    // Left out as it is gone, all is looked through again in a week.
    let again = || {
        let mark = env
            .core
            .store
            .get_raw("whole:[\"patreon\",\"7\",null,null]");
        mark.unwrap()["again"].as_i64()
    };
    assert_eq!(again(), None);
    assert_eq!(scan(no_text()).await, (JobStatus::Done, 0, 1));
    let at = again().unwrap();
    // (Not later, however often it is left out.)
    assert_eq!(scan(no_text()).await, (JobStatus::Done, 0, 1));
    assert_eq!(again(), Some(at));
    env.core
        .store
        .forget_gone(&format!("pawchive:{}", lost.hash))
        .unwrap();
    assert_eq!(scan(no_text()).await, (JobStatus::Done, 1, 1));
    assert_eq!(again(), Some(at));
    let key = "whole:[\"patreon\",\"7\",null,null]";
    let mut mark = env.core.store.get_raw(key).unwrap();
    mark["again"] = json!(1);
    env.core.store.set(key, &mark).unwrap();
    assert_eq!(scan(no_text()).await, (JobStatus::Done, 0, 3));
    assert_eq!(again(), None);
    // So it is when a file was forgotten.
    let posts = ["patreon:7:1001".to_string(), "odd".into()];
    env.core.store.forget_files(&[], &posts).unwrap();
    assert!(env.core.store.get_raw(key).is_none());
    assert_eq!(scan(no_text()).await, (JobStatus::Done, 0, 3));

    // Other options may want other files: all is looked through once.
    let with_text = JobOverrides {
        save_metadata: Some(true),
        ..no_text()
    };
    assert_eq!(scan(with_text.clone()).await.2, 3);
    assert_eq!(scan(with_text).await.2, 1);
    // A part of the posts says nothing about the rest.
    let few = JobOverrides {
        filter: Some(pawchive_downloader_lib::jobs::filter::PostFilter {
            max_posts: 60,
            ..Default::default()
        }),
        ..no_text()
    };
    assert_eq!(scan(few).await.2, 2);
    // Without the setting everything is looked at, as ever.
    env.core.settings.write().stop_at_known = false;
    assert_eq!(scan(no_text()).await.2, 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_is_gone_is_not_asked_for_again_for_a_while() {
    let env = env().await;
    let shelf = Shelf::on(&env).await;
    let gone = shelf.put(0, 1, 1, false);
    let here = shelf.put(0, 2, 2, true);
    // Both in one post, for an archive.
    let both = post("3", "Both", &[&here, &gone]);
    shelf.posts.lock().unwrap().push(both);
    let at = gone.data_path();
    let run = async |id: &str, mode: DownloadMode| {
        let options = JobOverrides {
            mode: Some(mode),
            ..no_text()
        };
        let id = env.core.engine.create(refs_request(id, options));
        let job = env.wait(&id).await;
        (id, job.status)
    };
    let why = |id: &str| {
        let items = env.core.engine.items(id);
        items.last().unwrap().skip_reason
    };
    let (failed, status) = run("1", DownloadMode::Individual).await;
    assert_eq!((status, shelf.asked_for(&at)), (JobStatus::Failed, 1));
    // It does not try by itself either.
    assert_eq!(env.core.engine.auto_retry(0, 3), 0);
    let (id, status) = run("1", DownloadMode::Individual).await;
    assert_eq!((status, shelf.asked_for(&at)), (JobStatus::Done, 0));
    assert_eq!(why(&id), Some(SkipReason::Gone));
    // An archive is made with what there is, and stays as it is.
    let (id, status) = run("3", DownloadMode::Zip).await;
    assert_eq!((status, shelf.asked_for(&at)), (JobStatus::Done, 0));
    assert_eq!(why(&id), None);
    let (id, _) = run("3", DownloadMode::Zip).await;
    assert_eq!(shelf.asked_for(&at), 0);
    let items = env.core.engine.items(&id);
    assert!(items
        .iter()
        .any(|i| i.skip_reason == Some(SkipReason::Gone)));

    // Asked for by hand, the site is asked anew.
    env.core.engine.act(&failed, JobAction::Retry);
    assert_eq!(env.wait(&failed).await.status, JobStatus::Failed);
    assert_eq!(shelf.asked_for(&at), 1);
    env.core.engine.act(&id, JobAction::Redownload);
    env.wait(&id).await;
    assert_eq!(shelf.asked_for(&at), 1);
    // An archive notices it, too.
    env.core
        .store
        .forget_gone(&format!("pawchive:{}", gone.hash))
        .unwrap();
    let (id, status) = run("3", DownloadMode::Zip).await;
    assert_eq!((status, shelf.asked_for(&at)), (JobStatus::Failed, 1));
    env.core.engine.act(&id, JobAction::Retry);
    env.wait(&id).await;
    assert_eq!(shelf.asked_for(&at), 1);
    assert_eq!(env.core.engine.auto_retry(0, 3), 0);
    // Where another file is missing it tries by itself, and what is gone does
    // not count as complete then.
    let late = Fixture::new("late.bin", 40, 40);
    let three = post("4", "Three", &[&here, &gone, &late]);
    shelf.posts.lock().unwrap().push(three);
    env.core
        .store
        .forget_gone(&format!("pawchive:{}", gone.hash))
        .unwrap();
    let (mixed, status) = run("4", DownloadMode::Zip).await;
    assert_eq!((status, shelf.asked_for(&at)), (JobStatus::Failed, 1));
    env.core
        .store
        .forget_gone(&format!("pawchive:{}", late.hash))
        .unwrap();
    let served = (late.data_path(), late.bytes.clone());
    shelf.files.lock().unwrap().extend([served]);
    assert_eq!(env.core.engine.auto_retry(0, 3), 1);
    let job = env.wait(&mixed).await;
    assert_eq!(job.status, JobStatus::Failed);
    assert_eq!(shelf.asked_for(&at), 0);
    assert!(env.core.store.path_of(&late.hash).is_some());
    assert_eq!(run("3", DownloadMode::Zip).await.1, JobStatus::Done);
    assert_eq!(shelf.asked_for(&at), 0);

    // Its thumbnail does, where one is wanted, without asking for the file.
    let picture = Fixture::new("p.png", 30, 30);
    let small = format!("/thumbnail{}", picture.data_path());
    shelf
        .files
        .lock()
        .unwrap()
        .extend([(small, b"small".to_vec())]);
    shelf
        .posts
        .lock()
        .unwrap()
        .push(post("5", "Picture", &[&picture]));
    assert_eq!(
        run("5", DownloadMode::Individual).await.1,
        JobStatus::Failed
    );
    let at = picture.data_path();
    shelf.asked_for(&at);
    env.core.settings.write().thumbnail_fallback = true;
    assert_eq!(run("5", DownloadMode::Individual).await.1, JobStatus::Done);
    let asked = shelf.asked.lock().unwrap().clone();
    assert!(!asked.contains(&at), "{asked:?}");
    let saved = saved_names(&env);
    assert!(
        saved.iter().any(|n| n.ends_with("_preview.png")),
        "{saved:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gone_file_is_left_alone_for_a_week_and_no_longer() {
    const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;
    let env = env().await;
    let shelf = Shelf::on(&env).await;
    let gone = shelf.put(0, 1, 1, false);
    let run = async || {
        let id = env.core.engine.create(refs_request("1", no_text()));
        env.wait(&id).await;
        shelf.asked_for(&gone.data_path())
    };
    assert_eq!(run().await, 1);
    // As if the site had said so that long ago.
    let said = |ago: i64| {
        let at = chrono::Utc::now().timestamp_millis() - ago;
        let file = format!("pawchive:{}", gone.hash);
        env.core.store.mark_gone(&file, at, 0).unwrap();
    };
    said(WEEK_MS - 60_000);
    assert_eq!(run().await, 0);
    said(WEEK_MS + 60_000);
    assert_eq!(run().await, 1);
}

/// The site is in trouble with one post: the others are downloaded, the job
/// says that something is missing, and trying again brings it.
#[tokio::test(flavor = "multi_thread")]
async fn a_post_that_cannot_be_read_now_is_asked_for_again() {
    let env = env().await;
    let files: Vec<_> = (0..3)
        .map(|n| Fixture::new(&format!("{n}.png"), 60, n))
        .collect();
    for file in &files {
        env.serve(file).await;
    }
    let ids = ["51", "52", "53"];
    let posts: Vec<_> = (0..3)
        .map(|n| post(ids[n], &format!("P{n}"), &[&files[n]]))
        .collect();
    env.mount_creator(posts.clone()).await;
    Mock::given(path("/api/v1/posts"))
        .respond_with(ResponseTemplate::new(200).set_body_json(posts.clone()))
        .mount(&env.server)
        .await;
    let trouble = Arc::new(AtomicBool::new(true));
    let (now, whole) = (Arc::clone(&trouble), posts[1].clone());
    Mock::given(path("/api/v1/patreon/user/7/post/52"))
        .respond_with(move |_: &Request| match now.load(Ordering::SeqCst) {
            true => ResponseTemplate::new(500),
            false => ResponseTemplate::new(200).set_body_json(whole.clone()),
        })
        .with_priority(1)
        .mount(&env.server)
        .await;
    let mut list = refs_request("51", no_text());
    if let JobRequest::Refs { refs, .. } = &mut list {
        for id in &ids[1..] {
            let mut next = refs[0].clone();
            next.post_id = (*id).into();
            refs.push(next);
        }
    }
    let with_text = JobOverrides {
        skip_downloaded: Some(false),
        ..Default::default()
    };
    let engine = &env.core.engine;
    let jobs = [
        engine.create(list),
        engine.create(creator_request(with_text.clone())),
        engine.create(JobRequest::Search {
            site: Site::Pawchive,
            query: "P".into(),
            limit: 60,
            options: with_text,
        }),
    ];
    for id in &jobs {
        let job = env.wait(id).await;
        assert_eq!(job.status, JobStatus::Failed);
        assert!(job.error.is_some());
        assert_eq!((job.post_count, job.stats.failed), (2, 0));
        // (One of the jobs has a file, the others find it there.)
        assert!(job.stats.done + job.stats.skipped >= 2, "{:?}", job.stats);
    }
    trouble.store(false, Ordering::SeqCst);
    for id in &jobs {
        let before = env.wait(id).await.stats.total;
        engine.act(id, JobAction::Retry);
        let job = env.wait(id).await;
        assert_eq!((job.status, job.error), (JobStatus::Done, None));
        assert_eq!(job.post_count, 3);
        assert!(job.stats.total > before);
    }
    let saved = files_under(&env.out());
    for file in &files {
        assert!(saved
            .iter()
            .any(|p| std::fs::read(p).unwrap() == file.bytes));
    }
}

/// So many posts one after another that cannot be read are the site's trouble:
/// the rest is not asked for in vain.
#[tokio::test(flavor = "multi_thread")]
async fn a_site_in_trouble_is_not_asked_for_every_post_of_a_list() {
    let env = env().await;
    Mock::given(path_regex("/post/"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&env.server)
        .await;
    let mut list = refs_request("1", no_text());
    if let JobRequest::Refs { refs, .. } = &mut list {
        for id in 2..30 {
            let mut next = refs[0].clone();
            next.post_id = id.to_string();
            refs.push(next);
        }
    }
    let id = env.core.engine.create(list);
    let job = env.wait(&id).await;
    assert_eq!(job.status, JobStatus::Failed);
    let asked = env.server.received_requests().await.unwrap();
    let posts: std::collections::HashSet<_> = asked
        .iter()
        .filter(|r| r.url.path().contains("/post/"))
        .map(|r| r.url.path().to_string())
        .collect();
    assert_eq!(posts.len(), 5);
}

/// Large videos and archives have no place on Pawchive: a listing only names
/// them, the post has a link for some weeks, and then they are gone.
#[tokio::test(flavor = "multi_thread")]
async fn files_the_site_has_for_some_weeks_are_downloaded_while_they_are_there() {
    let env = env().await;
    let still = Fixture::new("still.png", 60, 1);
    env.serve(&still).await;
    let named = |name: &str| json!({ "name": name, "deferred": true });
    let mut listed = post("41", "Weeks", &[&still]);
    listed["attachments"] = json!([named("clip.mp4"), named("pack.zip"), named("late.mp4")]);
    let mut full = listed.clone();
    let link = |path: &str| format!("https://t2.pawchive.pw{path}?e=9999999999&s=x");
    full["attachments"][0]["temp_url"] = json!(link("/v/1/master.m3u8"));
    full["attachments"][0]["temp_download_url"] = json!(link("/d/1/clip.mp4"));
    full["attachments"][1]["temp_url"] = json!(link("/f/2/pack.zip"));
    env.mount_creator(vec![listed]).await;
    Mock::given(path("/api/v1/patreon/user/7/post/41"))
        .respond_with(ResponseTemplate::new(200).set_body_json(full))
        .with_priority(1)
        .mount(&env.server)
        .await;
    Mock::given(path("/patreon/user/7/post/41"))
        .respond_with(ResponseTemplate::new(200).set_body_raw("<html>post 41</html>", "text/html"))
        .mount(&env.server)
        .await;
    let (clip, pack) = (vec![7u8; 5000], vec![8u8; 3000]);
    let video = clip.clone();
    Mock::given(path("/d/1/clip.mp4"))
        .respond_with(move |r: &Request| match r.headers.contains_key("range") {
            true => ResponseTemplate::new(416),
            false => ResponseTemplate::new(200).set_body_bytes(video.clone()),
        })
        .mount(&env.server)
        .await;
    Mock::given(path("/f/2/pack.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(pack.clone()))
        .mount(&env.server)
        .await;
    let run = async || {
        let id = env.core.engine.create(creator_request(no_text()));
        let job = env.wait(&id).await;
        (job.stats.done, job.stats.skipped, job.stats.failed)
    };
    // (The start of the video is there from a try that broke off.)
    let folder = env
        .out()
        .join("Pawchive/Aster Vale (patreon)/2026-05-01 Weeks [41]");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("02_clip.mp4.part"), b"half").unwrap();
    assert_eq!(run().await, (3, 1, 0));
    assert_eq!(std::fs::read(folder.join("02_clip.mp4")).unwrap(), clip);
    assert_eq!(std::fs::read(folder.join("03_pack.zip")).unwrap(), pack);
    assert!(!folder.join("04_late.mp4").exists());

    // What is there is not fetched again.
    let asked = async || {
        let all = env.server.received_requests().await.unwrap();
        let of = |r: &&Request| ["/d/", "/f/"].iter().any(|p| r.url.path().starts_with(p));
        all.iter().filter(of).count()
    };
    assert_eq!(asked().await, 2);
    assert_eq!(run().await, (0, 4, 0));
    assert_eq!(asked().await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_link_a_preview_comes_with_is_used_before_its_page_is_read() {
    let env = env().await;
    let shelf = Shelf::on(&env).await;
    let page = "/patreon/user/7/post/";
    let older = "/revisions";
    let link = |path: &str| format!("https://t4.pawchive.pw{path}?e=9999999999&s=x");
    let preview = |f: &Fixture, link: &str| json!({ "name": f.name, "path": f.path(), "preview_only": true, "temp_url": link });
    let files: Vec<_> = (0..6)
        .map(|n| Fixture::new(&format!("{n}.bin"), 50, n))
        .collect();
    let post = |id: &str, files: Vec<Value>| {
        let mut p = post(id, "Preview", &[]);
        p["attachments"] = json!(files);
        p
    };
    shelf.posts.lock().unwrap().extend([
        post("11", vec![preview(&files[0], &link("/f/1/0.bin"))]),
        // A link that is over, one that does not work, one from elsewhere.
        post(
            "12",
            vec![
                preview(&files[1], "https://t4.pawchive.pw/f/1/0.bin?e=1&s=x"),
                preview(&files[2], &link("/f/dead/2.bin")),
                preview(&files[3], "https://example.com/f/1/0.bin"),
            ],
        ),
    ]);
    let put = |at: &str, bytes: &[u8]| {
        let mut files = shelf.files.lock().unwrap();
        files.insert(at.to_string(), bytes.to_vec());
    };
    put("/f/1/0.bin", &files[0].bytes);
    let html = [1, 2].map(|n| {
        put(&format!("/f/{n}/new.bin"), &files[n].bytes);
        let href = link(&format!("/f/{n}/new.bin"));
        format!("<a href=\"{href}\" download=\"{n}.bin\">x</a>")
    });
    let run = async |id: &str, mode: DownloadMode| {
        let options = JobOverrides {
            mode: Some(mode),
            skip_downloaded: Some(false),
            ..no_text()
        };
        let id = env.core.engine.create(refs_request(id, options));
        let job = env.wait(&id).await;
        (job.stats.done, job.stats.skipped, job.stats.failed)
    };
    env.core.settings.write().verify_hashes = true;
    assert_eq!(run("11", DownloadMode::Individual).await, (1, 0, 0));
    assert_eq!(shelf.asked_for(page), 1, "the post itself only");

    // The page has two of them. The third is in an older version for good.
    let responder = {
        let (of, html) = (shelf.clone(), html.concat());
        let mut old = post("12", vec![files[3].api(), files[4].api()]);
        old["revision_id"] = json!(5);
        move |r: &Request| {
            of.asked.lock().unwrap().push(r.url.path().to_string());
            let ok = ResponseTemplate::new(200);
            if r.url.path().ends_with("/revisions") {
                ok.set_body_json(json!([old]))
            } else {
                ok.set_body_raw(html.clone(), "text/html")
            }
        }
    };
    put(&files[3].data_path(), &files[3].bytes);
    for at in [
        "/patreon/user/7/post/12",
        "/api/v1/patreon/user/7/post/12/revisions",
    ] {
        Mock::given(path(at))
            .respond_with(responder.clone())
            .with_priority(1)
            .mount(&env.server)
            .await;
    }
    assert_eq!(run("12", DownloadMode::Individual).await, (3, 0, 0));
    assert_eq!(shelf.asked_for(older), 1);
    let saved: Vec<_> = files_under(&env.out())
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect();
    for file in &files[..4] {
        assert!(saved.contains(&file.bytes), "{}", file.name);
    }
    assert_eq!(run("12", DownloadMode::Zip).await, (1, 0, 0));
    assert_eq!(shelf.asked_for(older), 0, "what it had is known");

    // Nowhere to be had: older versions are looked at once for all files.
    let lost = [4, 5].map(|n: usize| preview(&files[n], ""));
    let lost = post("13", lost.to_vec());
    shelf.posts.lock().unwrap().push(lost);
    env.core.settings.write().concurrency = 1;
    assert_eq!(run("13", DownloadMode::Individual).await, (0, 2, 0));
    assert_eq!(shelf.asked_for(older), 1);
    // Where the site does not say which versions there are, it is no answer.
    shelf
        .posts
        .lock()
        .unwrap()
        .push(post("14", vec![preview(&files[4], "")]));
    Mock::given(path("/api/v1/patreon/user/7/post/14/revisions"))
        .respond_with(ResponseTemplate::new(403))
        .with_priority(1)
        .mount(&env.server)
        .await;
    assert_eq!(run("14", DownloadMode::Individual).await, (0, 0, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_of_the_files_addresses_is_saved_instead_of_the_files() {
    let env = env().await;
    let shelf = Shelf::on(&env).await;
    let [a, b, c] = [1, 2, 3].map(|n| shelf.put(0, n, n, true));
    let mut preview = post("4", "Preview", &[]);
    preview["attachments"] =
        json!([{ "name": "p.png", "path": Fixture::new("p", 9, 9).path(), "preview_only": true }]);
    shelf.posts.lock().unwrap().push(preview);
    {
        let mut s = env.core.settings.write();
        s.save_metadata = true;
        s.save_comments = true;
        s.save_announcements = true;
        s.conflict_action = pawchive_downloader_lib::settings::ConflictAction::Overwrite;
    }
    let links = JobOverrides {
        mode: Some(DownloadMode::Links),
        save_content: Some(ContentFormat::Both),
        ..Default::default()
    };
    let url = |f: &Fixture| format!("https://n1.pawchive.pw{}?f={}\n", f.data_path(), f.name);
    let read = |name: &str| std::fs::read_to_string(env.out().join(name)).unwrap();
    let run = async |request: JobRequest| {
        let id = env.core.engine.create(request);
        let job = env.wait(&id).await;
        assert_eq!(job.status, JobStatus::Done);
        (job.stats.done, job.stats.skipped)
    };
    // The preview has no address that lasts, which the download says.
    assert_eq!(run(creator_request(links.clone())).await, (1, 1));
    let folder = "Pawchive/Aster Vale (patreon)";
    let all = format!("{folder}/file links.txt");
    assert_eq!(read(&all), [url(&c), url(&b), url(&a)].concat());
    assert_eq!(saved_names(&env), [all.as_str()]);
    assert_eq!(shelf.asked_for("/data/"), 0);
    // Nothing counts as downloaded, and an earlier list stays.
    let keys = ["patreon:7:1".to_string(), "patreon:7:4".into()];
    assert!(env.core.store.known_posts(&keys).is_empty());
    assert_eq!(run(creator_request(links.clone())).await, (1, 1));
    read(&format!("{folder}/file links (1).txt"));
    // Of one post it has the title, and what is downloaded is left out.
    // (With its details, and no comments.)
    assert_eq!(run(refs_request("2", no_text())).await, (2, 1));
    assert_eq!(run(refs_request("2", links.clone())).await, (0, 1));
    assert_eq!(run(refs_request("1", links.clone())).await, (1, 0));
    let one = read(&format!("{folder}/Post 1 - file links.txt"));
    assert_eq!(one, url(&a));
    assert_eq!(run(refs_request("4", links.clone())).await, (0, 1));

    // Of several creators it is in the folder of none.
    let mut other = post("5", "Elsewhere", &[&b]);
    other["user"] = json!("8");
    shelf.posts.lock().unwrap().push(other);
    let of = |creator: &str, post: &str| PostRef {
        service: "patreon".into(),
        creator_id: creator.into(),
        post_id: post.into(),
    };
    let request = JobRequest::Refs {
        picks: Default::default(),
        title: None,
        creator: None,
        refs: vec![of("7", "1"), of("8", "5"), of("7", "3")],
        options: JobOverrides {
            skip_downloaded: Some(false),
            ..links
        },
    };
    assert_eq!(run(request).await, (1, 0));
    assert_eq!(read("file links.txt"), [url(&a), url(&b), url(&c)].concat());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_list_names_what_is_on_other_hosts_once() {
    let env = env().await;
    let shelf = Shelf::on(&env).await;
    let mega = "https://mega.nz/folder/abc#key";
    let texts = [
        ("1", format!("<p>{mega}</p><p>Password: hunter2</p>")),
        ("2", format!("<p>{mega} https://pixeldrain.com/u/xyz</p>")),
        ("3", format!("<p>Again {mega}</p>")),
        ("4", "<p>Nothing here</p>".to_string()),
    ];
    for (id, content) in texts {
        let mut p = post(id, &format!("Post {id}"), &[]);
        p["content"] = json!(content);
        p["substring"] = json!("Hello");
        shelf.posts.lock().unwrap().push(p);
    }
    let links = JobOverrides {
        mode: Some(DownloadMode::Links),
        ..Default::default()
    };
    // Not for those who want no links saved.
    env.core.settings.write().save_links = false;
    let id = env.core.engine.create(creator_request(links.clone()));
    env.wait(&id).await;
    assert!(saved_names(&env).is_empty());
    env.core.settings.write().save_links = true;
    let id = env.core.engine.create(creator_request(links));
    let job = env.wait(&id).await;
    assert_eq!((job.status, job.stats.done), (JobStatus::Done, 1));
    let name = "Pawchive/Aster Vale (patreon)/outside links.txt";
    assert_eq!(saved_names(&env), [name]);
    let text = std::fs::read_to_string(env.out().join(name)).unwrap();
    assert_eq!(text.matches(mega).count(), 1, "{text}");
    for part in [
        "https://pixeldrain.com/u/xyz",
        "Passwords\nhunter2",
        "patreon/user/7/post/",
    ] {
        assert!(text.contains(part), "{text}");
    }
    assert!(!text.contains("Post 4"));
}

/// The first results are downloaded, each into the folder of its creator.
#[tokio::test(flavor = "multi_thread")]
async fn a_search_of_a_whole_site_is_downloaded_up_to_its_limit() {
    let env = env().await;
    let shelf = Shelf::on(&env).await;
    for n in 0..70 {
        shelf.put(0, 1000 + n, 100 + n, true);
        let mut posts = shelf.posts.lock().unwrap();
        posts[0]["user"] = json!(if n % 2 == 0 { "7" } else { "8" });
        posts[0]["content"] = json!(if n == 69 { "<p>rare</p>" } else { "" });
    }
    let search = |limit: u32, options: JobOverrides| JobRequest::Search {
        site: Site::Pawchive,
        query: "bin".into(),
        limit,
        options,
    };
    let run = async |request: JobRequest| {
        let id = env.core.engine.create(request);
        let job = env.wait(&id).await;
        let scan = job.scan.unwrap();
        let _ = shelf.asked_for("/profile");
        (
            job.status,
            job.stats.done,
            scan.pages,
            scan.posts,
            scan.matched,
        )
    };
    let filter = |change: fn(&mut PostFilter)| {
        let mut filter = PostFilter::default();
        change(&mut filter);
        JobOverrides {
            filter: Some(filter),
            skip_downloaded: Some(false),
            ..no_text()
        }
    };
    let id = env.core.engine.create(search(60, no_text()));
    let job = env.wait(&id).await;
    assert_eq!(
        (job.title.as_str(), job.subtitle.as_str()),
        ("\"bin\"", "Pawchive")
    );
    assert_eq!((job.status, job.stats.done), (JobStatus::Done, 60));
    assert_eq!(shelf.asked_for("/profile"), 2, "each creator once");
    let there = saved_names(&env);
    let of = |name: &str| there.iter().filter(|n| n.contains(name)).count();
    assert_eq!(
        (of("Aster Vale (patreon)"), of("Bram Oak (patreon)")),
        (30, 30)
    );

    // Each creator counts with what is theirs, by their name.
    let stats = pawchive_downloader_lib::library::stats(&env.core.store.list_history(), &[], 0);
    let top = stats.top_creators.iter();
    let mut top: Vec<_> = top
        .map(|c| (c.name.as_str(), c.files, c.bytes > 0))
        .collect();
    top.sort();
    assert_eq!(top, [("Aster Vale", 30, true), ("Bram Oak", 30, true)]);

    // What is there already is not loaded again, and the end is the end.
    assert_eq!(
        run(search(1000, no_text())).await,
        (JobStatus::Done, 10, 2, 70, 70)
    );
    // Filters pick from the results, and do not look for more of them.
    let title = filter(|f| f.keywords = vec!["Post 1069".into()]);
    assert_eq!(run(search(3, title)).await.4, 1);
    let text = filter(|f| {
        f.keywords = vec!["rare".into()];
        f.scope = FilterScope::All;
    });
    assert_eq!(run(search(3, text)).await.4, 1);
    let most = filter(|f| f.max_posts = 2);
    assert_eq!(run(search(60, most)).await.4, 2);

    // The site is down.
    env.server.reset().await;
    let id = env.core.engine.create(search(5, no_text()));
    assert_eq!(env.wait(&id).await.status, JobStatus::Failed);
}

/// Creators answer questions there, and give the link that was missing.
#[tokio::test(flavor = "multi_thread")]
async fn links_and_passwords_in_comments_count_when_asked_for() {
    let env = env().await;
    let shelf = Shelf::on(&env).await;
    for id in ["1", "2"] {
        let mut p = post(id, &format!("Post {id}"), &[]);
        p["content"] = json!("<p>https://mega.nz/folder/abc#key</p>");
        shelf.posts.lock().unwrap().push(p);
    }
    // Those of the second post cannot be read.
    let said = json!([
        { "id": "a", "content": "Where is it?" },
        { "id": "b", "content": "Here: https://pixeldrain.com/u/xyz\nPassword: hunter2" },
        { "id": "c", "content": "Thanks! https://pixeldrain.com/u/xyz\nPassword: hunter2" },
    ]);
    let at = "/api/v1/patreon/user/7/post/1/comments".to_string();
    shelf.files.lock().unwrap().extend([
        (at.replace("/1/", "/2/"), b"broken".to_vec()),
        (at, said.to_string().into_bytes()),
    ]);
    let list = async |env: &Env| {
        let options = JobOverrides {
            mode: Some(DownloadMode::Links),
            ..Default::default()
        };
        let id = env.core.engine.create(creator_request(options));
        assert_eq!(env.wait(&id).await.status, JobStatus::Done);
        let name = "Pawchive/Aster Vale (patreon)/outside links.txt";
        let text = std::fs::read_to_string(env.out().join(name)).unwrap();
        std::fs::remove_file(env.out().join(name)).unwrap();
        (text, shelf.asked_for("/comments"))
    };
    let (text, asked) = list(&env).await;
    assert!(!text.contains("pixeldrain") && asked == 0, "{text}");
    env.core.settings.write().links_in_comments = true;
    let (text, asked) = list(&env).await;
    for once in ["https://mega.nz", "https://pixeldrain.com/u/xyz", "hunter2"] {
        assert_eq!(text.matches(once).count(), 1, "{text}");
    }
    assert_eq!(asked, 2);

    // In a normal download, a post that was downloaded is not looked at again.
    for asked in [2, 0] {
        let id = env
            .core
            .engine
            .create(creator_request(JobOverrides::default()));
        assert_eq!(env.wait(&id).await.status, JobStatus::Done);
        assert_eq!(shelf.asked_for("/comments"), asked);
    }
    let links = |id: &str| {
        let there = saved_names(&env);
        let name = there
            .iter()
            .find(|n| n.contains(&format!("[{id}]/links.txt")));
        std::fs::read_to_string(env.out().join(name.unwrap())).unwrap()
    };
    assert!(links("1").contains("https://pixeldrain.com/u/xyz"));
    assert!(!links("2").contains("pixeldrain"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_from_a_comment_opens_the_archive_of_the_post() {
    use std::io::Write;
    let env = env().await;
    let mut bytes = Vec::new();
    {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(&mut bytes));
        let options = zip::write::SimpleFileOptions::default()
            .with_aes_encryption(zip::AesMode::Aes256, "kitty");
        zip.start_file("page.txt", options).unwrap();
        zip.write_all(b"full resolution").unwrap();
        zip.finish().unwrap();
    }
    let pack = Fixture {
        hash: sha(&bytes),
        bytes,
        name: "pack.zip".into(),
    };
    env.mount_creator(vec![post("111", "Locked", &[&pack])])
        .await;
    env.serve(&pack).await;
    Mock::given(method("GET"))
        .and(path("/api/v1/patreon/user/7/post/111/comments"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!([{ "id": "a", "content": "Password: kitty" }])),
        )
        .mount(&env.server)
        .await;
    {
        let mut s = env.core.settings.write();
        s.links_in_comments = true;
        s.extract_archives = "delete".into();
    }
    let id = env.core.engine.create(creator_request(no_text()));
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    let saved = files_under(&env.out());
    let page = saved.iter().find(|p| p.ends_with("page.txt"));
    let page = page.unwrap_or_else(|| panic!("not unpacked: {saved:?}"));
    assert_eq!(std::fs::read(page).unwrap(), b"full resolution");
}

/// What is in an archive, by name.
fn entries_of(archive: &Path) -> Vec<(String, Vec<u8>)> {
    use std::io::Read;
    let mut zip = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
    let mut entries: Vec<_> = (0..zip.len())
        .map(|i| {
            let mut entry = zip.by_index(i).unwrap();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            (entry.name().unwrap().to_string(), bytes)
        })
        .collect();
    entries.sort();
    entries
}

#[tokio::test(flavor = "multi_thread")]
async fn a_post_becomes_a_comic_with_all_its_pages() {
    let env = env().await;
    let shelf = Shelf::on(&env).await;
    let names = ["z.png", "a.jfif", "clip.mp4", "layers.psd", "last.webp"];
    let files: Vec<_> = (0..5)
        .map(|n| Fixture::new(names[n], 60 + n, n as u8))
        .collect();
    for f in &files {
        let mut served = shelf.files.lock().unwrap();
        served.insert(f.data_path(), f.bytes.clone());
    }
    let mut comic = post("21", "Fog & <Sea>\u{1}", &files.iter().collect::<Vec<_>>());
    comic["tags"] = json!(["ink, black", "sea"]);
    comic["published"] = json!("2026-05-09T10:00:00");
    // Its first page was posted before, and there is a post without pages.
    let teaser = post("20", "Teaser", &[&files[0]]);
    let mut film = post("22", "Film", &[&files[2]]);
    film["published"] = Value::Null;
    shelf
        .posts
        .lock()
        .unwrap()
        .extend([comic, teaser, film.clone()]);
    env.core.settings.write().zip_max_size_mb = 1;
    let run = async |id: &str, mode: DownloadMode| {
        let options = JobOverrides {
            mode: Some(mode),
            save_comments: Some(true),
            ..Default::default()
        };
        let id = env.core.engine.create(refs_request(id, options));
        let job = env.wait(&id).await;
        assert_eq!(job.status, JobStatus::Done);
        shelf.asked_for("/data/")
    };
    assert_eq!(run("20", DownloadMode::Individual).await, 1);
    // The page that is here already is not downloaded again, but in it.
    assert_eq!(run("21", DownloadMode::Cbz).await, 4);
    let all = files_under(&env.out());
    let comic = all
        .iter()
        .find(|p| p.extension().is_some_and(|e| e == "cbz"));
    let comic = comic.unwrap();
    let name = comic.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(name, "Aster Vale - 2026-05-09 Fog & _Sea_ [21].cbz");
    let inside = entries_of(comic);
    let pages: Vec<_> = inside.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        pages,
        [
            "0001.png",
            "0002.jpg",
            "0005.webp",
            "ComicInfo.xml",
            "content.txt"
        ]
    );
    assert_eq!(inside[0].1, files[0].bytes);
    let xml = String::from_utf8(inside[3].1.clone()).unwrap();
    let want = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<ComicInfo>\n  \
        <Title>Fog &amp; &lt;Sea&gt;</Title>\n  <Series>Aster Vale</Series>\n  \
        <Summary>Body of Fog &amp; </Summary>\n  <Year>2026</Year>\n  <Month>5</Month>\n  \
        <Day>9</Day>\n  <Writer>Aster Vale</Writer>\n  <Penciller>Aster Vale</Penciller>\n  \
        <Tags>ink  black, sea</Tags>\n  <Web>https://pawchive.pw/patreon/user/7/post/21</Web>\n  \
        <PageCount>3</PageCount>\n</ComicInfo>\n";
    assert_eq!(xml, want);
    // What is no page is saved as ever.
    let names = saved_names(&env);
    for name in ["clip.mp4", "layers.psd"] {
        assert!(names.iter().any(|n| n.ends_with(name)), "{names:?}");
    }
    // Made once, it stays as it is.
    assert_eq!(run("21", DownloadMode::Cbz).await, 0);
    assert_eq!(entries_of(comic), inside);

    // A page changed on the disk is fetched, and no archive is taken for one.
    std::fs::remove_file(comic).unwrap();
    let first = all
        .iter()
        .find(|p| p.ends_with("1_z.png") || p.ends_with("01_z.png"));
    std::fs::write(first.unwrap(), b"painted over").unwrap();
    env.core
        .store
        .record_file(
            &files[0].hash,
            "patreon:7:20",
            &first.unwrap().to_string_lossy(),
            1,
        )
        .unwrap();
    assert_eq!(run("21", DownloadMode::Cbz).await, 3);
    assert_eq!(entries_of(comic), inside);
    // So is one that is known at a place where no picture is any more.
    for (n, at) in [(1, "gone/a.png"), (4, "no ending")] {
        let at = env.out().join(at);
        let post = "patreon:7:20";
        env.core
            .store
            .record_file(&files[n].hash, post, &at.to_string_lossy(), 1)
            .unwrap();
    }
    std::fs::remove_file(comic).unwrap();
    assert_eq!(run("21", DownloadMode::Cbz).await, 3);
    assert_eq!(entries_of(comic), inside);
    assert_eq!(run("22", DownloadMode::Cbz).await, 0);
    let kind = |p: &PathBuf| p.extension().is_some_and(|e| e == "cbz");
    let all = files_under(&env.out());
    assert_eq!(all.iter().filter(|p| kind(p)).count(), 1);
    // The picture that was saved by itself is still known as that.
    let known = env.core.store.path_of(&files[0].hash).unwrap();
    assert!(known.ends_with("z.png"), "{known}");

    // A page put first moves the others.
    let new = Fixture::new("cover.png", 70, 9);
    let served = (new.data_path(), new.bytes.clone());
    shelf.files.lock().unwrap().extend([served]);
    let mut edited = post("21", "Fog & <Sea>\u{1}", &[&new, &files[0], &files[4]]);
    edited["published"] = json!("2026-05-09T10:00:00");
    for p in shelf.posts.lock().unwrap().iter_mut() {
        if p["id"] == "21" {
            *p = edited.clone();
        }
    }
    assert_eq!(run("21", DownloadMode::Cbz).await, 1);
    let bytes = |name: &str| {
        let inside = entries_of(comic);
        inside.into_iter().find(|(n, _)| n == name).unwrap().1
    };
    assert_eq!(bytes("0001.png"), new.bytes);
    assert_eq!(bytes("0002.png"), files[0].bytes);
    assert_eq!(bytes("0003.webp"), files[4].bytes);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_a_new_file_replaces_is_not_known_any_more() {
    let env = env().await;
    let shelf = Shelf::on(&env).await;
    let old = shelf.put(0, 1, 1, true);
    {
        let mut s = env.core.settings.write();
        s.file_template = "same".into();
        s.conflict_action = pawchive_downloader_lib::settings::ConflictAction::Overwrite;
    }
    let run = async || {
        let id = env.core.engine.create(refs_request("1", no_text()));
        assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    };
    run().await;
    let path = env.core.store.path_of(&old.hash).unwrap();
    let new = Fixture::new("1.bin", 90, 90);
    let served = (new.data_path(), new.bytes.clone());
    shelf.files.lock().unwrap().extend([served]);
    let mut edited = post("1", "Post 1", &[&new]);
    edited["published"] = shelf.posts.lock().unwrap()[0]["published"].clone();
    shelf.posts.lock().unwrap()[0] = edited;
    run().await;
    assert_eq!(env.core.store.path_of(&new.hash), Some(path));
    assert_eq!(env.core.store.path_of(&old.hash), None);
}

// ------------------------------------------ copies, comics and their health

const COMIC: Option<DownloadMode> = Some(DownloadMode::Cbz);

fn as_mode(mode: Option<DownloadMode>) -> JobOverrides {
    JobOverrides { mode, ..no_text() }
}

/// Changes a bit of what `path` holds, as a bad disk does.
fn damage(path: &Path, what: &Fixture) {
    let mut bytes = std::fs::read(path).unwrap();
    let start = &what.bytes[..64];
    let at = bytes.windows(64).position(|w| w == start).unwrap();
    bytes[at + 5] ^= 1;
    std::fs::write(path, bytes).unwrap();
}

fn file_ending(env: &Env, end: &str) -> PathBuf {
    let mut files = files_under(&env.out()).into_iter();
    files
        .find(|p| p.to_string_lossy().ends_with(end))
        .unwrap_or_else(|| panic!("nothing ends with {end}: {:?}", saved_names(env)))
}

fn names_in(archive: &Path) -> Vec<String> {
    entries_of(archive)
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

impl Env {
    async fn get(&self, id: &str, options: JobOverrides) -> JobSummary {
        let id = self.core.engine.create(refs_request(id, options));
        self.wait(&id).await
    }

    /// How many files are healthy and damaged.
    fn health(&self) -> (usize, usize) {
        assert!(self.core.health.begin());
        self.core.health.run(self.core.store.list_saved_files());
        let status = self.core.health.status();
        (status.healthy, status.damaged)
    }

    async fn repair(&self) {
        for request in self.core.health.repair(&self.core.store).jobs {
            let job = self.wait(&self.core.engine.create(request)).await;
            assert_eq!(job.status, JobStatus::Done);
        }
    }
}

/// A comic has pages that are saved as single files, too. All of it is
/// checked, and all of it comes back.
#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_comic_comes_back_with_all_its_pages() {
    let env = env().await;
    let one = Fixture::new("one.png", 4000, 11);
    let two = Fixture::new("two.png", 4100, 12);
    let posts = vec![post("101", "A", &[&one]), post("102", "B", &[&one, &two])];
    env.mount_creator(posts).await;
    env.serve(&one).await;
    env.serve(&two).await;
    env.get("101", no_text()).await;
    env.get("102", as_mode(COMIC)).await;
    assert_eq!(env.health(), (2, 0));
    let comic = file_ending(&env, ".cbz");
    let pages = ["0001.png", "0002.png", "ComicInfo.xml"];
    env.core.settings.write().save_content = ContentFormat::None;
    // Damage in the page that is saved elsewhere, then in the other.
    for page in [&one, &two] {
        damage(&comic, page);
        assert_eq!(env.health(), (1, 1));
        env.repair().await;
        assert_eq!(names_in(&comic), pages);
        assert_eq!(env.health(), (2, 0));
    }
    // One that was deleted is not missed: its pages are there.
    std::fs::remove_file(&comic).unwrap();
    assert_eq!(env.health(), (1, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_copy_is_found_and_copied_again() {
    let env = env().await;
    env.core.settings.write().complete_folders = true;
    let both = Fixture::new("both.png", 4000, 16);
    let posts = vec![post("101", "A", &[&both]), post("102", "B", &[&both])];
    env.mount_creator(posts).await;
    env.serve(&both).await;
    env.get("101", no_text()).await;
    env.get("102", no_text()).await;
    let copy = file_ending(&env, "both.png");
    let copies = || {
        let all = files_under(&env.out()).into_iter();
        all.filter(|p| std::fs::read(p).unwrap() == both.bytes)
            .count()
    };
    assert_eq!((copies(), env.health()), (2, (2, 0)));
    // (Also when the setting is off by now.)
    env.core.settings.write().complete_folders = false;
    let second = files_under(&env.out())
        .into_iter()
        .find(|p| p.to_string_lossy().contains("[102]"))
        .unwrap();
    damage(&second, &both);
    assert_eq!(env.health(), (1, 1));
    env.repair().await;
    assert_eq!((copies(), env.health()), (2, (2, 0)));
    assert!(copy.exists() && second.exists());
}

/// Two posts have a file, and only the second its folder has it. Both are
/// damaged at once: each file comes back where it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_file_comes_back_to_the_post_that_had_it() {
    let env = env().await;
    let own = Fixture::new("own.png", 4000, 21);
    let both = Fixture::new("both.png", 4000, 22);
    let posts = vec![post("101", "A", &[&own, &both]), post("102", "B", &[&both])];
    env.mount_creator(posts).await;
    env.serve(&own).await;
    env.serve(&both).await;
    env.get("102", no_text()).await;
    env.get("101", no_text()).await;
    let saved = files_under(&env.out());
    assert_eq!(saved.len(), 2, "{saved:?}");
    for path in &saved {
        let whose = if path.ends_with("01_own.png") {
            &own
        } else {
            &both
        };
        damage(path, whose);
    }
    assert_eq!(env.health(), (0, 2));
    env.repair().await;
    for path in &saved {
        let whose = if path.ends_with("01_own.png") {
            &own
        } else {
            &both
        };
        assert_eq!(std::fs::read(path).unwrap(), whose.bytes, "{path:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_zip_of_one_file_comes_back_as_a_zip() {
    let env = env().await;
    let one = Fixture::new("one.png", 4000, 15);
    env.mount_creator(vec![post("101", "A", &[&one])]).await;
    env.serve(&one).await;
    env.get("101", as_mode(Some(DownloadMode::Zip))).await;
    let archive = files_under(&env.out()).remove(0);
    damage(&archive, &one);
    env.core.settings.write().save_content = ContentFormat::None;
    assert_eq!(env.health(), (0, 1));
    env.repair().await;
    assert_eq!(names_in(&archive), ["01_one.png"]);
    assert_eq!(files_under(&env.out()).len(), 2);
}

/// The details of a comic say how many pages it has: they are written anew
/// with a new page, and left alone without one.
#[tokio::test(flavor = "multi_thread")]
async fn the_details_of_a_comic_follow_its_pages() {
    let env = env().await;
    let one = Fixture::new("one.png", 4000, 17);
    let two = Fixture::new("two.png", 4100, 18);
    let details = |env: &Env| {
        let mut entries = entries_of(&file_ending(env, ".cbz")).into_iter();
        let info = entries.find(|(name, _)| name == "ComicInfo.xml").unwrap().1;
        String::from_utf8(info).unwrap()
    };
    for (title, files, pages, known_as) in [
        ("Old", vec![&one], 1, "Old"),
        ("New", vec![&one], 1, "Old"),
        ("New", vec![&one, &two], 2, "New"),
    ] {
        env.server.reset().await;
        env.mount_creator(vec![post("101", title, &files)]).await;
        env.serve(&one).await;
        env.serve(&two).await;
        env.core.settings.write().archive_template = "comic".into();
        env.get("101", as_mode(COMIC)).await;
        let text = details(&env);
        assert!(text.contains(&format!("<PageCount>{pages}<")), "{text}");
        assert!(text.contains(&format!("<Title>{known_as}<")), "{text}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_size_limit_is_for_copies_in_an_archive_too() {
    let env = env().await;
    env.core.settings.write().complete_folders = true;
    let big = Fixture::new("big.png", 40_000, 19);
    let small = Fixture::new("small.png", 500, 20);
    let posts = vec![post("101", "A", &[&big]), post("102", "B", &[&big, &small])];
    env.mount_creator(posts).await;
    env.serve(&big).await;
    env.serve(&small).await;
    env.get("101", no_text()).await;
    let filter = PostFilter {
        max_size_kb: 2,
        ..Default::default()
    };
    let mut options = as_mode(Some(DownloadMode::Zip));
    options.filter = Some(filter);
    env.get("102", options).await;
    assert_eq!(names_in(&file_ending(&env, ".zip")), ["02_small.png"]);
}

/// What one site lost, another may have.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_gone_on_one_site_is_asked_for_on_another() {
    let env = env().await;
    let a = Fixture::new("a.png", 900, 7);
    let mut kemono = post("101", "One", &[&a]);
    kemono["file"]["server"] = json!("https://n1.kemono.cr");
    env.mount_creator(vec![kemono]).await;
    let mut request = refs_request("101", no_text());
    if let JobRequest::Refs { refs, .. } = &mut request {
        refs[0].service = "patreon@kemono".into();
    }
    let job = env.wait(&env.core.engine.create(request)).await;
    assert_eq!(job.status, JobStatus::Failed);
    env.server.reset().await;
    env.mount_creator(vec![post("101", "One", &[&a])]).await;
    env.serve(&a).await;
    env.get("101", no_text()).await;
    assert_eq!(files_under(&env.out()).len(), 1);
}

/// One file of a cancelled download is tried again: the creator is not
/// complete with it, and the others come with the next download.
#[tokio::test(flavor = "multi_thread")]
async fn what_was_cancelled_is_downloaded_the_next_time() {
    let env = env().await;
    {
        let mut settings = env.core.settings.write();
        settings.stop_at_known = true;
        settings.concurrency = 1;
    }
    let files: Vec<Fixture> = (0..3u8)
        .map(|n| Fixture::new(&format!("f{n}.png"), 300, n))
        .collect();
    let posts = (0..3).map(|i| {
        let mut p = post(&format!("{}", 103 - i), "P", &[&files[i]]);
        p["published"] = json!(format!("2026-03-0{}T10:00:00", 3 - i));
        p
    });
    env.mount_creator(posts.collect()).await;
    let slow = ResponseTemplate::new(200).set_delay(Duration::from_secs(120));
    Mock::given(method("GET"))
        .and(path(files[0].data_path()))
        .respond_with(slow)
        .up_to_n_times(1)
        .mount(&env.server)
        .await;
    for f in &files {
        env.serve(f).await;
    }
    let id = env.core.engine.create(creator_request(no_text()));
    let mut tries = 0;
    let job = loop {
        let job = env.core.engine.job(&id).unwrap();
        let asked = env.server.received_requests().await.unwrap();
        let asked = asked.iter().any(|r| r.url.path() == files[0].data_path());
        if asked && job.request.is_none() {
            break job;
        }
        tries += 1;
        assert!(tries < 500, "never looked up");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    env.core.engine.act(&id, JobAction::Cancel);
    tokio::time::sleep(Duration::from_millis(200)).await;
    env.core.engine.retry_item(&id, &job.items[0].id);
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    assert_eq!(files_under(&env.out()).len(), 1);
    let again = env.core.engine.create(creator_request(no_text()));
    env.wait(&again).await;
    assert_eq!(files_under(&env.out()).len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_older_versions_with_one_number_are_both_saved() {
    let env = env().await;
    env.core.settings.write().save_older = true;
    let files = [("now.png", 21), ("a.png", 22), ("b.png", 23)];
    let files = files.map(|(name, seed)| Fixture::new(name, 900, seed));
    env.mount_creator(vec![post("101", "First", &[&files[0]])])
        .await;
    let older: Vec<Value> = (1..3)
        .map(|i| {
            let mut version = post("101", "Old", &[&files[i]]);
            version["revision_id"] = json!(1);
            version
        })
        .collect();
    Mock::given(method("GET"))
        .and(path("/api/v1/patreon/user/7/post/101/revisions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(older))
        .mount(&env.server)
        .await;
    for f in &files {
        env.serve(f).await;
    }
    let job = env.get("101", no_text()).await;
    assert_eq!(job.status, JobStatus::Done);
    let saved: Vec<Vec<u8>> = files_under(&env.out())
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect();
    assert!(files.iter().all(|f| saved.contains(&f.bytes)));
}

/// A file saved twice in one post is checked in both places.
#[tokio::test(flavor = "multi_thread")]
async fn both_files_are_checked_when_both_are_kept() {
    let env = env().await;
    {
        let mut settings = env.core.settings.write();
        settings.conflict_action = ConflictAction::Uniquify;
        settings.skip_downloaded = false;
    }
    let one = Fixture::new("one.png", 4000, 31);
    env.mount_creator(vec![post("101", "A", &[&one])]).await;
    env.serve(&one).await;
    env.get("101", no_text()).await;
    env.get("101", no_text()).await;
    let files = files_under(&env.out());
    assert_eq!((files.len(), env.health()), (2, (2, 0)));
    for (n, file) in files.iter().enumerate() {
        damage(file, &one);
        assert_eq!(env.health(), (1 - n, 1 + n));
    }
}

/// Paths below the download folder, `/` between them, and what is in archives.
fn all_names(env: &Env) -> Vec<String> {
    let mut names = Vec::new();
    for file in files_under(&env.out()) {
        let name = file.strip_prefix(env.out()).unwrap().to_string_lossy();
        let name = name.replace('\\', "/");
        match name.ends_with(".zip") {
            true => names.extend(names_in(&file).iter().map(|n| format!("{name}: {n}"))),
            false => names.push(name),
        }
    }
    names
}

/// The whole creator, waited for.
async fn whole_creator(env: &Env) -> JobSummary {
    let request = creator_request(JobOverrides::default());
    let id = env.core.engine.create(request);
    env.wait(&id).await
}

fn templates(env: &Env, folder: &str) {
    env.core.settings.write().folder_template = folder.into();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_post_queued_by_itself_and_with_its_creator_is_saved_once() {
    for (mode, conflict) in [
        (DownloadMode::Individual, ConflictAction::Skip),
        (DownloadMode::Individual, ConflictAction::Uniquify),
        (DownloadMode::Zip, ConflictAction::Uniquify),
    ] {
        let env = env().await;
        {
            let mut s = env.core.settings.write();
            s.download_mode = mode;
            s.conflict_action = conflict;
        }
        let (a, b) = (
            Fixture::new("a.png", 90_000, 1),
            Fixture::new("b.png", 90_000, 2),
        );
        env.mount_creator(vec![post("101", "One", &[&a, &b])]).await;
        env.serve(&a).await;
        env.serve(&b).await;
        let all = creator_request(JobOverrides::default());
        let one = refs_request("101", JobOverrides::default());
        for (id, _) in env.core.engine.create_all(vec![all, one]) {
            assert_eq!(env.wait(&id).await.status, JobStatus::Done);
        }
        assert_eq!(all_names(&env).len(), 3, "{:?}", all_names(&env));
    }
}

/// Texts belong to their post, not to a folder: they are saved once, also when
/// they are in an archive, or the folders have other names by now.
#[tokio::test(flavor = "multi_thread")]
async fn texts_are_not_saved_again_somewhere_else() {
    for (mode, videos, folder) in [
        (DownloadMode::Zip, true, "{creator}/{title} [{post_id}]"),
        (DownloadMode::Zip, false, "{creator}"),
        (DownloadMode::Individual, false, "{creator}/{title}"),
    ] {
        let env = env().await;
        {
            let mut s = env.core.settings.write();
            s.download_mode = mode;
            s.zip_videos_separately = videos;
            s.save_metadata = true;
        }
        templates(&env, folder);
        let a = Fixture::new("a.png", 900, 1);
        let v = Fixture::new("v.mp4", 900, 2);
        env.mount_creator(vec![post("101", "One", &[&a, &v])]).await;
        env.serve(&a).await;
        env.serve(&v).await;
        whole_creator(&env).await;
        let saved = all_names(&env);
        assert_eq!(saved.len(), 4, "{saved:?}");
        for folder in [folder, "{creator}", "{creator} {service}"] {
            templates(&env, folder);
            whole_creator(&env).await;
            assert_eq!(all_names(&env), saved, "{folder}");
        }
    }
}

/// What was not asked for the first time comes when it is; and a post whose
/// files another one has is told of by its text.
#[tokio::test(flavor = "multi_thread")]
async fn texts_a_post_lacks_come_later() {
    let env = env().await;
    let a = Fixture::new("a.png", 900, 1);
    env.mount_creator(vec![post("101", "One", &[&a]), post("102", "News", &[&a])])
        .await;
    env.serve(&a).await;
    let comments = "/api/v1/patreon/user/7/post/101/comments";
    let comment = json!([{ "id": "1", "commenter_name": "Birch", "content": "Nice" }]);
    Mock::given(path(comments))
        .respond_with(ResponseTemplate::new(200).set_body_json(comment))
        .expect(1)
        .mount(&env.server)
        .await;
    env.get("101", JobOverrides::default()).await;
    whole_creator(&env).await;
    let texts = |name: &str| all_names(&env).iter().filter(|n| n.ends_with(name)).count();
    assert_eq!((texts("content.txt"), texts("comments.txt")), (2, 0));
    env.core.settings.write().save_comments = true;
    for _ in 0..2 {
        whole_creator(&env).await;
        assert_eq!((texts("content.txt"), texts("comments.txt")), (2, 1));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_zip_that_was_unpacked_and_deleted_is_not_fetched_again() {
    let env = env().await;
    env.core.settings.write().extract_archives = "delete".into();
    templates(&env, "{creator}");
    // Two posts have one of the same name.
    let packs = ["one", "two"].map(|text| {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("in.txt", options).unwrap();
        std::io::Write::write_all(&mut writer, text.as_bytes()).unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        Fixture {
            hash: sha(&bytes),
            bytes,
            name: "pack.zip".into(),
        }
    });
    env.mount_creator(vec![
        post("101", "One", &[&packs[0]]),
        post("102", "Two", &[&packs[1]]),
    ])
    .await;
    for pack in &packs {
        env.serve(pack).await;
    }
    let asked = || async {
        let all = env.server.received_requests().await.unwrap();
        let files = all.iter().filter(|r| r.url.path().starts_with("/data/"));
        files.count()
    };
    for _ in 0..2 {
        whole_creator(&env).await;
        assert_eq!(asked().await, 2);
        let unpacked = all_names(&env);
        let unpacked = unpacked.iter().filter(|n| n.ends_with("/in.txt")).count();
        assert_eq!(unpacked, 2);
    }
    // Their folders are gone, too.
    std::fs::remove_dir_all(env.out()).unwrap();
    whole_creator(&env).await;
    assert_eq!(asked().await, 4);
}

/// The app is killed: its library as it is right then, opened by another one.
fn killed(env: &Env) -> Arc<Core> {
    let (from, to) = (env.dir.path().join("data"), env.dir.path().join("copy"));
    std::fs::create_dir_all(&to).unwrap();
    for name in ["library.db", "library.db-wal"] {
        std::fs::copy(from.join(name), to.join(name)).unwrap();
    }
    env.core.shutdown();
    Core::new(CoreOptions {
        data_dir: to,
        log_file: None,
        origin_override: Some(env.server.uri()),
        in_memory: false,
        fast_timing: true,
    })
    .unwrap()
}

/// An app with its library on the disk.
async fn env_on_disk(settings: Value) -> Env {
    let server = MockServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let core = Core::new(CoreOptions {
        data_dir: dir.path().join("data"),
        log_file: None,
        origin_override: Some(server.uri()),
        in_memory: false,
        fast_timing: true,
    })
    .unwrap();
    let mut all = json!({ "downloadDir": dir.path().join("out"), "minFreeSpaceMb": 0 });
    for (name, value) in settings.as_object().unwrap() {
        all[name] = value.clone();
    }
    let all = pawchive_downloader_lib::settings::coerce(&all);
    core.apply_settings(all).unwrap();
    core.start();
    Env { server, core, dir }
}

/// "Keep both" keeps both of two files, not one twice.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_doubles_nothing() {
    for mode in ["individual", "zip"] {
        let settings = json!({ "conflictAction": "uniquify", "downloadMode": mode });
        let mut env = env_on_disk(settings).await;
        let a = Fixture::new("a.png", 900, 1);
        env.mount_creator(vec![post("101", "One", &[&a])]).await;
        env.serve(&a).await;
        let id = env.core.engine.create(refs_request("101", no_text()));
        env.wait(&id).await;
        whole_creator(&env).await;
        let saved = all_names(&env);
        assert_eq!(saved.len(), 2, "{saved:?}");
        env.core = killed(&env);
        env.core.start();
        for job in env.core.engine.summaries() {
            assert_eq!(env.wait(&job.id).await.status, JobStatus::Done);
        }
        assert_eq!(all_names(&env), saved);
    }
}

/// Killed while the creator is looked up: a picture is there, the comments of
/// its post were still to come.
#[tokio::test(flavor = "multi_thread")]
async fn a_kill_loses_no_text() {
    let mut env = env_on_disk(json!({ "saveComments": true, "conflictAction": "uniquify" })).await;
    let a = Fixture::new("a.png", 900, 1);
    env.mount_creator(vec![post("101", "One", &[&a])]).await;
    env.serve(&a).await;
    let answer = json!([{ "id": "1", "commenter_name": "Birch", "content": "Nice" }]);
    let slow = Duration::from_secs(1);
    Mock::given(path("/api/v1/patreon/user/7/post/101/comments"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(answer)
                .set_delay(slow),
        )
        .mount(&env.server)
        .await;
    let id = (env.core.engine).create(creator_request(JobOverrides::default()));
    let there = |env: &Env| {
        let known = env.core.store.known_hashes(std::slice::from_ref(&a.hash));
        let post = env.core.store.texts_of("patreon:7:101");
        !known.is_empty() && post.contains("text")
    };
    for _ in 0..400 {
        if there(&env) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    env.core = killed(&env);
    env.core.start();
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    let names: Vec<String> = all_names(&env)
        .iter()
        .filter_map(|n| Some(n.rsplit_once('/')?.1.to_string()))
        .collect();
    assert_eq!(names, ["01_a.png", "comments.txt", "content.txt"]);
}

/// "Checking your browser" instead of the page with the link of a file: that
/// is a failure, which can be tried again.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_that_is_not_the_posts_is_a_failure() {
    let env = env().await;
    env.core.settings.write().max_retries = 0;
    let clip = Fixture::new("clip.mp4", 900, 6);
    let mut raw = post("105", "Clip", &[&clip]);
    raw["file"]["preview_only"] = json!(true);
    env.mount_creator(vec![raw]).await;
    let page = "/patreon/user/7/post/105";
    let wall = ResponseTemplate::new(200).set_body_string("<title>Just a moment...</title>");
    Mock::given(path(page))
        .respond_with(wall)
        .up_to_n_times(1)
        .mount(&env.server)
        .await;
    let link = r#"<a href="https://t4.pawchive.pw/f/abc/clip.mp4?s=sig" download="clip.mp4">"#;
    Mock::given(path(page))
        .respond_with(ResponseTemplate::new(200).set_body_string(format!("{link}x</a>")))
        .mount(&env.server)
        .await;
    Mock::given(path("/f/abc/clip.mp4"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(clip.bytes.clone()))
        .mount(&env.server)
        .await;
    let id = env.core.engine.create(refs_request("105", no_text()));
    assert_eq!(env.wait(&id).await.status, JobStatus::Failed);
    env.core.engine.act(&id, JobAction::Retry);
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn reuses_a_decomposed_post_folder_on_macos() {
    let env = env().await;
    let file = Fixture::new("photo.png", 300, 9);
    env.mount_creator(vec![post("104", "Café", &[&file])]).await;
    env.serve(&file).await;
    let parent = env.out().join("Pawchive/Aster Vale (patreon)");
    let folder = parent.join("2026-05-04 Cafe\u{301} [104]");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("existing.txt"), b"keep").unwrap();

    let id = env.core.engine.create(refs_request("104", no_text()));
    assert_eq!(env.wait(&id).await.status, JobStatus::Done);
    assert_eq!(std::fs::read_dir(parent).unwrap().count(), 1);
    assert_eq!(std::fs::read(folder.join("existing.txt")).unwrap(), b"keep");
    let files = env.core.store.list_known_files_with_time();
    assert_eq!(files.len(), 1);
    assert!(files_under(&folder)
        .iter()
        .any(|p| std::fs::read(p).unwrap() == file.bytes));
}
