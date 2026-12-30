//! Signatures of every kind of key over every form of data, which others can check, and none by a
//! key that is no good.
mod home;
use home::Home;
use std::fs;

/// Lines that a clear text has to write in another way, and blanks that count for nothing there.
const ODD: &[u8] = b"- one\n-----BEGIN PGP MESSAGE-----\nFrom me \t\r\n\n  two\nno end";
fn quietly(args: &str) -> String {
    format!("--batch --status-fd 2 {args}")
}
/// A key without a passphrase, by its fingerprint.
fn make(home: &Home, args: &str) -> String {
    let own = format!("--pinentry-mode loopback --passphrase= --quick-gen-key {args}");
    let (code, _, err) = home.run(&quietly(&own), b"");
    assert_eq!(code, 0, "{err}");
    let own = err.lines().find(|own| own.contains("KEY_CREATED")).unwrap();
    own.split(' ').nth(3).unwrap().to_owned()
}
fn give(from: &Home, to: &Home) {
    let own = from.raw("--batch --export", b"").1;
    to.good("--batch --import", &own);
}

#[test]
fn others_can_check_them() {
    let (home, other) = (Home::new("signs"), Home::new("checks"));
    let kinds = [
        "ed25519",
        "rsa2048",
        "nistp256",
        "nistp384",
        "nistp521",
        "brainpoolP256r1",
    ];
    for kind in kinds {
        make(&home, &format!("{kind}@example.org {kind} sign"));
    }
    give(&home, &other);
    let long: Vec<u8> = (0..300_000_u32)
        .map(|own| (own.wrapping_mul(own) >> 7) as u8)
        .collect();
    let good = |args: &str, raw: &[u8], text: Option<&[u8]>| {
        let (code, out, err) = other.raw(&quietly(args), raw);
        assert_eq!(code, 0, "{args}: {err}");
        assert!(text.is_none_or(|own| own == out), "{args}");
        err.matches("GOODSIG").count()
    };
    for kind in kinds {
        for text in [b"", ODD, &long] {
            let sign = |args: &str| {
                let args = quietly(&format!("-u {kind}@example.org {args}"));
                let (code, out, err) = home.raw(&args, text);
                assert!(code == 0 && err.contains("SIG_CREATED"), "{args}: {err}");
                out
            };
            for args in [
                "-s",
                "-s -a --compress-algo none",
                "-s --digest-algo SHA512",
            ] {
                assert_eq!(good("-d", &sign(args), Some(text)), 1);
            }
            for args in ["-b", "-b -a --textmode"] {
                fs::write(other.0.join("sig"), sign(args)).unwrap();
                assert_eq!(good("--verify sig -", text, None), 1);
                let bad = [text, b"x"].concat();
                let (code, _, err) = other.raw(&quietly("--verify sig -"), &bad);
                assert!(code == 1 && err.contains("BADSIG"), "{err}");
            }
            if text.len() > 1000 {
                continue;
            }
            for args in ["--clear-sign", "--clear-sign --not-dash-escaped"] {
                if args.ends_with("escaped") && !text.is_empty() {
                    continue;
                }
                let own = sign(args);
                assert_eq!(good("--verify", &own, None), 1);
                let out = other.raw("--batch -d", &own).1;
                // Whoever reads it gets only what was signed.
                let text = String::from_utf8_lossy(text).replace(" \t\r", "\r");
                assert_eq!(String::from_utf8_lossy(&out), text + "\n");
            }
        }
    }
    // Whatever is changed in a message, no other text is a good one.
    let raw = home.raw("--batch -u ed25519@example.org -s", ODD).1;
    for at in 0..raw.len() {
        let mut bad = raw.clone();
        bad[at] ^= 4;
        let (code, out, err) = other.raw(&quietly("-d"), &bad);
        assert!(code != 0 || out == ODD, "byte {at}: {err}");
    }
    let raw = home
        .raw("--batch -u ed25519@example.org --clear-sign", ODD)
        .1;
    let raw = String::from_utf8(raw).unwrap();
    for (old, new) in [("two", "too"), ("- From", "From"), ("no end", "no\nend")] {
        let bad = raw.replace(old, new);
        assert_ne!(bad, raw);
        let (code, _, err) = other.run(&quietly("--verify"), bad.as_bytes());
        // The dash in front is only a way to write such a line.
        assert_eq!(code, i32::from(new != "From"), "{new}: {err}");
    }
    // Two of them, and a message for somebody.
    make(&other, "you@example.org");
    give(&other, &home);
    let to =
        "--trust-model always -r you@example.org -u ed25519@example.org -u rsa2048@example.org";
    let raw = home.raw(&quietly(&format!("{to} -s -e")), ODD).1;
    assert_eq!(good("-d", &raw, Some(ODD)), 2);
    assert!(home.raw(&quietly("-d"), &raw).1.is_empty());
}
#[test]
fn no_key_that_is_no_good_signs() {
    let home = Home::new("bad-signs");
    make(&home, "me@example.org");
    let old = "--faked-system-time 20200101T000000";
    let own = format!("{old} --pinentry-mode loopback --passphrase= --quick-gen-key old@example.org default default 2020-06-01");
    home.good(&quietly(&own), b"");
    make(&home, "seals@example.org rsa2048 encr");
    let gone = make(&home, "gone@example.org");
    let own = fs::read_to_string(home.path(&format!("openpgp-revocs.d/{gone}.rev"))).unwrap();
    home.good(
        "--batch --import",
        own.replace(":-----", "-----").as_bytes(),
    );
    let word = "--pinentry-mode loopback --passphrase horse";
    let own = format!("{word} --quick-gen-key locked@example.org");
    home.good(&quietly(&own), b"");
    fs::write(home.0.join("text"), ODD).unwrap();
    for name in ["old", "seals", "gone", "nobody", "locked"] {
        for form in ["-s", "-b", "--clear-sign", "-s -e --default-recipient-self"] {
            for others in ["", "-u me@example.org"] {
                let args = quietly(&format!(
                    "--pinentry-mode loopback --passphrase hors {others} -u {name}@example.org -o out {form} text"
                ));
                let (code, _, err) = home.run(&args, b"");
                assert_eq!(code, 2, "{args}: {err}");
                let told = if name == "locked" {
                    "Bad passphrase"
                } else {
                    "INV_SGNR 9"
                };
                assert!(err.contains(told), "{args}: {err}");
                assert!(!home.0.join("out").exists(), "{args}");
            }
        }
    }
    let own = format!("{word} -u locked@example.org -o out -s text");
    home.good(&quietly(&own), b"");
}
#[test]
fn a_word_for_the_key_of_another() {
    let (home, other) = (Home::new("vouches"), Home::new("vouched"));
    let word = "--pinentry-mode loopback --passphrase horse";
    home.good(
        &quietly(&format!("{word} --quick-gen-key me@example.org")),
        b"",
    );
    let print = make(&other, "you@example.org");
    give(&other, &home);
    let seals = || home.raw(&quietly("-r you@example.org -e"), b"").0;
    assert_eq!(seals(), 2);
    let before = home.read("pubring.kbx");
    let (code, _, err) = home.run(
        &quietly(&format!(
            "--pinentry-mode loopback --passphrase hors --quick-sign-key {print}"
        )),
        b"",
    );
    assert!(code == 2 && err.contains("Bad passphrase"), "{err}");
    assert_eq!(home.read("pubring.kbx"), before);
    // One for oneself is not for others.
    home.good(&quietly(&format!("{word} --quick-lsign-key {print}")), b"");
    assert_eq!(seals(), 0);
    let sigs = || {
        let own = home.raw(&format!("--batch --export {print}"), b"").1;
        let own = home.run("--batch --list-packets", &own).1;
        own.matches("sigclass 0x10").count()
    };
    assert_eq!(sigs(), 0);
    home.good(&quietly(&format!("{word} --quick-sign-key {print}")), b"");
    assert_eq!((seals(), sigs()), (0, 1));
    home.good(
        &quietly(&format!("{word} --quick-revoke-sig {print} me@example.org")),
        b"",
    );
    assert_eq!(seals(), 2);
    // Said again, it counts again.
    home.good(&quietly(&format!("{word} --yes --sign-key {print}")), b"");
    assert_eq!(seals(), 0);
}
