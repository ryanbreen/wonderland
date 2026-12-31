//! What others can see of an output file, and what is left of it when a command is ended.
use bu_sys::signal::{kill, SIGINT};
use std::{
    collections::HashSet,
    fs::{self, Permissions},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        process::ExitStatusExt,
    },
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

struct Folder(PathBuf);
impl Folder {
    fn new(name: &str) -> Self {
        let own = std::env::temp_dir().join(format!("openssl-{name}-{}", std::process::id()));
        fs::create_dir(&own).unwrap();
        Self(own.canonicalize().unwrap())
    }
    /// The files of openssl that are not in their place yet.
    fn waiting(&self) -> Vec<PathBuf> {
        let all = fs::read_dir(&self.0).unwrap();
        let own = all.filter_map(|own| Some(own.ok()?.path()));
        own.filter(|own| own.file_name().unwrap().as_encoded_bytes()[0] == b'.')
            .collect()
    }
}
impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
/// The command, for which every file that it makes would be open to all.
fn openssl(folder: &Folder, args: &str) -> Command {
    let mut own = Command::new("sh");
    own.args(["-c", "umask 0; exec \"$0\" \"$@\""]);
    own.arg(env!("CARGO_BIN_EXE_openssl"))
        .args(args.split(' '))
        .current_dir(&folder.0)
        .stdin(Stdio::null())
        .stderr(Stdio::piped());
    own
}
fn good(own: Output) {
    assert!(own.status.success(), "{own:?}");
}
fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().mode() & 0o777
}

/// Another process looks at the folder all the time while a private key is written there. The name
/// of the file is nothing but chance: 32 digits, never the same ones, and not a small number.
#[test]
fn nobody_can_open_a_key_that_is_being_written() {
    let folder = Folder::new("watch");
    let mut names = HashSet::new();
    for n in 0..300 {
        let line = format!("genpkey -algorithm ED25519 -out {n}.key");
        let mut child = openssl(&folder, &line).spawn().unwrap();
        let mut own = HashSet::new();
        while child.try_wait().unwrap().is_none() {
            for path in folder.waiting() {
                if let Ok(own) = fs::metadata(&path) {
                    assert_eq!(own.mode() & 0o777, 0o600, "after {n} keys");
                }
                own.insert(path);
            }
        }
        for path in own {
            let digits = path.to_str().unwrap().rsplit("/.openssl-").next().unwrap();
            assert!(digits.len() == 32 && !digits.starts_with("00000000"));
            assert!(digits.bytes().all(|b| b.is_ascii_hexdigit()), "{digits}");
            assert!(names.insert(digits.to_string()), "{digits} again");
        }
        good(child.wait_with_output().unwrap());
        assert_eq!(mode(&folder.0.join(format!("{n}.key"))), 0o600);
    }
    assert!(!names.is_empty());
    let line = "x509 -in new.pem -out copy.pem";
    good(
        openssl(
            &folder,
            "req -x509 -key 0.key -subj /CN=a -config /dev/null -out new.pem",
        )
        .output()
        .unwrap(),
    );
    good(openssl(&folder, line).output().unwrap());
    assert_eq!(mode(&folder.0.join("copy.pem")), 0o666);
    assert_eq!(folder.waiting(), [""; 0].map(PathBuf::from));
}

/// What others could do with a file ends when a private key comes into it, and only then.
#[test]
fn others_lose_their_rights_to_a_private_file() {
    let folder = Folder::new("rights");
    let (one, two) = (folder.0.join("one"), folder.0.join("two"));
    for links in [false, true] {
        for (before, after) in [
            (0o644, 0o640),
            (0o666, 0o660),
            (0o600, 0o600),
            (0o604, 0o600),
        ] {
            let _ = fs::remove_file(&two);
            fs::write(&one, "old").unwrap();
            fs::set_permissions(&one, Permissions::from_mode(before)).unwrap();
            if links {
                fs::hard_link(&one, &two).unwrap();
            }
            let old = fs::metadata(&one).unwrap();
            good(openssl(&folder, "rand -hex -out one 8").output().unwrap());
            assert_eq!(mode(&one), before);
            let line = "genpkey -algorithm ED25519 -out one";
            good(openssl(&folder, line).output().unwrap());
            assert_eq!(mode(&one), after);
            let new = fs::metadata(&one).unwrap();
            assert_eq!((new.uid(), new.gid()), (old.uid(), old.gid()));
            if links {
                assert_eq!(new.ino(), old.ino());
                assert_eq!(fs::read(&one).unwrap(), fs::read(&two).unwrap());
            }
            assert_eq!(folder.waiting().len(), 0);
        }
    }
}

/// A file with two names is written in place. A signal in the middle of that leaves the new
/// content in the file that the message names.
#[test]
fn new_content_outlives_a_signal() {
    const SIZE: u64 = 1 << 26;
    let folder = Folder::new("signal");
    let (one, two) = (folder.0.join("one"), folder.0.join("two"));
    fs::write(&one, "old").unwrap();
    fs::hard_link(&one, &two).unwrap();
    for _ in 0..20 {
        fs::write(&one, "old").unwrap();
        let line = format!("rand -out one {SIZE}");
        let child = openssl(&folder, &line).spawn().unwrap();
        while fs::metadata(&one).unwrap().len() == 3 {}
        kill(child.id() as i32, SIGINT).unwrap();
        let own = child.wait_with_output().unwrap();
        assert_eq!(own.status.signal(), Some(SIGINT));
        if fs::metadata(&two).unwrap().len() == SIZE {
            // It was quicker than the signal.
            assert_eq!(folder.waiting().len(), 0);
            continue;
        }
        let said = String::from_utf8(own.stderr).unwrap();
        let named = said.trim_end().rsplit(' ').next().unwrap();
        assert_eq!(folder.waiting(), [PathBuf::from(named)], "{said}");
        let new = fs::read(named).unwrap();
        assert_eq!(new.len() as u64, SIZE);
        assert_eq!(mode(Path::new(named)), 0o600);
        assert!(new.starts_with(&fs::read(&two).unwrap()));
        return;
    }
    panic!("no signal came in time");
}
