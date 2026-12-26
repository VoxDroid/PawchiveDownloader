//! Writes a PDF of pictures as it goes, so that a long one takes no more
//! memory than its largest page.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{self, Write};

use sha2::{Digest, Sha256};

use super::picture::{Packing, Picture};

/// No side of a page may be longer or shorter, in points (1/72 inch).
const LONGEST: f64 = 14_400.0;
const SHORTEST: f64 = 3.0;
/// A page as large as its picture: 144 pixels to the inch.
const POINT_PER_PIXEL: f64 = 0.5;
/// Around a picture on paper: printers cannot reach the edge.
const MARGIN: f64 = 18.0;
/// A picture this much taller than the paper (a comic strip) goes over
/// several pages, for it would be a thin line on one.
const STRIP: f64 = 2.5;
/// But a line one pixel wide does not get thousands of them.
const MOST_PAGES: f64 = 500.0;

/// The numbers of the objects each file has once.
const CATALOG: u32 = 1;
const PAGES: u32 = 2;
const INFO: u32 = 3;
const OUTLINE: u32 = 4;

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Paper {
    /// Each page is as large as its picture.
    #[default]
    Picture,
    A4,
    Letter,
}

impl Paper {
    fn size(self) -> Option<(f64, f64)> {
        match self {
            Paper::Picture => None,
            Paper::A4 => Some((595.28, 841.89)),
            Paper::Letter => Some((612.0, 792.0)),
        }
    }
}

/// A page and where its picture is on it, from the lower left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spot {
    page: (f64, f64),
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    /// The part of the page a slice of a strip fills: its bottom and height.
    slice: Option<(f64, f64)>,
}

/// The pages a picture of this size takes.
fn spots((width, height): (f64, f64), paper: Paper) -> Vec<Spot> {
    let Some((short, long)) = paper.size() else {
        let scale = POINT_PER_PIXEL.min(LONGEST / width.max(height));
        let side = |pixels: f64| (pixels * scale).max(SHORTEST);
        let (width, height) = (side(width), side(height));
        return vec![Spot {
            page: (width, height),
            x: 0.0,
            y: 0.0,
            width,
            height,
            slice: None,
        }];
    };
    let page = if width > height {
        (long, short)
    } else {
        (short, long)
    };
    let (room_x, room_y) = (page.0 - 2.0 * MARGIN, page.1 - 2.0 * MARGIN);
    let full = height * room_x / width;
    if full > STRIP * room_y && full < MOST_PAGES * room_y {
        // (A sliver of a last page is not worth one.)
        let pages = (full / room_y - 0.02).ceil();
        let part = full / pages;
        return (1..=pages as u32)
            .map(|n| Spot {
                page,
                x: MARGIN,
                y: page.1 - MARGIN + part * f64::from(n - 1) - full,
                width: room_x,
                height: full,
                slice: Some((page.1 - MARGIN - part, part)),
            })
            .collect();
    }
    let scale = (room_x / width).min(room_y / height);
    let (width, height) = (width * scale, height * scale);
    vec![Spot {
        page,
        x: (page.0 - width) / 2.0,
        y: (page.1 - height) / 2.0,
        width,
        height,
        slice: None,
    }]
}

/// Puts the unit square a picture is drawn in where it belongs, turned the
/// way its camera was held.
fn matrix(spot: &Spot, turn: u8) -> [f64; 6] {
    let Spot {
        x,
        y,
        width: w,
        height: h,
        ..
    } = *spot;
    match turn {
        2 => [-w, 0.0, 0.0, h, x + w, y],
        3 => [-w, 0.0, 0.0, -h, x + w, y + h],
        4 => [w, 0.0, 0.0, -h, x, y + h],
        5 => [0.0, -h, -w, 0.0, x + w, y + h],
        6 => [0.0, -h, w, 0.0, x, y + h],
        7 => [0.0, h, w, 0.0, x, y],
        8 => [0.0, h, -w, 0.0, x + w, y],
        _ => [w, 0.0, 0.0, h, x, y],
    }
}

/// Text of any language, as PDF writes it.
fn text(words: &str) -> String {
    let mut out = String::from("<FEFF");
    for unit in words.encode_utf16() {
        let _ = write!(out, "{unit:04X}");
    }
    out + ">"
}

/// What a PDF says of itself.
#[derive(Debug, Clone, Default)]
pub struct About {
    pub title: String,
    pub author: String,
    /// When it was made: `20261224120000`, in UTC.
    pub made: String,
}

/// The first thing that goes wrong is kept and ends the writing; `finish`
/// (and `error`) tell it.
pub struct Writer<W: Write> {
    out: W,
    written: u64,
    error: Option<io::Error>,
    /// Where each object starts.
    offsets: Vec<u64>,
    pages: Vec<u32>,
    /// Names in the table of contents, with the page each leads to.
    marks: Vec<(String, u32)>,
    /// By their checksum: a profile can be large, and every picture have one.
    profiles: HashMap<[u8; 32], u32>,
}

impl<W: Write> Writer<W> {
    pub fn new(out: W) -> Self {
        let mut writer = Writer {
            out,
            written: 0,
            error: None,
            offsets: vec![0; OUTLINE as usize],
            pages: vec![],
            marks: vec![],
            profiles: HashMap::new(),
        };
        // (The second line tells programs that this is not a text file.)
        writer.put(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n");
        writer
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    pub fn pages(&self) -> usize {
        self.pages.len()
    }

    pub fn failed(&self) -> bool {
        self.error.is_some()
    }

    fn put(&mut self, bytes: &[u8]) {
        if self.error.is_none() {
            self.error = self.out.write_all(bytes).err();
            self.written += bytes.len() as u64;
        }
    }

    fn object(&mut self, number: u32, body: &str) {
        self.offsets[number as usize - 1] = self.written;
        self.put(format!("{number} 0 obj\n{body}\nendobj\n").as_bytes());
    }

    fn next(&mut self) -> u32 {
        self.offsets.push(0);
        self.offsets.len() as u32
    }

    fn stream(&mut self, entries: &str, data: &[u8]) -> u32 {
        let number = self.next();
        self.offsets[number as usize - 1] = self.written;
        let length = data.len();
        self.put(format!("{number} 0 obj\n<<{entries}/Length {length}>>\nstream\n").as_bytes());
        self.put(data);
        self.put(b"\nendstream\nendobj\n");
        number
    }

    fn picture(&mut self, picture: &Picture) -> u32 {
        let plain = match picture.colors {
            1 => "/DeviceGray",
            _ => "/DeviceRGB",
        };
        let space = match &picture.profile {
            None => plain.to_string(),
            Some(profile) => {
                let key: [u8; 32] = Sha256::digest(profile).into();
                let known = self.profiles.get(&key).copied();
                let number = known.unwrap_or_else(|| {
                    let entries = format!("/N {}/Alternate {plain}", picture.colors);
                    let number = self.stream(&entries, profile);
                    self.profiles.insert(key, number);
                    number
                });
                format!("[/ICCBased {number} 0 R]")
            }
        };
        let (width, height) = (picture.width, picture.height);
        let packing = match picture.packing {
            Packing::Jpeg => "/Filter/DCTDecode".to_string(),
            Packing::Png => format!(
                "/Filter/FlateDecode/DecodeParms<</Predictor 15/Colors {}/Columns {width}>>",
                picture.colors
            ),
        };
        let entries = format!(
            "/Type/XObject/Subtype/Image/Width {width}/Height {height}\
             /ColorSpace{space}/BitsPerComponent 8{packing}"
        );
        self.stream(&entries, &picture.data)
    }

    fn draw(&mut self, number: u32, turn: u8, spot: &Spot) {
        let [a, b, c, d, e, f] = matrix(spot, turn);
        let (width, height) = spot.page;
        let clip = spot.slice.map_or_else(String::new, |(bottom, tall)| {
            format!(
                "{} {bottom:.3} {:.3} {tall:.3} re W n\n",
                spot.x, spot.width
            )
        });
        let how = format!("q\n{clip}{a:.3} {b:.3} {c:.3} {d:.3} {e:.3} {f:.3} cm\n/P Do\nQ");
        let content = self.stream("", how.as_bytes());
        let page = self.next();
        self.object(
            page,
            &format!(
                "<</Type/Page/Parent {PAGES} 0 R/MediaBox[0 0 {width:.3} {height:.3}]\
                 /Resources<</XObject<</P {number} 0 R>>>>/Contents {content} 0 R>>"
            ),
        );
        self.pages.push(page);
    }

    /// The next page gets this name in the table of contents.
    pub fn mark(&mut self, name: &str) {
        // (The page is not there yet: its place among the pages.)
        self.marks.push((name.to_string(), self.pages.len() as u32));
    }

    pub fn add(&mut self, picture: &Picture, paper: Paper) {
        let number = self.picture(picture);
        for spot in spots(picture.shown(), paper) {
            self.draw(number, picture.turn, &spot);
        }
    }

    /// A page that is nothing but this picture, as wide as the paper.
    pub fn add_cover(&mut self, picture: &Picture, paper: Paper) {
        let number = self.picture(picture);
        let (width, _) = paper.size().unwrap_or((595.28, 0.0));
        let (w, h) = picture.shown();
        let height = (width * h / w).clamp(SHORTEST, LONGEST);
        let spot = Spot {
            page: (width, height),
            x: 0.0,
            y: 0.0,
            width,
            height,
            slice: None,
        };
        self.draw(number, picture.turn, &spot);
    }

    fn outline(&mut self) -> String {
        let marks = std::mem::take(&mut self.marks);
        // (A mark no page came after leads nowhere.)
        let mut marks: Vec<(String, u32)> = marks
            .into_iter()
            .filter_map(|(name, at)| Some((name, *self.pages.get(at as usize)?)))
            .collect();
        // The contents of one part are the file itself.
        if marks.len() < 2 {
            marks.clear();
        }
        let first = self.offsets.len() as u32 + 1;
        let last = self.offsets.len() as u32 + marks.len() as u32;
        let count = marks.len();
        for (name, page) in marks {
            let number = self.next();
            let mut links = String::new();
            if number > first {
                let _ = write!(links, "/Prev {} 0 R", number - 1);
            }
            if number < last {
                let _ = write!(links, "/Next {} 0 R", number + 1);
            }
            let name = text(&name);
            self.object(
                number,
                &format!("<</Title {name}/Parent {OUTLINE} 0 R{links}/Dest[{page} 0 R/Fit]>>"),
            );
        }
        match count {
            0 => String::from("<</Type/Outlines/Count 0>>"),
            _ => format!("<</Type/Outlines/First {first} 0 R/Last {last} 0 R/Count {count}>>"),
        }
    }

    /// Writes what holds the pages together. Says how large the file is.
    pub fn finish(mut self, about: &About) -> io::Result<u64> {
        let outline = self.outline();
        self.object(OUTLINE, &outline);
        let mut kids = String::new();
        for page in &self.pages {
            let _ = write!(kids, "{page} 0 R ");
        }
        let count = self.pages.len();
        self.object(
            PAGES,
            &format!("<</Type/Pages/Count {count}/Kids[{kids}]>>"),
        );
        // The table of contents is shown when there is one.
        let mode = match outline.contains("/First") {
            true => "/PageMode/UseOutlines",
            false => "",
        };
        self.object(
            CATALOG,
            &format!("<</Type/Catalog/Pages {PAGES} 0 R/Outlines {OUTLINE} 0 R{mode}>>"),
        );
        let (title, author) = (text(&about.title), text(&about.author));
        let (maker, made) = (text("Pawchive Downloader"), &about.made);
        self.object(
            INFO,
            &format!(
                "<</Title {title}/Author {author}/Creator {maker}/Producer {maker}\
                 /CreationDate(D:{made}Z)>>"
            ),
        );
        let start = self.written;
        let size = self.offsets.len() + 1;
        let mut table = format!("xref\n0 {size}\n0000000000 65535 f \n");
        for offset in &self.offsets {
            let _ = writeln!(table, "{offset:010} 00000 n ");
        }
        let _ = write!(
            table,
            "trailer\n<</Size {size}/Root {CATALOG} 0 R/Info {INFO} 0 R>>\n\
             startxref\n{start}\n%%EOF\n"
        );
        self.put(table.as_bytes());
        match self.error {
            Some(error) => Err(error),
            None => {
                self.out.flush()?;
                Ok(self.written)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(width: u32, height: u32) -> Picture {
        Picture {
            width,
            height,
            colors: 3,
            packing: Packing::Jpeg,
            data: b"the picture".to_vec(),
            profile: None,
            turn: 1,
        }
    }

    fn about() -> About {
        About {
            title: "猫 (1)".into(),
            author: "Aster".into(),
            made: "20261224120000".into(),
        }
    }

    /// The file, after checking that its table finds every object.
    fn finished(writer: Writer<&mut Vec<u8>>) -> usize {
        writer.finish(&about()).unwrap() as usize
    }

    fn checked(file: &[u8]) -> String {
        let text = String::from_utf8_lossy(file).into_owned();
        let find = |from: usize, what: &[u8]| {
            let at = file[from..].windows(what.len()).position(|w| w == what);
            from + at.unwrap()
        };
        let start = find(0, b"startxref\n") + 10;
        let end = find(start, b"\n");
        let table: usize = std::str::from_utf8(&file[start..end])
            .unwrap()
            .parse()
            .unwrap();
        assert!(file[table..].starts_with(b"xref\n0 "));
        let lines = std::str::from_utf8(&file[table..]).unwrap().lines();
        let rows: Vec<_> = lines
            .skip(3)
            .take_while(|l| l.ends_with(" n "))
            .map(|l| l[..10].parse::<usize>().unwrap())
            .collect();
        for (n, at) in rows.iter().enumerate() {
            let head = format!("{} 0 obj\n", n + 1);
            assert!(file[*at..].starts_with(head.as_bytes()), "{head}");
        }
        assert!(text.contains(&format!("/Size {}", rows.len() + 1)));
        text
    }

    #[test]
    fn a_page_is_as_large_as_its_picture() {
        let one = |size| spots(size, Paper::Picture)[0];
        assert_eq!(one((1000.0, 600.0)).page, (500.0, 300.0));
        assert_eq!(
            (one((1000.0, 600.0)).x, one((1000.0, 600.0)).width),
            (0.0, 500.0)
        );
        // Within what PDF allows.
        assert_eq!(one((100.0, 57_600.0)).page, (25.0, 14_400.0));
        assert_eq!(one((1.0, 1.0)).page, (3.0, 3.0));
    }

    #[test]
    fn on_paper_it_is_in_the_middle() {
        let [tall] = spots((1000.0, 1000.0), Paper::A4)[..] else {
            panic!("one page");
        };
        assert_eq!(tall.page, (595.28, 841.89));
        assert!((tall.width - 559.28).abs() < 0.001);
        assert!((tall.x + tall.width / 2.0 - 595.28 / 2.0).abs() < 0.001);
        assert!((tall.y + tall.height / 2.0 - 841.89 / 2.0).abs() < 0.001);
        let [wide] = spots((3000.0, 1000.0), Paper::Letter)[..] else {
            panic!("one page");
        };
        assert_eq!(wide.page, (792.0, 612.0));
    }

    #[test]
    fn a_comic_strip_goes_over_several_pages_without_a_gap() {
        let strip = spots((800.0, 12_000.0), Paper::Letter);
        assert_eq!(strip.len(), 12);
        let mut seen = 0.0;
        for spot in &strip {
            let (bottom, tall) = spot.slice.unwrap();
            // What is at the top of the slice, from the top of the picture.
            assert!((spot.y + spot.height - (bottom + tall) - seen).abs() < 0.001);
            assert!(bottom >= MARGIN - 0.001);
            seen += tall;
        }
        assert!((seen - strip[0].height).abs() < 0.001);
        // Unless it is no picture to look at.
        assert_eq!(spots((1.0, 2_000_000.0), Paper::A4).len(), 1);
    }

    #[test]
    fn turns_a_picture_the_way_its_camera_was_held() {
        let spot = spots((10.0, 10.0), Paper::Picture)[0];
        // Where the first pixel and the end of the first row are to be seen:
        // from the left, from the bottom.
        let corners = [
            ((0, 1), (1, 1)),
            ((1, 1), (0, 1)),
            ((1, 0), (0, 0)),
            ((0, 0), (1, 0)),
            ((0, 1), (0, 0)),
            ((1, 1), (1, 0)),
            ((1, 0), (1, 1)),
            ((0, 0), (0, 1)),
        ];
        for (turn, (first, end)) in (1..).zip(corners) {
            let [a, b, c, d, e, f] = matrix(&spot, turn);
            let seen = |u: f64, v: f64| {
                let (x, y) = (a * u + c * v + e, b * u + d * v + f);
                ((x / spot.width) as i32, (y / spot.height) as i32)
            };
            assert_eq!((seen(0.0, 1.0), seen(1.0, 1.0)), (first, end), "{turn}");
        }
    }

    #[test]
    fn writes_a_file_whose_parts_are_all_found() {
        let mut out = vec![];
        let mut writer = Writer::new(&mut out);
        writer.mark("First");
        writer.add_cover(&picture(20, 30), Paper::Picture);
        let mut colors = picture(200, 100);
        colors.profile = Some(b"what the colors mean".to_vec());
        writer.add(&colors, Paper::Picture);
        writer.mark("Second");
        writer.add(&colors, Paper::A4);
        writer.mark("Third");
        writer.add_cover(&picture(20, 30), Paper::Letter);
        let mut gray = picture(100, 2000);
        (gray.colors, gray.packing) = (1, Packing::Png);
        writer.add(&gray, Paper::A4);
        writer.mark("Nothing after it");
        assert_eq!(writer.pages(), 4 + spots((100.0, 2000.0), Paper::A4).len());
        assert!(!writer.failed());
        assert!(writer.written() > 0);
        let length = finished(writer);
        assert_eq!(length, out.len());
        let text = checked(&out);
        assert_eq!(text.matches("what the colors mean").count(), 1);
        assert_eq!(text.matches("/Dest[").count(), 3);
        assert!(text.contains("/Predictor 15/Colors 1/Columns 100"));
        assert!(text.contains("/Title <FEFF732B0020002800310029>"));
        assert!(text.contains("/PageMode/UseOutlines"));
        assert!(text.contains(" re W n\n"));
    }

    #[test]
    fn one_part_needs_no_table_of_contents() {
        let mut out = vec![];
        let mut writer = Writer::new(&mut out);
        writer.mark("Only");
        writer.add(&picture(20, 30), Paper::Picture);
        finished(writer);
        let text = checked(&out);
        assert!(!text.contains("/Dest[") && !text.contains("/PageMode"));
    }

    /// Takes so many bytes and no more, or none at the end.
    struct Full(usize, bool);

    impl Write for Full {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let took = bytes.len().min(self.0);
            self.0 -= took;
            Ok(took)
        }
        fn flush(&mut self) -> io::Result<()> {
            match self.1 {
                true => Ok(()),
                false => Err(io::ErrorKind::StorageFull.into()),
            }
        }
    }

    #[test]
    fn a_full_disk_is_told() {
        let mut writer = Writer::new(Full(100, true));
        writer.add(&picture(20, 30), Paper::Picture);
        assert!(writer.failed());
        assert!(writer.finish(&about()).is_err());
        assert!(Writer::new(Full(10_000, false)).finish(&about()).is_err());
        assert!(Writer::new(Full(10_000, true)).finish(&about()).is_ok());
    }
}
