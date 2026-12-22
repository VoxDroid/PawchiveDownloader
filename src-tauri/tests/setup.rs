//! The first-run setup screen: shown on a fresh install only, until finished.

use std::path::Path;
use std::sync::Arc;

use pawchive_downloader_lib::core::{Core, CoreOptions};
use pawchive_downloader_lib::store::Store;

fn open(data: &Path) -> Arc<Core> {
    Core::new(CoreOptions {
        data_dir: data.to_path_buf(),
        log_file: None,
        origin_override: Some("http://127.0.0.1:9".into()),
        in_memory: false,
        fast_timing: true,
    })
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_install_shows_the_setup_until_it_is_finished() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");

    let core = open(&data);
    assert!(
        core.setup_pending(),
        "a fresh install starts with the setup"
    );
    drop(core);

    // Closed before finishing: it shows again.
    let core = open(&data);
    assert!(core.setup_pending());
    core.finish_setup().unwrap();
    assert!(!core.setup_pending());
    drop(core);

    let core = open(&data);
    assert!(!core.setup_pending(), "finished once, it stays away");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_existing_library_never_shows_the_setup() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    // A library from a version without the setup screen: no mark in it.
    {
        let store = Store::open(&data.join("library.db")).unwrap();
        store.set("settings", &serde_json::json!({})).unwrap();
    }
    let core = open(&data);
    assert!(!core.setup_pending(), "updates skip the setup");
}

#[tokio::test(flavor = "multi_thread")]
async fn updating_keeps_the_layout_people_know() {
    let dir = tempfile::tempdir().unwrap();
    // A fresh install has the simplest layout, now and at the next start.
    let fresh = dir.path().join("fresh");
    for _ in 0..2 {
        let s = open(&fresh).settings();
        assert!(!s.side_menu && !s.details_panel);
        assert_eq!(s.post_view, "grid");
    }
    // Used before there were layouts, with and without a saved setting.
    for (name, stored) in [
        ("saved", Some(serde_json::json!({ "theme": "plum" }))),
        ("untouched", None),
    ] {
        let data = dir.path().join(name);
        {
            let store = Store::open(&data.join("library.db")).unwrap();
            if let Some(v) = &stored {
                store.set("settings", v).unwrap();
            }
        }
        let core = open(&data);
        let mut s = core.settings();
        assert!(s.side_menu && s.details_panel, "{name}");
        assert_eq!(s.post_view, "list", "{name}");
        if stored.is_some() {
            assert_eq!(s.theme, "plum", "the rest is untouched");
        }
        // The simple layout chosen later is not undone by a restart.
        s.side_menu = false;
        s.post_view = "grid".into();
        core.apply_settings(s).unwrap();
        drop(core);
        let s = open(&data).settings();
        assert!(!s.side_menu, "{name}");
        assert_eq!(s.post_view, "grid", "{name}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn tests_in_memory_never_show_the_setup() {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::new(CoreOptions {
        data_dir: dir.path().join("data"),
        log_file: None,
        origin_override: Some("http://127.0.0.1:9".into()),
        in_memory: true,
        fast_timing: true,
    })
    .unwrap();
    assert!(!core.setup_pending());
}
