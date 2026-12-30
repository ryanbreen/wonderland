//! Messages that nobody reads without a secret: what goes in comes out, or it is told that it does
//! not, and the secret stays where it is.
mod home;
use home::Home;
use std::fs;

const WORD: &str = "horse-battery-staple";
/// The options for a program that answers no question.
fn quietly(args: &str) -> String {
    format!("--batch --pinentry-mode loopback --passphrase {WORD} --s2k-count 1024 --status-fd 2 {args}")
}
/// Bytes that no program makes smaller, the same ones each time.
fn noise(size: usize) -> Vec<u8> {
    let mut own = 1u64;
    let next = |_| {
        own = own.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
        (own >> 40) as u8
    };
    (0..size).map(next).collect()
}
fn names(home: &Home) -> Vec<String> {
    let all = fs::read_dir(&home.0).unwrap();
    let mut all: Vec<_> = all
        .map(|own| own.unwrap().file_name().into_string().unwrap())
        .filter(|own| own != ".gnupg")
        .collect();
    all.sort();
    all
}

#[test]
fn what_goes_in_comes_out() {
    let home = Home::new("whole");
    let noise = noise(5 << 20);
    let text = b"The cat sat on the mat, and saw a hat.\n".repeat(140_000);
    // Around the sizes of the pieces, the parts, and the lengths of packets.
    let sizes = [
        0,
        1,
        21,
        22,
        191,
        192,
        8383,
        8384,
        65535,
        65536,
        1 << 20,
        4194304,
        4194305,
    ];
    let forms = [
        "",
        "--force-ocb",
        "--force-ocb --chunk-size 6",
        "--compress-algo none",
        "--force-ocb --compress-algo none",
        "--compress-algo bzip2 -a",
        "--cipher-algo 3des --allow-old-cipher-algos --compress-algo zlib",
    ];
    for (at, size) in sizes.into_iter().enumerate() {
        for (one, data) in [(0, &noise), (1, &text)] {
            let data = &data[..size];
            for (more, form) in forms.iter().enumerate() {
                // The large ones each in one form only.
                if size > 70_000 && (at + more + one) % forms.len() > 0 {
                    continue;
                }
                let (code, sealed, err) = home.raw(&quietly(&format!("{form} -c")), data);
                assert_eq!(code, 0, "{form}: {err}");
                let (code, back, err) = home.raw(&quietly("-d"), &sealed);
                assert_eq!(code, 0, "{form}: {err}");
                assert!(back == data, "{size} bytes, {form}");
                assert!(err.contains("DECRYPTION_OKAY"), "{err}");
            }
        }
    }
}
/// The same text for the same passphrase is another message each time.
#[test]
fn nothing_is_there_twice() {
    let home = Home::new("twice");
    for form in ["", "--force-ocb"] {
        let args = quietly(&format!("--compress-algo none {form} -c"));
        let own: Vec<_> = (0..20).map(|_| home.raw(&args, &[0; 4096]).1).collect();
        let pieces = own.iter().flat_map(|own| own.windows(16));
        let mut pieces: Vec<_> = pieces.collect();
        pieces.sort();
        assert!(pieces.windows(2).all(|own| own[0] != own[1]), "{form}");
    }
}
#[test]
fn what_is_not_whole_is_no_file() {
    let home = Home::new("not-whole");
    let data = noise(300_000);
    let old = home.0.join("old");
    for form in ["", "--force-ocb --chunk-size 10"] {
        let args = quietly(&format!("--compress-algo none {form} -c"));
        let good = home.raw(&args, &data).1;
        let mut changed = good.clone();
        changed[200_000] ^= 1;
        let cut = &good[..250_000];
        let wrong = quietly("").replace(WORD, "horse");
        let all = [
            (quietly(""), &changed[..]),
            (quietly(""), cut),
            (wrong, &good),
        ];
        for (args, message) in all {
            fs::write(&old, "old").unwrap();
            let (code, _, err) = home.raw(&format!("{args} --yes -o old -d"), message);
            assert_eq!(code, 2, "{err}");
            assert!(!err.contains("DECRYPTION_OKAY"), "{err}");
            assert_eq!(fs::read(&old).unwrap(), b"old");
            let (code, _, err) = home.raw(&format!("{args} -o new -d"), message);
            assert_eq!((code, names(&home)), (2, vec!["old".to_string()]), "{err}");
            // A pipe has got what was good before, and is told that there is more.
            let (code, out, err) = home.raw(&format!("{args} -d"), message);
            assert_eq!(code, 2, "{err}");
            assert!(err.contains("DECRYPTION_FAILED"), "{err}");
            assert!(!err.contains("DECRYPTION_OKAY"), "{err}");
            assert!(out.len() < data.len() && data.starts_with(&out) || form.is_empty());
        }
    }
}
#[test]
fn a_full_disk_leaves_no_part_of_a_text() {
    let home = Home::new("full-text");
    let sealed = home.raw(&quietly("-c"), &noise(300_000)).1;
    fs::write(home.0.join("sealed"), sealed).unwrap();
    fs::write(home.0.join("old"), "old").unwrap();
    for name in ["old", "new"] {
        // No file may have more than 100 blocks, and the program hears of it.
        let args = quietly(&format!("--yes -o {name} -d sealed"));
        let line = format!("trap '' XFSZ; ulimit -f 100; exec \"$0\" {args}");
        let mut run = std::process::Command::new("sh");
        run.args(["-c", &line, env!("CARGO_BIN_EXE_gpg")]);
        run.env("HOME", &home.0).env_remove("GNUPGHOME");
        let run = run.current_dir(&home.0).output().unwrap();
        let err = String::from_utf8_lossy(&run.stderr);
        assert_eq!(run.status.code(), Some(2), "{err}");
        assert_eq!(names(&home), ["old", "sealed"], "{err}");
        assert_eq!(fs::read(home.0.join("old")).unwrap(), b"old");
    }
}
/// No message, no file, and no line of a log has the passphrase in it.
#[test]
fn a_passphrase_stays_where_it_is() {
    let home = Home::new("stays");
    fs::write(home.0.join("text"), "the text").unwrap();
    let has = |own: &[u8]| {
        own.windows(5)
            .any(|own| WORD.as_bytes().windows(5).any(|word| word == own))
    };
    let runs = [
        "-v -v -c text",
        "-v -v -o back -d text.gpg",
        "-v -v --list-packets text.gpg",
        "--passphrase-repeat x -c text",
        "--pinentry-mode ask -c text",
        "--s2k-cipher-algo x -c text",
        "-v -v -d text",
    ];
    for args in runs {
        let (_, out, err) = home.raw(&quietly(args), WORD.as_bytes());
        assert!(!has(&out) && !has(err.as_bytes()), "{args}: {err}");
    }
    assert_eq!(fs::read(home.0.join("back")).unwrap(), b"the text");
    let mut folders = vec![home.0.clone()];
    while let Some(folder) = folders.pop() {
        for own in fs::read_dir(folder).unwrap() {
            let own = own.unwrap().path();
            match own.is_dir() {
                true => folders.push(own),
                false => assert!(!has(&fs::read(&own).unwrap()), "{}", own.display()),
            }
        }
    }
}
