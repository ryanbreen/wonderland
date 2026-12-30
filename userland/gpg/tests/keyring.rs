//! What stays in the folder of the keys from one command to the next, and with several at once.
use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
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
        own.args(args.split(' ')).current_dir(&self.0);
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
    let all = include_str!("../suite/fixtures/show.json");
    let row = all
        .lines()
        .find(|own| own.contains(&format!("\"path\": \"{name}.key\"")))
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
