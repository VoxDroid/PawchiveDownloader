//! The add-on from end to end with nothing from outside: the app's own
//! commands and events, a made-up model file from a mock server, pictures
//! drawn here and a made-up scorer in place of the model.

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::Receiver;
    use std::sync::Arc;
    use std::time::Duration;

    use image::{Rgb, RgbImage};
    use parking_lot::Mutex;
    use serde_json::{json, Value};
    use sha2::{Digest, Sha256};
    use tauri::test::MockRuntime;
    use tauri::Manager;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::super::filter::OUTPUTS;
    use super::super::tables::TABLE;
    use super::super::worker::{self, Listing, Scorer, Surroundings, Timing};
    use super::super::{Tagger, Wait};
    use crate::core::Core;
    use crate::testing::{app, block, core_in, events, invoke, wait_until, window};

    const FILE: &str = "/addons/ai-tags/model.onnx";

    /// Each colour a picture is drawn in, and the tag the made-up model sees in it.
    const SEEN: [([u8; 3], &str); 4] = [
        ([200, 0, 0], "red_hair"),
        ([0, 0, 200], "blue_hair"),
        ([0, 200, 0], "green_hair"),
        ([200, 200, 0], "hat"),
    ];

    /// The made-up model: the model's outputs, from the colour in the middle.
    struct Drawn(Arc<Mutex<Vec<&'static str>>>);

    impl Scorer for Drawn {
        fn scores(&self, rgb: &[u8], _: usize, _: &AtomicBool) -> Option<Vec<f32>> {
            let middle = (224 * 448 + 224) * 3;
            let colour = &rgb[middle..middle + 3];
            let (_, tag) = SEEN.iter().find(|(c, _)| c[..] == *colour).unwrap();
            self.0.lock().push(tag);
            let mut scores = vec![0.0; OUTPUTS];
            // (The first output says how harmless the picture is.)
            scores[0] = 1.0;
            let (output, _) = TABLE.iter().find(|(_, id)| id == tag).unwrap();
            scores[usize::from(*output)] = 1.0;
            Some(scores)
        }
    }

    /// The app's own surroundings, on a computer that is plugged in.
    struct Plugged(worker::Library);

    impl Surroundings for Plugged {
        fn list(&self) -> Option<Listing> {
            self.0.list()
        }

        fn waiting(&mut self) -> Option<Wait> {
            self.0.waiting().filter(|wait| *wait != Wait::Battery)
        }

        fn finished(&self) -> u64 {
            self.0.finished()
        }

        fn warn(&self, message: &str, detail: String) {
            self.0.warn(message, detail);
        }
    }

    /// One run of the app on a folder, wired as the app wires itself.
    struct Run {
        /// Held for the window and the events.
        _app: tauri::App<MockRuntime>,
        web: tauri::WebviewWindow<MockRuntime>,
        core: Arc<Core>,
        lists: Receiver<Value>,
        words: Receiver<Value>,
        /// What the made-up model was asked about, in this run.
        scored: Arc<Mutex<Vec<&'static str>>>,
        /// The model files that were opened.
        opened: Arc<Mutex<Vec<PathBuf>>>,
    }

    impl Drop for Run {
        fn drop(&mut self) {
            self.core.shutdown();
        }
    }

    impl Run {
        fn start(dir: &Path, origin: &str, model: &[u8]) -> Run {
            let core = core_in(dir, origin);
            {
                // The list names the made-up file in place of the real one.
                let mut addon = core.addons.addon.write();
                addon.size = model.len() as u64;
                addon.sha256 = hex::encode(Sha256::digest(model)).leak();
            }
            let scored: Arc<Mutex<Vec<&'static str>>> = Default::default();
            let opened: Arc<Mutex<Vec<PathBuf>>> = Default::default();
            let (seen, asked, model) = (scored.clone(), opened.clone(), model.to_vec());
            let open: worker::Open = Box::new(move |file, _| {
                // Only the file that was checked is ever given to the model.
                assert_eq!(std::fs::read(file)?, model);
                asked.lock().push(file.to_path_buf());
                Ok(Box::new(Drawn(seen.clone())) as Box<dyn Scorer>)
            });
            let timing = Timing {
                first: Duration::ZERO,
                between: Duration::from_millis(30),
                idle: Duration::from_secs(60),
                poll: Duration::from_millis(5),
                retry: Duration::from_millis(20),
            };
            let around = Box::new(Plugged(worker::Library::new(&core)));
            let tagger = Tagger::with(&core.data_dir, around, open, timing);
            core.addons.attach(tagger);
            let app = app();
            app.manage(Arc::clone(&core));
            let web = window(&app);
            let (lists, words) = (events(&app, "addons"), events(&app, "library-words"));
            crate::wire(app.handle(), &core);
            let started = Arc::clone(&core);
            block(async move { started.start() });
            Run {
                _app: app,
                web,
                core,
                lists,
                words,
                scored,
                opened,
            }
        }

        fn ok(&self, command: &str, args: Value) -> Value {
            invoke(&self.web, command, args).unwrap()
        }

        fn addon(&self) -> Value {
            self.ok("addons_list", json!({}))[0].clone()
        }

        fn press(&self, command: &str) {
            self.ok(command, json!({ "id": "ai-tags" }));
        }

        fn switch(&self, on: bool) {
            self.ok("addon_set_on", json!({ "id": "ai-tags", "on": on }));
        }

        /// Waits until this many pictures were looked at, which is all there are.
        fn looked_at(&self, pictures: u64) {
            let all = json!({ "done": pictures, "total": pictures, "failed": 0, "waiting": null });
            wait_until("the pictures to be looked at", || {
                let addon = self.addon();
                addon["state"] == "ready" && addon["work"] == all
            });
        }

        /// The id and post of each picture of the Library, by its file's name.
        fn library(&self) -> Vec<(String, String, String)> {
            let gallery = self.ok("library_media", json!({}));
            let posts = gallery["posts"].as_array().unwrap();
            let text = |value: &Value| value.as_str().unwrap().to_string();
            posts
                .iter()
                .flat_map(|post| {
                    let files = post["files"].as_array().unwrap();
                    files
                        .iter()
                        .map(|f| (text(&f["name"]), text(&f["hash"]), text(&post["key"])))
                })
                .collect()
        }

        /// The tags of each picture, by its file's name, as the viewer asks.
        fn tags(&self) -> BTreeSet<(String, String)> {
            let library = self.library();
            let ids: Vec<&str> = library.iter().map(|(_, id, _)| id.as_str()).collect();
            let found = self.ok("ai_tags", json!({ "ids": ids }));
            let mut tags = BTreeSet::new();
            for (name, id, _) in &library {
                for tag in found[id].as_array().into_iter().flatten() {
                    tags.insert((name.clone(), tag.as_str().unwrap().to_string()));
                }
            }
            tags
        }

        /// The names of the pictures in the posts a search for a tag finds, and
        /// that those posts say the computer saw it.
        fn search(&self, tag: &str) -> Vec<String> {
            let library = self.library();
            // (A word no post has in its own name or text.)
            let word = format!("x{tag}");
            let asked = json!({ "query": word, "tags": { &word: [tag] } });
            let hits = self.ok("library_search", asked);
            assert_eq!(hits["words"], json!([word]));
            let found: Vec<&str> = hits["posts"][0]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p.as_str().unwrap())
                .collect();
            let posts: Vec<&str> = library.iter().map(|(_, _, post)| post.as_str()).collect();
            let asked = json!({ "query": word, "posts": posts, "tags": [tag] });
            let in_posts = self.ok("library_found_in", asked);
            let mut names = Vec::new();
            for (name, _, post) in &library {
                let has = found.contains(&post.as_str());
                let seen = if has { json!([tag]) } else { json!([]) };
                assert_eq!(in_posts[post]["seen"], seen, "{name}");
                if has {
                    names.push(name.clone());
                }
            }
            names.sort();
            names
        }
    }

    /// Draws a picture of one colour into a post of its own in the download folder.
    fn draw(dir: &Path, name: &str, colour: [u8; 3], (width, height): (u32, u32)) {
        let folder = dir.join("out/Pawchive/Aster Vale (patreon)");
        let post = folder.join(format!("2026-11-02 {name} [{name}]"));
        std::fs::create_dir_all(&post).unwrap();
        let picture = RgbImage::from_pixel(width, height, Rgb(colour));
        picture.save(post.join(format!("{name}.png"))).unwrap();
    }

    /// Every file under a folder that has something to do with the add-on.
    fn of_the_add_on(folder: &Path) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let ours = ["addons", "ai-tags", "aitags", "model.onnx", "get.json"];
            if ours.iter().any(|part| name.contains(part)) {
                found.push(entry.path());
            } else if entry.path().is_dir() {
                found.extend(of_the_add_on(&entry.path()));
            }
        }
        found
    }

    fn pairs(tags: &[(&str, &str)]) -> BTreeSet<(String, String)> {
        let pair = |(name, tag): &(&str, &str)| (format!("{name}.png"), tag.to_string());
        tags.iter().map(pair).collect()
    }

    #[test]
    fn ai_tags_are_got_used_switched_off_and_removed_again() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let model: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let server = block(MockServer::start());
        let file = Mock::given(method("GET"))
            .and(path(FILE))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(model.clone()));
        block(file.mount(&server));
        let asked = || block(server.received_requests()).unwrap();
        draw(dir, "red", SEEN[0].0, (120, 120));
        draw(dir, "blue", SEEN[1].0, (120, 120));
        // A long strip is not judged.
        draw(dir, "strip", SEEN[0].0, (100, 600));

        // Before Get: nothing is asked of anyone and nothing is kept.
        let run = Run::start(dir, &server.uri(), &model);
        let addon = run.addon();
        assert_eq!(addon["state"], "absent");
        assert_eq!(
            (&addon["download"], &addon["installed"]),
            (&json!(300_000), &json!(0))
        );
        assert_eq!(run.library().len(), 3);
        assert_eq!(run.tags(), BTreeSet::new());
        assert_eq!(run.search("red_hair"), [""; 0]);
        assert!(asked().is_empty());
        assert!(of_the_add_on(&run.core.data_dir).is_empty());

        // Get: fetched, checked, switched on, and the pictures looked at.
        run.press("addon_get");
        run.looked_at(3);
        let addon = run.addon();
        assert_eq!((&addon["on"], &addon["kept"]), (&json!(true), &json!(true)));
        assert_eq!(addon["download"], 0);
        assert!(addon["installed"].as_u64().unwrap() > 300_000, "tags count");
        let installed = run.core.data_dir.join("addons/ai-tags/1/model.onnx");
        assert_eq!(std::fs::read(&installed).unwrap(), model);
        assert_eq!(*run.opened.lock(), std::slice::from_ref(&installed));
        assert!(asked().iter().all(|r| r.url.path() == FILE));
        let requests = asked().len();
        wait_until("the window to be told", || {
            run.lists
                .try_iter()
                .any(|list| list[0]["state"] == "ready" && list[0]["work"]["done"] == 3)
        });
        run.words.recv_timeout(Duration::from_secs(10)).unwrap();
        let both = pairs(&[("red", "red_hair"), ("blue", "blue_hair")]);
        assert_eq!(run.tags(), both);
        assert_eq!(run.search("red_hair"), ["red.png"]);
        assert_eq!(run.search("blue_hair"), ["blue.png"]);
        assert_eq!(run.search("hat"), [""; 0]);
        drop(run);

        // The next start: the file is checked again before it is used, nothing is
        // fetched, and only the new picture is looked at.
        draw(dir, "green", SEEN[2].0, (120, 120));
        let run = Run::start(dir, &server.uri(), &model);
        run.looked_at(4);
        assert_eq!(*run.scored.lock(), ["green_hair"]);
        assert_eq!(run.opened.lock().len(), 1);
        assert_eq!(asked().len(), requests);
        assert_eq!(run.search("red_hair"), ["red.png"]);
        drop(run);

        // A file that was changed is found out and not used; the tags stay.
        let mut changed = model.clone();
        changed[1000] ^= 1;
        std::fs::write(&installed, changed).unwrap();
        draw(dir, "hat", SEEN[3].0, (120, 120));
        let run = Run::start(dir, &server.uri(), &model);
        wait_until("damaged", || run.addon()["state"] == "damaged");
        assert_eq!(run.addon()["why"], "files");
        assert!(run.opened.lock().is_empty());
        let three = pairs(&[
            ("red", "red_hair"),
            ("blue", "blue_hair"),
            ("green", "green_hair"),
        ]);
        assert_eq!(run.tags(), three);
        run.press("addon_get");
        run.looked_at(5);
        assert_eq!(*run.scored.lock(), ["hat"]);
        assert!(asked().len() > requests);

        // Switched off: nothing is shown or worked out, and all is kept.
        run.switch(false);
        let addon = run.addon();
        assert_eq!(
            (&addon["on"], &addon["work"]),
            (&json!(false), &Value::Null)
        );
        assert_eq!(run.tags(), BTreeSet::new());
        assert_eq!(run.search("red_hair"), [""; 0]);
        assert!(run.core.data_dir.join("aitags.db").is_file());
        run.switch(true);
        run.looked_at(5);
        assert_eq!(run.search("hat"), ["hat.png"]);
        assert_eq!(*run.scored.lock(), ["hat"], "nothing twice");

        // Removed: the file, the tags and the folders are gone.
        run.press("addon_remove");
        let addon = run.addon();
        assert_eq!(addon["state"], "absent");
        assert_eq!(
            (&addon["kept"], &addon["installed"]),
            (&json!(false), &json!(0))
        );
        assert_eq!(run.tags(), BTreeSet::new());
        assert_eq!(run.search("red_hair"), [""; 0]);
        assert!(of_the_add_on(&run.core.data_dir).is_empty());
    }

    /// The names the window has for the tags are those of the table, no more and
    /// no less: a tag without a name would never be shown.
    #[test]
    fn every_tag_has_a_name_in_the_window_and_every_name_a_tag() {
        let english = include_str!("../../../../scripts/i18n-src/en.json");
        let english: serde_json::Map<String, Value> = serde_json::from_str(english).unwrap();
        let named: BTreeSet<&str> = english
            .keys()
            .filter_map(|key| key.strip_prefix("aiTag."))
            .collect();
        let table: BTreeSet<&str> = TABLE.iter().map(|(_, id)| *id).collect();
        assert_eq!(named, table);
    }
}
