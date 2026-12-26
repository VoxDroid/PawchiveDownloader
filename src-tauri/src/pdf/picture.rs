//! A picture as a PDF can hold it. JPEG files go in as they are, byte for
//! byte; other kinds are unpacked and packed again without loss.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};

/// A small file that claims a huge picture is refused by the memory it would
/// take.
const MOST_MEMORY: u64 = 512 * 1024 * 1024;
/// "Smaller" pictures have this many pixels on their short side at most. (By
/// the long one, a comic strip would become unreadable.)
const SHORT_SIDE: u32 = 1600;
const SMALLER_QUALITY: u8 = 80;
/// For pictures with some loss already, in a packing a PDF does not know (WebP)
/// or not well (JPEG in print colors, or cut off): no more loss anyone sees.
const FINE_QUALITY: u8 = 95;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Packing {
    /// A JPEG file.
    Jpeg,
    /// Rows of bytes as a PNG file packs them.
    Png,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// 1 for grays, 3 for red, green and blue.
    pub colors: u8,
    pub packing: Packing,
    pub data: Vec<u8>,
    /// What its colors mean exactly (an ICC profile).
    pub profile: Option<Vec<u8>>,
    /// How it is to be turned, as cameras note it (1 to 8, 1 is not at all).
    pub turn: u8,
}

impl Picture {
    /// Its size the way it is to be seen.
    pub fn shown(&self) -> (f64, f64) {
        let (w, h) = (f64::from(self.width), f64::from(self.height));
        if self.turn > 4 {
            (h, w)
        } else {
            (w, h)
        }
    }
}

/// What a JPEG says of itself: width, height and colors. None when a PDF
/// cannot hold it as it is.
fn jpeg_head(file: &[u8]) -> Option<(u32, u32, u8)> {
    let two = |at: usize| Some(usize::from(*file.get(at)?) << 8 | usize::from(*file.get(at + 1)?));
    let mut at = 2;
    loop {
        if *file.get(at)? != 0xff {
            return None;
        }
        let marker = *file.get(at + 1)?;
        // (Any number of fill bytes may stand before a marker.)
        if marker == 0xff {
            at += 1;
            continue;
        }
        let length = two(at + 2)?;
        match marker {
            // Baseline, extended and progressive, 8 bits a color.
            0xc0..=0xc2 => {
                let colors = *file.get(at + 9)?;
                // (Three that call themselves R, G and B are mistaken for
                // the usual kind.)
                let named = |n: usize, name| file.get(at + 10 + 3 * n) == Some(&name);
                let plain = named(0, b'R') && named(1, b'G') && named(2, b'B');
                let fits = file[at + 4] == 8 && matches!(colors, 1 | 3) && !plain;
                let side = |at: usize| u32::from(file[at]) << 8 | u32::from(file[at + 1]);
                let (height, width) = (side(at + 5), side(at + 7));
                // Programs are strict with one that is cut off: it is unpacked, as
                // far as it goes, and packed again.
                // (A small copy before this place has an end of its own.)
                let whole = file[at..].windows(2).rev().any(|w| w == [0xff, 0xd9]);
                return (fits && whole && width > 0 && height > 0)
                    .then_some((width, height, colors));
            }
            // The picture before its size: not a JPEG anyone writes.
            0xda => return None,
            _ => {}
        }
        at += 2 + length;
    }
}

/// The profile, if it is one for so many colors.
fn fitting(profile: Option<Vec<u8>>, colors: u8) -> Option<Vec<u8>> {
    let kind: &[u8] = if colors == 1 { b"GRAY" } else { b"RGB " };
    profile.filter(|p| p.get(16..20) == Some(kind))
}

/// Whether a WebP file is packed with loss, as nearly all are.
fn is_lossy_webp(file: &[u8]) -> bool {
    !file.windows(4).take(4096).any(|w| w == b"VP8L")
}

fn as_jpeg(image: &DynamicImage, quality: u8) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let encoder = JpegEncoder::new_with_quality(&mut out, quality);
    // (A side can be too long for a JPEG.)
    image.write_with_encoder(encoder).ok()?;
    Some(out)
}

/// The rows of a picture, packed as in a PNG file.
fn as_rows(image: &DynamicImage) -> Vec<u8> {
    let mut png = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut png, CompressionType::Default, FilterType::Adaptive);
    image
        .write_with_encoder(encoder)
        .expect("written to memory");
    let mut rows = Vec::new();
    let mut rest = &png[8..];
    while let [a, b, c, d, kind @ ..] = rest {
        let length = u32::from_be_bytes([*a, *b, *c, *d]) as usize;
        if kind.starts_with(b"IDAT") {
            rows.extend_from_slice(&kind[4..4 + length]);
        }
        rest = &rest[length + 12..];
    }
    rows
}

/// Grays or red, green and blue, 8 bits each, on white paper where it is
/// transparent.
fn on_paper(image: DynamicImage) -> DynamicImage {
    if !image.color().has_alpha() {
        return match image.color().has_color() {
            true => DynamicImage::ImageRgb8(image.into_rgb8()),
            false => DynamicImage::ImageLuma8(image.into_luma8()),
        };
    }
    let from = image.into_rgba8();
    let mut paper = image::RgbImage::new(from.width(), from.height());
    for (to, p) in paper.pixels_mut().zip(from.pixels()) {
        let a = u16::from(p[3]);
        to.0 = [p[0], p[1], p[2]].map(|c| ((u16::from(c) * a + 255 * (255 - a)) / 255) as u8);
    }
    DynamicImage::ImageRgb8(paper)
}

/// Makes a file ready for a PDF; `smaller` trades fineness for size.
pub fn prepare(file: Vec<u8>, smaller: bool) -> Result<Picture, String> {
    let text = |e: image::ImageError| e.to_string();
    let format = image::guess_format(&file).map_err(text)?;
    let head = (format == ImageFormat::Jpeg)
        .then(|| jpeg_head(&file))
        .flatten();
    let mut reader = ImageReader::with_format(Cursor::new(&file), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MOST_MEMORY);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(text)?;
    // (Neither is worth leaving the picture out for.)
    let turn = decoder.orientation().map_or(1, |o| o.to_exif());
    let profile = decoder.icc_profile().ok().flatten();
    let as_it_is = |file: Vec<u8>, (width, height, colors), profile| Picture {
        width,
        height,
        colors,
        packing: Packing::Jpeg,
        data: file,
        profile: fitting(profile, colors),
        turn,
    };
    if let (Some(head), false) = (head, smaller) {
        drop(decoder);
        return Ok(as_it_is(file, head, profile));
    }
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 {
        return Err("empty".into());
    }
    if decoder.total_bytes() > MOST_MEMORY {
        return Err("too large".into());
    }
    let mut image = on_paper(DynamicImage::from_decoder(decoder).map_err(text)?);
    let short = image.width().min(image.height());
    let shrink = smaller && short > SHORT_SIDE;
    if shrink {
        let scaled =
            |side: u32| (u64::from(side) * u64::from(SHORT_SIDE) / u64::from(short)) as u32;
        let (width, height) = (scaled(image.width()), scaled(image.height()));
        // (Finer ways need several times the memory of the picture.)
        image = image.thumbnail_exact(width, height);
    }
    let jpeg = match format {
        _ if smaller => as_jpeg(&image, SMALLER_QUALITY),
        ImageFormat::Jpeg => as_jpeg(&image, FINE_QUALITY),
        ImageFormat::WebP if is_lossy_webp(&file) => as_jpeg(&image, FINE_QUALITY),
        _ => None,
    };
    // (Line art can be smaller without loss, but what had some loss already
    // is many times larger without more.)
    let lossless = head.is_some() || !matches!(format, ImageFormat::Jpeg | ImageFormat::WebP);
    let worth = |jpeg: &Vec<u8>| shrink || !(smaller && lossless) || jpeg.len() < file.len();
    let jpeg = jpeg.filter(worth);
    if let (Some(head), None) = (head, &jpeg) {
        return Ok(as_it_is(file, head, profile));
    }
    let (packing, data) = match jpeg {
        Some(jpeg) => (Packing::Jpeg, jpeg),
        None => (Packing::Png, as_rows(&image)),
    };
    let colors = image.color().channel_count();
    Ok(Picture {
        width: image.width(),
        height: image.height(),
        colors,
        packing,
        data,
        profile: fitting(profile, colors),
        turn,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use image::{GrayImage, Rgb, RgbImage, Rgba, RgbaImage};

    const LOSSY_WEBP: &str = "UklGRmgAAABXRUJQVlA4IFwAAAAQBACdASoYABAAPrVOoUmnJKOhMAgA4BaJbACdMoRwN6SAYIEaQq6hqAD+9FF4ysjhoMpasc77c+4sSmrMw5nfC91rGdDaTQAxjUxfLGDr9aO1ubdgaGBfhoAAAA==";
    const PRINT_JPEG: &str = "/9j/7gAOQWRvYmUAZAAAAAAA/9sAQwANCQoLCggNCwoLDg4NDxMgFRMSEhMnHB4XIC4pMTAuKS0sMzpKPjM2RjcsLUBXQUZMTlJTUjI+WmFaUGBKUVJP/8AAFAgAEAAYBEMRAE0RAFkRAEsRAP/EAB8AAAEFAQEBAQEBAAAAAAAAAAABAgMEBQYHCAkKC//EALUQAAIBAwMCBAMFBQQEAAABfQECAwAEEQUSITFBBhNRYQcicRQygZGhCCNCscEVUtHwJDNicoIJChYXGBkaJSYnKCkqNDU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6g4SFhoeIiYqSk5SVlpeYmZqio6Slpqeoqaqys7S1tre4ubrCw8TFxsfIycrS09TV1tfY2drh4uPk5ebn6Onq8fLz9PX29/j5+v/aAA4EQwBNAFkASwAAPwDhtL7VyP8AYn+xUVenV2Ol9qP7E/2KKK7HS+1H9if7FFFeO6X2r0n+xP8AYoorsdL7Uf2J/sUUV2Ol9qP7E/2KKK//2Q==";

    fn unpack(packed: &str) -> Vec<u8> {
        base64::engine::general_purpose::STANDARD
            .decode(packed)
            .unwrap()
    }

    fn slope(width: u32, height: u32) -> DynamicImage {
        let at = |x, y| Rgb([(x * 7) as u8, (y * 11) as u8, 90]);
        RgbImage::from_fn(width, height, at).into()
    }

    fn saved(image: &DynamicImage, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(vec![]);
        image.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    /// The rows in a PNG file of their own again, as any program reads them.
    fn as_png(picture: &Picture) -> DynamicImage {
        fn part(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
            let body = [kind, data].concat();
            let crc = body.iter().fold(!0u32, |crc, byte| {
                (0..8).fold(crc ^ u32::from(*byte), |c, _| {
                    (c >> 1) ^ (0xedb8_8320 * (c & 1))
                })
            });
            out.extend((data.len() as u32).to_be_bytes());
            out.extend(body);
            out.extend((!crc).to_be_bytes());
        }
        assert_eq!(picture.packing, Packing::Png);
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut head = picture.width.to_be_bytes().to_vec();
        head.extend(picture.height.to_be_bytes());
        head.extend([8, if picture.colors == 1 { 0 } else { 2 }, 0, 0, 0]);
        part(&mut out, b"IHDR", &head);
        part(&mut out, b"IDAT", &picture.data);
        part(&mut out, b"IEND", &[]);
        image::load_from_memory(&out).unwrap()
    }

    /// Puts a part of a JPEG file right after its start.
    fn with_part(jpeg: &[u8], marker: u8, data: &[u8]) -> Vec<u8> {
        let length = (data.len() as u16 + 2).to_be_bytes();
        [&jpeg[..2], &[0xff, marker], &length, data, &jpeg[2..]].concat()
    }

    fn noted(jpeg: &[u8], turn: u8) -> Vec<u8> {
        let tiff = [
            b"Exif\0\0MM\0*\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01\0".as_slice(),
            &[turn, 0, 0, 0, 0, 0, 0],
        ]
        .concat();
        with_part(jpeg, 0xe1, &tiff)
    }

    #[test]
    fn a_jpeg_goes_in_as_it_is() {
        let file = saved(&slope(30, 20), ImageFormat::Jpeg);
        let picture = prepare(file.clone(), false).unwrap();
        assert_eq!((picture.width, picture.height, picture.colors), (30, 20, 3));
        assert_eq!((&picture.data, picture.turn), (&file, 1));
        assert_eq!(picture.packing, Packing::Jpeg);
        assert_eq!(picture.shown(), (30.0, 20.0));

        let file = noted(&file, 6);
        let picture = prepare(file.clone(), false).unwrap();
        assert_eq!(picture.shown(), (20.0, 30.0));
        assert_eq!((picture.data, picture.turn), (file, 6));

        let gray = saved(&slope(9, 9).into_luma8().into(), ImageFormat::Jpeg);
        assert_eq!(prepare(gray, false).unwrap().colors, 1);
    }

    #[test]
    fn a_jpeg_that_a_pdf_cannot_hold_is_packed_again() {
        let whole = saved(&slope(64, 64), ImageFormat::Jpeg);
        let cut = whole[..whole.len() - 40].to_vec();
        for file in [cut, unpack(PRINT_JPEG)] {
            assert_eq!(jpeg_head(&file), None);
            let picture = prepare(file.clone(), false).unwrap();
            assert_eq!((picture.packing, picture.colors), (Packing::Jpeg, 3));
            assert_ne!(picture.data, file);
            assert!(jpeg_head(&picture.data).is_some());
        }
    }

    #[test]
    fn reads_what_a_jpeg_says_of_itself() {
        let file = saved(&slope(30, 20), ImageFormat::Jpeg);
        assert_eq!(jpeg_head(&file), Some((30, 20, 3)));
        // Fill bytes before a marker.
        let filled = [&file[..2], &[0xff, 0xff], &file[2..]].concat();
        assert_eq!(jpeg_head(&filled), Some((30, 20, 3)));
        let odd = |at: usize, byte: u8| {
            let mut odd = file.clone();
            odd[at] = byte;
            odd
        };
        let size = file.windows(2).position(|w| w == [0xff, 0xc0]).unwrap();
        for none in [
            odd(2, 0),
            // 12 bits a color; no height; one color too many.
            odd(size + 4, 12),
            odd(size + 6, 0),
            odd(size + 8, 0),
            odd(size + 9, 2),
            // Colors of another kind.
            {
                let mut rgb = file.clone();
                for (n, name) in b"RGB".iter().enumerate() {
                    rgb[size + 10 + 3 * n] = *name;
                }
                rgb
            },
            // The picture before its size.
            odd(size + 1, 0xda),
            file[..2].to_vec(),
            file[..3].to_vec(),
            file[..4].to_vec(),
            file[..5].to_vec(),
            file[..size + 6].to_vec(),
            file[..size + 8].to_vec(),
            file[..size + 9].to_vec(),
        ] {
            assert_eq!(jpeg_head(&none), None);
        }
    }

    #[test]
    fn what_the_colors_mean_goes_along() {
        let profile = |kind: &[u8]| [&[7; 16], kind, &[7; 20]].concat();
        let with = |kind| {
            let data = [b"ICC_PROFILE\0\x01\x01".as_slice(), &profile(kind)].concat();
            let jpeg = saved(&slope(9, 9), ImageFormat::Jpeg);
            prepare(with_part(&jpeg, 0xe2, &data), false).unwrap()
        };
        assert_eq!(with(b"RGB ").profile, Some(profile(b"RGB ")));
        // One for other colors would spoil it.
        assert_eq!(with(b"GRAY").profile, None);
        assert_eq!(fitting(Some(profile(b"GRAY")), 1), Some(profile(b"GRAY")));
    }

    #[test]
    fn other_kinds_are_packed_without_loss() {
        let image = slope(30, 20);
        for format in [ImageFormat::Png, ImageFormat::Bmp, ImageFormat::WebP] {
            let picture = prepare(saved(&image, format), false).unwrap();
            assert_eq!(as_png(&picture), image, "{format:?}");
        }
        let gray: DynamicImage = image.to_luma8().into();
        let picture = prepare(saved(&gray, ImageFormat::Png), false).unwrap();
        assert_eq!((as_png(&picture), picture.colors), (gray, 1));
        // WebP as nearly all are has some loss already.
        let picture = prepare(unpack(LOSSY_WEBP), false).unwrap();
        assert_eq!((picture.packing, picture.width), (Packing::Jpeg, 24));
        assert_eq!(
            prepare(unpack(LOSSY_WEBP), true).unwrap().packing,
            Packing::Jpeg
        );
    }

    #[test]
    fn what_is_transparent_is_on_white_paper() {
        let mut image = RgbaImage::from_pixel(3, 1, Rgba([10, 20, 30, 255]));
        image.put_pixel(1, 0, Rgba([10, 20, 30, 0]));
        image.put_pixel(2, 0, Rgba([0, 0, 0, 51]));
        let file = saved(&image.into(), ImageFormat::Png);
        let seen = as_png(&prepare(file, false).unwrap()).into_rgb8();
        assert_eq!(seen.into_raw(), [10, 20, 30, 255, 255, 255, 204, 204, 204]);
    }

    #[test]
    fn smaller_is_never_larger() {
        // The short side is what counts: a strip stays readable.
        let file = saved(&slope(1700, 2000), ImageFormat::Png);
        let picture = prepare(file, true).unwrap();
        assert_eq!((picture.width, picture.height), (1600, 1882));
        assert_eq!(picture.packing, Packing::Jpeg);
        // Packed tighter already than it would be.
        let mut tight = vec![];
        let encoder = JpegEncoder::new_with_quality(&mut tight, 20);
        slope(64, 64).write_with_encoder(encoder).unwrap();
        assert_eq!(prepare(tight.clone(), true).unwrap().data, tight);
        let plain: DynamicImage = GrayImage::from_pixel(64, 64, image::Luma([9])).into();
        let picture = prepare(saved(&plain, ImageFormat::Png), true).unwrap();
        assert_eq!(as_png(&picture), plain);
        // No JPEG can be this long.
        let long = saved(&slope(66_000, 1), ImageFormat::Png);
        assert_eq!(prepare(long, true).unwrap().packing, Packing::Png);
    }

    #[test]
    fn what_cannot_be_read_says_so() {
        assert!(prepare(b"hello".to_vec(), false).is_err());
        let avif = b"\0\0\0\x20ftypavif\0\0\0\0avifmif1".to_vec();
        assert!(prepare(avif, false).is_err());
        let png = saved(&slope(64, 64), ImageFormat::Png);
        assert!(prepare(png[..png.len() / 2].to_vec(), false).is_err());
        // 60,000 pixels wide and high, says a small file.
        let mut bmp = saved(&slope(2, 2), ImageFormat::Bmp);
        bmp[18..22].copy_from_slice(&60_000u32.to_le_bytes());
        bmp[22..26].copy_from_slice(&60_000u32.to_le_bytes());
        assert!(prepare(bmp, false).is_err());
        // None wide and high.
        let mut gif = saved(&slope(2, 2), ImageFormat::Gif);
        gif[6..10].fill(0);
        assert_eq!(prepare(gif, false).err().unwrap(), "empty");
    }
}
