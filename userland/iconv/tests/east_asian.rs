// Converts every character and every sequence of bytes of the East Asian sets,
// and compares the digests with those of the reference. east_asian.py recorded
// them, and says what the inputs are.
use std::{
    fs,
    process::{Command, Stdio},
};

fn is_host(name: &str) -> bool {
    name.starts_with("IBM") && !matches!(name, "IBM932" | "IBM943")
}

/// For the encodings with several sets, what goes to each.
fn escapes(name: &str) -> &'static [&'static [u8]] {
    const CHINESE: &[&[u8]] = &[
        b"\x1b$)A\x0e",
        b"\x1b$)G\x0e",
        b"\x1b$*H\x1bN",
        b"\x1b$)E\x0e",
        b"\x1b$+I\x1bO",
        b"\x1b$+J\x1bO",
        b"\x1b$+K\x1bO",
        b"\x1b$+L\x1bO",
        b"\x1b$+M\x1bO",
    ];
    match name {
        "ISO-2022-JP-2" => &[
            b"\x1b$@",
            b"\x1b$A",
            b"\x1b$(C",
            b"\x1b$(D",
            b"\x1b(I",
            b"\x1b.A\x1bN",
            b"\x1b.F\x1bN",
        ],
        "ISO-2022-JP-3" => &[
            b"\x1b$B", b"\x1b$(O", b"\x1b$(P", b"\x1b$(Q", b"\x1b(I", b"\x1b(J",
        ],
        "ISO-2022-CN" => &CHINESE[..3],
        "ISO-2022-CN-EXT" => CHINESE,
        _ => &[],
    }
}

fn sequences(name: &str) -> Vec<u8> {
    let mut lines = Vec::new();
    let mut line = |bytes: &[u8]| {
        lines.extend(bytes);
        lines.push(if is_host(name) { b'\x25' } else { b'\n' });
    };
    if is_host(name) {
        (0..=255).for_each(|a| line(&[a, 0x0f]));
        for a in 0..=255 {
            (0..=255).for_each(|b| line(&[0x0e, a, b, 0x0f]));
        }
        return lines;
    }
    let is_chinese = name.contains("-CN");
    for a in (0..=255).filter(|&a| !is_chinese || a != 0x7f) {
        line(&[a]);
    }
    if !escapes(name).is_empty() {
        let end: &[u8] = if is_chinese { b"\x0f" } else { b"\x1b(B" };
        for (escape, a) in escapes(name)
            .iter()
            .flat_map(|e| (0x21..0x7f).map(move |a| (e, a)))
        {
            (0x21..0x7f).for_each(|b| line(&[escape, &[a, b][..], end].concat()));
        }
        return lines;
    }
    for a in 0x80..=255 {
        let last = match (name, a) {
            ("EUC-JP-MS", 0x8e) => 0xdf,
            _ => 255,
        };
        let pairs = (0x20..=last).filter(|&b| (name, a, b) != ("TSCII", 0x99, 0x82));
        pairs.for_each(|b| line(&[a, b]));
    }
    match name {
        "EUC-JP" | "EUC-JP-MS" | "EUC-JISX0213" => {
            for a in 0xa0..=255 {
                (0xa0..=255).for_each(|b| line(&[0x8f, a, b]));
            }
        }
        "EUC-TW" => {
            for (plane, a) in (0xa0..=0xb0).flat_map(|p| (0xa0..=255).map(move |a| (p, a))) {
                (0xa0..=255).for_each(|b| line(&[0x8e, plane, a, b]));
            }
        }
        "GB18030" => {
            let halves = || (0x81..=0xfe).flat_map(|a| (b'0'..=b'9').map(move |b| [a, b]));
            for [a, b] in halves() {
                halves().for_each(|[c, d]| line(&[a, b, c, d]));
            }
        }
        "ISO-2022-JP" | "ISO-2022-KR" => {
            line(if name == "ISO-2022-JP" {
                b"\x1b$B"
            } else {
                b"\x0e"
            });
            for a in 0x21..=0x7e {
                (0x21..=0x7e).for_each(|b| line(&[a, b]));
            }
        }
        _ => {}
    }
    lines
}

#[test]
fn every_character_is_that_of_the_reference() {
    let folder = std::env::temp_dir().join(format!("iconv-east-asian-{}", std::process::id()));
    fs::create_dir(&folder).unwrap();
    let input = folder.join("input");
    let every: String = ('\0'..=char::MAX).flat_map(|c| [c, '\n']).collect();
    let mut wrong = Vec::new();
    for row in include_str!("east_asian.tsv").lines() {
        let [name, direction, wanted] = row.split('\t').collect::<Vec<_>>()[..] else {
            panic!("{row}");
        };
        let convert = |from: &str, to: &str, text: Vec<u8>| {
            fs::write(&input, text).unwrap();
            let done = Command::new(env!("CARGO_BIN_EXE_iconv"))
                .args(["-c", "-f", from, "-t", to])
                .stdin(fs::File::open(&input).unwrap())
                .stderr(Stdio::null())
                .output();
            done.unwrap().stdout
        };
        let got = match direction {
            "from" => convert(name, "UTF-8", sequences(name)),
            "back" => {
                let is_text = |b: &u8| !matches!(b, 0x7f | 0x0e | 0x0f | 0x1b);
                let some = every.bytes().filter(is_text).collect();
                convert(name, "UTF-8", convert("UTF-8", name, some))
            }
            _ => convert("UTF-8", name, every.clone().into()),
        };
        let mut digest = bu_hash::new("sha256", None).unwrap();
        digest.update(&got);
        let digest: String = digest.finish().iter().map(|b| format!("{b:02x}")).collect();
        if digest != wanted {
            wrong.push(format!("{direction} {name}"));
        }
    }
    fs::remove_dir_all(folder).unwrap();
    assert!(wrong.is_empty(), "other characters: {wrong:?}");
}
