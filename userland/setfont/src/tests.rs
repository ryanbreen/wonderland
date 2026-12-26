use crate::{common, format::*};
use bu_confont::Report;
use bu_vt::font::Font;

#[test]
fn psf1_extended_slots_aliases_and_sequences() {
    let mut data = vec![0x36, 4, 5, 2];
    data.resize(4 + 512 * 2, 0);
    data[1027] = 0xaa;
    for _ in 0..511 {
        data.extend([255, 255]);
    }
    for u in [65u16, 66, 0xfffe, 65, 66, 0xffff] {
        data.extend(u.to_le_bytes());
    }
    let font = decode(&data).unwrap();
    assert_eq!(font.map, [[65, 511], [66, 511]]);
    assert_eq!(font.rows[511][1], 0xaa);
    assert_eq!(decode(&encode(&font, true).unwrap()).unwrap(), font);
    assert!(decode(&data[..data.len() - 1]).is_err());
}

#[test]
fn a_raw_font_has_its_height_from_its_length() {
    let mut raw = vec![0; 256 * 14];
    raw[14] = 0xaa;
    let font = decode(&raw).unwrap();
    assert_eq!(font.height, 14);
    assert_eq!(font.rows[1][0], 0xaa);
}

#[test]
fn breenix_takes_the_two_letter_options() {
    let line = |words: &str| {
        let words: Vec<_> = words.split(' ').map(Into::into).collect();
        common::parse(&words).unwrap()
    };
    let work = line("-om a -ou b font");
    assert_eq!(work.font_file, None);
    assert_eq!(work.screen_file, Some("a".into()));
    assert_eq!(work.unicode_file, Some("b".into()));
    assert_eq!(work.fonts, ["font"]);
    assert_eq!(refusal(&work), None);
    assert_eq!(refusal(&line("-m none -f -u map -h8")), None);
    for refused in ["-m map", "-d", "-v", "-16", "a b"] {
        assert!(refusal(&line(refused)).is_some(), "{refused}");
    }
}

#[test]
fn a_font_keeps_its_table_when_the_map_is_empty() {
    let map = |words: &str, pairs| {
        let words: Vec<_> = words.split(' ').map(Into::into).collect();
        let mut font = Font {
            map: vec![[65, 1]],
            ..Font::default()
        };
        choose_map(&mut font, &common::parse(&words).unwrap(), pairs);
        font.map
    };
    // bu_confont::unimap::read gives None for a map that is not to be loaded.
    assert_eq!(map("a -u empty", None), [[65, 1]]);
    assert_eq!(map("a", None), [[65, 1]]);
    assert_eq!(map("a -u empty -f", Some(vec![])), [[0; 2]; 0]);
    assert_eq!(map("a -u none", None), [[0; 2]; 0]);
    assert_eq!(map("a -u map", Some(vec![[66, 2]])), [[66, 2]]);
}

#[test]
fn breenix_finds_fonts_by_name() {
    let folder = std::env::temp_dir().join(format!("setfont-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let find = |name: &str| {
        let mut out = Vec::new();
        let mut report = Report {
            name: "setfont",
            verbose: false,
            out: &mut out,
        };
        let path = folder.join(name);
        load(path.as_os_str(), &mut report).map(|font| font.height)
    };
    for (name, length) in [("raw.fnt", 256 * 14), ("tall.fnt", 256 * 33), ("odd", 3)] {
        std::fs::write(folder.join(name), vec![0; length]).unwrap();
    }
    std::fs::write(folder.join("big"), vec![0; (2 << 20) + 256]).unwrap();
    // The endings of the files in the system's folder may be left out.
    assert_eq!(find("raw"), Ok(14));
    assert_eq!(find("tall"), Err(71));
    assert_eq!(find("odd"), Err(65));
    assert_eq!(find("big"), Err(65));
    assert_eq!(find("missing"), Err(66));
    std::fs::remove_dir_all(&folder).unwrap();
    let mut out = Vec::new();
    let mut report = Report {
        name: "setfont",
        verbose: false,
        out: &mut out,
    };
    for (name, height) in [("breen-8x12", 12), ("breen-8x16.psf", 16)] {
        assert_eq!(load(name.as_ref(), &mut report).unwrap().height, height);
    }
}

#[test]
fn builtin_save_restores_custom_map() {
    let font = Font {
        map: vec![[0x2603, 300]],
        ..Font::default()
    };
    assert_eq!(decode(&encode(&font, true).unwrap()).unwrap(), font);
    assert_eq!(
        decode(&encode(&font, false).unwrap()).unwrap(),
        Font::default()
    );
}
