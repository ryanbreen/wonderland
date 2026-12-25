// Converts every character and every sequence of bytes of the East Asian sets,
// and compares the digests with those of the reference. east_asian.py recorded
// them, and says what the inputs are.
use std::{
    fs,
    process::{Command, Stdio},
};

fn sequences(name: &str) -> Vec<u8> {
    let mut lines = Vec::new();
    let mut line = |bytes: &[u8]| {
        lines.extend(bytes);
        lines.push(b'\n');
    };
    for a in 0..=255 {
        line(&[a]);
    }
    for a in 0x80..=255 {
        let last = match (name, a) {
            ("EUC-JP-MS", 0x8e) => 0xdf,
            _ => 255,
        };
        (0x20..=last).for_each(|b| line(&[a, b]));
    }
    match name {
        "EUC-JP" | "EUC-JP-MS" => {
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
        let (from, to) = match direction {
            "from" => (name, "UTF-8"),
            _ => ("UTF-8", name),
        };
        fs::write(
            &input,
            if from == name {
                sequences(name)
            } else {
                every.clone().into()
            },
        )
        .unwrap();
        let got = Command::new(env!("CARGO_BIN_EXE_iconv"))
            .args(["-c", "-f", from, "-t", to])
            .stdin(fs::File::open(&input).unwrap())
            .stderr(Stdio::null())
            .output()
            .unwrap();
        let mut digest = bu_hash::new("sha256", None).unwrap();
        digest.update(&got.stdout);
        let digest: String = digest.finish().iter().map(|b| format!("{b:02x}")).collect();
        if digest != wanted {
            wrong.push(format!("{direction} {name}"));
        }
    }
    fs::remove_dir_all(folder).unwrap();
    assert!(wrong.is_empty(), "other characters: {wrong:?}");
}
