//! A new key can take the place of one that a security key has, so ssh-keygen(1) asks everything
//! before that, and does not lose what it got.
use bu_fido::fixture::StandIn;
use std::{
    fs,
    io::Write,
    os::unix::{
        fs::{symlink, PermissionsExt},
        net::UnixListener,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
};

/// What happens at a security key before it answers.
type Before = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;
/// A folder, and a security key at a socket in it.
struct Desk {
    folder: PathBuf,
    uses: Arc<AtomicUsize>,
    before: Before,
}
impl Desk {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("keygen-{name}-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let door = UnixListener::bind(folder.join("security")).unwrap();
        let asks = folder.join("asks");
        fs::write(&asks, "#!/bin/sh\necho 1234\n").unwrap();
        fs::set_permissions(&asks, fs::Permissions::from_mode(0o700)).unwrap();
        let uses = Arc::new(AtomicUsize::new(0));
        let before = Before::default();
        let (counts, first) = (uses.clone(), before.clone());
        thread::spawn(move || {
            let mut key = StandIn::new([3; 32]);
            key.pin = Some(b"1234".to_vec());
            while let Ok((socket, _)) = door.accept() {
                counts.fetch_add(1, Ordering::SeqCst);
                if let Some(first) = first.lock().unwrap().take() {
                    first();
                }
                key.answer(socket);
            }
        });
        Self {
            folder,
            uses,
            before,
        }
    }
    /// Run ssh-keygen with these words and these answers. This gives whether it went well, and all
    /// that it said.
    fn run(&self, words: &[&str], answers: &str) -> (bool, String) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ssh-keygen"))
            .current_dir(&self.folder)
            .args(["-w", "security", "-N", ""])
            .args(words)
            .env("SSH_ASKPASS", self.folder.join("asks"))
            .env("SSH_ASKPASS_REQUIRE", "force")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A program that asks nothing can be gone before this.
        let _ = child.stdin.take().unwrap().write_all(answers.as_bytes());
        let end = child.wait_with_output().unwrap();
        let said = [end.stdout, end.stderr].concat();
        (end.status.success(), String::from_utf8(said).unwrap())
    }
    fn make(&self, file: &str, answers: &str) -> (bool, String) {
        let words = ["-t", "ed25519-sk", "-O", "resident", "-C", "", "-f", file];
        self.run(&words, answers)
    }
    fn uses(&self) -> usize {
        self.uses.load(Ordering::SeqCst)
    }
    /// The public key of the only one that the security key keeps.
    fn kept(&self) -> String {
        let (well, said) = self.run(&["-K"], "y\n");
        assert!(well, "{said}");
        public(&self.folder.join("id_ed25519_sk_rk.pub"))
    }
}
impl Drop for Desk {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}
fn public(file: &Path) -> String {
    let text = fs::read_to_string(file).unwrap();
    text.split(' ').nth(1).unwrap().trim().into()
}

#[test]
fn a_no_leaves_the_file_and_the_security_key_as_they_are() {
    let desk = Desk::new("no");
    let (well, said) = desk.make("key", "");
    assert!(well, "{said}");
    let own = desk.folder.join("key");
    let (old, name) = (
        fs::read(&own).unwrap(),
        public(&desk.folder.join("key.pub")),
    );
    assert_eq!(desk.kept(), name);

    // The file comes first, and the security key hears nothing of it.
    let uses = desk.uses();
    let (well, said) = desk.make("key", "n\n");
    assert!(!well && said.contains("already exists"), "{said}");
    assert_eq!(desk.uses(), uses, "{said}");
    // So does the file for what the maker says.
    fs::write(desk.folder.join("statement"), "old").unwrap();
    let words = "-t ed25519-sk -O resident -O write-attestation=statement -f other";
    let words: Vec<_> = words.split(' ').collect();
    let (well, said) = desk.run(&words, "n\n");
    assert!(!well && said.contains("statement already exists"), "{said}");
    assert_eq!(desk.uses(), uses, "{said}");
    // Then comes the key that it keeps.
    let (well, said) = desk.make("key", "y\nn\n");
    assert!(!well && said.contains("keeps a key"), "{said}");
    assert_eq!(fs::read(&own).unwrap(), old);
    assert_eq!(desk.kept(), name);

    let (well, said) = desk.make("key", "y\ny\n");
    assert!(well, "{said}");
    let new = public(&desk.folder.join("key.pub"));
    assert_ne!(new, name);
    assert_eq!(desk.kept(), new);
}

#[test]
fn a_file_that_cannot_be_is_found_before() {
    let desk = Desk::new("before");
    let (well, said) = desk.make("nowhere/key", "");
    assert!(
        !well && said.contains("Saving key \"nowhere/key\" failed"),
        "{said}"
    );
    fs::create_dir(desk.folder.join("folder")).unwrap();
    let (well, said) = desk.make("folder", "y\n");
    assert!(
        !well && said.contains("Saving key \"folder\" failed"),
        "{said}"
    );
    assert_eq!(desk.uses(), 0);
    let left = fs::read_dir(desk.folder.join("folder")).unwrap().count();
    assert_eq!(left, 0);
}

#[test]
fn a_key_that_does_not_fit_in_its_file_is_beside_it() {
    let desk = Desk::new("beside");
    let own = desk.folder.join("key");
    // Someone puts a folder there while the security key works.
    *desk.before.lock().unwrap() = Some(Box::new(move || fs::create_dir(own).unwrap()));
    let (well, said) = desk.make("key", "");
    assert!(!well && said.contains("It is in key.new"), "{said}");
    let new = desk.folder.join("key.new");
    assert_eq!(
        fs::metadata(&new).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let (well, said) = desk.run(&["-y", "-f", "key.new"], "");
    assert!(well, "{said}");
    let name = said.split(' ').nth(1).unwrap().trim();
    assert_eq!(name, desk.kept());
}

#[test]
fn what_the_maker_says_never_takes_the_place_of_the_key() {
    let desk = Desk::new("same");
    let make = |statement: &str, file: &str| {
        let statement = format!("write-attestation={statement}");
        desk.run(
            &["-t", "ed25519-sk", "-O", &statement, "-f", file],
            "y\ny\n",
        )
    };
    let here = |name: &str| desk.folder.join(name);
    symlink(".", here("folder")).unwrap();
    symlink("key", here("name")).unwrap();
    let whole = here("key").to_str().unwrap().to_owned();
    for statement in ["key", "key.pub", "./key", "folder/key.pub", "name", &whole] {
        let (well, said) = make(statement, "key");
        assert!(!well && said.contains("where the key goes"), "{said}");
    }
    let (well, said) = make("key", "name");
    assert!(!well && said.contains("where the key goes"), "{said}");
    assert_eq!(desk.uses(), 0);
    assert!(!here("key").exists() && !here("key.pub").exists());

    let (well, said) = make("said", "key");
    assert!(well && here("said").exists(), "{said}");
    // Nor does it take the place of a file that comes while the security key works.
    let late = here("late");
    *desk.before.lock().unwrap() = Some(Box::new(move || fs::write(late, "theirs").unwrap()));
    let (well, said) = make("late", "other");
    assert!(!well && said.contains("Unable to write \"late\""), "{said}");
    assert_eq!(fs::read(here("late")).unwrap(), b"theirs");
    assert!(here("other").exists() && here("other.pub").exists());
}
