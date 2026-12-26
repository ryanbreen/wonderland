//! Which hosts are trusted, and what happens to the files of known hosts. The keys and the
//! certificates in test-keys.txt were made for this by ssh-keygen of Debian 13.
use crate::{
    config::lonely,
    options::{self, Plan, Request},
    reach::{hosts_before, Peer},
    trust::{check, Book, Trusted},
};
use bu_ssh::key;
use std::{
    ffi::OsString,
    fs,
    io::Write,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::PathBuf,
    thread,
};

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
fn planned(argv: impl IntoIterator<Item = impl Into<OsString>>) -> Option<Box<Plan>> {
    match options::read(argv.into_iter().map(Into::into)) {
        Ok(Request::Run(plan)) => Some(plan),
        _ => None,
    }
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
        planned(argv).unwrap_or_else(|| panic!("{options:?}"))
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
#[test]
fn connections_side_by_side_lose_no_keys() {
    let home = Home::new("race");
    home.known("");
    let named = |name: &str| home.plan(&["HashKnownHosts=no", &format!("HostKeyAlias={name}")]);
    let (host, other) = (bytes("host"), bytes("other"));
    const EACH: usize = 40;
    thread::scope(|scope| {
        for part in 0..4 {
            let (named, host, other) = (&named, &host, &other);
            scope.spawn(move || {
                for at in 0..EACH {
                    let plan = named(&format!("h{part}-{at}"));
                    Book::read(&plan).add(&plan, &[other]).unwrap();
                    // The server has another key now, so that the file is written anew.
                    let book = Book::read(&plan);
                    let news = book.news(&plan, &[host]);
                    book.learn(&plan, &news).unwrap();
                    // A second connection to the same host finds the key there.
                    book.add(&plan, &[host]).unwrap();
                }
            });
        }
    });
    let text = fs::read_to_string(home.0.join("known")).unwrap();
    let mut lines: Vec<_> = text.lines().collect();
    lines.sort_unstable();
    let all = (0..4).flat_map(|part| (0..EACH).map(move |at| format!("h{part}-{at} {{host}}")));
    let mut all: Vec<_> = all.map(|line| filled(&line)).collect();
    all.sort_unstable();
    assert!(lines == all, "{} lines of {}", lines.len(), all.len());
}
#[test]
fn a_program_without_the_lock_loses_no_host_to_one_that_is_added() {
    let home = Home::new("append");
    // With its end of line, which the other program here does not look for.
    let known = home.known("x {ca}\n");
    let number = || fs::metadata(&known).unwrap().ino();
    let before = number();
    const EACH: usize = 200;
    thread::scope(|scope| {
        // Debian's ssh adds a line in one write, and asks nobody.
        scope.spawn(|| {
            for at in 0..EACH {
                let mut file = fs::File::options().append(true).open(&known).unwrap();
                let line = filled(&format!("theirs-{at} {{ca}}\n"));
                file.write_all(line.as_bytes()).unwrap();
            }
        });
        for at in 0..EACH {
            let plan = home.plan(&["HashKnownHosts=no", &format!("HostKeyAlias=ours-{at}")]);
            Book::read(&plan).add(&plan, &[&bytes("host")]).unwrap();
            // The server has one more key, and none that has to go.
            let book = Book::read(&plan);
            let news = book.news(&plan, &[&bytes("host"), &bytes("rsa")]);
            book.learn(&plan, &news).unwrap();
        }
    });
    // It is the same file, to whose end both wrote.
    assert_eq!(number(), before);
    let text = fs::read_to_string(&known).unwrap();
    let mut lines: Vec<_> = text.lines().filter(|line| !line.is_empty()).collect();
    lines.sort_unstable();
    let all = (0..EACH).flat_map(|at| {
        let theirs = format!("theirs-{at} {{ca}}");
        [
            theirs,
            format!("ours-{at} {{host}}"),
            format!("ours-{at} {{rsa}}"),
        ]
    });
    let mut all: Vec<_> = all
        .chain(["x {ca}".into()])
        .map(|line| filled(&line))
        .collect();
    all.sort_unstable();
    assert!(lines == all, "{} lines of {}", lines.len(), all.len());
}
#[test]
fn a_group_is_the_owners_alone_only_without_any_other_account() {
    let home = Home::new("group");
    let files = [home.0.join("group"), home.0.join("passwd")];
    let account = |name: &str, group: u32| format!("{name}:x:{group}:{group}::/:/bin/sh\n");
    let una = account("una", 1000);
    for (groups, accounts, want) in [
        ("una:x:1000:\n", una.clone(), true),
        ("una:x:1000:una\nall:x:100:ben,una\n", una.clone(), true),
        ("una:x:1000:una,ben\n", una.clone(), false),
        // Another name of the same group.
        ("una:x:1000:\nmore:x:1000:ben\n", una.clone(), false),
        // No list names an account whose own group it is.
        ("una:x:1000:\n", una.clone() + &account("ben", 1000), false),
        ("una:x:1000:\n", una.clone() + &account("ben", 1001), true),
        ("una:x:1000:\n", account("ben", 1000), false),
        ("una:x:1000:\n", String::new(), false),
    ] {
        fs::write(&files[0], groups).unwrap();
        fs::write(&files[1], &accounts).unwrap();
        let [group, passwd] = &files;
        let lone = lonely([group, passwd], 1000, b"una");
        assert_eq!(lone, want, "{groups} {accounts}");
        // Without one of the two files nobody knows.
        let none = home.0.join("none");
        assert!(!lonely([&none, passwd], 1000, b"una"));
        assert!(!lonely([group, &none], 1000, b"una"));
    }
}
#[test]
fn a_user_has_the_name_of_this_computer_and_a_login_is_not_bound() {
    let user = |value: &str| {
        let plan = planned(["-q", "-F", "none", "-o", &format!("User={value}"), "web"]);
        plan.map(|plan| (plan.settings.text("user").into_owned(), plan))
    };
    let (name, plan) = user("a-%L%j").unwrap();
    let machine = String::from_utf8_lossy(&plan.facts.machine).into_owned();
    assert_eq!(name, format!("a-{}", machine.split('.').next().unwrap()));
    assert!(user("%r").is_none() && user("%C").is_none());
    let jumps = ["-J", "ben@one:22,una@[::1]:23", "-o", "User=x%j", "web"];
    let plan = planned(["-q", "-F", "none"].into_iter().chain(jumps)).unwrap();
    assert_eq!(plan.settings.text("user"), "x::1");
    for (value, fine) in [("yes", true), ("unbound", true), ("host-bound", false)] {
        let option = format!("PubkeyAuthentication={value}");
        let plan = planned(["-q", "-F", "none", "-o", &option, "web"]).unwrap();
        assert_eq!(plan.refused().is_none(), fine, "{value}");
    }
}
#[test]
fn an_included_file_that_others_can_change_is_an_error() {
    let home = Home::new("include");
    let (config, more) = (home.0.join("config"), home.0.join("more"));
    fs::write(&config, format!("Include {}\n", more.display())).unwrap();
    fs::write(&more, "Port 2200\n").unwrap();
    for (mode, fine) in [(0o644, true), (0o600, true), (0o646, false), (0o666, false)] {
        fs::set_permissions(&more, PermissionsExt::from_mode(mode)).unwrap();
        let plan = planned(["-q", "-F", config.to_str().unwrap(), "web"]);
        let port = plan.map(|plan| plan.settings.text("port").into_owned());
        assert_eq!(port, fine.then(|| "2200".into()), "{mode:o}");
    }
}
#[test]
fn a_name_that_a_shell_would_expand_is_an_error() {
    for (user, fine) in [("a.b", true), ("a$IFS-oPort=1", false), ("a$b", false)] {
        assert_eq!(
            planned(["-q", "-F", "none", "-l", user, "web"]).is_some(),
            fine
        );
        let jump = format!("{user}@gate");
        assert_eq!(
            planned(["-q", "-F", "none", "-J", &jump, "web"]).is_some(),
            fine
        );
    }
}
#[test]
fn a_host_in_between_is_not_in_its_own_way() {
    let home = Home::new("jumps");
    let config = home.0.join("config");
    let before = |jumps: &str, argv: &[&str]| {
        fs::write(&config, format!("Host *\n ProxyJump {jumps}\n")).unwrap();
        let first = ["-q", "-F", config.to_str().unwrap()];
        let plan = planned(first.iter().chain(argv).copied()).unwrap();
        let jumps = plan.settings.word("proxyjump");
        let left = hosts_before(&plan, jumps).map(<[u8]>::to_vec);
        left.map(|left| String::from_utf8(left).unwrap())
    };
    for (jumps, argv, want) in [
        ("gate", &["web"][..], Some("gate")),
        ("gate", &["gate"], None),
        ("una@GATE", &["gate"], None),
        ("one,two", &["one"], None),
        ("one,two", &["two"], Some("one")),
        ("one,two", &["web"], Some("one,two")),
        // Another server on the same computer.
        ("gate:2200", &["gate"], Some("gate:2200")),
        ("gate:2200", &["-p", "2200", "gate"], None),
        ("ssh://gate:2200", &["-p", "2200", "gate"], None),
        // What the user asks for here and now.
        ("one", &["-J", "web", "web"], Some("web")),
    ] {
        assert_eq!(before(jumps, argv).as_deref(), want, "{jumps} {argv:?}");
    }
}
