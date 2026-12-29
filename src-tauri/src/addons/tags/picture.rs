//! A picture as the model takes it: 448 x 448 pixels of three bytes, red
//! first. It is decoded with the limits and orientation of the Library's
//! thumbnails, laid on white where it is transparent, scaled until its long
//! side fits and set in the middle of a white square.

use std::io::Cursor;

use image::imageops::{resize, FilterType};
use image::{DynamicImage, ImageDecoder, Rgb, RgbImage};

use super::filter;
use crate::gallery::{decoder, upright};

/// The sides of what the model takes.
pub(super) const SIDE: u32 = 448;
/// A bigger file is not looked at.
pub(super) const MOST_BYTES: u64 = 64 * 1024 * 1024;

/// The bytes of a picture for the model. None for one that gets no tags
/// without the model being asked: moving, too long or small, or a photo of a
/// camera. An error for one that cannot be decoded.
pub(super) fn prepare(bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    if !filter::still(bytes) {
        return Ok(None);
    }
    let mut decoder = decoder(Cursor::new(bytes))?;
    let (width, height) = decoder.dimensions();
    // (Looked at before a long strip is decoded.)
    if !filter::fits(width, height) {
        return Ok(None);
    }
    let exif = decoder.exif_metadata().ok().flatten();
    if exif.is_some_and(|exif| from_a_camera(&exif)) {
        return Ok(None);
    }
    Ok(Some(square(upright(decoder)?)))
}

fn square(picture: DynamicImage) -> Vec<u8> {
    let picture = on_white(picture);
    let (width, height) = picture.dimensions();
    let long = width.max(height);
    let scaled = |side: u32| {
        let side =
            (u64::from(side) * u64::from(SIDE) * 2 + u64::from(long)) / (2 * u64::from(long));
        (side as u32).max(1)
    };
    let (w, h) = (scaled(width), scaled(height));
    // (The cubic the model's own preparation uses.)
    let picture = if (w, h) == (width, height) {
        picture
    } else {
        resize(&picture, w, h, FilterType::CatmullRom)
    };
    let mut square = RgbImage::from_pixel(SIDE, SIDE, Rgb([255; 3]));
    let (left, top) = ((SIDE - w) / 2, (SIDE - h) / 2);
    image::imageops::replace(&mut square, &picture, left.into(), top.into());
    square.into_raw()
}

fn on_white(picture: DynamicImage) -> RgbImage {
    if !picture.color().has_alpha() {
        return picture.into_rgb8();
    }
    let picture = picture.into_rgba8();
    let mut flat = RgbImage::new(picture.width(), picture.height());
    for (out, pixel) in flat.pixels_mut().zip(picture.pixels()) {
        let alpha = u32::from(pixel[3]);
        let mix = |c: u8| ((u32::from(c) * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
        *out = Rgb([mix(pixel[0]), mix(pixel[1]), mix(pixel[2])]);
    }
    flat
}

/// Whether the picture's data name the maker or model of what took it: then
/// it is a photo (or a scan), and the model was not made for those.
fn from_a_camera(exif: &[u8]) -> bool {
    let tiff = exif.strip_prefix(b"Exif\0\0").unwrap_or(exif);
    let big = tiff.starts_with(b"MM");
    let short = |at: usize| {
        let b: [u8; 2] = *tiff.get(at..)?.first_chunk()?;
        Some(if big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    };
    let long = |at: usize| {
        let b: [u8; 4] = *tiff.get(at..)?.first_chunk()?;
        Some(if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    };
    if !big && !tiff.starts_with(b"II") {
        return false;
    }
    let Some(first) = long(4).map(|at| at as usize) else {
        return false;
    };
    let entries = usize::from(short(first).unwrap_or(0));
    // The tags "Make" and "Model".
    (0..entries).any(|n| matches!(short(first + 2 + 12 * n), Some(0x010f | 0x0110)))
}

#[cfg(test)]
pub(crate) mod tests {
    use image::{ImageFormat, Rgba, RgbaImage};

    use super::*;

    pub fn file(picture: impl Into<DynamicImage>, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        picture.into().write_to(&mut bytes, format).unwrap();
        bytes.into_inner()
    }

    /// Colours that run across a picture.
    pub fn drawn(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| {
            Rgb([(x * 255 / width) as u8, (y * 255 / height) as u8, 90])
        })
    }

    /// What the preparation makes of a picture that it scales, lays on white
    /// and pads: part of what the rules number stands for.
    pub fn a_drawn_picture_prepared() -> Vec<u8> {
        let mut picture = RgbaImage::from_fn(600, 300, |x, y| {
            Rgba([
                (x % 256) as u8,
                (y % 256) as u8,
                ((x + y) % 7 * 30) as u8,
                255,
            ])
        });
        for x in 100..300 {
            for y in 50..150 {
                picture.get_pixel_mut(x, y)[3] = (x % 256) as u8;
            }
        }
        prepare(&file(picture, ImageFormat::Png)).unwrap().unwrap()
    }

    fn pixel(prepared: &[u8], x: u32, y: u32) -> [u8; 3] {
        let at = ((y * SIDE + x) * 3) as usize;
        prepared[at..at + 3].try_into().unwrap()
    }

    #[test]
    fn a_picture_is_scaled_and_set_in_a_white_square() {
        let red = RgbImage::from_pixel(1000, 500, Rgb([200, 10, 20]));
        for format in [ImageFormat::Png, ImageFormat::Bmp] {
            let prepared = prepare(&file(red.clone(), format)).unwrap().unwrap();
            assert_eq!(prepared.len(), (SIDE * SIDE * 3) as usize);
            // 448 x 224, from row 112 on.
            assert_eq!(pixel(&prepared, 224, 111), [255; 3]);
            assert_eq!(pixel(&prepared, 0, 112), [200, 10, 20]);
            assert_eq!(pixel(&prepared, 447, 335), [200, 10, 20]);
            assert_eq!(pixel(&prepared, 224, 336), [255; 3]);
        }
        // A small one is made larger, one of the size is left as it is.
        let small = prepare(&file(drawn(100, 200), ImageFormat::Png))
            .unwrap()
            .unwrap();
        assert_eq!(pixel(&small, 111, 0), [255; 3]);
        assert_ne!(pixel(&small, 112, 0), [255; 3]);
        let exact = drawn(448, 448);
        let same = prepare(&file(exact.clone(), ImageFormat::Png))
            .unwrap()
            .unwrap();
        assert_eq!(same, exact.into_raw());
        for format in [ImageFormat::Jpeg, ImageFormat::Gif, ImageFormat::WebP] {
            let prepared = prepare(&file(drawn(300, 300), format)).unwrap();
            assert_eq!(prepared.unwrap().len(), (SIDE * SIDE * 3) as usize);
        }
    }

    #[test]
    fn what_is_transparent_is_white() {
        let picture = RgbaImage::from_fn(448, 448, |x, _| match x {
            0..100 => Rgba([0, 0, 0, 0]),
            100..200 => Rgba([0, 100, 200, 128]),
            _ => Rgba([1, 2, 3, 255]),
        });
        let prepared = prepare(&file(picture, ImageFormat::Png)).unwrap().unwrap();
        assert_eq!(pixel(&prepared, 0, 0), [255; 3]);
        assert_eq!(pixel(&prepared, 150, 0), [127, 177, 227]);
        assert_eq!(pixel(&prepared, 447, 447), [1, 2, 3]);
    }

    /// A JPEG with these data of a camera beside it.
    fn with_exif(tiff: &[u8]) -> Vec<u8> {
        let mut jpeg = file(drawn(200, 100), ImageFormat::Jpeg);
        let mut part = vec![0xff, 0xe1];
        part.extend(((tiff.len() + 8) as u16).to_be_bytes());
        part.extend(b"Exif\0\0");
        part.extend(tiff);
        jpeg.splice(2..2, part);
        jpeg
    }

    #[test]
    fn a_photo_of_a_camera_is_left_out_and_one_turned_stands_right() {
        // One entry: tag, type, count, value.
        let little = |tag: u16| {
            let mut tiff = b"II*\0\x08\0\0\0\x01\0".to_vec();
            tiff.extend(tag.to_le_bytes());
            tiff.extend(b"\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0");
            tiff
        };
        for tag in [0x010f, 0x0110] {
            assert_eq!(prepare(&with_exif(&little(tag))).unwrap(), None);
        }
        let big = b"MM\0*\0\0\0\x08\0\x01\x01\x0f\0\x02\0\0\0\x01\0\0\0\0\0\0\0\0";
        assert_eq!(prepare(&with_exif(big)).unwrap(), None);
        assert!(from_a_camera(&[b"Exif\0\0".as_slice(), big].concat()));
        // Turned a quarter: the 200 x 100 stands as 100 x 200.
        let turned = prepare(&with_exif(&little(0x0112))).unwrap().unwrap();
        assert_eq!(pixel(&turned, 0, 224), [255; 3]);
        assert_ne!(pixel(&turned, 224, 0), [255; 3]);
        for broken in [
            &b""[..],
            b"II",
            b"XX*\0\x08\0\0\0",
            b"II*\0\xff\xff\0\0",
            b"MM\0*\0\0",
            b"II*\0\x08\0\0\0\x01",
        ] {
            assert!(!from_a_camera(broken));
        }
    }

    #[test]
    fn moving_long_and_tiny_pictures_are_not_looked_at() {
        let strip = file(drawn(100, 1200), ImageFormat::Png);
        assert_eq!(prepare(&strip).unwrap(), None);
        let tiny = file(drawn(64, 64), ImageFormat::Png);
        assert_eq!(prepare(&tiny).unwrap(), None);
        let mut moving = Vec::new();
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut moving);
        for _ in 0..2 {
            let frame = image::Frame::new(RgbaImage::new(200, 200));
            encoder.encode_frame(frame).unwrap();
        }
        drop(encoder);
        assert_eq!(prepare(&moving).unwrap(), None);
    }

    #[test]
    fn what_cannot_be_decoded_is_an_error() {
        assert!(prepare(b"no picture at all").is_err());
        let png = file(drawn(200, 200), ImageFormat::Png);
        // Cut short, its frames cannot be counted: not looked at.
        assert_eq!(prepare(&png[..png.len() / 2]).unwrap(), None);
        // Whole in its parts, broken in its data.
        let data = png.windows(4).position(|w| w == b"IDAT").unwrap() + 4;
        let mut broken = png.clone();
        broken[data..data + 8].fill(0xff);
        assert!(prepare(&broken).is_err());
    }

    /// The preparation of the model's maker (Pillow: on white, padded to a
    /// square, then a bicubic to 448) for the pictures of the proof. Here a
    /// picture is scaled before it is padded, which sets it a part of a pixel
    /// apart at some edges; with the model there too, the tags are compared.
    ///
    /// PDL_TAGS_DATA=<folder with pics/, own/pics.rgb and maybe model.onnx>
    /// cargo test --release like_the_reference -- --ignored --nocapture
    #[test]
    #[ignore = "needs pictures that are not in the repository"]
    fn prepared_like_the_reference() {
        let data = std::path::PathBuf::from(std::env::var_os("PDL_TAGS_DATA").unwrap());
        let reference = std::fs::read(data.join("own/pics.rgb")).unwrap();
        let mut names: Vec<_> = std::fs::read_dir(data.join("pics"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        names.sort();
        let size = (SIDE * SIDE * 3) as usize;
        assert_eq!(reference.len(), names.len() * size);
        let model = crate::addons::tags::model::Model::open(&data.join("model.onnx")).ok();
        let mut same = 0;
        for (path, expected) in names.iter().zip(reference.chunks_exact(size)) {
            let bytes = std::fs::read(path).unwrap();
            let name = path.file_name().unwrap().to_string_lossy();
            let prepared = prepare(&bytes).unwrap().unwrap();
            let differences = prepared.iter().zip(expected).map(|(a, b)| a.abs_diff(*b));
            let mean = differences.clone().map(f64::from).sum::<f64>() / size as f64;
            println!(
                "{name}: mean {mean:.3}, largest {}",
                differences.max().unwrap()
            );
            assert!(mean < 4.0);
            if let Some(model) = &model {
                let tags = |rgb: &[u8]| filter::filter(&model.scores(rgb, 3));
                let (ours, theirs) = (tags(&prepared), tags(expected));
                if ours == theirs {
                    same += 1;
                } else {
                    println!("  here {:?}\n  there {:?}", ours.ids(), theirs.ids());
                }
            }
        }
        if model.is_some() {
            println!("same tags for {same} of {}", names.len());
        }
    }
}
