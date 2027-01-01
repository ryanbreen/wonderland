//! Keys of one's own: they are made, changed, and moved, none is ever lost or half there, and no
//! secret is left where others find it.
mod home;
use home::Home;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

const WORD: &str = "horse-battery-staple";
fn with(word: &str, args: &str) -> String {
    format!("--batch --yes --pinentry-mode loopback --passphrase {word} --status-fd 2 {args}")
}
fn quietly(args: &str) -> String {
    with(WORD, args)
}
/// The values of a field in the lines of a listing for programs.
fn field(home: &Home, line: &str, at: usize) -> Vec<String> {
    let own = home.good("--batch --with-colons --with-keygrip -K", b"");
    let all = own.lines().map(|own| own.split(':').collect::<Vec<_>>());
    let all = all.filter(|own| own[0] == line);
    all.map(|own| own[at].to_owned()).collect()
}
fn private(home: &Home) -> Vec<(String, Vec<u8>)> {
    let folder = home.path("private-keys-v1.d");
    let Ok(all) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let all = all.map(|own| own.unwrap().path());
    let name = |own: &Path| own.file_name().unwrap().to_str().unwrap().to_owned();
    let mut all: Vec<_> = all
        .map(|own| (name(&own), fs::read(&own).unwrap()))
        .collect();
    all.sort();
    all
}
fn files(folder: &Path, all: &mut Vec<(String, Vec<u8>, u32)>) {
    for own in fs::read_dir(folder).unwrap() {
        let own = own.unwrap().path();
        if own.is_dir() {
            files(&own, all);
        } else {
            let mode = fs::metadata(&own).unwrap().permissions().mode() & 0o777;
            let raw = fs::read(&own).unwrap();
            all.push((own.display().to_string(), raw, mode));
        }
    }
}

#[test]
fn a_key_is_made_changed_and_moved() {
    let home = Home::new("own");
    for own in [
        "--quick-gen-key ada@example.org",
        "--quick-gen-key rsa@example.org rsa2048+rsa2048/encr - 1y",
        "--quick-gen-key p256@example.org nistp256/sign+nistp256",
    ] {
        home.good(&quietly(own), b"");
    }
    let grips = field(&home, "grp", 9);
    let names: Vec<_> = private(&home).into_iter().map(|own| own.0).collect();
    let mut wanted: Vec<_> = grips.iter().map(|own| format!("{own}.key")).collect();
    wanted.sort();
    assert_eq!((names, wanted.len()), (wanted, 6));

    // Every change is one that the key itself vouches for.
    let print = &field(&home, "fpr", 9)[0];
    let changes = [
        format!("--quick-add-key {print} ed25519 sign 2y"),
        format!("--quick-add-key {print} rsa2048 auth"),
        format!("--quick-set-expire {print} 5y"),
        format!("--quick-set-expire {print} 3w *"),
        "--quick-add-uid ada@example.org ada@example.com".into(),
        "--quick-set-primary-uid ada@example.com ada@example.com".into(),
        "--quick-update-pref ada@example.org".into(),
        "--quick-revoke-uid ada@example.com ada@example.org".into(),
    ];
    for own in &changes {
        home.good(&quietly(own), b"");
    }
    let (code, out, err) = home.run("--with-colons --check-sigs ada@example.com", b"");
    assert_eq!(code, 0, "{err}");
    let sigs: Vec<_> = out
        .lines()
        .filter(|own| own.starts_with("sig") || own.starts_with("rev"))
        .collect();
    assert!(
        sigs.len() == 6 && sigs.iter().all(|own| own.split(':').nth(1) == Some("!")),
        "{out}"
    );
    let users: Vec<_> = out.lines().filter(|own| own.starts_with("uid")).collect();
    assert!(
        users[0].starts_with("uid:u:") && users[0].contains("ada@example.com"),
        "{out}"
    );
    assert!(users[1].starts_with("uid:r:"), "{out}");
    let end = |line: &str| {
        let own = out.lines().find(|own| own.starts_with(line)).unwrap();
        let own: Vec<u64> = own
            .split(':')
            .skip(5)
            .take(2)
            .map(|own| own.parse().unwrap())
            .collect();
        (own[1] - own[0]) / 86400
    };
    assert_eq!((end("pub"), end("sub")), (5 * 365, 21));

    // Elsewhere, with the passphrase that it left with, until there is another one.
    let (code, sealed, err) = home.raw(&quietly("--export-secret-keys ada@example.com"), b"");
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("EXPORT_RES 1 1 1"), "{err}");
    let other = Home::new("other");
    let (code, _, err) = other.run("--batch --status-fd 2 --import", &sealed);
    assert!(
        code == 0 && err.contains("IMPORT_RES 1 0 1 0 0 0 0 0 0 1 1 0 0 0 0"),
        "{err}"
    );
    let before = private(&other);
    let (_, _, err) = other.run("--batch --status-fd 2 --import", &sealed);
    assert!(
        err.contains("IMPORT_RES 1 0 0 0 1 0 0 0 0 1 0 1 0 0 0"),
        "{err}"
    );
    let (code, out, err) = other.raw(&with("wrong", "--export-secret-keys ada"), b"");
    assert!(
        code == 2 && out.is_empty() && err.contains("Bad passphrase"),
        "{err}"
    );
    let (code, _, err) = other.run(&with("wrong", "--change-passphrase ada"), b"");
    assert!(
        code == 2 && err.contains("Bad passphrase") && !err.contains("SUCCESS"),
        "{err}"
    );
    assert_eq!(before, private(&other));
    let answers = format!("{WORD}\nanother\n");
    let asks =
        "--pinentry-mode loopback --no-tty --status-fd 2 --command-fd 0 --change-passphrase ada";
    let (_, _, err) = other.run(asks, answers.as_bytes());
    assert!(err.contains("SUCCESS keyedit.passwd"), "{err}");
    let (code, ..) = other.raw(&quietly("--export-secret-keys ada"), b"");
    assert_eq!(code, 2);
    let (code, ..) = other.raw(&with("another", "--export-secret-keys ada"), b"");
    assert_eq!(code, 0);

    // Its public part does not go while the private one is there.
    let (code, _, err) = home.run(&quietly(&format!("--delete-keys {print}")), b"");
    assert!(code == 2 && err.contains("DELETE_PROBLEM 2"), "{err}");
    home.good(
        &quietly(&format!("--delete-secret-and-public-key {print}")),
        b"",
    );
    assert_eq!((private(&home).len(), field(&home, "sec", 4).len()), (4, 2));
}
/// Nobody else can read what is secret, and it stands nowhere else.
#[test]
fn a_secret_stays_where_it_belongs() {
    let home = Home::new("secret");
    let script = format!(
        "Key-Type: eddsa\nKey-Curve: ed25519\nSubkey-Type: ecdh\nSubkey-Curve: cv25519\n\
         Name-Real: Ada\nPassphrase: {WORD}\n%commit\nPassphrase: {WORD}\n"
    );
    let (code, _, err) = home.run("--batch --generate-key", script.as_bytes());
    assert!(code == 2 && !err.contains(WORD), "{err}");
    let mut told = String::new();
    for own in [
        "-K --with-key-data --with-colons",
        "--change-passphrase Ada",
        "--quick-gen-key b@example.org",
        "-v -v --export-secret-keys -a",
    ] {
        let (_, out, err) = home.run(&quietly(own), b"");
        told.extend([out, err]);
    }
    assert!(!told.contains(WORD));
    let mut all = Vec::new();
    files(&home.0, &mut all);
    for (name, raw, mode) in &all {
        let has = raw.windows(WORD.len()).any(|own| own == WORD.as_bytes());
        assert!(!has, "{name}");
        let own = name.contains("private-keys") || name.contains("revocs");
        assert!(!own || *mode == 0o600, "{name}: {mode:o}");
    }
    // Four private keys, two certificates, the keyring, and the file with the trust.
    let extra = all.iter().filter(|own| own.0.ends_with(".lock"));
    assert_eq!(
        all.len() - extra.count(),
        8,
        "{:?}",
        all.iter().map(|own| &own.0).collect::<Vec<_>>()
    );
    for own in [".gnupg/private-keys-v1.d", ".gnupg/openpgp-revocs.d"] {
        assert_eq!(home.mode(own), 0o700);
    }
}
/// The questions of the guide to a first key, answered as most people do: the usual kinds, no end, a
/// name, an address, no comment, and O for okay.
#[test]
fn the_guide_makes_a_key_that_works() {
    for (at, kind) in ["9\n1", "9\n", "\n", "10\n1", "9\n3", "1\n2048"].iter().enumerate() {
        let home = Home::new(&format!("guide-{at}"));
        let answers = format!("{kind}\n0\nAda Lovelace\nada@example.org\n\nO\n");
        let fixed = "--no-tty --pinentry-mode loopback --status-fd 2 --command-fd 0";
        let args = format!("{fixed} --passphrase {WORD} --full-generate-key");
        let (code, _, err) = home.run(&args, answers.as_bytes());
        assert!(code == 0 && err.contains("KEY_CREATED"), "{kind:?}: {err}");
        let signed = home.raw(&quietly("-s"), b"good morning").1;
        assert_eq!(home.good("--batch -d", &signed), "good morning");
    }
}
/// A size that no key has is not taken without a word, and no warning is about a file that the
/// program itself made of what it checked.
#[test]
fn sizes_and_files_are_told_as_they_are() {
    let home = Home::new("told");
    for (size, text) in [
        (500, "keysize invalid; using 3072 bits"),
        (1025, "keysize rounded up to 1056 bits"),
        (5000, "keysize invalid; using 4096 bits"),
    ] {
        let plan = format!("%dry-run\n%no-protection\nKey-Type: RSA\nKey-Length: {size}\nName-Real: Ada Lovelace\n%commit\n");
        let (_, _, err) = home.run("--batch --gen-key", plan.as_bytes());
        assert!(err.contains(text), "{size}: {err}");
    }
    home.good(&quietly("--quick-gen-key ada@example.org"), b"");
    let signed = home.raw(&quietly("-s"), b"good morning").1;
    fs::write(home.path("notes.asc"), signed).unwrap();
    let (asc, notes) = (home.path("notes.asc"), home.path("notes"));
    let warns = |args: &str| {
        let (code, _, err) = home.run(args, b"");
        assert_eq!(code, 0, "{err}");
        err.contains("was NOT verified!")
    };
    let verify = format!("--verify {}", asc.display());
    let output = format!("--batch --yes --output {} {verify}", notes.display());
    assert!(!warns(&output));
    assert_eq!(fs::read(&notes).unwrap(), b"good morning");
    assert!(!warns(&output));
    assert!(warns(&verify));
}
/// Where there is no room for a new file, the old one stays, and nothing half done is left.
#[test]
fn a_full_disk_costs_no_key() {
    let home = Home::new("full");
    home.good(&quietly("--quick-gen-key ada@example.org"), b"");
    let state = |home: &Home| {
        let mut all = Vec::new();
        files(&home.0, &mut all);
        all.sort();
        all
    };
    let print = &field(&home, "fpr", 9)[0];
    let before = state(&home);
    for own in [
        "--change-passphrase ada".to_owned(),
        "--quick-gen-key b@example.org".to_owned(),
        format!("--quick-add-key {print}"),
        format!("--quick-set-expire {print} 1y"),
    ] {
        // No file may have more than nothing in it, and the program hears of it.
        let args = quietly(&own);
        let line = format!("trap '' XFSZ; ulimit -f 0; exec \"$0\" {args}");
        let mut run = Command::new("sh");
        run.args(["-c", &line, env!("CARGO_BIN_EXE_gpg")]);
        run.env("HOME", &home.0).env_remove("GNUPGHOME");
        let run = run.output().unwrap();
        let err = String::from_utf8(run.stderr).unwrap();
        assert!(
            !err.contains("SUCCESS") && !err.contains("KEY_CREATED"),
            "{own}: {err}"
        );
        assert!(err.contains("ERROR"), "{own}: {err}");
        assert!(before == state(&home), "{own}: {err}");
    }
}
/// A key has several private parts. Where one of them cannot change, each is named with the
/// passphrase that it has.
#[cfg(target_os = "macos")]
#[test]
fn a_passphrase_that_changes_for_a_part_is_told() {
    let home = Home::new("parts");
    home.good(&quietly("--quick-gen-key ada@example.org"), b"");
    let answers = format!("{WORD}\nanother\n");
    let asks =
        "--pinentry-mode loopback --no-tty --status-fd 2 --command-fd 0 --change-passphrase ada";
    let ids = [field(&home, "sec", 4), field(&home, "ssb", 4)].concat();
    let grips = field(&home, "grp", 9);
    // What a program left behind that was killed.
    let left = format!("private-keys-v1.d/{}.key.new-1", grips[1]);
    fs::write(home.path(&left), "old").unwrap();
    for (at, grip) in grips.iter().enumerate() {
        let name = format!("{grip}.key");
        let own = home.path(&format!("private-keys-v1.d/{name}"));
        let mut before = private(&home);
        before.retain(|own| own.0.ends_with(".key"));
        // Nothing takes the place of such a file, not even for its owner.
        let flag = |flag: &str| {
            let done = Command::new("/usr/bin/chflags")
                .arg(flag)
                .arg(&own)
                .status();
            assert!(done.unwrap().success());
        };
        flag("uchg");
        let (code, _, err) = home.run(asks, answers.as_bytes());
        flag("nouchg");
        assert!(code == 2 && !err.contains("SUCCESS"), "{err}");
        for (part, id) in ids.iter().enumerate() {
            let word = if part < at { "new" } else { "old" };
            let text = format!("key {id} has the {word} passphrase");
            assert!(err.contains(&text), "{err}");
        }
        // The files say the same, and there are no others.
        let after = private(&home);
        assert_eq!(after.len(), 2, "{err}");
        for (old, new) in before.iter().zip(&after) {
            let stays = at == 0 || old.0 == name;
            assert!(old.0 == new.0 && (old.1 == new.1) == stays, "{err}");
        }
    }
    // The next change asks for both.
    let before = private(&home);
    let answers = format!("another\n{WORD}\nthird\n");
    let (code, _, err) = home.run(asks, answers.as_bytes());
    assert!(code == 0 && err.contains("SUCCESS keyedit.passwd"), "{err}");
    let after = private(&home);
    assert!(before.iter().zip(&after).all(|(old, new)| old != new));
    assert_eq!(after.len(), 2);
}
#[test]
fn programs_at_the_same_time_lose_no_key() {
    let home = Home::new("many");
    std::thread::scope(|scope| {
        for at in 0..8 {
            let home = &home;
            scope.spawn(move || {
                home.good(&quietly(&format!("--quick-gen-key k{at}@example.org")), b"");
            });
        }
    });
    let print = &field(&home, "fpr", 9)[0];
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                home.good(
                    &quietly(&format!("--quick-add-key {print} ed25519 sign")),
                    b"",
                )
            });
        }
    });
    assert_eq!(
        (field(&home, "sec", 4).len(), field(&home, "ssb", 4).len()),
        (8, 16)
    );
    assert_eq!(private(&home).len(), 24);
}
#[test]
fn a_certificate_takes_the_key_back() {
    let home = Home::new("back");
    home.good(&quietly("--quick-gen-key ada@example.org"), b"");
    let print = &field(&home, "fpr", 9)[0];
    let own = home.read(&format!("openpgp-revocs.d/{print}.rev"));
    // As it is, it does nothing.
    let (code, _, err) = home.run("--batch --import", &own);
    assert!(code == 2 && field(&home, "sec", 1) == ["u"], "{err}");
    let own = String::from_utf8(own).unwrap().replace(":-----", "-----");
    home.good("--batch --import", own.as_bytes());
    assert_eq!(field(&home, "sec", 1), ["r"]);
}

/// What a key gives to others: a subkey of somebody else that reads along, a private part for
/// ssh, and the power to take the key back.
#[test]
fn a_key_with_more_people() {
    let home = Home::new("people-of-a-key");
    for own in ["ada@example.org", "eve@example.org"] {
        let open = "--batch --pinentry-mode loopback --passphrase= --status-fd 2";
        home.good(&format!("{open} --quick-gen-key {own} default default 0"), b"");
    }
    let prints = field(&home, "fpr", 9);
    let (ada, eve) = (&prints[0], &prints[2]);
    let open = "--batch --pinentry-mode loopback --passphrase= --status-fd 2";
    home.good(&format!("{open} --quick-add-adsk {ada} {}", prints[3]), b"");
    let all = home.good(&format!("--batch --with-colons -k {ada}"), b"");
    let sub = all.lines().filter(|own| own.starts_with("sub:"));
    let sub: Vec<_> = sub.filter(|own| own.contains(&prints[3][24..])).collect();
    assert!(sub.len() == 1 && sub[0].split(':').nth(11) == Some("r"), "{all}");
    // What is for one of them is for both.
    let seal = format!("--batch --status-fd 2 --trust-model always -r {ada} -e");
    let (code, sealed, err) = home.raw(&seal, b"a word");
    assert_eq!(code, 0, "{err}");
    let (_, _, err) = home.raw(&format!("{open} -d"), &sealed);
    assert_eq!(err.matches("ENC_TO").count(), 2, "{err}");

    let grips = field(&home, "grp", 9);
    let file = home.0.join("id");
    let name = file.display();
    let (code, _, err) = home.run(&format!("{open} -o {name} --export-secret-ssh-key {}", grips[0]), b"");
    assert_eq!(code, 0, "{err}");
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----\n"));
    assert_eq!(home.mode("id"), 0o600);

    let change = format!("--no-tty --command-fd 0 --pinentry-mode loopback --passphrase= --edit-key {ada}");
    home.good(&change, format!("addrevoker\n{eve}\ny\nsave\n").as_bytes());
    let make = format!("--no-tty --command-fd 0 --status-fd 2 --pinentry-mode loopback --passphrase= --generate-designated-revocation {ada}");
    let (code, back, err) = home.run(&make, b"y\n0\n\ny\n");
    assert_eq!(code, 0, "{err}");
    home.good("--batch --import", back.as_bytes());
    let all = home.good(&format!("--batch --with-colons -k {ada}"), b"");
    assert!(all.lines().any(|own| own.starts_with("pub:r:")), "{all}");
}
