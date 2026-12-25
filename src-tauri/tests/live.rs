//! Checks against the real pawchive.pw. Ignored by default so CI never
//! touches the site; run by hand with
//!   cargo test --test live -- --ignored --test-threads=1
//! Each test makes a handful of requests through the app's polite client.

use std::time::Duration;

use pawchive_downloader_lib::net::http::build_client;
use pawchive_downloader_lib::net::limiter::SiteLimiter;
use pawchive_downloader_lib::pawchive::client::PawchiveClient;
use pawchive_downloader_lib::pawchive::directory::{Directory, Sort};
use tokio_util::sync::CancellationToken;

/// A creator known to have comments, announcements and a fanbox account.
const SERVICE: &str = "fanbox";
const CREATOR: &str = "1176892";
const POST: &str = "12929940";
const OLDER: (&str, &str, &str) = ("patreon", "90256293", "170707106");

fn client() -> PawchiveClient {
    let http = build_client(&Default::default()).unwrap();
    let limiter = SiteLimiter::new(2, Duration::from_millis(1000));
    let client = PawchiveClient::new(http, limiter);
    client.configure(2, Duration::from_millis(1000));
    client
}

#[tokio::test]
#[ignore]
async fn live_creator_list_search() {
    let dir = tempfile::tempdir().unwrap();
    let directory = Directory::new(dir.path().to_path_buf());
    let cancel = CancellationToken::new();
    directory
        .ensure(
            &client(),
            chrono::Utc::now().timestamp_millis(),
            false,
            &cancel,
        )
        .await
        .unwrap();
    let all = directory.search("", None, Sort::Favorited, 5);
    println!(
        "{} creators; most favorited: {:?}",
        all.size,
        all.creators
            .iter()
            .map(|c| (&c.name, c.favorited))
            .collect::<Vec<_>>()
    );
    assert!(all.size > 10_000);
    let found = directory.search(CREATOR, None, Sort::Relevance, 5);
    assert_eq!(found.creators[0].id, CREATOR);
    assert!(dir.path().join("creators.json").exists());
}

#[tokio::test]
#[ignore]
async fn live_comments_announcements_and_links() {
    let c = client();
    let cancel = CancellationToken::new();
    let comments = c
        .get_comments(SERVICE, CREATOR, POST, &cancel)
        .await
        .unwrap();
    println!("{} comments", comments.len());
    assert!(comments.iter().all(|x| !x.id.is_empty()));
    let announcements = c
        .get_announcements(SERVICE, CREATOR, &cancel)
        .await
        .unwrap();
    println!("{} announcements", announcements.len());
    assert!(!announcements.is_empty());
    let linked = c.get_linked(SERVICE, CREATOR, &cancel).await.unwrap();
    println!("{} linked accounts", linked.len());
    let post = c.get_post(SERVICE, CREATOR, POST, &cancel).await.unwrap();
    println!("links {:?} passwords {:?}", post.links, post.passwords);
}

#[tokio::test]
#[ignore]
async fn live_kemono_and_coomer() {
    use pawchive_downloader_lib::pawchive::urls::Site;
    let c = client();
    let cancel = CancellationToken::new();
    let creator = c
        .get_creator("fanbox@kemono", CREATOR, &cancel)
        .await
        .unwrap();
    println!("kemono creator {} {}", creator.name, creator.icon_url);
    assert_eq!(creator.service, "fanbox@kemono");
    let page = c
        .get_creator_page("fanbox@kemono", CREATOR, 0, None, None, &cancel)
        .await
        .unwrap()
        .posts;
    println!("kemono posts {}", page.len());
    assert!(!page.is_empty());
    let first = &page[0];
    assert_eq!(first.service, "fanbox@kemono");
    assert!(first.url.starts_with("https://kemono.cr/fanbox/user/"));
    let file = first.files.first().expect("a file");
    println!("file {:?} thumb {:?}", file.url, file.thumbnail_url);
    assert!(file
        .url
        .as_deref()
        .unwrap()
        .starts_with("https://kemono.cr/data/"));
    for site in [Site::Kemono, Site::Coomer] {
        let recent = c
            .get_recent_posts(site, 0, None, &cancel)
            .await
            .unwrap()
            .posts;
        println!("{} recent {}", site.name(), recent.len());
        assert!(!recent.is_empty());
        assert!(recent[0].service.ends_with(&format!("@{}", site.id())));
    }
}

/// Issue 27: a Mega folder shared inside other shared folders, whose files
/// came out named by their handle and still encrypted. Every file must get
/// its real name, and a real file must decrypt and pass Mega's MAC check.
#[tokio::test]
#[ignore]
async fn live_mega_folder_inside_other_shares() {
    use pawchive_downloader_lib::hosts::{self, mega};
    let http = build_client(&Default::default()).unwrap();
    let cancel = CancellationToken::new();
    let files = hosts::resolve(
        &http,
        "https://mega.nz/folder/KotgSDaY#9ELgROMHalKV81hwrtjixg",
        &[],
        &cancel,
    )
    .await
    .unwrap();
    for f in &files {
        println!("{:>11} {}/{}", f.size.unwrap_or(0), f.folder, f.name);
    }
    assert_eq!(files.len(), 9);
    assert!(
        files.iter().all(|f| f.name.contains('.')),
        "every name decrypted"
    );
    for handle in ["CxclUJwQ", "Og8XjChR"] {
        assert!(files.iter().all(|f| f.name != handle));
    }
    // The smallest file: downloaded, decrypted, checked.
    let small = files
        .iter()
        .min_by_key(|f| f.size.unwrap_or(u64::MAX))
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (src, dest) = (dir.path().join("f.part"), dir.path().join("f"));
    let bytes = http
        .get(&small.url)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(Some(bytes.len() as u64), small.size);
    std::fs::write(&src, &bytes).unwrap();
    mega::decrypt_file(&src, &dest, small.mega.as_ref().unwrap()).unwrap();
    let head = std::fs::read(&dest).unwrap();
    println!("{} starts with {:02x?}", small.name, &head[..8]);

    // A file link of the same creator.
    let single = hosts::resolve(
        &http,
        "https://mega.nz/file/38tEEaKB#gbAX3Z-M6WL9nnPWhblnQ4n90hFSZz9hgsYOxljNfkQ",
        &[],
        &cancel,
    )
    .await
    .unwrap();
    println!("file link: {} ({:?} bytes)", single[0].name, single[0].size);
    assert!(single[0].name.contains('.'));

    // The same creator writes the key after the link, past a space: read
    // from the post's text, the link gets its key and the file opens.
    let text = "<p>trailer :  https://mega.nz/file/C59iTDIT #n9uLn5UMPxKP_3ve9LCwQ-IOnc5_OfUBsBlfjvfa04Q    Hello guys</p>";
    let links = pawchive_downloader_lib::pawchive::links::file_host_links(text);
    assert_eq!(links.len(), 1);
    let trailer = hosts::resolve(&http, &links[0], &[], &cancel)
        .await
        .unwrap();
    println!(
        "key after the link: {} ({:?} bytes)",
        trailer[0].name, trailer[0].size
    );
    assert!(trailer[0].name.contains('.'));
    // A wrong key is refused instead of saving noise.
    let wrong = hosts::resolve(
        &http,
        "https://mega.nz/file/C59iTDIT#AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        &[],
        &cancel,
    )
    .await;
    println!("wrong key: {wrong:?}");
    assert_eq!(wrong, Err(hosts::HostError::WrongKey));
}

/// What 2.5.0 goes by: posts of one tag, older versions of edited posts, and
/// the time the site last added something to a creator.
#[tokio::test]
#[ignore]
async fn live_tags_older_versions_and_news() {
    let c = client();
    let cancel = CancellationToken::new();
    // (The site's own list of new posts has no tags.)
    let recent = c
        .get_recent_posts(Default::default(), 1000, None, &cancel)
        .await
        .unwrap()
        .posts;
    let mut listed = Vec::new();
    for post in recent.iter().take(8) {
        let (service, id) = (&post.service, &post.creator_id);
        let page = c
            .get_creator_page(service, id, 0, None, None, &cancel)
            .await;
        listed.push(page.unwrap().posts);
    }
    let page = listed
        .iter()
        .find(|page| page.iter().any(|p| !p.tags.is_empty()))
        .unwrap();
    let post = page.iter().find(|p| !p.tags.is_empty()).unwrap();
    let (service, id, tag) = (&post.service, &post.creator_id, &post.tags[0]);
    let tagged = c
        .get_creator_page(service, id, 0, None, Some(tag), &cancel)
        .await
        .unwrap();
    println!(
        "{} posts on the first page with the tag",
        tagged.posts.len()
    );
    assert!(tagged.posts.iter().any(|p| p.id == post.id));
    assert!(tagged.posts.iter().all(|p| p.has_tag(tag)));
    let none = c
        .get_creator_page(service, id, 0, None, Some("no such tag here"), &cancel)
        .await
        .unwrap();
    assert_eq!((none.sent, none.posts.len()), (0, 0));

    let updated = c.get_creator(service, id, &cancel).await.unwrap().updated;
    let newest = page.iter().filter_map(|p| p.added.clone()).max();
    println!("last news {updated:?}, newest on the first page {newest:?}");
    assert!(updated.is_some() && updated >= newest);

    // A post known to have been edited after the site took it in.
    let (service, id, post) = OLDER;
    let now = c.get_post(service, id, post, &cancel).await.unwrap();
    assert!(now.may_have_older());
    let older = c.get_older(service, id, post, &cancel).await.unwrap();
    println!(
        "{} files now, {} in the older version",
        now.files.len(),
        older[0].post.files.len()
    );
    assert_eq!(older[0].post.id, now.id);
    // And one that never was.
    let plain = c.get_older(SERVICE, CREATOR, POST, &cancel).await.unwrap();
    assert!(plain.is_empty(), "{} versions", plain.len());
}

/// A tag of a creator, and a post with an older version, downloaded for real
/// into a folder that is gone afterwards. Large files are left out.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn live_downloads_of_a_tag_and_an_older_version() {
    use pawchive_downloader_lib::core::{Core, CoreOptions};
    use pawchive_downloader_lib::jobs::model::{JobRequest, SkipReason};
    use pawchive_downloader_lib::settings::ContentFormat;

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let core = Core::new(CoreOptions {
        data_dir: dir.path().join("data"),
        log_file: None,
        origin_override: None,
        in_memory: true,
        fast_timing: false,
    })
    .unwrap();
    {
        let mut s = core.settings.write();
        s.download_dir = out.to_string_lossy().into_owned();
        s.save_content = ContentFormat::Txt;
        s.save_older = true;
        s.post_dates = true;
        s.concurrency = 1;
        s.filter.max_size_kb = 400;
    }
    core.start();
    let cancel = CancellationToken::new();
    let (service, creator, post) = OLDER;
    let mut jobs = vec![(service.to_string(), creator.to_string(), None, post.into())];
    let c = client();
    let recent = c
        .get_recent_posts(Default::default(), 1000, None, &cancel)
        .await
        .unwrap()
        .posts;
    for new in recent.iter().take(12) {
        let (service, id) = (&new.service, &new.creator_id);
        let page = c
            .get_creator_page(service, id, 0, None, None, &cancel)
            .await
            .unwrap();
        let few = |p: &&_| {
            let p: &pawchive_downloader_lib::pawchive::types::Post = p;
            !p.tags.is_empty() && (1..5).contains(&p.files.len())
        };
        if let Some(p) = page.posts.iter().find(few) {
            let tag = Some(p.tags[0].clone());
            jobs.push((service.clone(), id.clone(), tag, p.id.clone()));
            break;
        }
    }
    assert_eq!(jobs.len(), 2);
    for (service, creator, tag, post) in jobs {
        let id = core.engine.create(JobRequest::Creator {
            service,
            creator_id: creator,
            query: None,
            tag,
            post_ids: Some(vec![post]),
            since: None,
            until: None,
            options: Default::default(),
        });
        let job = loop {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let jobs = core.engine.summaries();
            let job = jobs.into_iter().find(|j| j.id == id).unwrap();
            if job.status.finished() {
                break job;
            }
        };
        let items = core.engine.items(&id);
        let large = items
            .iter()
            .filter(|i| i.skip_reason == Some(SkipReason::Size));
        println!(
            "{:?}: {} saved, {} too large, {} failed",
            job.status,
            job.stats.done,
            large.count(),
            job.stats.failed
        );
        assert_eq!(job.stats.failed, 0);
    }
    let mut folders = vec![out];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                folders.push(entry.path());
                continue;
            }
            let date: chrono::DateTime<chrono::Utc> = meta.modified().unwrap().into();
            let name = entry.file_name();
            println!("{:>7} {} {name:?}", meta.len(), date.format("%Y-%m-%d"));
            assert!(meta.len() <= 400 * 1024);
        }
    }
}

/// The newest parts of 2.5.0 with a real post: a comic of it, its files found
/// by their content, and one that is damaged brought back from the site.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn live_comic_search_and_repair() {
    use pawchive_downloader_lib::core::{Core, CoreOptions};
    use pawchive_downloader_lib::jobs::model::{JobOverrides, JobRequest, PostRef};
    use pawchive_downloader_lib::pawchive::types::FileCategory;
    use pawchive_downloader_lib::settings::DownloadMode;

    let c = client();
    let cancel = CancellationToken::new();
    let recent = c
        .get_recent_posts(Default::default(), 1000, None, &cancel)
        .await
        .unwrap()
        .posts;
    let post = recent
        .into_iter()
        .find(|p| {
            let full = |f: &pawchive_downloader_lib::pawchive::types::PostFile| {
                f.category == FileCategory::Image && !f.preview_only && f.hash.is_some()
            };
            (2..5).contains(&p.files.len()) && p.files.iter().all(full)
        })
        .expect("a new post with a few pictures");
    let hash = post.files[0].hash.clone().unwrap();

    let dir = tempfile::tempdir().unwrap();
    let core = Core::new(CoreOptions {
        data_dir: dir.path().join("data"),
        log_file: None,
        origin_override: None,
        in_memory: true,
        fast_timing: false,
    })
    .unwrap();
    {
        let mut s = core.settings.write();
        s.download_dir = dir.path().join("out").to_string_lossy().into_owned();
        s.concurrency = 1;
    }
    core.start();
    let run = async |request: JobRequest| {
        let id = core.engine.create(request);
        loop {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let jobs = core.engine.summaries();
            let job = jobs.into_iter().find(|j| j.id == id).unwrap();
            if job.status.finished() {
                println!("{}: {:?}, {} saved", job.title, job.status, job.stats.done);
                assert_eq!(job.stats.failed, 0);
                break;
            }
        }
    };
    let saved_as = |mode| JobRequest::Refs {
        picks: Default::default(),
        title: None,
        creator: None,
        refs: vec![PostRef {
            service: post.service.clone(),
            creator_id: post.creator_id.clone(),
            post_id: post.id.clone(),
        }],
        options: JobOverrides {
            mode: Some(mode),
            ..Default::default()
        },
    };
    run(saved_as(DownloadMode::Cbz)).await;
    let comic = core.store.path_of(&hash).unwrap();
    assert!(comic.ends_with(".cbz"), "{comic}");
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&comic).unwrap()).unwrap();
    let info = zip.by_name("ComicInfo.xml").unwrap();
    let info = std::io::read_to_string(info).unwrap();
    assert!(info.contains(&format!("<PageCount>{}</PageCount>", post.files.len())));
    assert!(info.contains(&post.url), "{info}");
    drop(zip);

    let found = c
        .get_posts_with_file(
            pawchive_downloader_lib::pawchive::urls::Site::Pawchive,
            &hash,
            &cancel,
        )
        .await
        .unwrap();
    println!("the site knows the file from {} posts", found.len());
    assert!(found.iter().any(|p| p.id == post.id));

    // One byte of the comic turns, and its date stays.
    let sound = std::fs::read(&comic).unwrap();
    let date = std::fs::metadata(&comic).unwrap().modified().unwrap();
    let mut bytes = sound.clone();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    std::fs::write(&comic, &bytes).unwrap();
    let file = std::fs::File::options().write(true).open(&comic).unwrap();
    file.set_modified(date).unwrap();
    drop(file);
    let check = || {
        assert!(core.health.begin());
        core.health.run(core.store.list_known_files_with_time());
        core.health.status()
    };
    assert_eq!((check().damaged, check().healthy), (1, 0));
    let repair = core.health.repair(&core.store);
    assert_eq!((repair.again, repair.left), (1, 0));
    for job in repair.jobs {
        run(job).await;
    }
    let status = check();
    assert_eq!((status.damaged, status.healthy), (0, 1), "{status:?}");
    assert!(std::path::Path::new(&comic.replace(".cbz", " (damaged).cbz")).is_file());
}

/// A folder that does not exist: GoFile only says so to a visitor it accepts,
/// so a change of how its page asks shows here.
#[tokio::test]
#[ignore = "talks to the real site"]
async fn live_gofile_accepts_the_visitor() {
    use pawchive_downloader_lib::hosts::{resolve, HostError};
    let http = client().http();
    let cancel = CancellationToken::new();
    let found = resolve(&http, "https://gofile.io/d/zzZZ00", &[], &cancel).await;
    assert_eq!(found, Err(HostError::NotFound));
}

/// Kemono's Discord servers: one with a channel of two thousand messages.
#[tokio::test]
#[ignore = "talks to the real site"]
async fn live_discord_server() {
    const DISCORD: &str = "discord@kemono";
    const SERVER: &str = "963026080204214313";
    let c = client();
    let cancel = CancellationToken::new();
    let creator = c.get_creator(DISCORD, SERVER, &cancel).await.unwrap();
    println!("{}: {:?}", creator.name, creator.channels);
    let channel = creator.channels[0].id.as_str();
    let page = c.get_creator_page(DISCORD, SERVER, 100, None, Some(channel), &cancel);
    let page = page.await.unwrap();
    println!("{} posts", page.posts.len());
    assert!(page.full() && page.posts.iter().any(|p| !p.files.is_empty()));
    let first = &page.posts[0];
    let same = c.get_post(DISCORD, SERVER, &first.id, &cancel).await;
    assert_eq!(&same.unwrap(), first);
}
