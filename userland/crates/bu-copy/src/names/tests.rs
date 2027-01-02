use super::*;

/// A folder with the files NAMES, and whether its disk takes two spellings for one name.
fn folder(label: &str, names: &[&str]) -> (PathBuf, bool) {
    let dir = std::env::temp_dir().join(format!("bu-copy-{label}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    for name in names {
        fs::write(dir.join(name), name).unwrap();
    }
    let blind = dir
        .with_file_name(dir.file_name().unwrap().to_ascii_uppercase())
        .exists();
    (dir, blind)
}

/// Each change that a disk may pass over leaves the key as it is. The key of a name is put
/// together from those of its characters, so this holds for every name.
#[test]
fn a_key_is_as_coarse_as_any_disk() {
    let of = |text: &str| key(text.as_ref());
    let data = concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/unicode/");
    let text = |name: &str| fs::read_to_string(format!("{data}{name}")).unwrap();
    let code = |code: &str| u32::from_str_radix(code, 16).unwrap();
    let spelled = |codes: &str| -> String {
        codes
            .split_whitespace()
            .filter_map(|c| char::from_u32(code(c)))
            .collect()
    };
    let mut forms = 0;
    for row in text("UnicodeData.txt").lines() {
        let row: Vec<&str> = row.split(';').collect();
        let own = spelled(row[0]);
        // Rust gets the cases of these letters, which Unicode 17 added, with its own tables.
        let new = matches!(code(row[0]), 0xa7ce..=0xa7d5 | 0x16ea0..=0x16ed3);
        if new && char::UNICODE_VERSION.0 < 17 {
            continue;
        }
        // The other characters: one form, a capital, a small letter, and a title letter.
        for other in [row[5], row[12], row[13], row[14]] {
            if !other.is_empty() && !other.starts_with('<') {
                assert_eq!(of(&own), of(&spelled(other)), "{}", row[0]);
                forms += 1;
            }
        }
    }
    assert!(forms > 4000);
    for c in '\u{1}'..=char::MAX {
        let own = of(&format!("{c}x"));
        for other in [c.to_lowercase().to_string(), c.to_uppercase().to_string()] {
            assert_eq!(own, of(&format!("{other}x")), "{c:?}");
        }
    }
    for row in text("DerivedCoreProperties.txt").lines() {
        let mut fields = row.split('#').next().unwrap().split(';').map(str::trim);
        let (codes, kind) = (fields.next().unwrap(), fields.next());
        if kind == Some("Default_Ignorable_Code_Point") {
            let (first, last) = codes.split_once("..").unwrap_or((codes, codes));
            for c in (code(first)..=code(last)).filter_map(char::from_u32) {
                assert!(!shows(c), "{c:?}");
            }
        }
    }
    for (a, b) in [
        ("Stra\u{df}e", "STRASSE"),
        ("\u{ac01}", "\u{1100}\u{1161}\u{11a8}"),
        ("a\u{323}\u{307}", "a\u{307}\u{323}"),
        ("Name. .", "name"),
        ("x.", "x.\u{200b}"),
        ("X \u{200b}. \u{ad}.", "x"),
        ("\u{c9}t\u{e9}.\u{200b}", "\u{e9}t\u{e9}"),
    ] {
        assert_eq!(of(a), of(b));
        assert!(alike(a.as_ref(), b.as_ref()));
    }
    assert_ne!(of("one"), of("two"));
    assert_ne!(of("cafe"), of("caf\u{e9}"));
}

#[test]
fn a_short_name_is_one_that_fat_makes() {
    let short = ["LONGNA~1.TXT", "A~12", "longna~1.t", "LONGNA~1.TXT. ", "\u{c9}\u{c9}\u{c9}\u{c9}\u{c9}~1"];
    let long = [
        "f.~1~",
        "LONGNAM~1.TXT",
        "~",
        "a~",
        "1",
        "A~1.HTML",
        "",
        ".~1",
        "a~b.c",
    ];
    assert!(short.iter().all(|name| is_short(name.as_ref())));
    assert!(!long.iter().any(|name| is_short(name.as_ref())));
}

/// Two hard links can have names that are alike in every way but the disk's.
#[test]
fn a_link_is_no_spelling_of_another() {
    let (dir, blind) = folder("links", &["Café", "one"]);
    let at = |name: &str| dir.join(name);
    fs::hard_link(at("Café"), at("Noël")).unwrap();
    let same = |a, b| same_entry(&at(a), &at(b)).unwrap();
    assert!(!same("Café", "Noël"));
    assert!(!same("Café", "noël"));
    assert!(same("one", "one"));
    assert_eq!(same("Noël", "noël"), blind);
    assert_eq!(respelled(&at("Noël"), &at("noël")), blind);
    assert_eq!(respelled(&at("one"), &at("ONE")), blind);
    assert!(!respelled(&at("ONE"), &at("one")));
    assert!(!respelled(&at("one"), &at("two")));
    fs::remove_dir_all(dir).unwrap();
}

/// The list of a folder follows what the command does there. Here it is one that this test
/// writes, of a disk that takes two spellings for one or does not.
#[test]
fn a_list_tells_names_apart() {
    let nowhere = Folder::of(Path::new("/nowhere/x"));
    let listed = |names: &[&str]| {
        let mut listed = Listed::new();
        for name in names {
            let name = OsStr::new(name);
            listed.entry(key(name)).or_default().push(name.to_owned());
        }
        Names {
            listed: Some(Ok(listed)),
            ..Names::default()
        }
    };
    let find = |names: &mut Names, name: &str| names.find(nowhere, name.as_ref()).unwrap();
    // `old` was there, and `File` is new.
    let mut names = listed(&["old"]);
    names.made("File".as_ref(), Kind::Operand, false);
    names.made("old".as_ref(), Kind::Copy, true);
    assert!(find(&mut names, "file") == Some((Kind::Operand, false)));
    assert!(find(&mut names, "File") == Some((Kind::Operand, true)));
    assert!(find(&mut names, "OLD") == Some((Kind::Copy, false)));
    assert!(find(&mut names, "other").is_none());
    // The folder has both, so its disk tells them apart.
    let mut names = listed(&["file"]);
    names.made("File".as_ref(), Kind::Operand, false);
    assert!(find(&mut names, "file").is_none());
    // The copy went into `FILE`, which keeps its name, and then that became a backup.
    let mut names = listed(&["FILE"]);
    names.made("File".as_ref(), Kind::Copy, true);
    assert!(find(&mut names, "file") == Some((Kind::Copy, false)));
    names.moved("File".as_ref(), "File~".as_ref(), false);
    names.made("File~".as_ref(), Kind::Backup, true);
    assert!(find(&mut names, "file~") == Some((Kind::Backup, false)));
    let listed = names.listed.unwrap().unwrap();
    assert!(!has(listed.get(&b"file"[..]), "FILE".as_ref()));
}

/// Nothing can be asked, so there is no answer.
#[test]
fn an_error_is_no_answer() {
    let mut names = Names::default();
    names.made("File".as_ref(), Kind::Operand, false);
    let long = "/".to_owned() + &"x".repeat(5000) + "/file";
    assert!(names
        .find(Folder::of(Path::new(&long)), "file".as_ref())
        .is_err());
}

#[test]
fn trees_meet_in_one_folder() {
    let meet = |names: &[&str]| can_meet(&names.iter().map(OsStr::new).collect::<Vec<_>>());
    assert!(!meet(&["a/one", "b/two/", "."].split_at(2).0));
    assert!(meet(&["a/Sub", "b/sub/"]));
    assert!(meet(&["one", "b/."]));
}
