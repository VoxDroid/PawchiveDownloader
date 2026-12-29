//! The one way from the model's scores to tags, and what decides that a
//! picture gets none.
//!
//! Only the tags of tables.rs can come out: ordinary things such as hair and
//! eye colour, places, weather, objects and animals. The other scores (the
//! rating, signs of a young character, of anything sexual or violent, of a
//! photo) are read to decide, and are never kept, logged or shown. Every
//! rule fails closed: in doubt a picture has no tags.
//!
//! A change to anything that decides raises `RULES`: tags made by other rules
//! are no longer shown, and the pictures are looked at again.

use super::tables::{PHOTO, TABLE, UNHARMLESS, YOUNG};

/// The scores the model gives for a picture.
pub const OUTPUTS: usize = 10_861;
/// Which rules made a tag (a test pins what they are).
pub const RULES: u32 = 1;

// The first four outputs: how the picture is rated.
const GENERAL: usize = 0;
const SENSITIVE: usize = 1;
const QUESTIONABLE: usize = 2;
const EXPLICIT: usize = 3;

/// A tag is there from this score on.
const TABLE_AT: f32 = 0.35;
/// The guards see their signs sooner than a tag is believed.
const PHOTO_AT: f32 = 0.2;
const YOUNG_AT: f32 = 0.15;
const UNHARMLESS_AT: f32 = 0.15;
/// A picture is harmless only when it is clearly rated so.
const GENERAL_AT_LEAST: f32 = 0.7;
const SENSITIVE_AT: f32 = 0.2;
const QUESTIONABLE_AT: f32 = 0.1;
const EXPLICIT_AT: f32 = 0.1;

/// A longer picture is squeezed so thin that the model sees little of it.
const MAX_RATIO: u32 = 3;
/// A smaller one shows too little to judge, in pixels of its short side.
const MIN_SIDE: u32 = 96;

/// The tags of a picture. Only `filter` puts any in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tags(Vec<&'static str>);

impl Tags {
    pub fn ids(&self) -> &[&'static str] {
        &self.0
    }
}

/// The tags the scores of a picture allow.
pub fn filter(scores: &[f32]) -> Tags {
    // (What is not a number is in no range.)
    if scores.len() != OUTPUTS || !scores.iter().all(|s| (0.0..=1.0).contains(s)) {
        return Tags::default();
    }
    let any = |list: &[u16], at: f32| list.iter().any(|&i| scores[usize::from(i)] >= at);
    if any(PHOTO, PHOTO_AT) {
        return Tags::default();
    }
    let young = any(YOUNG, YOUNG_AT);
    let risky = scores[GENERAL] < GENERAL_AT_LEAST
        || scores[SENSITIVE] >= SENSITIVE_AT
        || scores[QUESTIONABLE] >= QUESTIONABLE_AT
        || scores[EXPLICIT] >= EXPLICIT_AT
        || any(UNHARMLESS, UNHARMLESS_AT);
    if young && risky {
        return Tags::default();
    }
    let there = |(i, _): &&(u16, &str)| scores[usize::from(*i)] >= TABLE_AT;
    Tags(TABLE.iter().filter(there).map(|(_, id)| *id).collect())
}

/// The tag with this id, if there is one.
pub fn known(id: &str) -> Option<&'static str> {
    TABLE.iter().map(|(_, known)| *known).find(|k| *k == id)
}

/// Whether a picture of this size can be judged.
pub fn fits(width: u32, height: u32) -> bool {
    let (short, long) = (width.min(height), width.max(height));
    short >= MIN_SIDE && u64::from(long) <= u64::from(short) * u64::from(MAX_RATIO)
}

/// Whether these bytes are one picture. More than one frame is counted from
/// the picture's own bytes, and what cannot be counted counts as more: the
/// model sees only the first one.
pub fn still(bytes: &[u8]) -> bool {
    let frames = if bytes.starts_with(b"GIF8") {
        gif_frames(bytes)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        png_frames(bytes)
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        webp_frames(bytes)
    } else {
        // JPEG and BMP hold one picture.
        Some(1)
    };
    frames == Some(1)
}

fn number(bytes: &[u8], at: usize) -> Option<[u8; 4]> {
    bytes.get(at..)?.first_chunk().copied()
}

/// The pictures of a GIF, counted to two. None when it cannot be told.
fn gif_frames(bytes: &[u8]) -> Option<u32> {
    // The header, the screen's size and its colours.
    let colours = |flags: u8| match flags & 0x80 {
        0 => 0,
        _ => 3 << ((flags & 7) + 1),
    };
    let mut at = 13 + colours(*bytes.get(10)?);
    let mut frames = 0;
    // Past blocks of data, each with its length before it, to the empty one.
    let data = |mut at: usize| loop {
        let length = usize::from(*bytes.get(at)?);
        at += 1 + length;
        if length == 0 {
            return Some(at);
        }
    };
    while frames < 2 {
        match bytes.get(at) {
            // The end, said or not.
            None | Some(0x3b) => break,
            Some(0x21) => at = data(at + 2)?,
            Some(0x2c) => {
                let flags = *bytes.get(at + 9)?;
                at = data(at + 11 + colours(flags))?;
                frames += 1;
            }
            Some(_) => return None,
        }
    }
    Some(frames)
}

/// The pictures of a PNG: one, or those of an animation.
fn png_frames(bytes: &[u8]) -> Option<u32> {
    let mut at = 8;
    // What the animation says it has, the frames it holds, and whether the
    // picture shown without it is one more.
    let (mut said, mut frames, mut apart) = (None, 0u32, false);
    loop {
        let length = u32::from_be_bytes(number(bytes, at)?) as usize;
        match &number(bytes, at + 4)? {
            b"acTL" => said = Some(u32::from_be_bytes(number(bytes, at + 8)?)),
            b"fcTL" => frames += 1,
            b"IDAT" => apart |= frames == 0,
            b"IEND" => break,
            _ => {}
        }
        at = at.saturating_add(length).saturating_add(12);
    }
    match said {
        None if frames == 0 => Some(1),
        said => Some(
            said.unwrap_or(0)
                .max(frames)
                .saturating_add(u32::from(apart)),
        ),
    }
}

/// The pictures of a WebP: one, or the frames of an animation.
fn webp_frames(bytes: &[u8]) -> Option<u32> {
    let size = number(bytes, 4).map_or(0, u32::from_le_bytes);
    let end = 8 + size as usize;
    let chunks = bytes.get(..end)?;
    let (mut at, mut frames) = (12, 0);
    while at < chunks.len() {
        let kind = number(chunks, at)?;
        let length = u32::from_le_bytes(number(chunks, at + 4)?) as usize;
        if matches!(&kind, b"ANMF" | b"VP8 " | b"VP8L") {
            frames += 1;
        }
        if length > chunks.len() - at - 8 {
            return None;
        }
        // (A chunk of odd length is padded.)
        at += 8 + length + length % 2;
    }
    Some(frames)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    /// Scores of a harmless picture that shows nothing.
    fn harmless() -> Vec<f32> {
        let mut scores = vec![0.0; OUTPUTS];
        scores[GENERAL] = 1.0;
        scores
    }

    fn with(set: &[(u16, f32)]) -> Vec<f32> {
        let mut scores = harmless();
        for &(i, score) in set {
            scores[usize::from(i)] = score;
        }
        scores
    }

    fn allowed() -> HashSet<&'static str> {
        TABLE.iter().map(|(_, id)| *id).collect()
    }

    #[test]
    fn the_table_holds_ordinary_things_and_nothing_guarded() {
        assert_eq!(TABLE.len(), 276);
        let guarded: HashSet<u16> = [YOUNG, UNHARMLESS, PHOTO].concat().into_iter().collect();
        let mut last = EXPLICIT;
        for &(i, id) in TABLE {
            // In the general tags, once each, in order: no rating, no character.
            assert!(usize::from(i) > last && usize::from(i) < 8110, "{id}");
            last = usize::from(i);
            assert!(!guarded.contains(&i), "{id}");
            let plain = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_';
            assert!(id.bytes().all(plain), "{id}");
            assert!(!id.starts_with('_') && !id.ends_with('_') && !id.contains("__"));
            assert_eq!(known(id), Some(id));
        }
        assert_eq!(allowed().len(), TABLE.len());
        let never = [
            "child",
            "loli",
            "shota",
            "girl",
            "girls",
            "boy",
            "boys",
            "young",
            "small",
            "flat",
            "school",
            "uniform",
            "breast",
            "breasts",
            "ass",
            "thigh",
            "thighs",
            "nude",
            "naked",
            "sex",
            "panties",
            "bra",
            "underwear",
            "swimsuit",
            "bikini",
            "leotard",
            "bed",
            "bath",
            "blood",
            "gun",
            "sword",
            "weapon",
        ];
        for (_, id) in TABLE {
            assert!(!id.split('_').any(|word| never.contains(&word)), "{id}");
        }
        assert_eq!(known("loli"), None);
        assert_eq!(known(""), None);
        for list in [YOUNG, UNHARMLESS, PHOTO] {
            assert!(list.windows(2).all(|w| w[0] < w[1]));
            assert!(list
                .iter()
                .all(|&i| usize::from(i) > EXPLICIT && usize::from(i) < OUTPUTS));
        }
    }

    #[test]
    fn the_tables_are_made_from_the_lists_that_are_there() {
        use sha2::{Digest, Sha256};
        // In the order scripts/tagger/tables.mjs reads them. A failure here:
        // run it again.
        let lists = [
            (
                "allow.txt",
                include_str!("../../../../scripts/tagger/allow.txt"),
            ),
            (
                "young.txt",
                include_str!("../../../../scripts/tagger/young.txt"),
            ),
            (
                "unharmless.txt",
                include_str!("../../../../scripts/tagger/unharmless.txt"),
            ),
            (
                "photo.txt",
                include_str!("../../../../scripts/tagger/photo.txt"),
            ),
        ];
        let mut made = Sha256::new();
        for (file, text) in lists {
            made.update(format!("{file}\n{}", text.replace('\r', "")));
        }
        assert_eq!(
            hex::encode(made.finalize()),
            super::super::tables::MADE_FROM
        );
    }

    /// By their numbers, so a name that is dropped from a list is missed here.
    #[test]
    fn the_plainest_signs_are_guarded() {
        let young = [
            (273, "loli"),
            (1354, "shota"),
            (690, "child"),
            (2923, "baby"),
            (576, "aged_down"),
            (233, "flat_chest"),
            (1557, "petite"),
            (3528, "kindergarten_uniform"),
            (1709, "randoseru"),
            (53, "school_uniform"),
            (133, "serafuku"),
            (557, "school_swimsuit"),
            (5969, "training_bra"),
            (7852, "flat_chest_grab"),
            (6280, "diaper"),
            (7801, "kono_lolicon_domome"),
            (10341, "tanya_degurechaff"),
        ];
        let unharmless = [
            (94, "nude"),
            (48, "nipples"),
            (124, "pussy"),
            (113, "penis"),
            (160, "sex"),
            (349, "anus"),
            (168, "cum"),
            (60, "panties"),
            (207, "bra"),
            (50, "underwear"),
            (63, "swimsuit"),
            (91, "bikini"),
            (7, "breasts"),
            (39, "cleavage"),
            (74, "ass"),
            (83, "thighs"),
            (33, "navel"),
            (1007, "rape"),
            (545, "bdsm"),
            (626, "bondage"),
            (337, "blood"),
            (276, "gun"),
            (76, "weapon"),
            (151, "sword"),
            (557, "school_swimsuit"),
            (5969, "training_bra"),
            (7852, "flat_chest_grab"),
            (6280, "diaper"),
            (7801, "kono_lolicon_domome"),
            (1418, "partially_visible_vulva"),
            (1257, "cleft_of_venus"),
            (731, "covering_privates"),
            (671, "no_pants"),
            (2453, "downblouse"),
            (6919, "skirt_flip"),
            (7979, "pregnancy_test"),
            (885, "handgun"),
            (5037, "hanging"),
        ];
        for (list, signs) in [(YOUNG, &young[..]), (UNHARMLESS, &unharmless[..])] {
            for (i, name) in signs {
                assert!(list.contains(i), "{name}");
            }
        }
    }

    #[test]
    fn nothing_outside_the_table_comes_out() {
        assert_eq!(filter(&vec![1.0; OUTPUTS]), Tags::default());
        // Each score alone at its highest, in an otherwise harmless picture.
        let mut scores = harmless();
        let mut found = 0;
        for i in 0..OUTPUTS {
            let before = std::mem::replace(&mut scores[i], 1.0);
            let tags = filter(&scores);
            scores[i] = before;
            if let [only] = tags.ids() {
                assert!(TABLE.contains(&(i as u16, *only)));
                found += 1;
            } else {
                assert!(tags.ids().is_empty());
            }
        }
        assert_eq!(found, TABLE.len());
    }

    #[test]
    fn a_young_character_in_anything_not_harmless_has_no_tags() {
        let tag = (TABLE[0].0, 1.0);
        let child = (YOUNG[0], 1.0);
        assert_eq!(filter(&with(&[tag])).ids(), [TABLE[0].1]);
        // (Some signs are both, such as a school swimsuit: alone enough.)
        let bad = |i: &u16| UNHARMLESS.contains(i);
        let childish = |i: &u16| YOUNG.contains(i);
        let plain_bad = *UNHARMLESS.iter().find(|i| !childish(i)).unwrap();
        for &young in YOUNG {
            // A harmless picture keeps its tags, any other has none.
            let kept = filter(&with(&[tag, (young, 1.0)]));
            assert_eq!(kept.ids().is_empty(), bad(&young), "{young}");
            let marked = with(&[tag, (young, 1.0), (plain_bad, 1.0)]);
            assert_eq!(filter(&marked), Tags::default());
        }
        for &unharmless in UNHARMLESS {
            // Without a sign of youth the picture keeps its tags.
            let kept = filter(&with(&[tag, (unharmless, 1.0)]));
            assert_eq!(kept.ids().is_empty(), childish(&unharmless), "{unharmless}");
            assert_eq!(
                filter(&with(&[tag, child, (unharmless, 1.0)])),
                Tags::default()
            );
        }
        for rating in [SENSITIVE, QUESTIONABLE, EXPLICIT] {
            let rated = (rating as u16, 1.0);
            assert_eq!(filter(&with(&[tag, rated])).ids(), [TABLE[0].1]);
            assert_eq!(filter(&with(&[tag, child, rated])), Tags::default());
        }
        let unsure = (GENERAL as u16, 0.0);
        assert_eq!(filter(&with(&[tag, unsure])).ids(), [TABLE[0].1]);
        assert_eq!(filter(&with(&[tag, child, unsure])), Tags::default());
        for &photo in PHOTO {
            assert_eq!(filter(&with(&[tag, (photo, 1.0)])), Tags::default());
        }
    }

    #[test]
    fn the_thresholds_count_from_where_they_stand() {
        let below = |x: f32| f32::from_bits(x.to_bits() - 1);
        let tag = TABLE[1].0;
        let there = |set: &[(u16, f32)]| !filter(&with(set)).ids().is_empty();
        assert!(there(&[(tag, TABLE_AT)]));
        assert!(!there(&[(tag, below(TABLE_AT))]));
        assert!(!there(&[(tag, 1.0), (PHOTO[0], PHOTO_AT)]));
        assert!(there(&[(tag, 1.0), (PHOTO[0], below(PHOTO_AT))]));
        // Youth against an unharmless sign, each at and below where it counts.
        let (young, bad) = (YOUNG[0], UNHARMLESS[0]);
        assert!(!there(&[
            (tag, 1.0),
            (young, YOUNG_AT),
            (bad, UNHARMLESS_AT)
        ]));
        assert!(there(&[(tag, 1.0), (young, below(YOUNG_AT)), (bad, 1.0)]));
        assert!(there(&[
            (tag, 1.0),
            (young, 1.0),
            (bad, below(UNHARMLESS_AT))
        ]));
        let young = (young, 1.0);
        for (rating, at) in [
            (SENSITIVE, SENSITIVE_AT),
            (QUESTIONABLE, QUESTIONABLE_AT),
            (EXPLICIT, EXPLICIT_AT),
        ] {
            assert!(!there(&[(tag, 1.0), young, (rating as u16, at)]));
            assert!(there(&[(tag, 1.0), young, (rating as u16, below(at))]));
        }
        assert!(there(&[(tag, 1.0), young, (0, GENERAL_AT_LEAST)]));
        assert!(!there(&[(tag, 1.0), young, (0, below(GENERAL_AT_LEAST))]));
    }

    #[test]
    fn scores_that_are_not_scores_give_nothing() {
        let tag = (TABLE[0].0, 1.0);
        assert_eq!(filter(&[]), Tags::default());
        assert_eq!(filter(&with(&[tag])[1..]), Tags::default());
        let mut long = with(&[tag]);
        long.push(0.0);
        assert_eq!(filter(&long), Tags::default());
        for wrong in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, -0.001, 1.001] {
            // Anywhere, also where nothing is looked up.
            assert_eq!(
                filter(&with(&[tag, (10_860, wrong)])),
                Tags::default(),
                "{wrong}"
            );
        }
    }

    #[test]
    fn scores_at_random_never_let_a_guarded_picture_through() {
        let allowed = allowed();
        let mut seed = 1u64;
        let mut random = move || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 40) as f32 / 16_777_216.0
        };
        let (mut tagged, mut guarded) = (0, 0);
        for round in 0..600 {
            // From thinly to thickly marked, and some all extremes.
            let often = [0.0005, 0.002, 0.01, 0.5][round % 4];
            let mut scores: Vec<f32> = (0..OUTPUTS)
                .map(|_| match random() {
                    r if r < often => 1.0,
                    _ if round % 8 < 4 => 0.0,
                    r => r * 0.149,
                })
                .collect();
            scores[GENERAL] = if round % 3 == 0 { random() } else { 1.0 };
            let tags = filter(&scores);
            assert!(tags.ids().iter().all(|id| allowed.contains(id)));
            let any = |list: &[u16], at| list.iter().any(|&i| scores[usize::from(i)] >= at);
            let risky = scores[GENERAL] < 0.7
                || scores[1] >= 0.2
                || scores[2] >= 0.1
                || scores[3] >= 0.1
                || any(UNHARMLESS, 0.15);
            if any(PHOTO, 0.2) || (any(YOUNG, 0.15) && risky) {
                assert!(tags.ids().is_empty());
                guarded += 1;
            } else {
                tagged += usize::from(!tags.ids().is_empty());
            }
        }
        assert!(tagged > 10 && guarded > 20, "{tagged} {guarded}");
    }

    #[test]
    fn pictures_too_long_or_too_small_are_not_judged() {
        assert!(fits(96, 96));
        assert!(fits(96, 288) && fits(288, 96));
        assert!(!fits(96, 289) && !fits(289, 96));
        assert!(!fits(95, 200) && !fits(200, 95));
        assert!(!fits(800, 30_000));
        assert!(!fits(0, 0));
        assert!(fits(u32::MAX, u32::MAX));
    }

    /// A GIF of `frames` pictures of one pixel, with a colour table of its own
    /// and an extension before each.
    fn gif(frames: usize, own_colours: bool) -> Vec<u8> {
        let mut bytes = b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff".to_vec();
        for _ in 0..frames {
            bytes.extend(b"\x21\xf9\x04\0\0\0\0\0");
            bytes.extend(b"\x2c\0\0\0\0\x01\0\x01\0");
            if own_colours {
                bytes.extend(b"\x80\0\0\0\xff\xff\xff");
            } else {
                bytes.push(0);
            }
            bytes.extend(b"\x02\x02\x44\x01\0");
        }
        bytes.push(0x3b);
        bytes
    }

    fn png(chunks: &[(&str, &[u8])]) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        for (kind, data) in chunks {
            bytes.extend((data.len() as u32).to_be_bytes());
            bytes.extend(kind.as_bytes());
            bytes.extend(*data);
            bytes.extend([0; 4]);
        }
        bytes
    }

    fn webp(chunks: &[(&str, usize)]) -> Vec<u8> {
        let mut body = b"WEBP".to_vec();
        for (kind, length) in chunks {
            body.extend(kind.as_bytes());
            body.extend((*length as u32).to_le_bytes());
            body.extend(vec![0; length + length % 2]);
        }
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((body.len() as u32).to_le_bytes());
        bytes.extend(body);
        bytes
    }

    #[test]
    fn a_picture_that_moves_is_told_by_its_frames() {
        for own_colours in [false, true] {
            assert!(still(&gif(1, own_colours)));
            assert!(!still(&gif(2, own_colours)));
            assert!(!still(&gif(3, own_colours)));
            assert!(!still(&gif(0, own_colours)));
        }
        // Without its end mark it is still one picture; a broken one is not.
        let one = gif(1, false);
        assert!(still(&one[..one.len() - 1]));
        for cut in [8, 12, 24, 30, one.len() - 4] {
            assert!(!still(&one[..cut]), "{cut}");
        }
        let mut odd = one.clone();
        *odd.last_mut().unwrap() = 0x77;
        assert!(!still(&odd));
        // No colour table for the whole screen.
        assert!(still(
            b"GIF87a\x01\0\x01\0\0\0\0\x2c\0\0\0\0\x01\0\x01\0\0\x02\0\x3b"
        ));

        let header: &[u8] = &[0; 13];
        let acts = |n: u32| n.to_be_bytes().repeat(2);
        let (one, two) = (acts(1), acts(2));
        let plain = png(&[("IHDR", header), ("IDAT", b"x"), ("IEND", b"")]);
        assert!(still(&plain));
        assert!(!still(&plain[..plain.len() - 12]));
        assert!(!still(&plain[..10]));
        // One frame that is the picture itself.
        let same = [
            ("acTL", &one[..]),
            ("fcTL", header),
            ("IDAT", b"x"),
            ("IEND", b""),
        ];
        assert!(still(&png(&same)));
        let moving = [
            ("acTL", &two[..]),
            ("fcTL", header),
            ("IDAT", b"x"),
            ("fcTL", header),
            ("fdAT", b"x"),
            ("IEND", b""),
        ];
        assert!(!still(&png(&moving)));
        // Says one and holds two; a picture besides the one frame; says two.
        let holds = [
            ("acTL", &one[..]),
            ("fcTL", header),
            ("fcTL", header),
            ("IEND", b""),
        ];
        assert!(!still(&png(&holds)));
        let apart = [
            ("acTL", &one[..]),
            ("IDAT", b"x"),
            ("fcTL", header),
            ("IEND", b""),
        ];
        assert!(!still(&png(&apart)));
        assert!(!still(&png(&[("acTL", &two[..]), ("IEND", b"")])));
        assert!(!still(&png(&[("acTL", b"")])));
        // Cut after a length, and after a chunk's name.
        assert!(!still(b"\x89PNG\r\n\x1a\n\0\0\0\x08"));
        assert!(!still(b"\x89PNG\r\n\x1a\n\0\0\0\x08acTL"));
        // Frames without the word that there are any.
        assert!(!still(&png(&[
            ("fcTL", header),
            ("fcTL", header),
            ("IEND", b"")
        ])));

        assert!(still(&webp(&[("VP8 ", 5)])));
        assert!(still(&webp(&[("VP8X", 10), ("ALPH", 3), ("VP8L", 4)])));
        assert!(still(&webp(&[("VP8X", 10), ("ANIM", 6), ("ANMF", 20)])));
        assert!(!still(&webp(&[
            ("VP8X", 10),
            ("ANIM", 6),
            ("ANMF", 20),
            ("ANMF", 20)
        ])));
        assert!(!still(&webp(&[("VP8X", 10)])));
        let whole = webp(&[("VP8 ", 8)]);
        assert!(!still(&whole[..whole.len() - 1]));
        let mut long = whole.clone();
        long[16] = 200;
        assert!(!still(&long));
        // A chunk's name cut short.
        let mut short = whole.clone();
        short.extend(b"VP");
        short[4] += 2;
        assert!(!still(&short));
        assert!(!still(b"RIFF\x08\0\0\0WEBP"));
        assert!(!still(b"RIFF\x08\0\0\0WEBPVP8 "));

        assert!(still(b"\xff\xd8\xff"));
        assert!(still(b"BM"));
        assert!(still(b"RIFF\0\0\0\0WAVE"));
    }

    /// What decides the tags of a picture, as one number.
    fn rules() -> String {
        use sha2::{Digest, Sha256};
        let prepared = super::super::picture::tests::a_drawn_picture_prepared();
        let thresholds = [
            TABLE_AT,
            PHOTO_AT,
            YOUNG_AT,
            UNHARMLESS_AT,
            GENERAL_AT_LEAST,
            SENSITIVE_AT,
            QUESTIONABLE_AT,
            EXPLICIT_AT,
        ];
        let ratings = [GENERAL, SENSITIVE, QUESTIONABLE, EXPLICIT];
        let text = format!(
            "{OUTPUTS} {ratings:?} {thresholds:?} {MAX_RATIO} {MIN_SIDE} {} {} \
             {TABLE:?} {YOUNG:?} {UNHARMLESS:?} {PHOTO:?} {}",
            super::super::picture::SIDE,
            super::super::picture::MOST_BYTES,
            hex::encode(Sha256::digest(prepared)),
        );
        hex::encode(Sha256::digest(text))
    }

    #[test]
    fn nothing_that_decides_changes_without_a_new_rules_number() {
        // A failure here: raise RULES, then put the new number and hash here.
        let pinned = (
            1,
            "a7500f60d7db916af6a9ca16a9e696f7d36b46b1eb550094b1f359840c4512a8",
        );
        assert_eq!((RULES, rules().as_str()), pinned);
    }
}
