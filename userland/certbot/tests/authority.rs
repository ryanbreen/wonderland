//! What a whole run leaves on the disk, with a small authority of our own that reads the
//! answers to its challenges from the folder of a web server.
use bu_fixture::acme::Authority;
use std::{
    fs,
    net::{Ipv4Addr, TcpListener},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{Arc, Mutex},
    thread,
};

struct Place {
    root: PathBuf,
    server: String,
    /// The mode of each answer that the authority read.
    read: Arc<Mutex<Vec<u32>>>,
}

impl Place {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("certbot-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("www")).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let read = Arc::new(Mutex::new(Vec::new()));
        let (www, seen) = (root.join("www"), read.clone());
        let fetch = move |_: &str, path: &str| {
            let file = www.join(path.trim_start_matches('/'));
            let mode = fs::metadata(&file)?.permissions().mode();
            seen.lock().unwrap().push(mode & 0o777);
            fs::read(file)
        };
        let authority = Arc::new(Authority::new(port, Box::new(fetch)));
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let authority = authority.clone();
                thread::spawn(move || authority.serve(stream));
            }
        });
        let server = format!("http://{}:{port}/dir", Ipv4Addr::LOCALHOST);
        Self { root, server, read }
    }
    fn run(&self, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_certbot"));
        command.args(args).args(["-n", "--server", &self.server]);
        for part in ["config", "work", "logs"] {
            command
                .arg(format!("--{part}-dir"))
                .arg(self.root.join(part));
        }
        command.env("HOME", &self.root).output().unwrap()
    }
    fn mode(&self, path: &str) -> u32 {
        let found = fs::metadata(self.root.join("config").join(path));
        found.unwrap().permissions().mode() & 0o7777
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn good(output: Output) {
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{text}");
}

fn names(folder: &Path) -> usize {
    fs::read_dir(folder).map_or(0, |names| names.count())
}

#[test]
fn a_certificate_comes_through_a_web_server_and_renews() {
    let place = Place::new("webroot");
    let www = place.root.join("www");
    let first = [
        "certonly",
        "--agree-tos",
        "--webroot",
        "-w",
        www.to_str().unwrap(),
    ];
    good(place.run(&[&first[..], &["-d", "site.test,www.site.test"]].concat()));
    // Anybody may read an answer while it is there, and it goes again with its folders.
    assert_eq!(*place.read.lock().unwrap(), [0o644, 0o644]);
    assert_eq!(names(&www), 0);
    for (path, mode) in [
        ("accounts", 0o700),
        ("archive", 0o700),
        ("live", 0o700),
        ("archive/site.test", 0o755),
        ("archive/site.test/privkey1.pem", 0o600),
        ("archive/site.test/fullchain1.pem", 0o644),
        ("renewal/site.test.conf", 0o644),
    ] {
        assert_eq!(place.mode(path), mode, "{path}");
    }
    let live = place.root.join("config/live/site.test");
    let old = fs::read(live.join("privkey.pem")).unwrap();
    // The settings remember the folder, and the key is a new one.
    good(place.run(&["renew", "--force-renewal", "--no-random-sleep-on-renew"]));
    let link = fs::read_link(live.join("privkey.pem")).unwrap();
    assert_eq!(link, Path::new("../../archive/site.test/privkey2.pem"));
    assert_ne!(fs::read(live.join("privkey.pem")).unwrap(), old);
    let whole = [
        fs::read(live.join("cert.pem")),
        fs::read(live.join("chain.pem")),
    ];
    let whole = whole.map(Result::unwrap).concat();
    assert_eq!(fs::read(live.join("fullchain.pem")).unwrap(), whole);
}

#[test]
fn a_limit_says_when_to_come_back() {
    let place = Place::new("limit");
    let www = place.root.join("www");
    let args = [
        "certonly",
        "--agree-tos",
        "--webroot",
        "-w",
        www.to_str().unwrap(),
    ];
    let output = place.run(&[&args[..], &["-d", "limit.test"]].concat());
    let text = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text.contains("Too many certificates for this name"),
        "{text}"
    );
    assert!(text.contains("which is in 60 minutes"), "{text}");
    assert_eq!(names(&place.root.join("config/live")), 0);
}
