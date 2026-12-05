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
        .get_creator_page("fanbox@kemono", CREATOR, 0, None, &cancel)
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
    let trailer = hosts::resolve(&http, &links[0], &cancel).await.unwrap();
    println!(
        "key after the link: {} ({:?} bytes)",
        trailer[0].name, trailer[0].size
    );
    assert!(trailer[0].name.contains('.'));
    // A wrong key is refused instead of saving noise.
    let wrong = hosts::resolve(
        &http,
        "https://mega.nz/file/C59iTDIT#AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        &cancel,
    )
    .await;
    println!("wrong key: {wrong:?}");
    assert_eq!(wrong, Err(hosts::HostError::WrongKey));
}
