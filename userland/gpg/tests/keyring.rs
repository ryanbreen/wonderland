//! What stays in the folder of the keys from one command to the next, and with several at once.
use std::{
    fs,
    io::Write,
    os::unix::fs::{chown, MetadataExt, PermissionsExt},
    path::PathBuf,
    process::{Command, Stdio},
};

const ROSA: &str = "12B8B959A0BF51311A5859978708C95D1069F331";
const NAMES: [&str; 8] = [
    "rosa", "sub", "two", "expired", "goldi", "nistp256", "subexp", "subrev",
];

struct Home(PathBuf);
impl Home {
    fn new(name: &str) -> Self {
        let own = std::env::temp_dir().join(format!("gpg-{name}-{}", std::process::id()));
        fs::create_dir(&own).unwrap();
        Self(own.canonicalize().unwrap())
    }
    /// The status, what it wrote, and what it said.
    fn run(&self, args: &str, input: &[u8]) -> (i32, String, String) {
        let mut own = Command::new(env!("CARGO_BIN_EXE_gpg"));
        own.args(args.split_ascii_whitespace()).current_dir(&self.0);
        own.env("HOME", &self.0)
            .env_remove("GNUPGHOME")
            .env("LC_ALL", "C");
        own.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut own = own.spawn().unwrap();
        // Who asks for nothing may be gone already.
        let _ = own.stdin.take().unwrap().write_all(input);
        let own = own.wait_with_output().unwrap();
        let text = |own| String::from_utf8(own).unwrap();
        (
            own.status.code().unwrap(),
            text(own.stdout),
            text(own.stderr),
        )
    }
    fn good(&self, args: &str, input: &[u8]) -> String {
        let (code, out, err) = self.run(args, input);
        assert_eq!(code, 0, "{args}: {err}");
        out
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(".gnupg").join(name)
    }
    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.path(name)).unwrap()
    }
    /// Which of the names in the keyring have this letter for their validity.
    fn valid(&self, args: &str, letter: &str) -> String {
        let list = self.good(&format!("--with-colons {args} -k"), b"");
        let rows = list.lines().filter_map(|own| {
            let own: Vec<_> = own.split(':').collect();
            (own[0] == "uid" && own[1] == letter).then(|| own[9].split(['<', '>']).nth(1).unwrap())
        });
        rows.collect::<Vec<_>>().join(" ")
    }
    fn mode(&self, name: &str) -> u32 {
        fs::metadata(self.0.join(name))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
/// A key of the suite.
fn key(name: &str) -> Vec<u8> {
    row(
        include_str!("../suite/fixtures/show.json"),
        &format!("{name}.key"),
    )
}
/// What no case of the suite has: keys that vouch for each other, and what programs do not know.
fn odd(name: &str) -> Vec<u8> {
    row(include_str!("keys.json"), name)
}
fn row(all: &str, name: &str) -> Vec<u8> {
    let row = all
        .lines()
        .find(|own| own.contains(&format!("\"path\": \"{name}\"")))
        .unwrap();
    let (_, own) = row.split_once("\"hex\": \"").unwrap();
    let digits = own.split('"').next().unwrap().as_bytes().chunks(2);
    digits
        .map(|own| u8::from_str_radix(std::str::from_utf8(own).unwrap(), 16).unwrap())
        .collect()
}
fn prints(list: &str) -> usize {
    list.lines().filter(|own| own.starts_with("pub:")).count()
}

#[test]
fn a_key_comes_and_goes() {
    let home = Home::new("comes");
    let (code, _, err) = home.run("--import", &key("rosa"));
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        (home.mode(".gnupg"), home.mode(".gnupg/pubring.kbx")),
        (0o700, 0o600)
    );
    home.good("--import", &key("sub"));
    assert_eq!(prints(&home.good("--with-colons -k", b"")), 2);

    home.good("--import-ownertrust", format!("{ROSA}:6:\n").as_bytes());
    assert!(home
        .good("--export-ownertrust", b"")
        .contains(&format!("\n{ROSA}:6:\n")));
    assert!(home.good("-k rosa@", b"").contains("[ultimate] Rosa"));
    assert_eq!(home.mode(".gnupg/trustdb.gpg"), 0o600);
    home.good("--command-fd 0 --edit-key rosa@ trust", b"3\nquit\n");
    assert!(home
        .good("--export-ownertrust", b"")
        .contains(&format!("\n{ROSA}:4:\n")));

    // Without a yes, nothing goes.
    assert_ne!(home.run("--batch --delete-keys rosa@", b"").0, 0);
    home.run("--command-fd 0 --delete-keys rosa@", b"n\n");
    assert_eq!(prints(&home.good("--with-colons -k", b"")), 2);
    home.good("--command-fd 0 --delete-keys rosa@", b"y\n");
    assert_eq!(prints(&home.good("--with-colons -k", b"")), 1);
    assert_eq!(home.run("-k rosa@", b"").0, 2);
    // What is exported is what was imported.
    home.good("--import", &key("rosa"));
    home.good("-o rosa.gpg --export rosa@", b"");
    assert_eq!(fs::read(home.0.join("rosa.gpg")).unwrap(), key("rosa"));
}
/// Each of several programs that import a key at the same time has it in the keyring in the end.
#[test]
fn several_at_once() {
    let home = Home::new("several");
    for round in 0..5 {
        std::thread::scope(|scope| {
            for name in NAMES {
                let home = &home;
                scope.spawn(move || home.good("--batch --import", &key(name)));
            }
        });
        let list = home.good("--with-colons -k", b"");
        assert_eq!(prints(&list), NAMES.len(), "round {round}: {list}");
        std::thread::scope(|scope| {
            for name in &NAMES[1..] {
                let home = &home;
                scope
                    .spawn(move || home.good(&format!("--batch --yes --delete-keys {name}@"), b""));
            }
        });
        assert_eq!(
            prints(&home.good("--with-colons -k", b"")),
            1,
            "round {round}"
        );
    }
    let left = fs::read_dir(home.0.join(".gnupg")).unwrap();
    let left: Vec<_> = left.map(|own| own.unwrap().file_name()).collect();
    assert!(
        left.iter()
            .all(|own| !own.to_string_lossy().contains(".new-")),
        "{left:?}"
    );
}
/// A keyring that is damaged is not written over.
#[test]
fn a_damaged_keyring_stays() {
    let home = Home::new("damaged");
    home.good("--import", &key("rosa"));
    let path = home.0.join(".gnupg/pubring.kbx");
    let mut raw = fs::read(&path).unwrap();
    raw.truncate(raw.len() - 7);
    fs::write(&path, &raw).unwrap();
    assert_eq!(home.run("--import", &key("sub")).0, 2);
    assert_eq!(fs::read(&path).unwrap(), raw);
}
#[test]
fn a_folder_that_others_can_open() {
    let home = Home::new("open");
    home.good("--import", &key("rosa"));
    let set = |mode| {
        fs::set_permissions(home.0.join(".gnupg"), fs::Permissions::from_mode(mode)).unwrap()
    };
    let warns = || {
        home.run("-k", b"")
            .2
            .contains("WARNING: unsafe permissions on homedir")
    };
    assert!(!warns());
    set(0o755);
    assert!(warns());
    assert!(!home
        .run("--no-permission-warning -k", b"")
        .2
        .contains("unsafe"));
}

fn holds(all: &[u8], part: &[u8]) -> bool {
    all.windows(part.len()).any(|own| own == part)
}
/// Old keys, private keys, and packets of new kinds stay as they are when other keys change.
#[test]
fn what_nobody_knows_stays_in_a_keyring() {
    let old = odd("oldring");
    let (more, other) = (odd("rosa-more.key"), odd("odd.key"));
    // Both have the same key in front, and then the one a name and the other a subkey.
    let size = more.iter().zip(&other).take_while(|(a, b)| a == b).count();
    let at = old
        .windows(size)
        .position(|own| *own == more[..size])
        .unwrap();
    // A packet of the program itself stands behind the name, and the new name comes behind both.
    let (front, behind) = old.split_at(at + size + 4);

    let home = Home::new("unknown");
    fs::create_dir(home.0.join(".gnupg")).unwrap();
    fs::set_permissions(home.0.join(".gnupg"), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(home.path("pubring.gpg"), &old).unwrap();
    home.good("--import", &more);
    let raw = home.read("pubring.gpg");
    assert!(raw.starts_with(front) && holds(&raw, behind) && raw.len() > old.len());
    assert!(home.good("-k", b"").contains("new@example.org"));
    home.good("--import", &key("goldi"));
    let raw = home.read("pubring.gpg");
    assert!(raw.starts_with(front) && holds(&raw, behind));
    home.good("--batch --yes --delete-keys goldi@", b"");
    let raw = home.read("pubring.gpg");
    assert!(raw.starts_with(front) && holds(&raw, behind));

    // A keybox has records, and one of another kind stays too.
    let home = Home::new("box");
    home.good("--import", &key("two"));
    let mut raw = home.read("pubring.kbx");
    let mut strange = 40u32.to_be_bytes().to_vec();
    strange.extend([77, 9]);
    strange.resize(40, b'?');
    raw.extend(&strange);
    fs::write(home.path("pubring.kbx"), &raw).unwrap();
    home.good("--import", &key("rosa"));
    home.good("--import", &more);
    home.good("--batch --yes --delete-keys two@", b"");
    assert!(holds(&home.read("pubring.kbx"), &strange));
    assert_eq!(prints(&home.good("--with-colons -k", b"")), 1);
}
#[test]
fn what_nobody_knows_stays_in_a_trust_file() {
    let home = Home::new("levels");
    home.good("--import", &key("rosa"));
    // More with the same first byte than one record has room for.
    let lines = |from: u32, level: u32| -> String {
        let all = (from..from + 30).map(|n| format!("AA{n:038X}:{level}:\n"));
        all.collect()
    };
    home.good("--import-ownertrust", lines(0, 4).as_bytes());
    let mut raw = home.read("trustdb.gpg");
    let mut strange = [b'!'; 40];
    strange[0] = 99;
    let at = raw.len();
    raw.extend(strange);
    fs::write(home.path("trustdb.gpg"), &raw).unwrap();
    home.good("--import-ownertrust", lines(20, 5).as_bytes());
    assert_eq!(home.read("trustdb.gpg")[at..at + 40], strange);
    let list = home.good("--export-ownertrust", b"");
    for own in lines(0, 4).lines().take(20).chain(lines(20, 5).lines()) {
        assert!(list.contains(own), "{own}");
    }
    assert_eq!(list.lines().filter(|own| own.starts_with("AA")).count(), 50);
}
/// A key that is in another keyring is changed there, under the lock of that file.
#[test]
fn several_at_once_in_another_keyring() {
    let home = Home::new("others");
    home.good("--import", &key("goldi"));
    for round in 0..10 {
        fs::write(home.0.join("extra.gpg"), key("rosa")).unwrap();
        std::thread::scope(|scope| {
            let home = &home;
            scope.spawn(|| {
                home.good(
                    "--batch --keyring ./extra.gpg --import",
                    &odd("rosa-more.key"),
                )
            });
            for name in &NAMES[1..] {
                scope.spawn(move || {
                    let own = "--batch --no-default-keyring --keyring ./extra.gpg --import";
                    home.good(own, &key(name))
                });
            }
        });
        let list = home.good(
            "--no-default-keyring --keyring ./extra.gpg --with-colons -k",
            b"",
        );
        assert_eq!(prints(&list), NAMES.len(), "round {round}: {list}");
        assert!(list.contains("new@example.org"), "round {round}: {list}");
    }
    assert_eq!(prints(&home.good("--with-colons -k", b"")), 1);
}
/// Each question takes the next line of a file with answers.
#[test]
fn answers_one_after_another() {
    let home = Home::new("answers");
    home.good("--import", &[key("rosa"), key("two")].concat());
    fs::write(home.0.join("answers"), "y\nn\n").unwrap();
    home.run(
        "--no-tty --command-file answers --delete-keys rosa@ two@",
        b"",
    );
    let list = home.good("--with-colons -k", b"");
    assert!(prints(&list) == 1 && list.contains("two@"), "{list}");
}
#[test]
fn a_dry_run_changes_nothing() {
    let home = Home::new("dry");
    home.good("--dry-run --import", &key("rosa"));
    assert!(!home.path("pubring.kbx").exists());
    home.good("--import", &key("rosa"));
    home.good("--check-trustdb", b"");
    let was = (home.read("pubring.kbx"), home.read("trustdb.gpg"));
    home.good("--dry-run --quick-set-ownertrust rosa@ ultimate", b"");
    home.good(
        "--dry-run --import-ownertrust",
        format!("{ROSA}:5:\n").as_bytes(),
    );
    home.good("--dry-run --import", &key("two"));
    home.good("--dry-run --batch --yes --delete-keys rosa@", b"");
    assert!(was == (home.read("pubring.kbx"), home.read("trustdb.gpg")));
}
/// What is true for one command alone is not kept, and what is kept is looked at again in time.
#[test]
fn the_levels_of_one_command() {
    let home = Home::new("once");
    home.good("--import", &[key("rosa"), odd("twoR.key")].concat());
    assert_eq!(
        home.valid(&format!("--trusted-key {ROSA}"), "u"),
        "rosa@example.org"
    );
    assert_eq!(home.valid("", "u"), "");
    assert_eq!(home.valid("", "f"), "");
    home.good("--quick-set-ownertrust rosa@ ultimate", b"");
    assert_eq!(home.valid("", "f"), "two@example.org");
    home.good("--quick-set-ownertrust rosa@ never", b"");
    let list = home.good("--with-colons --show-keys", &key("rosa"));
    assert!(!list.contains("\nuid:u:"), "{list}");
}
/// Each name is believed for itself, and an owner vouches once, in however many keyrings a key is.
#[test]
fn names_and_who_vouches_for_them() {
    let home = Home::new("names");
    let all = [key("rosa"), odd("twoR.key"), odd("subR.key")].concat();
    home.good("--import", &all);
    let two = "B3A1272EBD6C8C1BCB77794472A73B9A9EDEAE38";
    let levels = |own: u32| format!("{ROSA}:6:\n{two}:{own}:\n");
    home.good("--import-ownertrust", levels(5).as_bytes());
    assert_eq!(
        home.valid("", "f"),
        "two@example.org sub2@example.org sub@example.org"
    );
    // One owner with marginal trust, whose key is there twice, is still one.
    fs::write(home.0.join("extra.gpg"), odd("twoR.key")).unwrap();
    home.good("--import-ownertrust", levels(4).as_bytes());
    let args = "--marginals-needed 2 --keyring ./extra.gpg";
    assert_eq!(home.valid(args, "m"), "sub2@example.org");
}
/// Nothing is told as done that is not, and an error while the trust is saved is told.
#[test]
fn a_folder_that_nobody_can_write() {
    let home = Home::new("closed");
    home.good("--import", &key("rosa"));
    home.good("--quick-set-ownertrust rosa@ ultimate", b"");
    let set = |mode| {
        fs::set_permissions(home.0.join(".gnupg"), fs::Permissions::from_mode(mode)).unwrap()
    };
    set(0o500);
    // Root can write everywhere.
    if fs::write(home.path("probe"), "").is_err() {
        let (code, out, _) = home.run("--status-fd 1 --import", &key("two"));
        assert!(code == 2 && !out.contains("IMPORT_OK"), "{out}");
        assert!(out.contains("IMPORT_RES 1 0 0 0"), "{out}");
        let (code, out, err) = home.run("-k", b"");
        assert!(code == 2 && out.contains("Rosa Quill"), "{code} {out}");
        assert!(err.contains("trustdb.gpg': Permission denied"), "{err}");
    }
    set(0o700);
}
/// Root can change the keyring of somebody else, and it stays theirs.
#[test]
fn a_keyring_keeps_its_owner_and_mode() {
    let home = Home::new("mode");
    home.good("--import", &key("rosa"));
    let ring = home.path("pubring.kbx");
    fs::set_permissions(&ring, fs::Permissions::from_mode(0o640)).unwrap();
    let _ = chown(&ring, Some(1234), Some(1235));
    let is = || fs::metadata(&ring).map(|own| (own.uid(), own.gid(), own.mode()));
    let was = is().unwrap();
    home.good("--import", &key("two"));
    assert_eq!(is().unwrap(), was);
}
/// The public key of a private one stays.
#[test]
fn a_key_of_ones_own_is_not_deleted() {
    let home = Home::new("own");
    home.good("--import", &key("rosa"));
    let list = home.good("--with-colons --with-keygrip -k", b"");
    let grip = list.lines().find(|own| own.starts_with("grp:")).unwrap();
    let grip = grip.split(':').nth(9).unwrap();
    fs::create_dir(home.path("private-keys-v1.d")).unwrap();
    fs::write(home.path(&format!("private-keys-v1.d/{grip}.key")), "x").unwrap();
    assert_eq!(home.run("--batch --yes --delete-keys rosa@", b"").0, 2);
    assert_eq!(prints(&home.good("--with-colons -k", b"")), 1);
}
/// A private subkey among the packets of an old keyring is not deleted with its public key.
#[test]
fn a_private_part_in_an_old_keyring() {
    let home = Home::new("private");
    // The public subkey becomes a private one by its first byte alone.
    let mut raw = key("sub");
    let begins = |own: &[u8]| matches!(own, [0xb8, _, 4] | [0xb9, _, _, 4]);
    let at = (0..raw.len() - 4).find(|at| begins(&raw[*at..at + 3]) || begins(&raw[*at..at + 4]));
    let at = at.unwrap();
    raw[at] = 0x9c | raw[at] & 3;
    fs::create_dir(home.path("")).unwrap();
    fs::set_permissions(home.path(""), fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(home.path("pubring.gpg"), &raw).unwrap();
    let (code, out, err) = home.run("--batch --yes --status-fd 1 --delete-keys sub@", b"");
    assert_eq!(code, 2, "{err}");
    assert!(out.contains("DELETE_PROBLEM 2"), "{out}");
    assert_eq!(home.read("pubring.gpg"), raw);
}
/// A file with two names stays whole where the disk has no room for what should go into it.
#[test]
fn a_file_with_two_names() {
    let home = Home::new("names2");
    let path = home.0.join("one");
    let old = vec![7; 900];
    fs::write(&path, &old).unwrap();
    fs::hard_link(&path, home.0.join("other")).unwrap();
    fs::write(home.0.join("in"), [3; 300]).unwrap();
    let run = |limit: &str| {
        let line = format!("trap '' XFSZ; {limit} exec \"$0\" --yes -o one --enarmor in");
        let mut own = Command::new("sh");
        own.args(["-c", &line, env!("CARGO_BIN_EXE_gpg")]);
        own.current_dir(&home.0).env("HOME", &home.0);
        own.output().unwrap()
    };
    // A block has 512 bytes for one shell, and 1024 for another.
    let own = run("ulimit -f 1;");
    assert_eq!(own.status.code(), Some(2), "{own:?}");
    assert_eq!(fs::read(&path).unwrap(), old);
    assert!(run("").status.success());
    let new = fs::read(home.0.join("other")).unwrap();
    assert!(new.starts_with(b"-----BEGIN") && new.ends_with(b"-----\n") && new.len() < 900);
}
/// Armor that ends too early is never told to be whole.
#[test]
fn armor_without_its_end() {
    let home = Home::new("cut");
    fs::write(home.0.join("in"), [3; 100]).unwrap();
    home.good("-o whole --enarmor in", b"");
    let whole = fs::read(home.0.join("whole")).unwrap();
    let sum = whole.iter().rposition(|own| *own == b'=').unwrap();
    let cases = [
        (sum, 2, "premature eof (no CRC)"),
        (sum + 1, 2, "premature eof (no CRC)"),
        (sum + 3, 2, "premature eof (in CRC)"),
        (sum + 5, 2, "premature eof (in CRC)"),
        (sum + 6, 0, ""),
        (whole.len() - 6, 0, ""),
    ];
    for (size, status, says) in cases {
        let (code, _, err) = home.run("--batch --yes -o out --dearmor", &whole[..size]);
        assert!(code == status && err.contains(says), "{size}: {code} {err}");
        let is_there = fs::read(home.0.join("out")).is_ok_and(|own| own == [3; 100]);
        assert_eq!(is_there, !says.contains("in CRC"), "{size}");
        let _ = fs::remove_file(home.0.join("out"));
    }
}
