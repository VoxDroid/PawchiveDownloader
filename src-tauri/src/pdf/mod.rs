//! "Make a PDF": pictures that are saved already, as the pages of a PDF. The
//! pictures are only read.

mod picture;
mod writer;

use std::io::BufWriter;
use std::path::{Path, PathBuf};

use base64::Engine as _;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::inside::Media;
use crate::jobs::transfer::{disk_words, numbered};
use crate::naming::sanitize::sanitize_segment;
use crate::organize::rename_new;
use picture::{prepare, Picture};
pub use writer::Paper;
use writer::{About, Writer};

/// A file goes on in another part from here: larger ones trouble many
/// programs that show PDFs.
const LARGEST: u64 = if cfg!(test) { 2 << 20 } else { 2 << 30 };
/// No picture file is larger than this.
const LARGEST_PICTURE: u64 = 512 * 1024 * 1024;
/// So many files are listed by name; all of them are counted.
const LISTED: usize = 200;

/// Some pictures under one name in the table of contents: a post.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chapter {
    pub title: String,
    /// A title page: a picture (base64) the window drew, for it has the
    /// letters of every language and a PDF would have to bring them along.
    #[serde(default)]
    pub cover: Option<String>,
    /// The pictures by their Library ids, in the order of the pages.
    pub files: Vec<String>,
}

/// One PDF to make.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    /// The file's, without its ending.
    pub name: String,
    pub title: String,
    #[serde(default)]
    pub author: String,
    pub chapters: Vec<Chapter>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub documents: Vec<Document>,
    /// Where they are saved: a folder "PDF" in the download folder, unless
    /// another one was chosen.
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub paper: Paper,
    #[serde(default)]
    pub smaller: bool,
    /// A new file after so many pages.
    #[serde(default)]
    pub split: Option<usize>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    #[default]
    Idle,
    Making,
    Stopped,
    Failed,
    Done,
}

/// A PDF that was made.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Made {
    pub path: String,
    pub pages: usize,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub phase: Phase,
    /// Pictures, of all the PDFs together.
    pub total: usize,
    pub done: usize,
    pub folder: String,
    /// The first ones; `made_count` has all.
    pub made: Vec<Made>,
    pub made_count: usize,
    pub bytes: u64,
    /// Pictures that are gone or cannot be read.
    pub left_out: usize,
    pub left_out_files: Vec<String>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Maker {
    status: Mutex<Status>,
    cancel: Mutex<CancellationToken>,
}

/// Why no more is made.
#[derive(Debug)]
enum End {
    Stopped,
    Failed(std::io::Error),
}

impl From<std::io::Error> for End {
    fn from(error: std::io::Error) -> Self {
        End::Failed(error)
    }
}

/// The files of one PDF while it is made. What did not get its name is
/// deleted when this goes.
#[derive(Default)]
struct Parts(Vec<(PathBuf, usize, u64)>);

impl Drop for Parts {
    fn drop(&mut self) {
        for (part, ..) in &self.0 {
            let _ = std::fs::remove_file(part);
        }
    }
}

type Out = Writer<BufWriter<std::fs::File>>;

/// Does something with the first name like this one that nothing has. `act`
/// itself says when a name is taken, so nothing can come in between.
fn with_free<T>(
    wanted: &Path,
    act: impl Fn(&Path) -> std::io::Result<T>,
) -> std::io::Result<(PathBuf, T)> {
    let mut n = 0;
    loop {
        let path = numbered(wanted, n);
        match act(&path) {
            Ok(done) => return Ok((path, done)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

fn read(picture: &Media) -> Result<Vec<u8>, String> {
    let text = |e: std::io::Error| e.to_string();
    let length = picture.size().map_err(text)?;
    if length > LARGEST_PICTURE {
        return Err("too large".into());
    }
    picture.read(0, length).map_err(text)
}

fn cover_of(chapter: &Chapter) -> Option<Picture> {
    let packed = chapter.cover.as_ref()?;
    let file = base64::engine::general_purpose::STANDARD
        .decode(packed)
        .ok()?;
    prepare(file, false).ok()
}

impl Maker {
    pub fn status(&self) -> Status {
        self.status.lock().clone()
    }

    pub fn stop(&self) {
        self.cancel.lock().cancel();
    }

    pub fn at_work(&self) -> bool {
        self.status.lock().phase == Phase::Making
    }

    /// Stops and gives it a moment to clean up, for when the app closes.
    pub fn stop_and_wait(&self) {
        self.stop();
        for _ in 0..60 {
            if !self.at_work() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// Claims the maker for this request; false when it is at work.
    pub fn begin(&self, request: &Request, folder: &Path) -> bool {
        let mut status = self.status.lock();
        if status.phase == Phase::Making {
            return false;
        }
        let chapters = request.documents.iter().flat_map(|d| &d.chapters);
        *status = Status {
            phase: Phase::Making,
            total: chapters.map(|c| c.files.len()).sum(),
            folder: folder.to_string_lossy().into_owned(),
            ..Default::default()
        };
        *self.cancel.lock() = CancellationToken::new();
        true
    }

    /// Makes the PDFs. `find` says where a picture is. Blocking: run it off
    /// the async threads.
    pub fn run(&self, request: &Request, find: impl Fn(&str) -> Option<Media>) {
        /// Also a run that broke off is over.
        struct Over<'a>(&'a Maker);
        impl Drop for Over<'_> {
            fn drop(&mut self) {
                let mut status = self.0.status.lock();
                if status.phase == Phase::Making {
                    status.phase = Phase::Stopped;
                }
                if std::thread::panicking() {
                    status.phase = Phase::Failed;
                    status.error = Some("internal error".into());
                }
            }
        }
        let _over = Over(self);
        let folder = PathBuf::from(&self.status.lock().folder);
        let made = request
            .documents
            .iter()
            .try_for_each(|document| self.make(document, request, &folder, &find));
        let mut status = self.status.lock();
        match made {
            Ok(()) => status.phase = Phase::Done,
            Err(End::Stopped) => {}
            Err(End::Failed(error)) => {
                status.phase = Phase::Failed;
                status.error = Some(disk_words(&error));
            }
        }
    }

    fn leave_out(&self, what: String) {
        let mut status = self.status.lock();
        status.left_out += 1;
        if status.left_out_files.len() < LISTED {
            status.left_out_files.push(what);
        }
    }

    fn make(
        &self,
        document: &Document,
        request: &Request,
        folder: &Path,
        find: impl Fn(&str) -> Option<Media>,
    ) -> Result<(), End> {
        let cancel = self.cancel.lock().clone();
        let name = sanitize_segment(&document.name, "Pictures");
        let about = About {
            title: document.title.clone(),
            author: document.author.clone(),
            made: chrono::Utc::now().format("%Y%m%d%H%M%S").to_string(),
        };
        let split = request.split.unwrap_or(usize::MAX).max(1);
        let mut parts = Parts::default();
        let mut open: Option<Out> = None;
        'chapters: for chapter in &document.chapters {
            let mut cover = cover_of(chapter);
            let mut named = false;
            for id in &chapter.files {
                if cancel.is_cancelled() {
                    return Err(End::Stopped);
                }
                let picture = find(id);
                let ready = match &picture {
                    Some(picture) => {
                        seam!("pdf", picture.name().display());
                        read(picture).and_then(|file| prepare(file, request.smaller))
                    }
                    None => Err("missing".into()),
                };
                self.status.lock().done += 1;
                let Ok(ready) = ready else {
                    self.leave_out(picture.map_or(id.clone(), |p| p.name().display().to_string()));
                    continue;
                };
                let full = |w: &Out| w.pages() >= split || w.written() >= LARGEST;
                if let Some(whole) = open.take_if(|w| full(w)) {
                    close(whole, &about, &mut parts)?;
                    named = false;
                }
                let writer = match &mut open {
                    Some(writer) => writer,
                    None => {
                        let wanted = folder.join(match parts.0.len() {
                            0 => format!("{name}.pdf.part"),
                            // (Not all names tried again for each of thousands.)
                            n => format!("{name} {n}.pdf.part"),
                        });
                        let (part, file) = with_free(&wanted, |p| std::fs::File::create_new(p))?;
                        parts.0.push((part, 0, 0));
                        open.insert(Writer::new(BufWriter::new(file)))
                    }
                };
                if !named {
                    writer.mark(&chapter.title);
                    named = true;
                }
                if let Some(cover) = cover.take() {
                    writer.add_cover(&cover, request.paper);
                }
                writer.add(&ready, request.paper);
                // (A full disk: no need to read the other pictures.)
                if writer.failed() {
                    break 'chapters;
                }
            }
        }
        if let Some(last) = open {
            close(last, &about, &mut parts)?;
        }
        let several = parts.0.len() > 1;
        for n in 1.. {
            let Some((part, pages, bytes)) = parts.0.first().cloned() else {
                break;
            };
            let name = match several {
                true => format!("{name} (part {n}).pdf"),
                false => format!("{name}.pdf"),
            };
            let (path, ()) = with_free(&folder.join(name), |to| rename_new(&part, to))?;
            parts.0.remove(0);
            let mut status = self.status.lock();
            status.made_count += 1;
            status.bytes += bytes;
            if status.made.len() < LISTED {
                status.made.push(Made {
                    path: path.to_string_lossy().into_owned(),
                    pages,
                    bytes,
                });
            }
        }
        Ok(())
    }
}

/// Completes the newest part.
fn close(writer: Out, about: &About, parts: &mut Parts) -> std::io::Result<()> {
    let pages = writer.pages();
    let bytes = writer.finish(about)?;
    let part = parts.0.last_mut().expect("a part");
    (part.1, part.2) = (pages, bytes);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::seam;
    use image::{DynamicImage, ImageFormat, RgbImage};

    struct Desk {
        dir: tempfile::TempDir,
        maker: Maker,
    }

    fn desk() -> Desk {
        let desk = Desk {
            dir: tempfile::tempdir().unwrap(),
            maker: Maker::default(),
        };
        std::fs::create_dir(desk.out()).unwrap();
        desk
    }

    impl Desk {
        fn out(&self) -> PathBuf {
            self.dir.path().join("PDF")
        }

        fn draw(&self, name: &str, width: u32, height: u32) -> String {
            let mut seed = 1u32;
            let noise = RgbImage::from_fn(width, height, |_, _| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                image::Rgb([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8])
            });
            let format = ImageFormat::from_path(name).unwrap();
            let path = self.dir.path().join(name);
            DynamicImage::from(noise)
                .save_with_format(path, format)
                .unwrap();
            name.into()
        }

        fn run(&self, request: &Request) -> Status {
            assert!(self.maker.begin(request, &self.out()));
            assert!(!self.maker.begin(request, &self.out()));
            self.maker.run(request, |id| {
                (id != "unknown").then(|| Media::file(self.dir.path().join(id)))
            });
            self.maker.status()
        }

        fn names(&self) -> Vec<String> {
            let entries = std::fs::read_dir(self.out()).unwrap().flatten();
            let mut names: Vec<_> = entries
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    }

    fn chapter(title: &str, files: &[&str]) -> Chapter {
        Chapter {
            title: title.into(),
            cover: None,
            files: files.iter().map(|f| f.to_string()).collect(),
        }
    }

    fn document(name: &str, chapters: Vec<Chapter>) -> Document {
        Document {
            name: name.into(),
            title: name.into(),
            author: "Aster".into(),
            chapters,
        }
    }

    fn request(documents: Vec<Document>) -> Request {
        Request {
            documents,
            ..Default::default()
        }
    }

    #[test]
    fn makes_a_pdf_for_each_post_and_never_replaces_one() {
        let desk = desk();
        let (a, b) = (desk.draw("a.png", 30, 20), desk.draw("b.jpg", 20, 30));
        std::fs::write(desk.dir.path().join("c.png"), "no picture").unwrap();
        std::fs::write(desk.out().join("One.pdf"), "mine").unwrap();
        let asked = request(vec![
            document(
                "One",
                vec![chapter("One", &[&a, "gone.png", &b, "unknown"])],
            ),
            document("T/wo?", vec![chapter("Two", &[&b])]),
            document("Three", vec![chapter("Three", &["c.png"])]),
        ]);
        let status = desk.run(&asked);
        assert_eq!(status.phase, Phase::Done);
        assert_eq!((status.total, status.done), (6, 6));
        assert_eq!(status.left_out, 3);
        assert!(status.left_out_files[0].ends_with("gone.png"));
        assert_eq!(status.left_out_files[1], "unknown");
        assert_eq!(desk.names(), ["One (1).pdf", "One.pdf", "T_wo_.pdf"]);
        assert_eq!(std::fs::read(desk.out().join("One.pdf")).unwrap(), b"mine");
        let pages: Vec<_> = status.made.iter().map(|m| m.pages).collect();
        assert_eq!(pages, [2, 1]);
        for made in &status.made {
            assert_eq!(std::fs::metadata(&made.path).unwrap().len(), made.bytes);
        }
        assert_eq!(
            status.bytes,
            status.made.iter().map(|m| m.bytes).sum::<u64>()
        );
    }

    #[test]
    fn the_pictures_are_only_read() {
        let desk = desk();
        let names = [
            desk.draw("a.png", 30, 20),
            desk.draw("b.jpg", 1700, 1800),
            desk.draw("c.webp", 9, 9),
        ];
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        let look = |name: &String| {
            let path = desk.dir.path().join(name);
            let time = path.metadata().unwrap().modified().unwrap();
            (std::fs::read(path).unwrap(), time)
        };
        for name in &names {
            let file = std::fs::File::options()
                .write(true)
                .open(desk.dir.path().join(name));
            file.unwrap().set_modified(old).unwrap();
        }
        let before: Vec<_> = names.iter().map(look).collect();
        for (smaller, paper) in [(false, Paper::Picture), (true, Paper::A4)] {
            let files: Vec<&str> = names.iter().map(String::as_str).collect();
            let mut asked = request(vec![document("Read", vec![chapter("Read", &files)])]);
            (asked.smaller, asked.paper) = (smaller, paper);
            let status = desk.run(&asked);
            assert_eq!((status.phase, status.left_out), (Phase::Done, 0));
        }
        let after: Vec<_> = names.iter().map(look).collect();
        assert!(after == before, "a picture was changed");
    }

    #[test]
    fn a_long_pdf_goes_on_in_another_file() {
        let desk = desk();
        let a = desk.draw("a.png", 8, 8);
        let mut first = chapter("One", &[&a, &a, &a]);
        let cover = std::fs::read(desk.dir.path().join(&a)).unwrap();
        first.cover = Some(base64::engine::general_purpose::STANDARD.encode(cover));
        // What is no picture is no title page.
        let mut second = chapter("Two", &[&a]);
        second.cover = Some("?".into());
        let mut third = chapter("Three", &[&a]);
        third.cover = Some("AAAA".into());
        let mut asked = request(vec![document("Long", vec![first, second, third])]);
        asked.split = Some(2);
        let status = desk.run(&asked);
        assert_eq!(status.made_count, 3);
        let pages: Vec<_> = status.made.iter().map(|m| m.pages).collect();
        assert_eq!(pages, [2, 2, 2]);
        assert_eq!(
            desk.names(),
            [
                "Long (part 1).pdf",
                "Long (part 2).pdf",
                "Long (part 3).pdf"
            ]
        );
    }

    #[test]
    fn also_one_that_gets_too_large_for_most_programs() {
        let desk = desk();
        let big = desk.draw("big.png", 900, 900);
        let asked = request(vec![document("Big", vec![chapter("Big", &[&big, &big])])]);
        assert_eq!(desk.run(&asked).made_count, 2);
    }

    #[test]
    fn a_file_too_large_to_be_a_picture_is_not_read() {
        let desk = desk();
        let huge = std::fs::File::create(desk.dir.path().join("huge.png")).unwrap();
        huge.set_len(LARGEST_PICTURE + 1).unwrap();
        let asked = request(vec![document("Huge", vec![chapter("Huge", &["huge.png"])])]);
        let status = desk.run(&asked);
        assert_eq!((status.phase, status.left_out), (Phase::Done, 1));
        assert!(desk.names().is_empty());
    }

    #[test]
    fn only_the_first_files_are_listed() {
        let desk = desk();
        let a = desk.draw("a.png", 4, 4);
        let many = LISTED + 1;
        let documents = vec![document("Many", vec![chapter("Many", &[&a, "gone"])]); many];
        let status = desk.run(&request(documents));
        assert_eq!((status.made_count, status.left_out), (many, many));
        assert_eq!(status.made.len(), LISTED);
        assert_eq!(status.left_out_files.len(), LISTED);
    }

    #[test]
    fn stopping_keeps_what_was_finished_and_nothing_else() {
        let desk = desk();
        let (a, b) = (desk.draw("a.png", 9, 9), desk.draw("stop.png", 9, 9));
        let asked = request(vec![
            document("One", vec![chapter("One", &[&a])]),
            document("Two", vec![chapter("Two", &[&a, &b, &a])]),
        ]);
        let place = desk.dir.path().join("stop.png");
        assert!(desk.maker.begin(&asked, &desk.out()));
        std::thread::scope(|threads| {
            let (tell, told) = std::sync::mpsc::channel();
            let (go, goes) = std::sync::mpsc::channel::<()>();
            let goes = parking_lot::Mutex::new(goes);
            let _step = seam::testing::at("pdf", place.display(), move |_| {
                tell.send(()).unwrap();
                goes.lock().recv().unwrap();
            });
            let run = threads.spawn(|| {
                desk.maker
                    .run(&asked, |id| Some(Media::file(desk.dir.path().join(id))));
            });
            told.recv().unwrap();
            assert_eq!(desk.names(), ["One.pdf", "Two.pdf.part"]);
            // The app closes: it waits, but not for ever.
            desk.maker.stop_and_wait();
            assert!(desk.maker.at_work());
            go.send(()).unwrap();
            desk.maker.stop_and_wait();
            assert!(!desk.maker.at_work());
            run.join().unwrap();
        });
        assert_eq!(desk.maker.status().phase, Phase::Stopped);
        assert_eq!(desk.names(), ["One.pdf"]);
        // Another run starts anew.
        assert_eq!(desk.run(&asked_again(&a)).phase, Phase::Done);
    }

    fn asked_again(file: &str) -> Request {
        request(vec![document("Again", vec![chapter("Again", &[file])])])
    }

    #[test]
    fn a_run_that_breaks_off_is_over() {
        let desk = desk();
        let asked = asked_again("a.png");
        assert!(desk.maker.begin(&asked, &desk.out()));
        let run = std::panic::AssertUnwindSafe(|| desk.maker.run(&asked, |_| panic!("broken")));
        assert!(std::panic::catch_unwind(run).is_err());
        let status = desk.maker.status();
        assert_eq!((status.phase, desk.maker.at_work()), (Phase::Failed, false));
        assert_eq!(status.error.as_deref(), Some("internal error"));
    }

    #[test]
    fn says_when_the_folder_is_gone() {
        let desk = desk();
        let a = desk.draw("a.png", 9, 9);
        std::fs::remove_dir(desk.out()).unwrap();
        let status = desk.run(&asked_again(&a));
        assert_eq!(status.phase, Phase::Failed);
        assert!(status.error.is_some());
    }

    /// Another program that keeps the unfinished file to itself, from the
    /// second picture on.
    #[cfg(windows)]
    fn disturbed(
        desk: &Desk,
        pictures: [&str; 3],
        split: Option<usize>,
        hold: impl Fn(&Path) -> std::fs::File + Send + Sync + 'static,
    ) -> Status {
        let part = desk.out().join("Again.pdf.part");
        let kept = std::sync::Arc::new(Mutex::new(None));
        let keep = kept.clone();
        let _step = seam::testing::at(
            "pdf",
            desk.dir.path().join(pictures[1]).display(),
            move |_| {
                keep.lock().get_or_insert_with(|| hold(&part));
            },
        );
        let mut asked = request(vec![document("Again", vec![chapter("Again", &pictures)])]);
        asked.split = split;
        let status = desk.run(&asked);
        kept.lock().take();
        status
    }

    #[cfg(windows)]
    #[test]
    fn a_disk_that_takes_no_more_ends_it() {
        for split in [None, Some(2)] {
            let desk = desk();
            let (a, big) = (desk.draw("a.png", 9, 9), desk.draw("big.png", 200, 200));
            let small = desk.draw("small.png", 9, 9);
            let pictures = match split {
                None => [a.as_str(), &big, &a],
                Some(_) => [a.as_str(), &small, &a],
            };
            let status = disturbed(&desk, pictures, split, |part| {
                let file = std::fs::File::open(part).unwrap();
                file.lock().unwrap();
                file
            });
            assert_eq!(status.phase, Phase::Failed);
            // The rest was not even read.
            assert_eq!(status.done, if split.is_none() { 2 } else { 3 });
            assert!(desk.names().is_empty());
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_file_that_cannot_get_its_name_ends_it() {
        use std::os::windows::fs::OpenOptionsExt;
        let desk = desk();
        let (a, b) = (desk.draw("a.png", 9, 9), desk.draw("b.png", 9, 9));
        let status = disturbed(&desk, [&a, &b, &a], None, |part| {
            // (Others may read and write it, but not rename it.)
            let mut open = std::fs::File::options();
            open.read(true).share_mode(3).open(part).unwrap()
        });
        assert_eq!((status.phase, status.made_count), (Phase::Failed, 0));
    }
}
