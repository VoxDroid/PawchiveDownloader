//! The words of saved posts, for the search of the Library: what the app
//! saved beside a post's files (its text, comments and details), and the
//! title, day and tags the site gave when it was downloaded.

use unicode_normalization::UnicodeNormalization;

use crate::gallery::Found;
use crate::index::Index;
use crate::pawchive::normalize::html_to_text;

/// The most that is kept of one text.
const MOST: usize = 200_000;
/// How much of a text is shown around a word that was found.
const AROUND: usize = 60;

/// What is known of a post from one place: a file, or the site.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Words {
    /// The file, or `site:<post>`.
    pub source: String,
    /// Its size and time: read again when they change.
    pub stamp: String,
    /// The post's key in the Library.
    pub post: String,
    pub title: String,
    /// When it was posted (epoch ms).
    pub posted: Option<i64>,
    pub tags: Vec<String>,
    pub body: String,
}

/// The texts that are searched, by how their names end: of this app, of the
/// comics it makes, and of KemonoDownloader.
const TEXTS: [&str; 6] = [
    "content.txt",
    "content.html",
    "comments.txt",
    "post.json",
    "comicinfo.xml",
    "description.txt",
];

/// Whether this is a text of a post, with or without its id before the name.
pub fn is_text(name: &str) -> bool {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let name = name.to_lowercase();
    let before = |end: &&str| name.strip_suffix(*end);
    let mut starts = TEXTS.iter().filter_map(before);
    starts.any(|start| start.is_empty() || start.ends_with('_') || start.ends_with("- "))
}

/// Reads a text of a post: its tags and its words.
pub fn read(name: &str, bytes: &[u8]) -> (Vec<String>, String) {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}');
    let name = name.to_lowercase();
    let mut tags = Vec::new();
    let mut body = if name.ends_with(".json") {
        let value: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
        let list = value["tags"].as_array().into_iter().flatten();
        tags.extend(list.filter_map(|t| t.as_str()).map(str::to_string));
        value["title"].as_str().unwrap_or_default().to_string()
    } else if name.ends_with(".xml") {
        let part = |name: &str| {
            let inner = text.split_once(&format!("<{name}>"))?.1;
            let inner = inner.split_once(&format!("</{name}>"))?.0;
            Some(html_to_text(inner))
        };
        let list = part("Tags").unwrap_or_default();
        tags.extend(list.split(',').map(|t| t.trim().to_string()));
        let parts = ["Title", "Summary"].into_iter().filter_map(part);
        parts.collect::<Vec<_>>().join("\n")
    } else if name.ends_with(".html") {
        let shown = text.split_once("<body>").map_or(text, |(_, body)| body);
        html_to_text(shown)
    } else {
        text.to_string()
    };
    tags.retain(|t| !t.is_empty());
    if let Some((end, _)) = body.char_indices().nth(MOST) {
        body.truncate(end);
    }
    body.shrink_to_fit();
    (tags, body)
}

/// Text as it is compared: any case, and wide and narrow letters alike.
pub fn fold(text: &str) -> String {
    text.nfkc().flat_map(char::to_lowercase).collect()
}

/// The words of a question, as they are compared.
pub fn asked(query: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in fold(query).split_whitespace().take(12) {
        if !words.iter().any(|w| w == word) {
            words.push(word.to_string());
        }
    }
    words
}

/// The line around the first of the words, or none when none is there.
pub fn around(body: &str, words: &[String]) -> Option<String> {
    let line = body
        .lines()
        .find(|line| words.iter().any(|w| fold(line).contains(w)))?;
    let letters: Vec<char> = line.trim().chars().collect();
    // Where the word begins in what is shown: folded letters can be more or
    // fewer than those written.
    let starts = |at: usize| {
        let rest: String = letters[at..].iter().take(80).collect();
        words.iter().any(|w| fold(&rest).starts_with(w))
    };
    let at = (0..letters.len()).find(|at| starts(*at)).unwrap_or(0);
    let from = at.saturating_sub(AROUND);
    let to = (at + 2 * AROUND).min(letters.len());
    let mut shown: String = letters[from..to].iter().collect();
    if from > 0 {
        shown.insert(0, '…');
    }
    if to < letters.len() {
        shown.push('…');
    }
    Some(shown)
}

/// The most texts that are taken in at once, and the most bytes of them.
const BATCH: usize = 500;
const BATCH_BYTES: usize = 8 * 1024 * 1024;

/// Reads the texts of the Library's posts that are new or have changed, and
/// forgets those that are gone. Tells whether there were any. Blocking.
pub fn learn(index: &Index, texts: &[(String, Found)]) -> bool {
    let mut before = index.read_before();
    let mut new = Vec::new();
    let mut held = 0;
    let mut learned = false;
    for (post, text) in texts {
        let path = text.path.to_string_lossy();
        let name = text.piece.as_ref().map(|p| &*p.name);
        let source = name.map_or(path.to_string(), |name| format!("{path}|{name}"));
        let stamp = text.stamp();
        let known = before.remove(&source);
        if known.is_some_and(|(then, of)| then == stamp && of == *post) {
            continue;
        }
        if text.size > crate::inside::MOST_TEXT {
            continue;
        }
        // (One that cannot be read now is tried the next time.)
        let Ok(bytes) = text.media().whole() else {
            continue;
        };
        let (tags, body) = read(name.unwrap_or(&path), &bytes);
        held += body.len();
        new.push(Words {
            source,
            stamp,
            post: post.clone(),
            tags,
            body,
            ..Default::default()
        });
        if new.len() == BATCH || held > BATCH_BYTES {
            held = 0;
            learned |= index.put(std::mem::take(&mut new)).is_ok();
        }
    }
    if !new.is_empty() {
        learned |= index.put(new).is_ok();
    }
    // (A drive that is not there now keeps its words.)
    let file = |source: &str| {
        let path = source.split('|').next().unwrap_or(source);
        std::path::PathBuf::from(path)
    };
    let gone = |source: &String| {
        let file = file(source);
        !file.exists()
            && file
                .ancestors()
                .skip(1)
                .any(|up| up.parent().is_some() && up.is_dir())
    };
    let gone: Vec<String> = before.into_keys().filter(gone).collect();
    if !gone.is_empty() {
        learned |= index.drop_sources(&gone).is_ok();
    }
    learned
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn texts_of_posts_are_told_by_their_names() {
        for name in [
            "content.txt",
            "175_content.txt",
            "Aster - 2026 Set [5] - comments.txt",
            "Set/Post.JSON",
            "ComicInfo.xml",
            "a\\description.txt",
        ] {
            assert!(is_text(name), "{name}");
        }
        for name in [
            "mycontent.txt",
            "notes.txt",
            "links.txt",
            "content.txt.png",
            "",
        ] {
            assert!(!is_text(name), "{name}");
        }
    }

    #[test]
    fn every_kind_of_text_gives_its_tags_and_words() {
        let (tags, body) = read(
            "1_post.json",
            "\u{feff}{\"title\": \"Forest\", \"tags\": [\"pine\", \"\", 5, \"moss\"]}".as_bytes(),
        );
        assert_eq!(
            (tags, body.as_str()),
            (vec!["pine".into(), "moss".into()], "Forest")
        );
        assert_eq!(read("post.json", b"broken"), (vec![], String::new()));
        let comic = b"<?xml?><ComicInfo><Title>A &amp; B</Title><Summary>Rain</Summary><Tags>ink, night</Tags></ComicInfo>";
        let (tags, body) = read("ComicInfo.xml", comic);
        assert_eq!(
            (tags, body.as_str()),
            (vec!["ink".into(), "night".into()], "A & B\nRain")
        );
        assert_eq!(read("ComicInfo.xml", b"<Title>open").1, "");
        let page = b"<style>p{}</style><body>\n<p>Hello <b>there</b></p></body>";
        assert_eq!(read("content.html", page).1.trim(), "Hello there");
        assert_eq!(read("content.html", b"<p>bare</p>").1.trim(), "bare");
        // Only so much is kept, and never half a letter.
        let long = "\u{e4}".repeat(MOST + 5);
        assert_eq!(read("content.txt", long.as_bytes()).1.chars().count(), MOST);
    }

    #[test]
    fn a_question_is_compared_in_any_case_and_width() {
        assert_eq!(asked(" Forest  FOREST ＡＢＣ 猫 "), ["forest", "abc", "猫"]);
        assert_eq!(asked("  "), Vec::<String>::new());
        assert_eq!(asked(&"a b c d e f g h i j k l m n".repeat(2)).len(), 12);
    }

    #[test]
    fn the_line_around_a_word_is_shown() {
        let words = asked("lantern");
        assert_eq!(
            around("no\n  Lanterns and rain  \nlantern", &words).unwrap(),
            "Lanterns and rain"
        );
        assert_eq!(around("nothing", &words), None);
        let line = format!("{}ＬＡＮＴＥＲＮ{}", "x".repeat(200), "y".repeat(200));
        let shown = around(&line, &words).unwrap();
        assert!(shown.starts_with("…x") && shown.ends_with("y…"), "{shown}");
        assert!(shown.contains("ＬＡＮＴＥＲＮ"));
        assert_eq!(shown.chars().count(), 3 * AROUND + 2);
    }

    #[test]
    fn texts_are_read_once_and_forgotten_when_they_are_gone() {
        let dir = tempfile::tempdir().unwrap();
        let index = Index::in_memory();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        let look = |post: &str| -> Vec<(String, Found)> {
            let texts = crate::gallery::look(&[dir.path().to_path_buf()]).texts;
            texts.into_iter().map(|f| (post.to_string(), f)).collect()
        };
        let path = write("content.txt", "Lanterns");
        assert!(learn(&index, &look("p:1:1")));
        assert!(!learn(&index, &look("p:1:1")), "nothing new");
        assert!(index.with_word("lantern").contains("p:1:1"));
        // It is another post's, and then says something else.
        assert!(learn(&index, &look("p:1:2")));
        assert_eq!(index.with_word("lantern").len(), 1);
        write("content.txt", "Rain on the roof");
        assert!(learn(&index, &look("p:1:2")));
        assert!(index.with_word("lantern").is_empty() && index.with_word("roof").contains("p:1:2"));
        // One that cannot be read is left for the next time.
        let mut lost = look("p:1:3");
        lost[0].1.path = dir.path().join("gone.txt");
        assert!(!learn(&index, &lost));
        std::fs::remove_file(path).unwrap();
        assert!(learn(&index, &[]));
        assert!(index.with_word("roof").is_empty());
        // More than are taken in at once.
        for n in 0..=BATCH {
            write(&format!("{n}_content.txt"), "many");
        }
        assert!(learn(&index, &look("p:1:4")));
        assert_eq!(index.read_before().len(), BATCH + 1);
        // One as long as no text is.
        write(
            "long_content.txt",
            &" ".repeat(crate::inside::MOST_TEXT as usize + 1),
        );
        assert!(!learn(&index, &look("p:1:4")));
        // On a drive that is not there: its words stay.
        let away = Words {
            source: "Q:/away/content.txt".into(),
            post: "p:1:5".into(),
            body: "faraway".into(),
            ..Default::default()
        };
        index.put(vec![away]).unwrap();
        learn(&index, &[]);
        let stays = !Path::new("Q:/").exists();
        assert_eq!(index.with_word("faraway").contains("p:1:5"), stays);
    }
}
