use super::*;
use std::fs;
use std::io::{self, Write};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use zip::write::SimpleFileOptions;

/// The files the test archives hold, with their words.
const HELLO: &[u8] = b"hello from an archive\n";
const INSIDE: &[u8] = b"inside a folder\n";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/archives")
        .join(name)
}

/// A folder of its own with copies of these test archives.
fn with(names: &[&str]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for name in names {
        let plain = Path::new(name).file_name().unwrap();
        fs::copy(fixture(name), dir.path().join(plain)).unwrap();
    }
    dir
}

/// The names of the parts of a set kept in the test archives.
fn parts(stem: &str) -> Vec<String> {
    match stem {
        "split" | "locksplit" | "solidsplit" => {
            let count = if stem == "split" { 3 } else { 4 };
            (1..=count).map(|n| format!("{stem}.part{n}.rar")).collect()
        }
        "span" => vec!["span.z01".into(), "span.zip".into()],
        kind => (1..=3).map(|n| format!("split.{kind}.{n:03}")).collect(),
    }
}

fn holding(stem: &str) -> tempfile::TempDir {
    let names = parts(stem);
    with(&names.iter().map(String::as_str).collect::<Vec<_>>())
}

fn words(passwords: &[&str]) -> Want {
    Want {
        passwords: passwords.iter().map(|p| p.to_string()).collect(),
        ..Want::default()
    }
}

fn run(path: &Path, want: &Want) -> Result<PathBuf, Why> {
    unpack(&set_of(path).unwrap(), want)
}

fn extract_zip(path: &Path, passwords: &[&str]) -> Result<PathBuf, Why> {
    run(path, &words(passwords))
}

/// What is in a folder, by name, with the folders in it.
fn listing(folder: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let mut left = vec![folder.to_path_buf()];
    while let Some(next) = left.pop() {
        for entry in fs::read_dir(next).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = path.strip_prefix(folder).unwrap().to_string_lossy();
            names.push(name.replace('\\', "/"));
            if path.is_dir() {
                left.push(path);
            }
        }
    }
    names.sort();
    names
}

/// That the folder holds what the made archives hold.
fn holds_the_files(folder: &Path, what: &str) {
    assert_eq!(fs::read(folder.join("hello.txt")).unwrap(), HELLO, "{what}");
    assert_eq!(
        fs::read(folder.join("dir/表紙.txt")).unwrap(),
        INSIDE,
        "{what}"
    );
    let noise = fs::read(folder.join("noise.bin")).unwrap();
    assert_eq!(noise.len(), 5000, "{what}");
    assert_eq!(
        listing(folder),
        ["dir", "dir/表紙.txt", "hello.txt", "noise.bin"],
        "{what}"
    );
}

#[test]
fn archives_made_by_real_programs_are_unpacked() {
    for name in [
        "plain.rar",
        "solid.rar",
        "plain.7z",
        "ppmd.7z",
        "bzip2.7z",
        "deflate.7z",
        "bcj2.7z",
    ] {
        let dir = with(&[name]);
        let archive = dir.path().join(name);
        assert_eq!(look(&set_of(&archive).unwrap()), Info::default(), "{name}");
        let folder = run(&archive, &Want::default()).unwrap();
        assert_eq!(folder, archive.with_extension(""), "{name}");
        holds_the_files(&folder, name);
        assert!(archive.exists());
        // Nothing of the unpacking is left beside them.
        assert_eq!(listing(dir.path()).len(), 6, "{name}");
    }
}

#[test]
fn a_locked_archive_takes_the_password_that_fits() {
    for name in ["enc.rar", "names.rar", "enc.7z", "names.7z"] {
        let dir = with(&[name]);
        let archive = dir.path().join(name);
        let set = set_of(&archive).unwrap();
        assert!(look(&set).locked && !look(&set).damaged, "{name}");
        for tries in [&[][..], &["", "wrong"]] {
            assert_eq!(run(&archive, &words(tries)), Err(Why::Locked), "{name}");
            assert_eq!(listing(dir.path()), [name]);
        }
        let folder = run(&archive, &words(&["wrong", "", "secret"])).unwrap();
        holds_the_files(&folder, name);
    }
}

#[test]
fn split_archives_are_unpacked_from_any_part() {
    for stem in ["split", "locksplit", "solidsplit", "7z", "zip", "span"] {
        let dir = holding(stem);
        let names = parts(stem);
        for name in &names {
            let set = set_of(&dir.path().join(name)).unwrap();
            assert_eq!(set.parts.len(), names.len(), "{stem} from {name}");
            assert_eq!(set.missing, None, "{stem} from {name}");
            assert_eq!(set.name(), names[0]);
        }
        let set = set_of(&dir.path().join(&names[0])).unwrap();
        let folder = unpack(&set, &words(&["secret"])).unwrap();
        assert_eq!(folder, set.folder());
        holds_the_files(&folder, stem);
    }
}

#[test]
fn a_part_that_is_not_there_is_named() {
    // Which part is taken away, and whether the names alone tell.
    let cases = [
        ("split", 2, "split.part3.rar"),
        ("split", 1, "split.part2.rar"),
        ("solidsplit", 3, "solidsplit.part4.rar"),
        ("7z", 2, "split.7z.003"),
        ("7z", 0, "split.7z.001"),
        ("zip", 2, "split.zip.003"),
        ("span", 0, "span.z01"),
        ("span", 1, "span.zip"),
    ];
    for (stem, gone, missing) in cases {
        let dir = holding(stem);
        let names = parts(stem);
        fs::remove_file(dir.path().join(&names[gone])).unwrap();
        let left = names.iter().find(|n| dir.path().join(n).exists()).unwrap();
        let set = set_of(&dir.path().join(left)).unwrap();
        assert_eq!(set.missing.as_deref(), Some(missing), "{stem} {gone}");
        let failed = unpack(&set, &words(&["secret"]));
        assert_eq!(failed, Err(Why::Missing(missing.into())), "{stem}");
        assert_eq!(listing(dir.path()).len(), names.len() - 1);
    }
    // With the names locked only reading them tells that there are more.
    let dir = holding("locksplit");
    fs::remove_file(dir.path().join("locksplit.part4.rar")).unwrap();
    let set = set_of(&dir.path().join("locksplit.part1.rar")).unwrap();
    assert_eq!(set.missing, None);
    let failed = unpack(&set, &words(&["secret"]));
    assert_eq!(failed, Err(Why::Missing("locksplit.part4.rar".into())));
    assert_eq!(listing(dir.path()).len(), 3);
}

#[test]
fn the_older_kinds_of_rar_are_read() {
    let dir = with(&[
        "old/multivol_oldnaming_rar300.rar",
        "old/multivol_oldnaming_rar300.r00",
    ]);
    let set = set_of(&dir.path().join("multivol_oldnaming_rar300.r00")).unwrap();
    assert_eq!(set.parts.len(), 2);
    let folder = unpack(&set, &Want::default()).unwrap();
    let big = fs::metadata(folder.join("bigtext_64k.bin")).unwrap();
    assert_eq!(big.len(), 65536);
    // Its last part is gone: the first says that it goes on.
    fs::remove_file(dir.path().join("multivol_oldnaming_rar300.r00")).unwrap();
    let set = set_of(&dir.path().join("multivol_oldnaming_rar300.rar")).unwrap();
    assert_eq!(
        set.missing.as_deref(),
        Some("multivol_oldnaming_rar300.r00")
    );

    for (name, password, file, length) in [
        ("rar4_header_encrypted.rar", "password", "file1.txt", 6),
        (
            "rar4_unicode_name_encrypted.rar",
            "test",
            "新建文本文档.txt",
            10,
        ),
        ("readme_154_password.rar", "password", "README.md", 4198),
        ("SOLID.RAR", "", "SOLID2.TXT", 13800),
        ("stored_rar70.rar", "", "first.bin", 4096),
    ] {
        let dir = with(&[&format!("old/{name}")]);
        let archive = dir.path().join(name);
        if !password.is_empty() {
            assert_eq!(run(&archive, &words(&["x"])), Err(Why::Locked), "{name}");
        }
        let folder = run(&archive, &words(&[password])).unwrap();
        let read = fs::read(folder.join(file)).unwrap();
        assert_eq!(read.len(), length, "{name}");
    }
    let dir = with(&["old/algorithm_version_2.rar"]);
    let unknown = run(
        &dir.path().join("algorithm_version_2.rar"),
        &Want::default(),
    );
    assert!(matches!(unknown, Err(Why::Damaged(_))), "{unknown:?}");
    assert_eq!(listing(dir.path()), ["algorithm_version_2.rar"]);
}

#[test]
fn names_that_try_to_leave_the_folder_stay_inside() {
    for name in ["hostile.rar", "hostile.7z"] {
        let dir = with(&[name]);
        let inner = dir.path().join("in");
        fs::create_dir(&inner).unwrap();
        fs::rename(dir.path().join(name), inner.join(name)).unwrap();
        let folder = run(&inner.join(name), &Want::default()).unwrap();
        // Nothing beside the folder and the archive, and nothing above them.
        assert_eq!(
            listing(dir.path())
                .iter()
                .filter(|n| !n.starts_with("in/hostile/"))
                .count(),
            3
        );
        let made = listing(&folder);
        assert!(made.iter().any(|n| n.ends_with("_CON.txt")), "{made:?}");
        assert!(made.iter().any(|n| n.ends_with("abs.txt")), "{made:?}");
        assert!(!made.iter().any(|n| n.contains("up")), "{made:?}");
    }
}

#[test]
fn no_link_is_ever_made() {
    let dir = with(&["old/symlink.rar"]);
    let folder = run(&dir.path().join("symlink.rar"), &Want::default()).unwrap();
    for name in listing(&folder) {
        let meta = fs::symlink_metadata(folder.join(&name)).unwrap();
        assert!(!meta.file_type().is_symlink(), "{name}");
    }
    let archive = dir.path().join("links.zip");
    let mut w = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    w.start_file("a.txt", SimpleFileOptions::default()).unwrap();
    w.write_all(b"a").unwrap();
    w.add_symlink("out", "../..", SimpleFileOptions::default())
        .unwrap();
    w.finish().unwrap();
    let folder = extract_zip(&archive, &[]).unwrap();
    assert_eq!(listing(&folder), ["a.txt"]);
}

/// A link the person made in the folder of an archive is never written
/// through.
#[cfg(unix)]
#[test]
fn what_is_in_the_folder_as_a_link_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("a.zip");
    zip_of(&archive, &[("sub/a.txt", b"new")]);
    let away = dir.path().join("away");
    fs::create_dir_all(dir.path().join("a")).unwrap();
    fs::create_dir(&away).unwrap();
    std::os::unix::fs::symlink(&away, dir.path().join("a/sub")).unwrap();
    extract_zip(&archive, &[]).unwrap();
    assert!(listing(&away).is_empty());
    assert_eq!(
        fs::read(dir.path().join("a/sub (1)/a.txt")).unwrap(),
        b"new"
    );
}

#[test]
fn a_damaged_or_cut_off_archive_leaves_nothing() {
    for name in [
        "plain.rar",
        "plain.7z",
        "solid.rar",
        "names.rar",
        "split.zip.001",
    ] {
        let dir = with(&[name]);
        let archive = dir.path().join(name);
        let whole = fs::read(&archive).unwrap();
        let mut flipped = whole.clone();
        flipped[whole.len() / 2] ^= 0x55;
        let cut = whole[..whole.len() / 2].to_vec();
        for (how, bytes) in [("flipped", flipped), ("cut", cut), ("junk", vec![7; 100])] {
            fs::write(&archive, &bytes).unwrap();
            let failed = run(&archive, &words(&["secret"]));
            assert!(failed.is_err(), "{name} {how}");
            assert_eq!(listing(dir.path()), [name], "{name} {how}");
            assert_eq!(fs::read(&archive).unwrap(), bytes);
        }
    }
    let dir = tempfile::tempdir().unwrap();
    for name in ["junk.zip", "junk.7z", "junk.rar"] {
        let archive = dir.path().join(name);
        fs::write(&archive, b"not an archive").unwrap();
        assert!(look(&set_of(&archive).unwrap()).damaged, "{name}");
    }
}

#[test]
fn a_fault_in_a_reader_stays_with_one_archive() {
    let dir = with(&["plain.rar"]);
    let _step = crate::seam::testing::at("unpack-read", dir.path().display(), |_| {
        panic!("a fault in the reader");
    });
    let set = set_of(&dir.path().join("plain.rar")).unwrap();
    assert!(look(&set).damaged);
    let failed = unpack(&set, &Want::default());
    assert_eq!(
        failed,
        Err(Why::Damaged("the archive cannot be read".into()))
    );
    assert_eq!(listing(dir.path()), ["plain.rar"]);
}

#[test]
fn stopping_leaves_nothing() {
    for name in ["plain.rar", "solid.rar", "plain.7z", "enc.7z"] {
        let dir = with(&[name]);
        let written = Arc::new(AtomicU64::new(0));
        let seen = Arc::clone(&written);
        let mut want = words(&["secret"]);
        want.progress = Arc::new(move |done, all| {
            assert_eq!(all, 5038);
            seen.store(done, Ordering::SeqCst);
        });
        let seen = Arc::clone(&written);
        want.stop = Arc::new(move || seen.load(Ordering::SeqCst) > 0);
        assert_eq!(
            run(&dir.path().join(name), &want),
            Err(Why::Stopped),
            "{name}"
        );
        assert_eq!(listing(dir.path()), [name]);
    }
    // Before anything is written, too.
    let dir = with(&["enc.rar"]);
    let mut want = words(&["secret"]);
    want.stop = Arc::new(|| true);
    assert_eq!(run(&dir.path().join("enc.rar"), &want), Err(Why::Stopped));
    assert_eq!(listing(dir.path()), ["enc.rar"]);
}

/// Room for a little while: the first look finds much, the next ones little.
fn little_room_later(_: &Path) -> Option<u64> {
    static LOOKS: AtomicU64 = AtomicU64::new(0);
    Some(if LOOKS.fetch_add(1, Ordering::SeqCst) == 0 {
        1 << 30
    } else {
        1
    })
}

#[test]
fn a_full_drive_is_seen_before_and_while_unpacking() {
    let dir = with(&["plain.7z"]);
    let archive = dir.path().join("plain.7z");
    let want = Want {
        free: |_| Some(5000),
        reserve: 100,
        ..Want::default()
    };
    let failed = run(&archive, &want);
    assert_eq!(
        failed,
        Err(Why::NoRoom {
            need: 5138,
            free: 5000
        })
    );
    assert_eq!(listing(dir.path()), ["plain.7z"]);
    // What the list says fits, but the drive fills up meanwhile.
    let want = Want {
        free: little_room_later,
        reserve: 100,
        look_every: 1,
        ..Want::default()
    };
    let failed = run(&archive, &want);
    assert_eq!(failed, Err(Why::NoRoom { need: 100, free: 1 }));
    assert_eq!(listing(dir.path()), ["plain.7z"]);
    // Where the drive cannot be asked, nothing is held up.
    let want = Want {
        free: |_| None,
        reserve: u64::MAX,
        ..Want::default()
    };
    run(&archive, &want).unwrap();
}

#[test]
fn archives_past_the_limits_are_not_unpacked() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("big.zip");
    zip_of(&archive, &[("a.txt", b"12345"), ("b.txt", b"67890")]);
    let set = set_of(&archive).unwrap();
    for (limits, why) in [
        ((100, 1), "too many entries"),
        ((8, 10), "the archive unpacks to too much"),
    ] {
        let limits = out::Limits {
            total: limits.0,
            entries: limits.1,
            ..Default::default()
        };
        let failed = unpack_within(&set, &Want::default(), limits);
        assert_eq!(failed, Err(Why::Damaged(why.into())));
        assert!(!dir.path().join("big").exists());
    }
    let limits = out::Limits {
        total: 10,
        entries: 2,
        ..Default::default()
    };
    unpack_within(&set, &Want::default(), limits).unwrap();
    assert_eq!(fs::read(dir.path().join("big/b.txt")).unwrap(), b"67890");
}

fn modified(path: &Path) -> i64 {
    let at = fs::metadata(path).unwrap().modified().unwrap();
    let since = at.duration_since(std::time::UNIX_EPOCH).unwrap();
    since.as_millis() as i64
}

#[test]
fn files_get_the_day_of_the_post_or_that_of_the_archive() {
    let day = 1_600_000_000_000;
    let made = modified(&fixture("plain.rar")) - 86_400_000;
    for name in ["plain.rar", "plain.7z"] {
        let dir = with(&[name]);
        let want = Want {
            date: Some(day),
            ..Want::default()
        };
        let folder = run(&dir.path().join(name), &want).unwrap();
        assert_eq!(modified(&folder.join("hello.txt")), day, "{name}");
        // Without a post's day, the archive's (the day it was made).
        fs::remove_dir_all(&folder).unwrap();
        let folder = run(&dir.path().join(name), &Want::default()).unwrap();
        let at = modified(&folder.join("hello.txt"));
        assert!(at >= made && at < made + 30 * 86_400_000, "{name} {at}");
    }
    // A ZIP's date is kept when it says one; one that cannot be is left.
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("dated.zip");
    let mut w = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    let old = zip::DateTime::from_date_and_time(2019, 3, 4, 12, 30, 10).unwrap();
    let none = zip::DateTime::default();
    for (name, at) in [("old.txt", old), ("none.txt", none)] {
        let options = SimpleFileOptions::default().last_modified_time(at);
        w.start_file(name, options).unwrap();
        w.write_all(b"x").unwrap();
    }
    w.finish().unwrap();
    let start = chrono::Utc::now().timestamp_millis() - 60_000;
    let folder = extract_zip(&archive, &[]).unwrap();
    let kept = chrono::DateTime::from_timestamp_millis(modified(&folder.join("old.txt")));
    let kept = kept.unwrap().with_timezone(&chrono::Local);
    assert_eq!(
        kept.format("%Y-%m-%d %H:%M:%S").to_string(),
        "2019-03-04 12:30:10"
    );
    assert!(modified(&folder.join("none.txt")) > start);
}

/// Into a folder that is there, what the person has stays as it is.
#[test]
fn an_archive_is_added_to_a_folder_that_is_there() {
    let dir = with(&["plain.rar"]);
    let folder = dir.path().join("plain");
    fs::create_dir_all(folder.join("dir")).unwrap();
    fs::write(folder.join("hello.txt"), "my own").unwrap();
    fs::write(folder.join("noise.bin"), "mine").unwrap();
    for _ in 0..2 {
        run(&dir.path().join("plain.rar"), &Want::default()).unwrap();
        assert_eq!(fs::read(folder.join("hello.txt")).unwrap(), b"my own");
        assert_eq!(fs::read(folder.join("hello (1).txt")).unwrap(), HELLO);
        assert_eq!(
            listing(&folder),
            [
                "dir",
                "dir/表紙.txt",
                "hello (1).txt",
                "hello.txt",
                "noise (1).bin",
                "noise.bin"
            ]
        );
    }
}

/// A ZIP as Japanese Windows makes it: Shift-JIS names, not marked UTF-8
/// ("イラスト/表紙.txt" holding "cover", "差分 01.txt" holding "diff").
const SJIS_ZIP: &str = "UEsDBBQAAAAAALhFgV3FhgiNBQAAAAUAAAARAAAAg0ODiYNYg2cvlVyOhi50eHRjb3ZlclBLAwQUAAAAAAC4RYFdq0dwRQQAAAAEAAAACwAAAI23laogMDEudHh0ZGlmZlBLAQIUABQAAAAAALhFgV3FhgiNBQAAAAUAAAARAAAAAAAAAAAAAACAAQAAAACDQ4OJg1iDZy+VXI6GLnR4dFBLAQIUABQAAAAAALhFgV2rR3BFBAAAAAQAAAALAAAAAAAAAAAAAACAATQAAACNt5WqIDAxLnR4dFBLBQYAAAAAAgACAHgAAABhAAAAAAA=";

#[test]
fn reads_japanese_names_and_cleans_every_name() {
    use base64::Engine;
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("set.zip");
    let bytes = base64::engine::general_purpose::STANDARD.decode(SJIS_ZIP);
    fs::write(&archive, bytes.unwrap()).unwrap();
    extract_zip(&archive, &[]).unwrap();
    assert_eq!(
        fs::read(dir.path().join("set/イラスト/表紙.txt")).unwrap(),
        b"cover"
    );
    assert_eq!(
        fs::read(dir.path().join("set/差分 01.txt")).unwrap(),
        b"diff"
    );

    // UTF-8 names stay as they are; names Windows cannot hold are cleaned
    // instead of failing the whole archive.
    let other = dir.path().join("odd.zip");
    let mut w = zip::ZipWriter::new(fs::File::create(&other).unwrap());
    for name in ["日本語/ok.txt", "a:b?.txt", "CON.txt", "sub/../../up.txt"] {
        w.start_file(name, SimpleFileOptions::default()).unwrap();
        w.write_all(b"x").unwrap();
    }
    w.finish().unwrap();
    extract_zip(&other, &[]).unwrap();
    assert!(dir.path().join("odd/日本語/ok.txt").exists());
    assert!(dir.path().join("odd/a_b_.txt").exists());
    assert!(dir.path().join("odd/_CON.txt").exists());
    assert!(!dir.path().join("up.txt").exists());
    assert!(!dir.path().join("odd/up.txt").exists());

    assert_eq!(entry_name(b"plain.txt", Some("plain.txt")), "plain.txt");
}

fn make(path: &Path, password: Option<&str>) {
    let mut w = zip::ZipWriter::new(fs::File::create(path).unwrap());
    let mut opts = SimpleFileOptions::default();
    if let Some(p) = password {
        opts = opts.with_aes_encryption(zip::AesMode::Aes256, p);
    }
    w.start_file("art/a.txt", opts).unwrap();
    w.write_all(b"hello").unwrap();
    w.start_file("../evil.txt", opts).unwrap();
    w.write_all(b"nope").unwrap();
    w.finish().unwrap();
}

#[test]
fn unpacks_safely_and_tries_passwords() {
    let dir = tempfile::tempdir().unwrap();
    let plain = dir.path().join("Set 1.zip");
    make(&plain, None);
    assert_eq!(extract_zip(&plain, &[]), Ok(dir.path().join("Set 1")));
    assert_eq!(
        fs::read(dir.path().join("Set 1/art/a.txt")).unwrap(),
        b"hello"
    );
    assert!(!dir.path().join("evil.txt").exists());

    let locked = dir.path().join("Locked.zip");
    make(&locked, Some("kitty"));
    assert_eq!(extract_zip(&locked, &["wrong"]), Err(Why::Locked));
    assert!(!dir.path().join("Locked").exists());
    extract_zip(&locked, &["wrong", "kitty"]).unwrap();
    assert_eq!(
        fs::read(dir.path().join("Locked/art/a.txt")).unwrap(),
        b"hello"
    );
}

fn zip_of(path: &Path, entries: &[(&str, &[u8])]) {
    let mut w = zip::ZipWriter::new(fs::File::create(path).unwrap());
    for (name, bytes) in entries {
        if name.ends_with('/') {
            w.add_directory(name.trim_end_matches('/'), SimpleFileOptions::default())
                .unwrap();
        } else {
            w.start_file(*name, SimpleFileOptions::default()).unwrap();
            w.write_all(bytes).unwrap();
        }
    }
    w.finish().unwrap();
}

#[test]
fn folders_are_made_and_problems_are_reported() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("dirs.zip");
    zip_of(&archive, &[("empty/", b""), ("sub/a.txt", b"a")]);
    extract_zip(&archive, &[]).unwrap();
    assert!(dir.path().join("dirs/empty").is_dir());
    assert_eq!(fs::read(dir.path().join("dirs/sub/a.txt")).unwrap(), b"a");

    assert!(extract_zip(&dir.path().join("none.zip"), &[]).is_err());
    assert!(!dir.path().join("none").exists());
    // A file has the folder's name.
    let taken = dir.path().join("taken.zip");
    zip_of(&taken, &[("a.txt", b"a")]);
    fs::write(dir.path().join("taken"), b"mine").unwrap();
    assert!(matches!(extract_zip(&taken, &[]), Err(Why::Disk(_))));
    assert_eq!(fs::read(dir.path().join("taken")).unwrap(), b"mine");
    // A file where a folder is needed: the folder gets a number.
    for (name, entry, block, made) in [
        ("one", "sub/", "one/sub", "one/sub (1)"),
        ("two", "sub/a.txt", "two/sub", "two/sub (1)/a.txt"),
    ] {
        let archive = dir.path().join(format!("{name}.zip"));
        zip_of(&archive, &[(entry, b"x")]);
        fs::create_dir_all(dir.path().join(name)).unwrap();
        fs::write(dir.path().join(block), b"mine").unwrap();
        extract_zip(&archive, &[]).unwrap();
        assert_eq!(fs::read(dir.path().join(block)).unwrap(), b"mine");
        assert!(dir.path().join(made).exists(), "{made}");
    }
    // The same inside one archive (all three are one name here).
    let both = dir.path().join("both.zip");
    zip_of(
        &both,
        &[("a_", b"file"), ("a_/b.txt", b"inside"), ("a?", b"more")],
    );
    let folder = extract_zip(&both, &[]).unwrap();
    assert_eq!(listing(&folder), ["a_", "a_ (1)", "a_ (1)/b.txt", "a_ (2)"]);
    // A folder where a file goes: the file goes next to it.
    let three = dir.path().join("three.zip");
    zip_of(&three, &[("a.txt", b"x")]);
    fs::create_dir_all(dir.path().join("three/a.txt")).unwrap();
    extract_zip(&three, &[]).unwrap();
    assert_eq!(fs::read(dir.path().join("three/a (1).txt")).unwrap(), b"x");
}

#[test]
fn names_that_read_as_neither_encoding_are_kept_as_the_library_read_them() {
    // Half of a pair in Shift-JIS, and no UTF-8.
    let raw = [b'a', 0x82];
    assert_eq!(entry_name(&raw, Some("a?")), "a?");
    assert_eq!(entry_name(&raw, None), "a\u{FFFD}");
    assert_eq!(folder_for(Path::new("..")), Path::new("..").join("archive"));
    assert_eq!(folder_for(Path::new("a/...zip")), Path::new("a/archive"));
    assert_eq!(folder_for(Path::new("a/01_x.part2.rar")), Path::new("a/x"));
    assert_eq!(folder_for(Path::new("a/x.7z.001")), Path::new("a/x"));
    assert_eq!(folder_for(Path::new("a/01_x.zip")), Path::new("a/01_x"));
}

/// A Shift-JIS name can end in a byte that is a backslash elsewhere (表).
#[test]
fn a_file_whose_name_ends_like_a_folder_is_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("a.zip");
    let mut w = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    w.start_file("xy", SimpleFileOptions::default()).unwrap();
    w.write_all(b"text").unwrap();
    w.finish().unwrap();
    let mut bytes = fs::read(&archive).unwrap();
    while let Some(at) = bytes.windows(2).position(|b| b == b"xy") {
        bytes[at..at + 2].copy_from_slice(&[0x95, 0x5C]);
    }
    fs::write(&archive, bytes).unwrap();
    extract_zip(&archive, &[]).unwrap();
    assert_eq!(fs::read(dir.path().join("a/表")).unwrap(), b"text");
}

/// An empty file opens with any password, so it does not tell which fits.
#[test]
fn an_empty_file_does_not_choose_the_password() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("a.zip");
    let mut w = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for (name, body) in [("empty", ""), ("long", "a longer text"), ("short", "text")] {
        let options =
            SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, "right");
        w.start_file(name, options).unwrap();
        w.write_all(body.as_bytes()).unwrap();
    }
    w.finish().unwrap();
    extract_zip(&archive, &["wrong", "right"]).unwrap();
    let long = fs::read(dir.path().join("a/long")).unwrap();
    assert_eq!(long, b"a longer text");
}

#[test]
fn files_locked_with_different_passwords_stop_the_unpacking() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("two.zip");
    let mut w = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    for (name, password) in [("a.txt", "one"), ("b.txt", "two")] {
        let options =
            SimpleFileOptions::default().with_aes_encryption(zip::AesMode::Aes256, password);
        w.start_file(name, options).unwrap();
        w.write_all(b"hello").unwrap();
    }
    w.finish().unwrap();
    assert_eq!(extract_zip(&archive, &["one", "two"]), Err(Why::Locked));
    assert_eq!(listing(dir.path()), ["two.zip"]);
}

#[test]
fn a_file_that_is_there_is_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("pack.zip");
    let zip = |entries: &[(&str, &[u8])]| zip_of(&archive, entries);
    let at = |name: &str| dir.path().join("pack").join(name);
    let big = vec![7u8; 200_000];
    zip(&[("a.txt", b"hello"), ("big.bin", &big), ("dir", b"file")]);
    fs::create_dir_all(at("dir")).unwrap();
    // The same archive again adds nothing.
    for _ in 0..2 {
        extract_zip(&archive, &[]).unwrap();
        assert_eq!(fs::read(at("a.txt")).unwrap(), b"hello");
        assert_eq!(fs::read(at("big.bin")).unwrap(), big);
        assert_eq!(fs::read(at("dir (1)")).unwrap(), b"file");
        assert_eq!(fs::read_dir(dir.path().join("pack")).unwrap().count(), 4);
    }
    // One changed since stays as it is, whatever its size.
    for mine in ["HELLO", "my own notes"] {
        fs::write(at("a.txt"), mine).unwrap();
        extract_zip(&archive, &[]).unwrap();
        assert_eq!(fs::read(at("a.txt")).unwrap(), mine.as_bytes());
        assert_eq!(fs::read(at("a (1).txt")).unwrap(), b"hello");
        assert!(!at("a (2).txt").exists());
    }
    // Two entries whose names are the same once cleaned both stay.
    zip(&[("1?.txt", b"one"), ("1*.txt", b"two")]);
    extract_zip(&archive, &[]).unwrap();
    let ones = listing(&dir.path().join("pack"));
    let bodies = ones.iter().filter(|n| n.starts_with('1')).count();
    assert_eq!(bodies, 2, "{ones:?}");
    assert!(!ones.iter().any(|n| n.ends_with(".part")));
}

#[test]
fn only_the_folder_of_an_archive_stands_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let [zip, picture] = ["a.ZIP", "b.png"].map(|name| dir.path().join(name));
    for folder in ["a", "b", "c"] {
        fs::create_dir(dir.path().join(folder)).unwrap();
    }
    for part in ["c.7z", "01_c.part2.rar", "c.zip.003", "c.r00"] {
        assert!(is_unpacked(&dir.path().join(part)), "{part}");
    }
    assert!(is_there(&zip) && is_unpacked(&zip));
    assert!(!is_there(&picture) && !is_unpacked(&picture));
    fs::write(&zip, "z").unwrap();
    assert!(is_there(&zip) && !is_unpacked(&zip));
}

/// Something in the way of the files being written: the unpacking says so and
/// leaves nothing looking whole.
#[test]
fn a_file_that_cannot_be_written_stops_the_unpacking() {
    for name in ["plain.rar", "plain.7z", "split.zip.001"] {
        let dir = with(&[
            "plain.rar",
            "plain.7z",
            "split.zip.001",
            "split.zip.002",
            "split.zip.003",
        ]);
        let _step = crate::seam::testing::at("unpack", dir.path().display(), |staging| {
            fs::remove_dir_all(staging).unwrap();
        });
        let failed = run(&dir.path().join(name), &Want::default());
        assert!(matches!(failed, Err(Why::Disk(_))), "{name} {failed:?}");
        assert_eq!(listing(dir.path()).len(), 5, "{name}");
    }
}

#[test]
fn what_each_reason_says() {
    for (why, said) in [
        (Why::Locked, "it needs a password that was not given"),
        (Why::Missing("a.r00".into()), "the part a.r00 is missing"),
        (
            Why::NoRoom {
                need: 3 << 20,
                free: 1 << 20,
            },
            "not enough room on the drive: 3 MB needed, 1 MB free",
        ),
        (Why::Stopped, "stopped"),
        (Why::Damaged("torn".into()), "torn"),
        (Why::Disk("full".into()), "full"),
    ] {
        assert_eq!(why.to_string(), said);
    }
    let io = io::Error::other("x");
    assert_eq!(
        zipped::why(zip::result::ZipError::Io(io)),
        Why::Damaged("i/o error: x".into())
    );
    assert_eq!(
        zipped::why(zip::result::ZipError::InvalidPassword),
        Why::Locked
    );
    let missing =
        zip::result::ZipError::UnsupportedArchive(zip::result::ZipError::PASSWORD_REQUIRED);
    assert_eq!(zipped::why(missing), Why::Locked);
    let memory = sevenz_rust2::Error::MaxMemLimited {
        max_kb: 1,
        actaul_kb: 2,
    };
    assert_eq!(
        seven::why(memory),
        Why::Damaged("needs too much memory".into())
    );
}

/// A ZIP of two disks with its list in the large form (ZIP64), as PKZIP writes
/// one: `a.txt` on the first, the list on the second. The numbers given here
/// can be made wrong.
struct Large {
    list_disk: u32,
    record_disk: u32,
    list_size: Option<u64>,
    list_at: u64,
    entry_at: u64,
    entry_disk: u32,
    name_len: u16,
    field_len: u16,
}

impl Default for Large {
    fn default() -> Self {
        Large {
            list_disk: 1,
            record_disk: 1,
            list_size: None,
            list_at: 0,
            entry_at: 4,
            entry_disk: 0,
            name_len: 5,
            field_len: 28,
        }
    }
}

impl Large {
    fn write(&self, dir: &Path) -> Set {
        let le16 = u16::to_le_bytes;
        let le32 = u32::to_le_bytes;
        let le64 = u64::to_le_bytes;
        let crc = le32(0x3610_a686);
        let full = [0xff; 4];
        let mut first = b"PK\x07\x08PK\x03\x04".to_vec();
        for part in [45, 0, 0, 0, 0x21] {
            first.extend(le16(part));
        }
        first.extend(crc);
        first.extend([le32(5), le32(5)].concat());
        first.extend([le16(5), le16(0)].concat());
        first.extend(b"a.txthello");

        let mut list = b"PK\x01\x02".to_vec();
        for part in [45, 45, 0, 0, 0, 0x21] {
            list.extend(le16(part));
        }
        list.extend([crc, full, full].concat());
        // Name, extra fields, comment, disk, two kinds of attributes, place.
        for part in [self.name_len, 36, 0, 0xffff, 0] {
            list.extend(le16(part));
        }
        list.extend([le32(0), full].concat());
        list.extend(b"a.txt");
        // One field nobody knows, then the large numbers.
        list.extend([le16(0x9999), le16(0)].concat());
        list.extend([le16(1), le16(self.field_len)].concat());
        list.extend([le64(5), le64(5), le64(self.entry_at)].concat());
        list.extend(le32(self.entry_disk));

        let size = self.list_size.unwrap_or(list.len() as u64);
        let mut last = list.clone();
        last.extend(b"PK\x06\x06");
        last.extend(le64(44));
        last.extend([le16(45), le16(45)].concat());
        last.extend([le32(1), le32(self.list_disk)].concat());
        last.extend([le64(1), le64(1), le64(size), le64(self.list_at)].concat());
        last.extend(b"PK\x06\x07");
        last.extend(le32(self.record_disk));
        last.extend(le64(list.len() as u64));
        last.extend(le32(2));
        last.extend(b"PK\x05\x06");
        last.extend([le16(1), le16(0xffff), le16(0xffff), le16(0xffff)].concat());
        last.extend([full, full].concat());
        last.extend(le16(0));
        fs::write(dir.join("large.z01"), first).unwrap();
        fs::write(dir.join("large.zip"), last).unwrap();
        set_of(&dir.join("large.zip")).unwrap()
    }
}

#[test]
fn a_large_split_zip_is_read_and_a_broken_one_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let set = Large::default().write(dir.path());
    assert_eq!((set.parts.len(), &set.missing), (2, &None));
    unpack(&set, &Want::default()).unwrap();
    assert_eq!(fs::read(dir.path().join("large/a.txt")).unwrap(), b"hello");

    let whole = Large::default;
    for broken in [
        Large {
            list_disk: 7,
            ..whole()
        },
        Large {
            record_disk: 7,
            ..whole()
        },
        Large {
            list_size: Some(1 << 40),
            ..whole()
        },
        Large {
            list_size: Some(10),
            ..whole()
        },
        Large {
            list_at: u64::MAX,
            ..whole()
        },
        Large {
            entry_at: u64::MAX,
            ..whole()
        },
        Large {
            entry_disk: 7,
            ..whole()
        },
        Large {
            name_len: 60_000,
            ..whole()
        },
        Large {
            field_len: 60_000,
            ..whole()
        },
    ] {
        let dir = tempfile::tempdir().unwrap();
        let set = broken.write(dir.path());
        assert!(zipped::open(&set).is_err());
        assert!(unpack(&set, &Want::default()).is_err());
        assert_eq!(listing(dir.path()), ["large.z01", "large.zip"]);
    }
    // A last part with no end of a list.
    let set = Large::default().write(dir.path());
    fs::write(dir.path().join("large.zip"), "junk").unwrap();
    assert!(zipped::open(&set).is_err());
    // A part that went away since it was listed.
    let set = Large::default().write(dir.path());
    fs::remove_file(dir.path().join("large.z01")).unwrap();
    assert!(zipped::open(&set).is_err());
}

#[test]
fn a_zip_with_a_broken_entry_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("a.zip");
    let mut w = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
    let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    w.start_file("a.txt", stored).unwrap();
    w.write_all(b"hello").unwrap();
    w.finish().unwrap();
    let whole = fs::read(&archive).unwrap();
    let text = whole.windows(5).position(|w| w == b"hello").unwrap();
    // Its words, which no longer fit the checksum; then where it begins.
    for at in [text, 0] {
        let mut bytes = whole.clone();
        bytes[at] ^= 1;
        fs::write(&archive, bytes).unwrap();
        let failed = run(&archive, &Want::default());
        assert!(matches!(failed, Err(Why::Damaged(_))), "{failed:?}");
        assert_eq!(listing(dir.path()), ["a.zip"]);
    }
}

#[test]
fn a_locked_zip_is_said_to_be_locked() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("a.zip");
    make(&archive, Some("kitty"));
    let info = look(&set_of(&archive).unwrap());
    assert!(info.locked && !info.damaged);
}

/// The next try needs an empty folder again: without one there is none.
#[test]
fn a_try_that_cannot_be_cleared_ends_the_unpacking() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("a.zip");
    make(&archive, Some("kitty"));
    let root = dir.path().to_path_buf();
    let _step = crate::seam::testing::at("unpack-read", dir.path().display(), move |_| {
        for entry in fs::read_dir(&root).unwrap().flatten() {
            if entry.path().is_dir() {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    });
    let failed = extract_zip(&archive, &["kitty"]);
    assert!(matches!(failed, Err(Why::Disk(_))), "{failed:?}");
}

#[test]
fn rar_and_7z_past_the_limits_or_cut_short_are_not_unpacked() {
    let small = out::Limits {
        total: 1,
        entries: 1000,
        ..Default::default()
    };
    for name in ["plain.rar", "plain.7z"] {
        let dir = with(&[name]);
        let set = set_of(&dir.path().join(name)).unwrap();
        let failed = unpack_within(&set, &Want::default(), small);
        assert!(matches!(failed, Err(Why::Damaged(_))), "{failed:?}");
        assert_eq!(listing(dir.path()), [name]);
    }
    // Taken for whole though parts are not there.
    let dir = with(&["split.part1.rar"]);
    let mut set = set_of(&dir.path().join("split.part1.rar")).unwrap();
    set.missing = None;
    assert!(unpack(&set, &Want::default()).is_err());
    assert_eq!(listing(dir.path()), ["split.part1.rar"]);

    let gone = Set {
        kind: Kind::SevenZ,
        split: Split::Numbered,
        parts: vec![dir.path().join("none.7z.001")],
        missing: None,
    };
    assert!(seven::open(&gone, None).is_err());
    let gone = Set {
        kind: Kind::Zip,
        ..gone
    };
    assert!(zipped::open(&gone).is_err());
    // Parts given out of their order.
    let dir = with(&["split.part1.rar", "split.part2.rar"]);
    let mut set = set_of(&dir.path().join("split.part1.rar")).unwrap();
    set.parts.reverse();
    set.missing = None;
    assert!(unpack(&set, &Want::default()).is_err());
}

#[test]
fn a_whole_zip_beside_parts_of_its_name_is_on_its_own() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.z01"), "left over").unwrap();
    zip_of(&dir.path().join("a.zip"), &[("x", b"y")]);
    let set = set_of(&dir.path().join("a.zip")).unwrap();
    assert_eq!(set.parts, [dir.path().join("a.zip")]);
    assert_eq!(set.missing, None);
    // Names that are of no archive make no set.
    let other = ("x.txt".to_string(), dir.path().join("x.txt"));
    assert_eq!(set_among("x.txt", std::slice::from_ref(&other)), None);
    assert_eq!(set_among("a.zip", std::slice::from_ref(&other)), None);
    assert_eq!(set_in(Path::new(".."), &[]), None);
}

#[test]
fn copies_and_hard_links_in_a_rar_become_files_of_their_own() {
    let dir = with(&["copies.rar"]);
    let folder = run(&dir.path().join("copies.rar"), &Want::default()).unwrap();
    for name in ["hello.txt", "dir/again.txt", "linked.txt"] {
        assert_eq!(fs::read(folder.join(name)).unwrap(), HELLO, "{name}");
    }
    // Written out, they count towards the most an archive may bring.
    let set = set_of(&dir.path().join("copies.rar")).unwrap();
    let limits = out::Limits {
        entries: 3,
        ..Default::default()
    };
    let failed = unpack_within(&set, &Want::default(), limits);
    assert!(matches!(failed, Err(Why::Damaged(_))), "{failed:?}");
    // Stopped anywhere, also while a copy is written, nothing is left half done.
    let mut stopped = 0;
    for turns in 0..40 {
        let left = AtomicUsize::new(turns);
        let want = Want {
            stop: Arc::new(move || {
                let over = left.load(Ordering::SeqCst) == 0;
                left.fetch_sub(usize::from(!over), Ordering::SeqCst);
                over
            }),
            ..Want::default()
        };
        match unpack_within(&set, &want, out::Limits::default()) {
            Err(why) => assert_eq!(why, Why::Stopped),
            Ok(_) => break,
        }
        stopped += 1;
    }
    assert!((3..40).contains(&stopped), "{stopped}");
}

/// With locked names, and a file ending where its part does, nothing but the
/// part itself says that another follows.
#[test]
fn a_part_that_says_more_follows_is_not_taken_for_the_last() {
    let dir = with(&["edge.part1.rar"]);
    let first = dir.path().join("edge.part1.rar");
    let missing = Err(Why::Missing("edge.part2.rar".into()));
    assert_eq!(run(&first, &words(&["secret"])), missing);
    assert_eq!(listing(dir.path()), ["edge.part1.rar"]);
    fs::copy(fixture("edge.part2.rar"), dir.path().join("edge.part2.rar")).unwrap();
    let folder = run(&first, &words(&["secret"])).unwrap();
    assert_eq!(listing(&folder).len(), 2);
}

#[test]
fn trying_a_password_can_be_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let archive = dir.path().join("a.zip");
    make(&archive, Some("kitty"));
    let want = Want {
        stop: Arc::new(|| true),
        // (Were the list of files reached, this would be said instead.)
        free: |_| Some(0),
        reserve: 1,
        ..Want::default()
    };
    let folder = dir.path().join("a");
    let mut out = out::Out::new(&folder, &want, Default::default()).unwrap();
    let set = set_of(&archive).unwrap();
    let stopped = zipped::unpack(&set, Some("kitty"), &mut out);
    assert_eq!(stopped, Err(Why::Stopped));
}

#[test]
fn what_is_only_passed_over_in_a_7z_can_be_stopped_too() {
    let dir = with(&["anti.7z"]);
    let want = Want {
        stop: Arc::new(|| true),
        ..Want::default()
    };
    let set = set_of(&dir.path().join("anti.7z")).unwrap();
    let mut out = out::Out::new(&set.folder(), &want, Default::default()).unwrap();
    assert_eq!(seven::unpack(&set, None, &mut out), Err(Why::Stopped));
}

#[test]
fn what_no_password_could_cause_is_not_blamed_on_it() {
    use sevenz_rust2::Error;
    let method = Error::UnsupportedCompressionMethod("zstd".into());
    let memory = Error::MaxMemLimited {
        max_kb: 1,
        actaul_kb: 2,
    };
    let version = Error::UnsupportedVersion { major: 1, minor: 0 };
    for error in [method, memory, version, Error::Unsupported("x".into())] {
        let why = seven::behind_password(error, true);
        assert!(matches!(why, Why::Damaged(_)), "{why:?}");
    }
    let other = || Error::BadTerminatedUnpackInfo;
    assert_eq!(seven::behind_password(other(), true), Why::Locked);
    let plain = seven::behind_password(other(), false);
    assert!(matches!(plain, Why::Damaged(_)), "{plain:?}");
}

#[test]
fn the_dictionaries_of_a_block_count_together() {
    for name in ["plain.7z", "ppmd.7z"] {
        let dir = with(&[name]);
        let set = set_of(&dir.path().join(name)).unwrap();
        let limits = out::Limits {
            memory: 1,
            ..Default::default()
        };
        let too_much = Err(Why::Damaged("needs too much memory".into()));
        assert_eq!(unpack_within(&set, &Want::default(), limits), too_much);
    }
}

/// Where the reader itself finds that a file goes on in a part that is not there.
#[test]
fn a_part_the_reader_misses_is_named() {
    let dir = with(&["split.part1.rar"]);
    let set = set_of(&dir.path().join("split.part1.rar")).unwrap();
    let why = rar::why(&set, &rars::Error::MissingVolume);
    assert_eq!(why, Why::Missing("split.part2.rar".into()));
}
