//! Which hosts are trusted, and what happens to the files of known hosts. The keys and the
//! certificates in test-keys.txt were made for this by ssh-keygen of Debian 13.
use crate::{
    options::{self, Plan, Request},
    reach::Peer,
    trust::{check, Book, Trusted},
};
use bu_ssh::key;
use std::{ffi::OsString, fs, path::PathBuf};

/// A key or a certificate by its name, as a file has it.
fn text(name: &str) -> &'static str {
    let mut all = include_str!("test-keys.txt").lines();
    let found = all.find_map(|line| line.strip_prefix(name)?.strip_prefix(' '));
    found.unwrap()
}
fn bytes(name: &str) -> Vec<u8> {
    key::line(text(name).as_bytes()).unwrap()
}
/// The same text with the name of a key in braces replaced by the key.
fn filled(lines: &str) -> String {
    let mut out = lines.to_string();
    for name in ["ca", "host", "other", "rsa"] {
        out = out.replace(&format!("{{{name}}}"), text(name));
    }
    out
}
struct Home(PathBuf);
impl Home {
    fn new(name: &str) -> Self {
        let own = format!("ssh-trust-{}-{name}", std::process::id());
        let dir = std::env::temp_dir().join(own);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    /// A user who wants to reach the host `web` on port 2222, and cannot be asked.
    fn plan(&self, options: &[&str]) -> Box<Plan> {
        let known = self.0.join("known");
        let mut argv: Vec<OsString> = ["-q", "-F", "/dev/null", "-p", "2222"]
            .map(Into::into)
            .into();
        argv.extend(["-o".into(), "BatchMode=yes".into(), "-o".into()]);
        argv.push(format!("UserKnownHostsFile={}", known.display()).into());
        argv.extend(["-o".into(), "GlobalKnownHostsFile=/dev/null".into()]);
        for option in options {
            argv.extend(["-o".into(), option.into()]);
        }
        argv.push("web".into());
        match options::read(argv.into_iter()) {
            Ok(Request::Run(plan)) => plan,
            _ => panic!("{options:?}"),
        }
    }
    fn known(&self, lines: &str) -> PathBuf {
        let known = self.0.join("known");
        fs::write(&known, filled(lines)).unwrap();
        known
    }
    /// Whether the host may ask for secrets, and whether it can bring other keys. None is for one
    /// that ssh does not talk to.
    fn check(&self, key: &str, lines: &str, options: &[&str]) -> Option<(bool, bool)> {
        self.known(lines);
        let plan = self.plan(options);
        let found = check(&plan, &Book::read(&plan), &Peer::unknown(), &bytes(key));
        found.ok().map(|Trusted { sure, updates }| (sure, updates))
    }
}
impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const FINE: Option<(bool, bool)> = Some((true, false));
/// One that can bring its other keys too.
const OWN: Option<(bool, bool)> = Some((true, true));
/// The user wants to go on with one that can be an impostor.
const LOOSE: Option<(bool, bool)> = Some((false, false));

#[test]
fn only_a_host_with_its_known_key_is_trusted() {
    let home = Home::new("plain");
    let no = ["StrictHostKeyChecking=no"];
    let new = ["StrictHostKeyChecking=accept-new"];
    let yes = ["StrictHostKeyChecking=yes"];
    for (key, lines, options, want) in [
        ("host", "[web]:2222 {host}\n", &yes[..], OWN),
        ("host", "[WEB]:2222,x {host}\n", &yes, OWN),
        ("host", "[*]:2222 {host}\n", &yes, FINE),
        // Without a port it is about the usual one, but nobody else has the key.
        ("host", "web {host}\n", &yes, FINE),
        ("host", "", &yes, None),
        ("host", "", &[], None),
        ("host", "", &new, FINE),
        ("host", "", &no, FINE),
        // Another key, of the same kind or not, is a change.
        ("host", "[web]:2222 {other}\n", &[], None),
        ("host", "[web]:2222 {other}\n", &new, None),
        ("host", "[web]:2222 {rsa}\n", &new, None),
        ("host", "[web]:2222 {other}\n", &no, LOOSE),
        ("host", "[web]:2222 {other}\n[web]:2222 {host}\n", &yes, OWN),
        ("host", "web {other}\n", &new, FINE),
        // A revoked key stays so under each name.
        ("host", "[web]:2222 {host}\n@revoked * {host}\n", &yes, None),
        ("host", "@revoked web {host}\n", &new, None),
        ("host", "@revoked * {host}\n", &no, LOOSE),
        // A key that signs certificates is not one of a host.
        ("host", "@cert-authority * {host}\n", &yes, None),
        ("host", "!web,* {host}\n", &yes, FINE),
        ("host", "!web,![web]:2222,* {host}\n", &yes, None),
    ] {
        assert_eq!(home.check(key, lines, options), want, "{lines} {options:?}");
    }
}
#[test]
fn a_certificate_counts_for_its_names_and_its_time() {
    let home = Home::new("signed");
    let ca = "@cert-authority [web]:2222 {ca}\n";
    let yes = ["StrictHostKeyChecking=yes"];
    let alias = ["StrictHostKeyChecking=yes", "HostKeyAlias=third"];
    let kind = ["CASignatureAlgorithms=ecdsa-sha2-nistp256"];
    for (key, lines, options, want) in [
        ("good", ca, &yes[..], FINE),
        ("good", "@cert-authority third {ca}\n", &alias, None),
        ("all", "@cert-authority third {ca}\n", &alias, FINE),
        ("old", ca, &yes, None),
        ("user", ca, &yes, None),
        ("good", ca, &kind, None),
        ("good", "@cert-authority other {ca}\n", &yes, None),
        ("good", "@cert-authority * {other}\n", &yes, None),
        (
            "good",
            "@cert-authority * {ca}\n@revoked * {ca}\n",
            &yes,
            None,
        ),
        (
            "good",
            "@cert-authority * {ca}\n@revoked * {host}\n",
            &yes,
            None,
        ),
        // The key in it can be known without the authority.
        ("good", "[web]:2222 {host}\n", &yes, OWN),
    ] {
        assert_eq!(home.check(key, lines, options), want, "{key} {lines}");
    }
    // One of these ends each check, whatever the files of known hosts say.
    let list = home.0.join("revoked");
    fs::write(&list, filled("{host}\n")).unwrap();
    let option = format!("RevokedHostKeys={}", list.display());
    let known = "[web]:2222 {host}\n";
    assert_eq!(home.check("host", known, &[&option]), None);
    assert_eq!(home.check("good", ca, &[&option]), None);
    assert_eq!(home.check("host", known, &["RevokedHostKeys=/none"]), None);
}
#[test]
fn the_file_gets_new_keys_and_loses_old_ones() {
    let home = Home::new("file");
    let new = ["StrictHostKeyChecking=accept-new", "HashKnownHosts=no"];
    assert_eq!(home.check("host", "x {other}", &new), FINE);
    let read = || fs::read_to_string(home.0.join("known")).unwrap();
    assert_eq!(read(), filled("x {other}\n[web]:2222 {host}\n"));
    // A hashed name is as good as a plain one.
    assert_eq!(
        home.check(
            "host",
            "",
            &["StrictHostKeyChecking=accept-new", "HashKnownHosts=yes"]
        ),
        FINE
    );
    let hashed = read();
    assert!(hashed.starts_with("|1|") && !hashed.contains("web"));
    assert_eq!(
        home.check("host", &hashed, &["StrictHostKeyChecking=yes"]),
        OWN
    );

    let news = |lines: &str, offered: &[&str]| {
        home.known(lines);
        let plan = home.plan(&["HashKnownHosts=no"]);
        let book = Book::read(&plan);
        let offered: Vec<_> = offered.iter().map(|name| bytes(name)).collect();
        let offered: Vec<&[u8]> = offered.iter().map(|key| &key[..]).collect();
        let news = book.news(&plan, &offered);
        book.learn(&plan, &news).unwrap();
        read()
    };
    let before = "# mine\nx {other}\n[web]:2222 {other}\n[web]:2222 {host}";
    let after = "# mine\nx {other}\n[web]:2222 {host}\n[web]:2222 {rsa}\n";
    assert_eq!(news(before, &["host", "rsa", "good"]), filled(after));
    // Lines about more than this host stay, and a revoked key does not come back.
    let before = "[web]:2222,y {other}\n[web]:2222 {host}\n@revoked * {rsa}\n";
    assert_eq!(news(before, &["host", "rsa"]), filled(before));
}
