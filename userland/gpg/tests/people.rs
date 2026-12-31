//! Messages for the owners of keys: all of them can read one and nobody else, and it goes to no
//! key that is no good.
mod home;
use home::Home;
use std::fs;

const TEXT: &[u8] = b"The cat sat on the mat.\n";
fn quietly(args: &str) -> String {
    format!("--batch --status-fd 2 {args}")
}
/// A key without a passphrase. The status lines tell about it.
fn make(home: &Home, args: &str) -> String {
    let own = format!("--pinentry-mode loopback --passphrase= {args}");
    let (code, _, err) = home.run(&quietly(&own), b"");
    assert_eq!(code, 0, "{err}");
    let own = err.lines().find(|own| own.contains("KEY_CREATED")).unwrap();
    own.split(' ').nth(3).unwrap().to_owned()
}
/// Give the public keys of one to the other.
fn give(from: &Home, to: &Home) {
    let own = from.raw("--batch --export", b"").1;
    to.good("--batch --import", &own);
}

#[test]
fn each_of_them_reads_it() {
    let home = Home::new("people");
    let all = [
        ("default", "ed@example.org"),
        ("rsa2048+rsa2048/encr", "rsa@example.org"),
        ("nistp256/sign+nistp256/encr", "p256@example.org"),
        ("nistp384/sign+nistp384/encr", "p384@example.org"),
        ("nistp521/sign+nistp521/encr", "p521@example.org"),
        (
            "brainpoolP512r1/sign+brainpoolP512r1/encr",
            "bp@example.org",
        ),
    ];
    let homes: Vec<_> = all
        .iter()
        .map(|(kind, name)| {
            let own = Home::new(name);
            make(&own, &format!("--quick-gen-key {name} {kind}"));
            give(&own, &home);
            own
        })
        .collect();
    let to = |flag: &str| -> String {
        let own = all.iter().map(|own| format!("{flag} {} ", own.1));
        own.collect()
    };
    for (form, named) in [
        (to("-r"), true),
        (to("-R"), false),
        (format!("--force-ocb --throw-keyids {}", to("-r")), false),
    ] {
        let args = quietly(&format!("--trust-model always {form} -e"));
        let (code, sealed, err) = home.raw(&args, TEXT);
        assert_eq!(code, 0, "{err}");
        let (_, packets, _) = home.run("--batch --list-only --list-packets", &sealed);
        let hidden = packets.matches("keyid 0000000000000000").count();
        assert_eq!(hidden, if named { 0 } else { 6 }, "{packets}");
        for own in &homes {
            let (code, out, err) = own.raw(&quietly("-d"), &sealed);
            assert_eq!((code, &out[..]), (0, TEXT), "{err}");
            assert!(err.contains("DECRYPTION_KEY"), "{err}");
        }
        // The one who wrote it has none of these keys.
        let (code, out, err) = home.raw(&quietly("-d"), &sealed);
        assert_eq!((code, out.len()), (2, 0), "{err}");
        assert!(err.contains("NO_SECKEY"), "{err}");
    }
    // With a passphrase as well, and either is enough.
    let word = "--pinentry-mode loopback --passphrase horse";
    let args = quietly(&format!(
        "{word} --s2k-count 1024 --trust-model always -r ed@example.org -c -e"
    ));
    let (code, sealed, err) = home.raw(&args, TEXT);
    assert_eq!(code, 0, "{err}");
    for own in [&homes[0], &home] {
        let (code, out, err) = own.raw(&quietly(&format!("{word} -d")), &sealed);
        assert_eq!((code, &out[..]), (0, TEXT), "{err}");
    }
    // Changed anywhere, it is told, and no file is there.
    let args = quietly("--trust-model always --compress-algo none -r ed@example.org -e");
    let sealed = home.raw(&args, TEXT).1;
    for at in 2..sealed.len() {
        let mut bad = sealed.clone();
        bad[at] ^= 0x10;
        let (code, _, err) = homes[0].raw(&quietly("-o out -d"), &bad);
        assert!(
            code != 0 && !err.contains("DECRYPTION_OKAY"),
            "byte {at}: {err}"
        );
        assert!(!homes[0].0.join("out").exists(), "byte {at}");
    }
}
/// A script never writes to a key by itself that is over, taken back, or for something else, nor to
/// one that nobody vouches for.
#[test]
fn no_message_goes_to_a_bad_key() {
    let home = Home::new("bad-people");
    make(&home, "--quick-gen-key me@example.org");
    let old = "--faked-system-time 20200101T000000";
    make(
        &home,
        &format!("{old} --quick-gen-key old@example.org default default 2020-06-01"),
    );
    make(&home, "--quick-gen-key signs@example.org ed25519 sign");
    let gone = make(&home, "--quick-gen-key gone@example.org");
    let own = fs::read_to_string(home.path(&format!("openpgp-revocs.d/{gone}.rev"))).unwrap();
    home.good(
        "--batch --import",
        own.replace(":-----", "-----").as_bytes(),
    );
    let other = Home::new("stranger");
    make(&other, "--quick-gen-key stranger@example.org");
    give(&other, &home);
    fs::write(home.0.join("text"), TEXT).unwrap();

    home.good(&quietly("-r me@example.org -o good -e text"), b"");
    for (name, always, code) in [
        ("old@example.org", true, "INV_RECP"),
        ("signs@example.org", true, "INV_RECP"),
        ("gone@example.org", true, "INV_RECP"),
        ("nobody@example.org", true, "INV_RECP 1 "),
        ("stranger@example.org", false, "INV_RECP 10 "),
    ] {
        for trust in ["", "--trust-model always"] {
            if !always && !trust.is_empty() {
                continue;
            }
            // Among good ones too.
            for others in ["", "-r me@example.org"] {
                // Nobody else is asked for the one who is not here.
                let args = quietly(&format!(
                    "--no-auto-key-locate {trust} {others} -r {name} -o out -e text"
                ));
                let (own, _, err) = home.run(&args, b"y\n");
                assert!(own == 2 && err.contains(code), "{args}: {err}");
                assert!(!home.0.join("out").exists(), "{args}");
            }
        }
    }
    // One who is asked may do it.
    let args = "--status-fd 2 --command-fd 0 -r stranger@example.org -o out -e text";
    let (code, _, err) = home.run(args, b"n\n");
    assert!(code == 2 && !home.0.join("out").exists(), "{err}");
    let (code, _, err) = home.run(args, b"y\n");
    assert!(
        code == 0 && err.contains("GET_BOOL untrusted_key.override"),
        "{err}"
    );
    let sealed = fs::read(home.0.join("out")).unwrap();
    assert_eq!(other.raw("--batch -d", &sealed).1, TEXT);
}
/// Its own key that is locked opens with its passphrase alone.
#[test]
fn a_locked_key_stays_locked() {
    let home = Home::new("locked");
    let with = |word: &str, args: &str| {
        quietly(&format!(
            "--pinentry-mode loopback --passphrase {word} {args}"
        ))
    };
    home.good(&with("horse", "--quick-gen-key me@example.org"), b"");
    let sealed = home.raw(&quietly("--default-recipient-self -e"), TEXT).1;
    let (code, out, err) = home.raw(&with("horse", "-d"), &sealed);
    assert_eq!((code, &out[..]), (0, TEXT), "{err}");
    for args in [with("hors", "-d"), quietly("--pinentry-mode error -d")] {
        let (code, out, err) = home.raw(&args, &sealed);
        assert_eq!((code, out.len()), (2, 0), "{err}");
        assert!(err.contains("DECRYPTION_FAILED"), "{err}");
    }
}
