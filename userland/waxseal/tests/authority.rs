//! What a whole run leaves on the disk, with a small authority of our own that reads the
//! answers to its challenges from the folder of a web server. A name that begins with
//! `gone` has no answers once there is a file with the name "gone".
use bu_fixture::acme::Authority;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, TcpListener},
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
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
        let root = std::env::temp_dir().join(format!("waxseal-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("www")).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let read = Arc::new(Mutex::new(Vec::new()));
        let (www, seen) = (root.join("www"), read.clone());
        let gone = root.join("gone");
        let fetch = move |name: &str, path: &str| {
            if name.starts_with("gone") && gone.exists() {
                return Err(std::io::ErrorKind::ConnectionRefused.into());
            }
            let file = www.join(path.trim_start_matches('/'));
            let mode = fs::metadata(&file)?.permissions().mode();
            seen.lock().unwrap().push(mode & 0o777);
            fs::read(file)
        };
        let records = root.join("records");
        let lookup = move |name: &str| {
            let text = fs::read_to_string(records.join(name))?;
            Ok(text.lines().map(String::from).collect())
        };
        let authority = Arc::new(Authority::new(port, Box::new(fetch), Box::new(lookup)));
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
        self.bare(&[args, &["--server", &self.server]].concat())
    }
    /// Without the server.
    fn bare(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_waxseal"));
        command.args(args).arg("-n");
        for part in ["config", "work", "logs"] {
            command
                .arg(format!("--{part}-dir"))
                .arg(self.root.join(part));
        }
        command.env("HOME", &self.root);
        command
    }
    /// Get a certificate through the folder of the web server.
    fn get(&self, args: &[&str]) -> Output {
        let www = self.root.join("www");
        let first = ["certonly", "--agree-tos", "--webroot", "-w"];
        self.run(&[&first[..], &[www.to_str().unwrap()], args].concat())
    }
    fn renew(&self, args: &[&str]) -> Output {
        self.run(&[&["renew", "--no-random-sleep-on-renew"], args].concat())
    }
    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root.join("config").join(path)).unwrap()
    }
    /// The version that a link of a certificate leads to.
    fn link(&self, path: &str) -> String {
        let path = fs::read_link(self.root.join("config/live").join(path)).unwrap();
        path.file_name().unwrap().to_str().unwrap().into()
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
fn bad(output: Output, why: &str) {
    let text = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success() && text.contains(why), "{text}");
}

fn names(folder: &Path) -> usize {
    fs::read_dir(folder).map_or(0, |names| names.count())
}

#[test]
fn a_certificate_comes_through_a_web_server_and_renews() {
    let place = Place::new("webroot");
    let www = place.root.join("www");
    good(place.get(&["-d", "site.test,www.site.test"]));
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
    let folder = fs::metadata(&live).unwrap().ino();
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
    // A container that has the folder mounted sees the new links in it.
    assert_eq!(fs::metadata(&live).unwrap().ino(), folder);
    assert_eq!(names(&place.root.join("config/live")), 2);
}

#[test]
fn hooks_answer_the_challenges() {
    let place = Place::new("hooks");
    let records = place.root.join("records");
    fs::create_dir(&records).unwrap();
    let shown = records.display();
    let first = format!(
        "echo \"$CERTBOT_VALIDATION\" >> '{shown}'/_acme-challenge.$CERTBOT_DOMAIN; echo \
         $CERTBOT_REMAINING_CHALLENGES of $CERTBOT_ALL_DOMAINS"
    );
    let last = format!(
        "rm -f '{shown}'/_acme-challenge.$CERTBOT_DOMAIN; echo \"$CERTBOT_AUTH_OUTPUT\" >> \
         '{shown}'/said"
    );
    let get = |more: &[&str]| {
        let first = [
            "certonly",
            "--agree-tos",
            "--manual",
            "-d",
            "a.test,*.a.test",
        ];
        place.run(&[&first[..], more].concat())
    };
    bad(get(&[]), "--manual-auth-hook");
    let hooks = ["--manual-auth-hook", &first, "--manual-cleanup-hook", &last];
    good(get(
        &[&hooks[..], &["--preferred-challenges", "dns"]].concat()
    ));
    let said = || fs::read_to_string(records.join("said")).unwrap();
    assert_eq!(said(), "1 of a.test,a.test\n0 of a.test,a.test\n");
    assert_eq!(names(&records), 1);
    // The settings remember the hooks and the kind of challenge.
    good(place.renew(&["--force-renewal"]));
    assert_eq!(said().lines().count(), 4);
    assert_eq!(place.link("a.test/cert.pem"), "cert2.pem");
    // Nothing answers where a web server would be, and what was made goes all the same.
    let star = [
        "certonly",
        "--manual",
        "--preferred-challenges",
        "http",
        "-d",
        "*.b.test",
    ];
    let output = place.run(&[&star[..], &hooks[..]].concat());
    bad(output, "does not support any combination");
    let output = place.run(&[&["certonly", "--manual", "-d", "b.test"], &hooks[..]].concat());
    bad(output, "Some challenges have failed.");
    assert_eq!(said().lines().last(), Some("0 of b.test"));
}

#[test]
fn a_limit_says_when_to_come_back() {
    let place = Place::new("limit");
    let output = place.get(&["-d", "limit.test"]);
    let text = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        text.contains("Too many certificates for this name"),
        "{text}"
    );
    assert!(text.contains("which is in 60 minutes"), "{text}");
    assert_eq!(names(&place.root.join("config/live")), 0);
}

#[test]
fn a_link_in_the_webroot_leads_nowhere() {
    let place = Place::new("links");
    let known = place.root.join("www/.well-known");
    let other = place.root.join("other");
    fs::create_dir_all(&known).unwrap();
    fs::create_dir(&other).unwrap();
    symlink(&other, known.join("acme-challenge")).unwrap();
    // Somebody else could have put it there.
    fs::set_permissions(&known, fs::Permissions::from_mode(0o777)).unwrap();
    bad(place.get(&["-d", "site.test"]), "another user can change");
    assert_eq!(place.read.lock().unwrap().len(), 0);
    // Nobody but this user can.
    fs::set_permissions(&known, fs::Permissions::from_mode(0o755)).unwrap();
    good(place.get(&["-d", "site.test"]));
    assert_eq!((place.read.lock().unwrap().len(), names(&other)), (1, 0));
}

#[test]
fn a_mistaken_archive_costs_no_other_certificate() {
    let place = Place::new("delete");
    for name in ["one.test", "two.test"] {
        good(place.get(&["-d", name]));
    }
    let conf = place.root.join("config/renewal/one.test.conf");
    let text = place.read("renewal/one.test.conf");
    fs::write(&conf, text.replace("/archive/one.test", "/archive")).unwrap();
    // A file of somebody else's stays with its folder.
    let live = place.root.join("config/live");
    fs::write(live.join("one.test/dhparam.pem"), "x").unwrap();
    good(place.bare(&["delete", "--cert-name", "one.test"]));
    assert!(!conf.exists());
    assert_eq!(names(&live.join("one.test")), 1);
    assert_eq!(names(&place.root.join("config/archive")), 1);
    assert!(place
        .read("live/two.test/privkey.pem")
        .contains("PRIVATE KEY"));
}

#[test]
fn a_certificate_beside_another_is_revoked_alone() {
    let place = Place::new("revoke");
    for name in ["one.test", "two.test"] {
        good(place.get(&["-d", name]));
    }
    let live = place.root.join("config/live");
    let guest = live.join("one.test/guest.pem");
    fs::copy(live.join("two.test/cert.pem"), &guest).unwrap();
    good(place.get(&["-d", "two.test", "--force-renewal"]));
    let path = guest.to_str().unwrap();
    good(place.run(&["revoke", "--cert-path", path, "--delete-after-revoke"]));
    for name in ["one.test", "two.test"] {
        assert!(place
            .read(&format!("live/{name}/privkey.pem"))
            .contains("PRIVATE KEY"));
    }
}

#[test]
fn a_renewal_does_what_the_settings_say() {
    let place = Place::new("settings");
    good(place.get(&["-d", "site.test,gone.test"]));
    let refused = place.bare(&["renew", "--force-renewal", "--staging"]);
    bad(refused, "--break-my-certs");
    assert_eq!(place.link("site.test/cert.pem"), "cert1.pem");

    let change = [
        "reconfigure",
        "--cert-name",
        "site.test",
        "--key-type",
        "rsa",
    ];
    good(place.run(&change));
    fs::write(place.root.join("gone"), "").unwrap();
    let out = place.root.join("names");
    let hook = format!(
        "--post-hook=echo \"$RENEWED_DOMAINS\" > '{}'",
        out.display()
    );
    good(place.renew(&["--force-renewal", "--allow-subset-of-names", &hook]));
    assert_eq!(fs::read_to_string(out).unwrap(), "site.test\n");
    let listed = place.bare(&["certificates"]);
    let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
    assert!(listed.contains("Key Type: RSA"), "{listed}");

    // The links of a run that was cut off lead to one version again, long before the end.
    let live = place.root.join("config/live/site.test");
    fs::remove_file(live.join("privkey.pem")).unwrap();
    symlink(
        "../../archive/site.test/privkey1.pem",
        live.join("privkey.pem"),
    )
    .unwrap();
    good(place.renew(&[]));
    assert_eq!(place.link("site.test/privkey.pem"), "privkey2.pem");
}

#[test]
fn a_profile_that_is_required_has_to_be_offered() {
    let place = Place::new("profile");
    let output = place.get(&["-d", "site.test", "--required-profile", "short"]);
    bad(output, "does not offer the required profile \"short\"");
}

/// Only a certificate that renews gets a longer time of Strict-Transport-Security, and one site
/// that somebody has changed by hand does not keep the others from theirs.
#[test]
fn the_steps_of_auto_hsts() {
    let place = Place::new("steps");
    good(place.get(&["-d", "one.test", "-d", "two.test"]));
    let root = place.root.join("apache");
    fs::create_dir(&root).unwrap();
    let conf = root.join("sites.conf");
    let live = place.root.join("config/live/one.test");
    let host = |name: &str| {
        format!(
            "<VirtualHost *:443>\nServerName {name}\nSSLEngine on\nSSLCertificateFile \
             {0}/fullchain.pem\nSSLCertificateKeyFile {0}/privkey.pem\n</VirtualHost>\n",
            live.display()
        )
    };
    fs::write(&conf, host("one.test") + &host("two.test")).unwrap();
    let control = place.root.join("control");
    let text = format!(
        "#!/bin/sh\ncase $* in\n*RUN_CFG) echo 'ServerRoot: \"{}\"';;\n*INCLUDES) echo '  (*) {}';;\n\
         *MODULES) echo ' ssl_module (shared)'; echo ' headers_module (shared)';;\nesac\n",
        root.display(),
        conf.display()
    );
    fs::write(&control, text).unwrap();
    fs::set_permissions(&control, fs::Permissions::from_mode(0o755)).unwrap();
    let apache = |args: &[&str]| {
        let mut command = place.command(args);
        command.arg("--apache-ctl").arg(&control);
        command.arg("--apache-server-root").arg(&root);
        command.output().unwrap()
    };
    let site = || fs::read_to_string(&conf).unwrap();
    let times = || {
        let site = site();
        let all = site.split("max-age=").skip(1);
        all.map(|own| own.split('"').next().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    let storage = place.root.join("config/.pluginstorage.json");
    let later = || {
        let text = fs::read_to_string(&storage).unwrap();
        let mut parts = text.split("\"timestamp\":");
        let mut out = parts.next().unwrap().to_string();
        for part in parts {
            out += "\"timestamp\":1000";
            out += &part[part.find(['}', ',']).unwrap()..];
        }
        fs::write(&storage, out).unwrap();
    };
    let enhance = ["enhance", "--apache", "--auto-hsts", "--cert-name"];
    good(apache(&[&enhance[..], &["one.test"]].concat()));
    assert_eq!(times(), ["60", "60"]);
    let settings = place.root.join("config/renewal/one.test.conf");
    let first = fs::read_to_string(&settings).unwrap();
    let set = |ahead: &str, more: &str| {
        let params = format!("[renewalparams]\ninstaller = apache\n{more}");
        let text = ahead.to_string() + &first.replace("[renewalparams]\n", &params);
        fs::write(&settings, text).unwrap();
    };
    let renew = ["renew", "--no-random-sleep-on-renew"];

    later();
    set("", "autorenew = False\n");
    good(apache(&renew));
    assert_eq!(times(), ["60", "60"]);
    // It is due, and its authority is away.
    fs::write(
        &settings,
        format!("renew_before_expiry = 9000 days\n{first}"),
    )
    .unwrap();
    bad(
        apache(&[&renew[..], &["--server", "http://127.0.0.1:9/dir"]].concat()),
        "1 renew failure(s)",
    );
    assert_eq!(times(), ["60", "60"]);
    set("", "");
    good(apache(&renew));
    assert_eq!(times(), ["300", "300"]);

    // Somebody takes the header out of the first site, and leaves the mark.
    later();
    let line = "Header always set Strict-Transport-Security \"max-age=300\"\n";
    fs::write(&conf, site().replacen(line, "", 1)).unwrap();
    bad(apache(&renew), "unable to find the existing HSTS header");
    assert_eq!(times(), ["900"]);
}

/// The copies of the old settings are there until the server has taken them, and a file that
/// somebody else changed since stays.
#[test]
fn a_rollback_asks_the_server_first() {
    let place = Place::new("rollback");
    good(place.get(&["-d", "site.test"]));
    let root = place.root.join("nginx");
    fs::create_dir(&root).unwrap();
    let conf = root.join("nginx.conf");
    let old = "events {}\nhttp {\n    server {\n        listen 80;\n        server_name site.test;\n    }\n}\n";
    fs::write(&conf, old).unwrap();
    // It has nothing against the new settings.
    let (control, refuses) = (place.root.join("control"), place.root.join("refuses"));
    let text = format!(
        "#!/bin/sh\n[ ! -e '{}' ] || grep -q ssl_certificate '{}'\n",
        refuses.display(),
        conf.display()
    );
    fs::write(&control, text).unwrap();
    fs::set_permissions(&control, fs::Permissions::from_mode(0o755)).unwrap();
    let nginx = |args: &[&str]| {
        let mut command = place.command(args);
        command.arg("--nginx-ctl").arg(&control);
        command.arg("--nginx-server-root").arg(&root);
        command.args(["--nginx-sleep-seconds", "0"]);
        command.output().unwrap()
    };
    let install = || {
        good(nginx(&[
            "install",
            "--nginx",
            "--no-redirect",
            "--cert-name",
            "site.test",
        ]));
        fs::read_to_string(&conf).unwrap()
    };
    let new = install();
    assert!(new.contains("ssl_certificate"), "{new}");
    fs::write(&refuses, "").unwrap();
    bad(nginx(&["rollback"]), "did not take its old settings");
    assert_eq!(fs::read_to_string(&conf).unwrap(), new);
    fs::remove_file(&refuses).unwrap();
    good(nginx(&["rollback"]));
    assert_eq!(fs::read_to_string(&conf).unwrap(), old);
    let changes = place.root.join("work/changes");
    assert_eq!(names(&changes), 0);

    let other = install() + "# of the administrator\n";
    fs::write(&conf, &other).unwrap();
    let output = nginx(&["rollback"]);
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    good(output);
    assert_eq!(fs::read_to_string(&conf).unwrap(), other);
    let copy = said.lines().last().and_then(|own| own.rsplit(' ').next());
    assert_eq!(fs::read_to_string(copy.unwrap()).unwrap(), old, "{said}");
    assert!(said.contains(conf.to_str().unwrap()), "{said}");
}

#[test]
fn a_proxy_gets_its_login_over_tls() {
    let place = Place::new("proxy");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let proxy = thread::spawn(move || {
        let site = bu_tls::fixture::Site::default();
        let stream = listener.accept().unwrap().0;
        let mut stream = BufReader::new(bu_tls::fixture::accept(stream, &site).unwrap());
        let mut head = String::new();
        while !head.ends_with("\r\n\r\n") {
            assert!(stream.read_line(&mut head).unwrap() > 0);
        }
        stream
            .get_mut()
            .write_all(b"HTTP/1.1 407 No\r\n\r\n")
            .unwrap();
        head
    });
    let mut command = place.command(&["register", "--agree-tos", "--no-verify-ssl"]);
    command.args([
        "--register-unsafely-without-email",
        "--server",
        &place.server,
    ]);
    let address = format!("https://me:a%40b@{}:{port}", Ipv4Addr::LOCALHOST);
    command
        .env("http_proxy", address)
        .env_remove("no_proxy")
        .env_remove("NO_PROXY");
    bad(
        command.output().unwrap(),
        "the proxy answered with status 407",
    );
    let head = proxy.join().unwrap();
    assert!(head.starts_with("CONNECT "), "{head}");
    assert!(
        head.contains("Proxy-Authorization: Basic bWU6YUBi\r\n"),
        "{head}"
    );
}
