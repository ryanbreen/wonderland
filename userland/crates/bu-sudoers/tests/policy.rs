//! The policy language: what parses, and which rule decides.
use bu_sudoers::{
    load, seconds, Error, Kind, Lecture, Listing, Person, Policy, Roots, Site, Tag, Task, Wish,
};
use std::{
    ffi::OsString,
    fs,
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

fn read(text: &[u8]) -> Result<Policy, Vec<Error>> {
    load(Path::new("/nowhere/sudoers"), b"box.lan", &mut |_, _| {
        Ok(text.to_vec())
    })
    .map_err(|(_, errors)| errors)
}
fn policy(text: &str) -> Policy {
    read(text.as_bytes()).unwrap_or_else(|e| panic!("{text}: {e:?}"))
}
fn person(name: &str, uid: u32, groups: &[(&str, u32)]) -> Person {
    Person {
        name: name.into(),
        uid,
        gids: groups.iter().map(|g| g.1).collect(),
        groups: groups.iter().map(|g| g.0.into()).collect(),
    }
}
fn root() -> Person {
    person("root", 0, &[("root", 0)])
}
fn words(args: &[&str]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

/// `Some(needs a password)` for a call that is allowed.
fn decide(
    policy: &Policy,
    caller: &Person,
    target: &Person,
    command: &str,
    args: &[&str],
) -> Option<bool> {
    let wish = Wish {
        usual: Some(0),
        caller,
        target,
        group: None,
    };
    let mut defaults = policy.defaults(Some((caller, target)));
    let args = words(args);
    let task = Task::Run(Path::new(command), Path::new(command), &args);
    policy.command_defaults(&mut defaults, task).unwrap();
    policy
        .decide(&wish, task)
        .unwrap()
        .map(|grant| grant.needs_password(&defaults))
}

/// Every mistake is found, and the policy goes on without what is wrong, unless
/// that could lift a restriction.
#[test]
fn mistakes_cost_their_line_or_the_policy() {
    use Kind::{Broken, Lacking, Stop, Unknown};
    for (text, at, why, kind) in [
        (
            "ua ALL=/nowhere/a\nua ALL",
            (2, 7),
            "'=' was expected",
            Broken,
        ),
        ("ua 10.0.0=ALL", (1, 4), "address is not correct", Broken),
        // Nothing follows, so nobody knows what the line was to say.
        ("ua ALL=/bin/ls \\\n", (1, 16), "nothing follows the backslash", Broken),
        ("Defaults !insults \\\n", (1, 19), "nothing follows the backslash", Broken),
        (
            "ua ALL, !10.0.0.0/33=ALL",
            (1, 10),
            "address is not correct",
            Stop,
        ),
        (
            "ua 10.0.0.0/0=ALL",
            (1, 4),
            "address is not correct",
            Broken,
        ),
        ("ua ::1/129=ALL", (1, 4), "address is not correct", Broken),
        ("ua +=ALL", (1, 4), "empty netgroup", Broken),
        ("ua %g=ALL", (1, 4), "a host was expected", Broken),
        ("/a ALL=ALL", (1, 1), "a name was expected", Broken),
        ("1.2.3.4/8 ALL=ALL", (1, 1), "a name was expected", Broken),
        ("ua ALL=(root:) ALL", (1, 14), "a name was expected", Broken),
        ("ua ALL=/", (1, 8), "absolute path", Broken),
        ("ua ALL=sudoedit/etc/f", (1, 8), "absolute path", Broken),
        ("Defaults mailto=a\"b\"", (1, 18), "a quote within", Broken),
        ("Defaults mailto=a=b", (1, 18), "'='", Broken),
        ("Defaults!/a=b !syslog", (1, 12), "'='", Stop),
        ("ua ALL=/=/ls", (1, 8), "absolute path", Broken),
        ("ua ALL=/a/=b", (1, 11), "'='", Broken),
        ("ua ALL=/a=, /b", (1, 10), "'='", Broken),
        ("ua ALL=/a b =", (1, 13), "'='", Broken),
        ("ua ALL=ALL #1", (1, 12), "a user ID", Broken),
        ("ua ALL=/a b #1000, /c", (1, 13), "a user ID", Broken),
        ("ua ALL=(root:+n) ALL", (1, 14), "no '+'", Broken),
        (
            "Defaults>root netgroup_tuple",
            (1, 29),
            "for a target or a command",
            Stop,
        ),
        ("Defaults runchroot=n", (1, 20), "must start with", Stop),
        ("ua, !%:net ALL=ALL", (1, 6), "other databases", Stop),
        ("%:others ALL=ALL", (1, 1), "other databases", Lacking),
        ("ua ALL=relative", (1, 8), "absolute path", Broken),
        ("ua ALL=PASSWD: relative", (1, 16), "absolute path", Stop),
        ("ua ALL=(root ALL", (1, 14), "')' was expected", Broken),
        (
            "ua ALL=INTERCEPT: ALL",
            (1, 8),
            "INTERCEPT is not supported",
            Stop,
        ),
        (
            "ua ALL=ROLE=n ALL",
            (1, 8),
            "ROLE is not supported",
            Stop,
        ),
        (
            "ua ALL=CHROOT=n ALL",
            (1, 15),
            "must start with a '/', '~', or '*'",
            Stop,
        ),
        (
            "Cmnd_Alias CWD = /n/a",
            (1, 12),
            "reserved word CWD",
            Broken,
        ),
        (
            "ua ALL=CWD=x ALL",
            (1, 12),
            "must start with a '/', '~', or '*'",
            Stop,
        ),
        (
            "ua ALL=TIMEOUT=1x ALL",
            (1, 16),
            "invalid timeout value",
            Stop,
        ),
        (
            "ua ALL=NOTAFTER=2030 ALL",
            (1, 17),
            "invalid notafter value",
            Stop,
        ),
        (
            "ua ALL=NOPASSWD: UMASK=1 ALL",
            (1, 23),
            "unexpected text",
            Broken,
        ),
        (
            "ua ALL=sha224:00 /n/a",
            (1, 22),
            "digest is not correct",
            Stop,
        ),
        ("ua ALL=/nowhere/a ^x", (1, 21), "unterminated", Broken),
        (
            "ua ALL=/nowhere/a ^(x$",
            (1, 19),
            "unmatched parenthesis",
            Broken,
        ),
        (
            "ua ALL=/nowhere/ x",
            (1, 18),
            "a directory takes no arguments",
            Broken,
        ),
        ("User_Alias a = ua", (1, 12), "name of an alias", Broken),
        (
            "User_Alias A = ua : ALL = ub",
            (1, 21),
            "reserved word ALL",
            Broken,
        ),
        (
            "Cmnd_Alias A = NOPASSWD: /n/a",
            (1, 26),
            "name of an alias",
            Broken,
        ),
        (
            "Host_Alias A = x\nHost_Alias A = y",
            (2, 12),
            "defined at /nowhere/sudoers:1:12",
            Stop,
        ),
        // What an exclusion names has to exist.
        (
            "ua ALL=ALL, !SHELLS",
            (1, 14),
            "Cmnd_Alias \"SHELLS\" referenced",
            Stop,
        ),
        (
            "User_Alias A = ua\nua ALL=(A) ALL",
            (2, 9),
            "Runas_Alias \"A\" referenced",
            Stop,
        ),
        (
            "User_Alias A = B : B = A\nA ALL=ALL",
            (1, 20),
            "cycle in User_Alias \"A\"",
            Stop,
        ),
        ("#4294967295 ALL=ALL", (1, 1), "numeric ID", Broken),
        ("\"ua ALL=ALL", (1, 1), "unclosed quote", Broken),
        ("Defaults:ua", (1, 12), "setting was expected", Broken),
        (
            "Defaults:al!authenticate",
            (1, 13),
            "blank was expected",
            Broken,
        ),
        (
            "Defaults:al!noexec, requiretty",
            (1, 13),
            "blank was expected",
            Stop,
        ),
        (
            "Defaults!/n/a -x setenv",
            (1, 15),
            "setting was expected",
            Broken,
        ),
        (
            "Defaults !lecture=once",
            (1, 18),
            "'=' was not expected",
            Broken,
        ),
        (
            "Defaults noexec passwd_tries=2",
            (1, 17),
            "unexpected text",
            Stop,
        ),
        (
            "Defaults:ua umask=8",
            (1, 19),
            "value \"8\" is invalid for option \"umask\"",
            Stop,
        ),
        (
            "Defaults env_reset, bogus",
            (1, 26),
            "unknown defaults entry \"bogus\"",
            Unknown,
        ),
        (
            "Defaults log_subcmds",
            (1, 21),
            "\"log_subcmds\" is not supported",
            Stop,
        ),
        // A lost setting for the logs is no trouble if they have more then.
        ("Defaults !log_input=1", (1, 20), "'='", Broken),
        ("Defaults !log_passwords=1", (1, 24), "'='", Stop),
        (
            "Defaults passprompt_regex=\"pin: a[\"",
            (1, 27),
            "invalid regular expression \"a[\"",
            Stop,
        ),
        (
            "Defaults iolog_mode=8",
            (1, 21),
            "value \"8\" is invalid",
            Broken,
        ),
        (
            "Defaults maxseq=0",
            (1, 17),
            "value \"0\" is invalid",
            Broken,
        ),
        (
            "Defaults log_format=json",
            (1, 21),
            "\"log_format\" is not supported",
            Lacking,
        ),
        (
            "Defaults timestamp_timeout=inf",
            (1, 28),
            "value \"inf\" is invalid",
            Stop,
        ),
        (
            "Defaults secure_path=bin",
            (1, 22),
            "value \"bin\" is invalid",
            Stop,
        ),
        (
            "Defaults closefrom=2",
            (1, 20),
            "value \"2\" is invalid",
            Stop,
        ),
        (
            "Defaults lecture=sometimes",
            (1, 18),
            "value \"sometimes\" is invalid",
            Broken,
        ),
        (
            "Defaults syslog=mail",
            (1, 17),
            "value \"mail\" is invalid",
            Stop,
        ),
        (
            "Defaults mailerpath=sendmail",
            (1, 21),
            "must start with a '/'",
            Broken,
        ),
        (
            "Defaults env_reset=1",
            (1, 20),
            "does not take a value",
            Stop,
        ),
        (
            "Defaults !env_reset, insults+=1",
            (1, 31),
            "invalid operator \"+=\"",
            Broken,
        ),
        (
            "Defaults rlimit_nofile=\"20,10\"",
            (1, 24),
            "is invalid",
            Stop,
        ),
        (
            "Defaults rlimit_nofile=20,10",
            (1, 27),
            "syntax error",
            Stop,
        ),
        ("Defaults a1", (1, 11), "syntax error", Broken),
        ("ua ALL=(ALL) NOPASWD: /bin/a", (1, 23), "syntax error", Broken),
        (
            "Defaults badpass_message=\"a\\\\\"",
            (1, 31),
            "unclosed quote",
            Broken,
        ),
        (
            "ua ALL=/bin/a\\*",
            (1, 8),
            "path or ALL was expected",
            Broken,
        ),
        ("ua ALL=/bin/a x\\-", (1, 16), "syntax error", Broken),
        (
            "ua ALL=/bin/a ^x(#)$",
            (1, 18),
            "unterminated regular expression",
            Broken,
        ),
        ("@incldue /x", (1, 1), "unknown directive", Stop),
    ] {
        let errors = match read(text.as_bytes()) {
            Ok(policy) => policy.mistakes,
            Err(errors) => {
                assert_eq!(kind, Stop, "{text}: {errors:?}");
                errors
            }
        };
        assert_eq!(errors.len(), 1, "{text}: {errors:?}");
        assert_eq!(
            (errors[0].at, errors[0].kind),
            (Some(at), kind),
            "{text}: {errors:?}"
        );
        assert!(errors[0].why.contains(why), "{text}: {errors:?}");
    }
    // Each bad line is named, and a continued one counts its own lines.
    let found = policy("bad\nua ALL=/nowhere/a,\\\n  bad\nua ALL=ALL\r\nbad");
    let lines: Vec<_> = found.mistakes.iter().map(|e| e.at.unwrap().0).collect();
    assert_eq!((lines, found.specs.len()), (vec![1, 3, 5], 1));
}

/// A rule that is lost can have asked for a password where the one before it
/// does not, so that one asks now.
#[test]
fn a_lost_rule_leaves_no_more_than_it_gave() {
    let ua = person("ua", 2001, &[]);
    let rules = "ua ALL=NOPASSWD: ALL\nua ALL=(root /n/a\nua ALL=NOPASSWD: /n/b\n";
    let rules = policy(rules);
    assert_eq!(decide(&rules, &ua, &root(), "/n/a", &[]), Some(true));
    assert_eq!(decide(&rules, &ua, &root(), "/n/b", &[]), Some(false));
    // It says nothing about others, unless its users are lost too.
    for (lost, asks) in [
        ("ub ALL=(root /n/a", false),
        ("ALL ALL=(root /n/a", true),
        ("SOME ALL=(root /n/a", true),
        ("ub, ua ALL", true),
        ("nonsense", false),
        ("Host_Alias HOSTS", false),
        ("+net ALL=ALL", false),
        ("ua, +net ALL=/n/a", true),
        ("= ALL", true),
    ] {
        let rules = policy(&format!("ua ALL=NOPASSWD: ALL\n{lost}\n"));
        let found = decide(&rules, &ua, &root(), "/n/a", &[]);
        assert_eq!(found, Some(asks), "{lost}");
    }
}

#[test]
fn options_digests_and_expressions() {
    let ua = person("ua", 2001, &[]);
    let ask = |rule: &str, command: &str, args: &[&str]| {
        decide(
            &policy(&format!("ua ALL={rule}\n")),
            &ua,
            &root(),
            command,
            args,
        )
        .is_some()
    };
    assert!(ask(
        "NOTBEFORE=20200101000000Z NOTAFTER=20990101000000Z ALL",
        "/n/a",
        &[]
    ));
    assert!(!ask("NOTBEFORE=20990101000000Z ALL", "/n/a", &[]));
    // A rule that has ended says nothing, neither yes nor no.
    assert!(ask("ALL, NOTAFTER=20200101000000Z !/n/a", "/n/a", &[]));
    assert!(!ask("NOTAFTER=20200101000000Z ALL", "/n/a", &[]));

    let ls = "/nowhere/ls ^-[la]+ (a,b|c:d)$";
    assert!(ask(ls, "/nowhere/ls", &["-la", "a,b"]) && ask(ls, "/nowhere/ls", &["-l", "c:d"]));
    assert!(!ask(ls, "/nowhere/ls", &["-l", "a,b", "x"]) && !ask(ls, "/nowhere/ls", &[]));
    assert!(ask("^/nowhere/(a|b)$ x, /nowhere/c", "/nowhere/b", &["x"]));
    assert!(!ask(
        "^/nowhere/(a|b)$ x, /nowhere/c",
        "/nowhere/ab",
        &["x"]
    ));
    assert!(ask("^(?i)/NOWHERE/a$", "/nowhere/A", &[]));
    assert!(ask("/nowhere/a x=1", "/nowhere/a", &["x=1"]));

    let path = std::env::temp_dir().join(format!("sudoers-digest-{}", std::process::id()));
    let path = fs::canonicalize(path.parent().unwrap())
        .unwrap()
        .join(path.file_name().unwrap());
    fs::write(&path, "abc").unwrap();
    let file = path.to_str().unwrap();
    let hex = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015ad";
    let base = "ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0=";
    let other = "0".repeat(64);
    let rule = |digest: &str| ask(&format!("sha256:{digest} {file}"), file, &[]);
    let found = [rule(hex), rule(base), rule(&other)];
    let both = ask(&format!("sha256:{other}, sha256 : {hex} ALL"), file, &[]);
    // An exclusion with another digest is about another file.
    let excluded = ask(&format!("ALL, sha256:{hex} !{file}"), file, &[]);
    let kept = ask(&format!("ALL, sha256:{other} !{file}"), file, &[]);
    // What the match went by stays, whatever becomes of the file.
    let root = root();
    let wish = Wish {
        usual: Some(0),
        caller: &ua,
        target: &root,
        group: None,
    };
    for rule in ["ONE", "ALL, TWO", &format!("sha256:{hex} {file}")] {
        let text = format!(
            "Cmnd_Alias ONE = /n/a, sha256:{hex} {file}\nCmnd_Alias TWO = ONE\nua ALL={rule}\n"
        );
        fs::write(&path, "abc").unwrap();
        let rules = policy(&text);
        let grant = rules.decide(&wish, Task::Run(&path, &path, &[]));
        let grant = grant.unwrap().unwrap();
        fs::write(&path, "abcd").unwrap();
        assert_eq!(
            (grant.digests.len(), &grant.digests[0][0].text[..]),
            (1, hex),
            "{rule}"
        );
    }
    fs::remove_file(&path).unwrap();
    assert_eq!(found, [true, true, false]);
    assert_eq!((both, excluded, kept), (true, false, true));
}

/// A command can be another file in each root directory. The rule has to mean the
/// one that would run.
#[test]
fn a_root_directory_has_files_of_its_own() {
    let base = std::env::temp_dir().join(format!("sudoers-roots-{}", std::process::id()));
    fs::create_dir_all(base.join("jail/usr/bin")).unwrap();
    let base = fs::canonicalize(&base).unwrap();
    let jail = base.join("jail");
    std::os::unix::fs::symlink("usr/bin", jail.join("bin")).unwrap();
    let value = jail.to_str().unwrap().as_bytes();
    fn site<'a>(root: &'a Path, path: &'a str) -> Site<'a> {
        Site {
            root,
            real: Path::new(path),
            typed: Path::new(path),
        }
    }
    let (ua, target) = (person("ua", 2001, &[]), root());
    // What the rule gives: whether there is one, and its CHROOT.
    let ask = |rule: &str, below: Option<&str>| {
        let text = format!("ua ALL={}\n", rule.replace("JAIL", jail.to_str().unwrap()));
        let rules = policy(&text);
        let roots = Roots {
            own: site(Path::new("/"), "/n/a"),
            rules: vec![(value, below.map(|path| site(&jail, path)))],
            chosen: None,
        };
        let wish = Wish {
            usual: Some(0),
            caller: &ua,
            target: &target,
            group: None,
        };
        let grant = rules.decide(&wish, Task::RunIn(&roots, &[])).unwrap();
        grant.map(|grant| grant.chroot().is_some())
    };
    let inside = Some("/usr/bin/a");
    let answers = [
        ask("CHROOT=JAIL /usr/bin/a", inside),
        // The links of a pattern are those in the root directory.
        ask("CHROOT=JAIL /bin/a", inside),
        ask("CHROOT=JAIL /n/a", inside),
        ask("/n/a, CHROOT=JAIL /usr/bin/b", inside),
        ask("ALL, CHROOT=JAIL !/usr/bin/a", inside),
        // Without such a file there, the path elsewhere counts.
        ask("ALL, CHROOT=JAIL !/n/a", None),
        ask("CHROOT=/other /n/a", inside),
    ];
    fs::remove_dir_all(&base).unwrap();
    let (own, below) = (Some(false), Some(true));
    assert_eq!(answers, [below, below, None, own, None, None, below]);

    // A setting for the command holds if it means both files, and otherwise only
    // where it restricts.
    let settings = policy("Defaults!/n/a !authenticate\nDefaults!/usr/bin/a noexec, runchroot=/x\n");
    let own = site(Path::new("/"), "/n/a");
    for (chosen, wanted) in [
        (None, (false, false, false)),
        (Some("/n/a"), (false, false, false)),
        (Some("/usr/bin/a"), (true, true, true)),
    ] {
        let roots = Roots {
            own,
            rules: Vec::new(),
            chosen: chosen.map(|path| site(&jail, path)),
        };
        let mut found = settings.defaults(None);
        settings
            .command_defaults(&mut found, Task::RunIn(&roots, &[]))
            .unwrap();
        let found = (found.authenticate, found.noexec, found.unrooted);
        assert_eq!(found, wanted, "{chosen:?}");
    }
}

/// Who is in a netgroup is known only after a look at the file. A name that is
/// not there leaves its rule without anyone, unless that would give more.
#[test]
fn netgroups_are_lists_of_users_and_hosts() {
    let base = std::env::temp_dir().join(format!("sudoers-netgroups-{}", std::process::id()));
    fs::create_dir_all(base.join("etc")).unwrap();
    fs::write(
        base.join("etc/netgroup"),
        "admins (,ua,)\nboxes (box,,) (box.lan,,)\nfull (box.lan,,)\n\
         here (box,ua,)\naway (far,ua,)\nother (box,ub,)\nlong (box.lan,ua,)\n",
    )
    .unwrap();
    let ua = person("ua", 2001, &[]);
    let ask = |text: &str, unnamed: bool| {
        let mut rules = policy(text);
        rules.host = b"box".to_vec();
        rules.unnamed = unnamed;
        rules.read_netgroups(&base, Some(&ua));
        if let Err(errors) = rules.settle_netgroups(Some(&ua)) {
            return Err(errors[0].why.clone());
        }
        let allowed = decide(&rules, &ua, &root(), "/n/a", &[]).is_some();
        Ok((allowed, rules.mistakes.len()))
    };
    let rule = |text: &str| ask(&format!("{text}\n"), false);
    let answers = [
        rule("+admins ALL=ALL"),
        rule("\"+admins\" +boxes=ALL"),
        rule("+admins ALL, !+boxes=ALL"),
        rule("ALL, !+admins ALL=ALL"),
        rule("User_Alias A = +admins\nA ALL=ALL"),
        rule("+none ALL=ALL"),
        rule("Defaults !use_netgroups\n+admins ALL=ALL"),
    ];
    // With `netgroup_tuple` one triple has the host and the user. Both settings count
    // from where they stand, for those they are for.
    let tuples = [
        ("+away ALL=ALL", true),
        ("Defaults netgroup_tuple\n+away ALL=ALL", false),
        ("Defaults netgroup_tuple\n+here ALL=ALL", true),
        ("ua +other=ALL", true),
        ("Defaults:ua netgroup_tuple\nua +other=ALL", false),
        ("Defaults:ua netgroup_tuple\nua +here=ALL", true),
        ("Defaults:ub netgroup_tuple\nua +other=ALL", true),
        ("Defaults netgroup_tuple\nDefaults:+away !use_netgroups\n+here ALL=ALL", true),
        ("Defaults:+away netgroup_tuple\n+away ALL=ALL", false),
        ("Defaults:ua !use_netgroups\n+here ALL=ALL", false),
        ("Defaults:ub !use_netgroups\n+here ALL=ALL", true),
        ("Defaults@box !use_netgroups\n+here ALL=ALL", false),
    ]
    .map(|(text, wanted)| (text, rule(text), wanted));
    let lost = [
        rule("ALL, !+none ALL=ALL"),
        rule("Host_Alias H = +none\nua H=ALL"),
        rule("Defaults !use_netgroups\nALL, !+admins ALL=ALL"),
    ];
    // Without its full name, the host may be the one that is excluded.
    let doubt = [
        ask("ua +full=ALL\n", true),
        ask("ua ALL, !+full=ALL\n", true),
        ask("ua ALL, !+full=ALL\n", false),
    ];
    // What the caller asks about another user is judged by that user's triples.
    let mut rules = policy("Defaults netgroup_tuple\nDefaults@+other insults\nub +other=ALL\nub +here=/n/b\n");
    rules.host = b"box".to_vec();
    rules.read_netgroups(&base, Some(&ua));
    rules.settle_netgroups(Some(&ua)).unwrap();
    let ub = person("ub", 2002, &[]);
    let listed = [
        rules.entries(&ub).count() == 1,
        decide(&rules, &ub, &root(), "/n/a", &[]).is_some(),
        rules.defaults(Some((&ub, &root()))).insults,
        !rules.defaults(Some((&ua, &root()))).insults,
    ];
    let hidden = ask("Defaults netgroup_tuple\n+long ALL=ALL\n", true);
    fs::write(base.join("etc/nsswitch.conf"), "netgroup: files sss\n").unwrap();
    let foreign = rule("ALL, !+admins ALL=ALL");
    fs::remove_dir_all(&base).unwrap();
    let (yes, no) = (Ok((true, 0)), Ok((false, 0)));
    assert_eq!(
        answers,
        [&yes, &yes, &no, &no, &yes, &Ok((false, 1)), &no].map(Clone::clone)
    );
    for (text, got, wanted) in tuples {
        assert_eq!(got, Ok((wanted, 0)), "{text}");
    }
    assert_eq!(listed, [true; 4]);
    assert!(hidden.unwrap_err().starts_with("the full name of box is not known"));
    let unknown = Err("there is no netgroup \"none\"".to_string());
    let off = Err("netgroups are off, by the setting \"use_netgroups\"".into());
    assert_eq!(lost, [unknown.clone(), unknown, off]);
    assert_eq!(doubt, [no.clone(), no, yes]);
    let foreign = foreign.unwrap_err();
    assert!(foreign.contains("\"sss\" are not supported"), "{foreign}");
}

/// A rule with an unknown netgroup can have asked for a password, so the rules before
/// it lose NOPASSWD for its users, or for everyone if it is not known who they are.
#[test]
fn a_rule_with_an_unknown_netgroup_loosens_nothing() {
    let base = std::env::temp_dir().join(format!("sudoers-unknown-{}", std::process::id()));
    fs::create_dir_all(base.join("etc")).unwrap();
    fs::write(base.join("etc/netgroup"), "others (,ub,)\nfar (far,,)\n").unwrap();
    let ua = person("ua", 2001, &[("staff", 50)]);
    let free = |later: &str| {
        let mut rules = policy(&format!("%staff ALL=(ALL) NOPASSWD: SETENV: ALL\n{later}\n"));
        rules.host = b"box".to_vec();
        rules.read_netgroups(&base, None);
        rules.settle_netgroups(None).unwrap();
        let target = root();
        let wish = Wish { usual: Some(0), caller: &ua, target: &target, group: None };
        let grant = rules.decide(&wish, Task::Run(Path::new("/n/a"), Path::new("/n/a"), &[]));
        let tags = grant.unwrap().unwrap().tags;
        (tags.get(Tag::Passwd), tags.get(Tag::Setenv))
    };
    let (kept, lost) = ((Some(false), Some(true)), (None, None));
    for (later, wanted) in [
        ("%staff +prod=(ALL) ALL", lost),
        ("User_Alias S = %staff\nS +prod=(ALL) ALL", lost),
        ("ub +prod=(ALL) ALL", kept),
        ("+contractors ALL=(ALL) ALL", lost),
        ("%staff ALL=(+owners) ALL", lost),
        ("%staff box=(ALL) NOPASSWD: SETENV: ALL : +prod=(ALL) ALL", lost),
        // These are known, and not for this user or this host.
        ("+others ALL=(ALL) ALL", kept),
        ("%staff +far=(ALL) ALL", kept),
        // What stands behind it is as it says.
        ("%staff +prod=(ALL) ALL\n%staff ALL=(ALL) NOPASSWD: SETENV: ALL", kept),
        ("Defaults !use_netgroups\n%staff +prod=(ALL) ALL", kept),
    ] {
        assert_eq!(free(later), wanted, "{later}");
    }
    // Nobody knows who is in one of another service.
    fs::write(base.join("etc/nsswitch.conf"), "netgroup: files sss\n").unwrap();
    assert_eq!(free("%staff +far=(ALL) ALL"), lost);
    fs::remove_dir_all(&base).unwrap();
}

/// Only the short name of the host is known. A rule that may not be for it
/// gives nobody more than the author meant.
#[test]
fn a_host_without_its_full_name() {
    let ua = person("ua", 2001, &[]);
    let ask = |rules: &str, unnamed| {
        let mut rules = policy(rules);
        rules.host = b"db1".to_vec();
        rules.unnamed = unnamed;
        let doubts = rules.doubts(&ua).len();
        (decide(&rules, &ua, &root(), "/n/a", &[]), doubts)
    };
    let free = "ua ALL=NOPASSWD: ALL\n";
    for (rules, wanted) in [
        ("ua ALL, !db1.example.com = ALL", (None, 1)),
        ("ua ALL, !DB?.example.com = ALL", (None, 1)),
        ("ua ALL, !*.example.com = ALL", (None, 1)),
        ("Host_Alias X = db1.a, db1.b\nua ALL, !X = ALL", (None, 2)),
        ("ua ALL, !db1.a, db1.b = ALL", (None, 2)),
        // It cannot be one of these.
        ("ua ALL, !db2.example.com = ALL", (Some(true), 0)),
        ("ua ALL, !db1x.example.com = ALL", (Some(true), 0)),
        ("ua ALL, !db.*.com = ALL", (Some(true), 0)),
        (
            "ub ALL, !db1.example.com = ALL\nua ALL = ALL",
            (Some(true), 0),
        ),
        // The last member decides without it.
        ("ua !db1.example.com, ALL = ALL", (Some(true), 0)),
        // Such a rule allows nothing alone, and what it asks for still counts.
        ("ua db1.example.com = ALL", (None, 1)),
        (&format!("{free}ua db1.example.com = !/n/a"), (None, 1)),
        (
            &format!("{free}ua db1.example.com = NOEXEC: ALL"),
            (Some(true), 1),
        ),
        // The last command that matches is the one that counts.
        (
            "ua ALL = /n/a\nua db1.example.com = !ALL, /n/a",
            (Some(true), 1),
        ),
        ("ua ALL = /n/a\nua db1.example.com = /n/a, !ALL", (None, 1)),
        (&format!("{free}ua db1.example.com = ALL"), (Some(true), 1)),
        (
            &format!("{free}ua db1.example.com = !/n/b"),
            (Some(false), 1),
        ),
        (
            &format!("ua db1.example.com = !/n/a\n{free}"),
            (Some(false), 1),
        ),
        (
            &format!("Defaults@db1.example.com insults\n{free}"),
            (Some(false), 1),
        ),
        // A setting counts as far as it takes something away.
        (
            "Defaults !authenticate\nDefaults@db1.example.com authenticate\nua ALL = ALL",
            (Some(true), 1),
        ),
        (
            "Defaults@db1.example.com !authenticate\nua ALL = ALL",
            (Some(true), 1),
        ),
    ] {
        assert_eq!(ask(rules, true), wanted, "{rules}");
        assert_eq!(ask(rules, false).1, 0, "{rules}");
    }
    let full = "ua ALL, !db1.example.com = ALL";
    assert_eq!(ask(full, false), (Some(true), 0));
}

/// Two rules, one of which may not be for this host. What each asks for counts.
#[test]
fn rules_in_doubt_add_up() {
    let (ua, zero) = (person("ua", 2001, &[]), root());
    let wish = Wish {
        usual: Some(0),
        caller: &ua,
        target: &zero,
        group: None,
    };
    let path = Path::new("/n/a");
    let task = Task::Run(path, path, &[]);
    // The time, the directory, NOEXEC, and SETENV.
    let ask = |general: &str, own: &str| {
        let mut rules = policy(&format!(
            "Defaults command_timeout=50\nua ALL = {general}\nua db1.example.com = {own}\n"
        ));
        (rules.host, rules.unnamed) = (b"db1".to_vec(), true);
        let grant = rules.decide(&wish, task).unwrap()?;
        let settings = rules.defaults(None);
        Some((
            grant.timeout(&settings),
            grant
                .directory(&settings)
                .map(|dir| String::from_utf8_lossy(dir).into_owned()),
            grant.noexec(&settings),
            grant.setenv(&settings),
        ))
    };
    let dir = |name: &str| Some(name.to_string());
    for (general, own, wanted) in [
        ("/n/a", "/n/a", Some((50, None, false, false))),
        (
            "TIMEOUT=60 /n/a",
            "TIMEOUT=60 /n/a",
            Some((60, None, false, false)),
        ),
        (
            "TIMEOUT=60 /n/a",
            "TIMEOUT=70 /n/a",
            Some((60, None, false, false)),
        ),
        ("TIMEOUT=60 /n/a", "/n/a", Some((50, None, false, false))),
        ("/n/a", "TIMEOUT=9 /n/a", Some((9, None, false, false))),
        ("NOEXEC: /n/a", "/n/a", Some((50, None, true, false))),
        ("EXEC: /n/a", "NOEXEC: /n/a", Some((50, None, true, false))),
        // ALL implies SETENV.
        ("ALL", "ALL", Some((50, None, false, true))),
        ("ALL", "SETENV: /n/a", Some((50, None, false, true))),
        ("ALL", "/n/a", Some((50, None, false, false))),
        ("/n/a", "ALL", Some((50, None, false, false))),
        (
            "CWD=/x /n/a",
            "CWD=* /n/a",
            Some((50, dir("/x"), false, false)),
        ),
        (
            "CWD=* /n/a",
            "CWD=/x /n/a",
            Some((50, dir("/x"), false, false)),
        ),
        ("CWD=* /n/a", "/n/a", Some((50, None, false, false))),
        ("CWD=/x /n/a", "CWD=/y /n/a", None),
        ("CWD=/x /n/a", "/n/a", None),
    ] {
        assert_eq!(ask(general, own), wanted, "{general}; {own}");
    }
    let mut rules = policy(
        "Defaults command_timeout=50\nDefaults@db1.a command_timeout=9\n\
         Defaults@db1.b command_timeout=70, !noexec, setenv\nDefaults@db1.c noexec\n",
    );
    (rules.host, rules.unnamed) = (b"db1".to_vec(), true);
    let settings = rules.defaults(None);
    assert_eq!(
        (settings.command_timeout, settings.noexec, settings.setenv),
        (9, true, false)
    );
}

/// Without the full name of the host, a call goes on when the rules allow it by
/// each full name that the host could have, and only then.
#[test]
fn a_doubt_allows_what_every_name_allows() {
    let ua = person("ua", 2001, &[]);
    let names = [
        "db1",
        "db1.a.com",
        "db1.b.com",
        "db1.x.a.com",
        "db1.x.b.com",
        "db1.c.com",
        "db1.org",
    ];
    let mut hosts = vec!["ALL".to_string()];
    for name in [
        "db1.a.com",
        "db?.a.com",
        "db1.b.com",
        "db?.org",
        "*.a.com",
        "*.com",
        "db1.*",
        "db1.b.com, db1.a.com",
    ] {
        hosts.push(name.into());
        hosts.push(format!("ALL, !{}", name.replace(", ", ", !")));
    }
    hosts.push("ALL, !db1.a.com, db1.b.com".into());
    for one in &hosts {
        for other in &hosts {
            for not in 0..8 {
                let mark = |bit: u32| if not & bit == 0 { "" } else { "!" };
                let text = format!(
                    "ua ALL = {}/n/a\nua {one} = {}/n/a\nua {other} = {}/n/a\n",
                    mark(1),
                    mark(2),
                    mark(4)
                );
                let mut rules = policy(&text);
                let mut ask = |name: &str, unnamed| {
                    (rules.host, rules.unnamed) = (name.into(), unnamed);
                    decide(&rules, &ua, &root(), "/n/a", &[]).is_some()
                };
                let every = names.iter().all(|name| ask(name, false));
                assert_eq!(ask("db1", true), every, "{text}");
            }
        }
    }
    // Many patterns that no name can match together are no trouble, and with too
    // many that one name can match, nothing is allowed.
    let list = |end: &str| {
        let names: Vec<_> = (0..40).map(|n| format!("*.{n}{end}")).collect();
        format!("ua ALL = /n/a\nua {} = /n/a\n", names.join(", "))
    };
    for (end, allowed) in [(".com", true), (".*", false)] {
        let mut rules = policy(&list(end));
        (rules.host, rules.unnamed) = (b"db1".to_vec(), true);
        let found = decide(&rules, &ua, &root(), "/n/a", &[]);
        assert_eq!(found.is_some(), allowed, "{end}");
    }
}

/// A command whose directory is a link has two paths. A rule that allows it has
/// to be for the real one, and one that takes something away can be for either.
#[test]
fn a_typed_path_can_only_take_away() {
    let (ua, zero) = (person("ua", 2001, &[]), root());
    let wish = Wish {
        usual: Some(0),
        caller: &ua,
        target: &zero,
        group: None,
    };
    // The real path is /r/bin/sh, and the caller typed /l/sh.
    let (real, typed) = (Path::new("/r/bin/sh"), Path::new("/l/sh"));
    let task = Task::Run(real, typed, &[]);
    // Whether it takes a password, and whether NOEXEC holds.
    let ask = |text: &str| {
        let rules = policy(text);
        let mut settings = rules.defaults(None);
        rules.command_defaults(&mut settings, task).unwrap();
        let grant = rules.decide(&wish, task).unwrap()?;
        Some((grant.needs_password(&settings), grant.noexec(&settings)))
    };
    let free = Some((false, false));
    for (rule, wanted) in [
        ("ALL, !^/l/(ba)?sh$", None),
        ("ALL, !^/r/bin/(ba)?sh$", None),
        ("ALL, !^/x/(ba)?sh$", free),
        ("ALL, !OUT", None),
        ("IN", None),
        // Neither do the names of directories hide it from a pattern.
        ("ALL, !/l*/sh", None),
        ("ALL, !/*/", None),
        ("ALL, !/l*/x", free),
        ("^/l/sh$", None),
        ("/l*/sh", None),
        ("^/r/bin/sh$", free),
        ("ALL, !/r/bin/sh, ^/l/sh$", None),
        ("ALL, !^/l/sh$, ^/r/.*$", free),
        ("ALL, PASSWD: ^/l/sh$", Some((true, false))),
        ("ALL, NOEXEC: ^/l/sh$", Some((false, true))),
        ("PASSWD: ALL, NOPASSWD: ^/l/sh$", Some((true, false))),
        ("NOEXEC: ALL, EXEC: ^/l/sh$", Some((false, true))),
    ] {
        let text =
            format!("Cmnd_Alias OUT = ^/l/sh$, /x : IN = ALL, !OUT\nua ALL = NOPASSWD: {rule}\n");
        assert_eq!(ask(&text), wanted, "{rule}");
    }
    for (settings, wanted) in [
        ("Defaults!^/l/sh$ noexec", (true, true)),
        ("Defaults!^/r/bin/sh$ noexec", (true, true)),
        ("Defaults!^/l/sh$ !authenticate", (true, false)),
        ("Defaults!^/r/bin/sh$ !authenticate", (false, false)),
        (
            "Defaults !authenticate\nDefaults!^/l/sh$ authenticate",
            (true, false),
        ),
        ("Defaults!ALL,!^/l/sh$ !authenticate", (true, false)),
    ] {
        let text = format!("{settings}\nua ALL = ALL\n");
        assert_eq!(ask(&text), Some(wanted), "{settings}");
    }
}

/// An expression that gives no answer refuses the call, and its line is named.
#[test]
fn an_expression_without_an_answer_refuses_the_call() {
    let (ua, zero) = (person("ua", 2001, &[]), root());
    let wish = Wish {
        usual: Some(0),
        caller: &ua,
        target: &zero,
        group: None,
    };
    let path = Path::new("/n/a");
    let hard = "^(a|aa)*(b*)\\2$";
    let long = words(&[&("a".repeat(4000) + "c")]);
    let short = words(&["aac"]);
    let rules = policy(&format!("ua ALL = ALL, \\\n  !/n/a {hard}\n"));
    assert!(rules
        .decide(&wish, Task::Run(path, path, &short))
        .unwrap()
        .is_some());
    let error = rules
        .decide(&wish, Task::Run(path, path, &long))
        .unwrap_err();
    assert_eq!(
        (error.kind, error.at),
        (Kind::Stop, Some((2, 9))),
        "{error}"
    );
    // One that nothing asks is no trouble.
    let rules = policy(&format!("ua ALL = !/n/a {hard}, ALL\nua ALL = ALL"));
    assert!(rules
        .decide(&wish, Task::Run(path, path, &long))
        .unwrap()
        .is_some());
}

/// The original reads the line behind such a comment too.
#[test]
fn a_comment_ends_with_its_line() {
    let ua = person("ua", 2001, &[]);
    let rules = policy("ua ALL=ALL\nua ALL = bad # old \\\nua ALL=!/n/a\n");
    assert_eq!(rules.mistakes.len(), 1);
    assert_eq!(decide(&rules, &ua, &root(), "/n/a", &[]), None);
    assert_eq!(decide(&rules, &ua, &root(), "/n/b", &[]), Some(true));
    // What is in front of a comment counts, and a number sign in a word is none.
    for (line, refuses) in [
        ("ua ALL = bad # !/n/a", false),
        ("ua ALL = bad \\#a, !/n/a", true),
        ("ua ALL = bad \"#a\", !/n/a", true),
    ] {
        assert_eq!(read(line.as_bytes()).is_err(), refuses, "{line}");
    }
}

#[test]
fn a_wrong_definition_leaves_no_part_of_an_alias() {
    for line in [
        "OUT = ub, uc ud",
        "IN = ux : OUT = ub, uc ud",
        "OUT = ub, uc : IN = (",
    ] {
        let text = format!("User_Alias {line}\nALL, !OUT ALL=ALL\n");
        let errors = read(text.as_bytes()).unwrap_err();
        let why = "User_Alias \"OUT\" referenced but not defined";
        assert!(errors.iter().any(|e| e.why == why), "{line}: {errors:?}");
    }
}

#[test]
fn time_limits_are_read_as_the_original_does() {
    for (text, wanted) in [
        ("90", Some(90)),
        (" 1D2h3M4s", Some(93784)),
        ("1d2d3h", Some(270_000)),
        ("1s1s", Some(2)),
        ("1m30", Some(90)),
        ("0", Some(0)),
        ("30s10m", None),
        ("12m2w", None),
        ("", None),
        ("-1", None),
        ("1.5", None),
        ("99999999999", None),
    ] {
        assert_eq!(seconds(text), wanted, "{text}");
    }
}

#[test]
fn names_have_one_case_only_if_the_policy_says_so() {
    let ua = person("ua", 2001, &[("ops", 2100)]);
    let ask = |text: &str| decide(&policy(text), &ua, &root(), "/n/a", &[]).is_some();
    assert!(ask("UA2, Ua ALL=ALL\nUser_Alias UA2 = ub\n") && ask("%OPS ALL=ALL\n"));
    assert!(!ask("Ua ALL=ALL\nDefaults !case_insensitive_user\n"));
    assert!(!ask("%OPS ALL=ALL\nDefaults !case_insensitive_group\n"));
}

#[test]
fn the_last_matching_rule_decides() {
    let ua = person("ua", 2001, &[("ua", 2001), ("ops", 2100)]);
    let rules = policy(
        "%ops ALL=(root) ALL, !/nowhere/b, NOPASSWD: /nowhere/c, PASSWD: /nowhere/d\n\
         # comment \\\n\
         #2001 ALL=(ub) NOPASSWD: /nowhere/a, (root) /nowhere/e : ALL = /nowhere/f # more\n\
         ALL, !%#2100 ALL=(root) NOPASSWD: ALL\n",
    );
    let ask = |command| decide(&rules, &ua, &root(), command, &[]);
    assert_eq!(ask("/nowhere/a"), Some(true));
    assert_eq!(ask("/nowhere/b"), None);
    assert_eq!(ask("/nowhere/c"), Some(false));
    assert_eq!(ask("/nowhere/d"), Some(true));
    // Tags and the runas list go on to the commands behind them, within `=`.
    assert_eq!(ask("/nowhere/e"), Some(false));
    assert_eq!(ask("/nowhere/f"), Some(true));
    let ub = person("ub", 2002, &[("ub", 2002)]);
    assert_eq!(decide(&rules, &ua, &ub, "/nowhere/a", &[]), Some(false));
    assert_eq!(decide(&rules, &ua, &ub, "/nowhere/c", &[]), None);
    assert_eq!(decide(&rules, &ub, &root(), "/nowhere/b", &[]), Some(false));
}

#[test]
fn a_name_can_have_hexadecimal_escapes() {
    let ua = person("ua", 2001, &[("ua", 2001), ("ops", 2100)]);
    for (rule, allowed) in [
        ("u\\x61 ALL=ALL", true),
        ("\"\\x75a\" ALL=ALL", true),
        ("%\\x6Fps ALL=ALL", true),
        ("ALL, !u\\x61 ALL=ALL", false),
        ("ua ALL=(ALL, !r\\x6fot) ALL", false),
    ] {
        let found = decide(&policy(rule), &ua, &root(), "/nowhere/a", &[]);
        assert_eq!(found.is_some(), allowed, "{rule}");
    }
}

#[test]
fn runas_lists_cover_users_and_groups() {
    let ua = person("ua", 2001, &[("ua", 2001), ("ops", 2100)]);
    let ub = person("ub", 2002, &[("ub", 2002), ("tape", 26)]);
    let (tape, ops, disk) = (("tape", 26), ("ops", 2100), ("disk", 6));
    // No target means -g alone, which keeps the caller's own identity.
    let ask = |runas: &str, target: Option<&Person>, group: Option<(&'static str, u32)>| {
        let rules = policy(&format!("ua ALL={runas} ALL"));
        let wish = Wish {
            usual: Some(0),
            caller: &ua,
            target: target.unwrap_or(&ua),
            group: group.map(|(name, gid)| (name.as_bytes(), gid)),
        };
        let path = Path::new("/nowhere/a");
        let grant = rules.decide(&wish, Task::Run(path, path, &[]));
        grant.unwrap().is_some()
    };
    let zero = root();
    assert!(ask("", Some(&zero), None) && ask("", Some(&zero), Some(("root", 0))));
    assert!(
        !ask("", Some(&ub), None) && !ask("", Some(&zero), Some(disk)) && !ask("", None, Some(ops))
    );
    assert!(ask("()", Some(&ua), None) && ask("()", None, Some(ops)));
    assert!(!ask("()", Some(&zero), None) && !ask("()", None, Some(disk)));
    assert!(ask("(ub)", Some(&ub), None) && ask("(ub)", Some(&ub), Some(tape)));
    assert!(!ask("(ub)", Some(&ub), Some(disk)) && !ask("(ub)", None, Some(tape)));
    // The user list has to cover the caller too.
    assert!(ask("(ub:disk)", Some(&ub), Some(disk)) && !ask("(ub:disk)", None, Some(disk)));
    assert!(ask("(ua:disk)", None, Some(disk)) && !ask("(ALL, !ua:disk)", None, Some(disk)));
    assert!(!ask("(ub:disk)", Some(&zero), Some(disk)));
    assert!(ask("(:#6)", None, Some(disk)) && !ask("(:#6)", Some(&ub), Some(disk)));
    assert!(ask("(%tape, !root)", Some(&ub), None) && !ask("(ALL, !root)", Some(&zero), None));
    assert!(
        !ask("(ALL, !#0)", Some(&zero), None) && !ask("(ALL:ALL, !disk)", Some(&ub), Some(disk))
    );
}

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("bu-sudoers-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(fs::canonicalize(dir).unwrap())
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn commands_match_by_real_directory_pattern_and_arguments() {
    let dir = Dir::new("commands");
    fs::create_dir(dir.0.join("real")).unwrap();
    std::os::unix::fs::symlink("real", dir.0.join("alias")).unwrap();
    let base = dir.0.to_str().unwrap();
    let ua = person("ua", 2001, &[]);
    let ask = |rule: &str, command: &str, args: &[&str]| {
        let rules = policy(&format!("ua ALL={}", rule.replace('@', base)));
        decide(&rules, &ua, &root(), &command.replace('@', base), args).is_some()
    };
    // A directory is the same one by each of its names.
    assert!(ask("@/alias/tool", "@/real/tool", &[]) && ask("@/alias/t*", "@/real/tool", &["x"]));
    assert!(!ask("@/alias/tool", "@/real/other", &[]) && !ask("@/tool", "@/real/tool", &[]));
    // A wildcard stays within one directory and out of hidden names.
    assert!(ask("/n/*", "/n/a", &[]) && !ask("/n/*", "/n/a/b", &[]) && !ask("/n/*", "/n/.a", &[]));
    assert!(ask("/n/*/b", "/n/a/b", &[]) && ask("/n/", "/n/.a", &[]) && !ask("/n/", "/n/a/b", &[]));
    assert!(
        ask("/n/[[\\:alpha\\:]]?", "/n/ab", &[])
            && ask("/n/a[*]", "/n/a*", &[])
            && !ask("/n/a[*]", "/n/ab", &[])
    );
    assert!(ask("/n/a x\\*", "/n/a", &["x*"]) && !ask("/n/a x\\*", "/n/a", &["xy"]));
    // No arguments, exact ones, and a pattern that covers slashes and blanks.
    assert!(
        ask("/n/a", "/n/a", &["x"])
            && ask("/n/a \"\"", "/n/a", &[])
            && !ask("/n/a \"\"", "/n/a", &["x"])
    );
    assert!(
        ask("/n/a -x   b\\,c", "/n/a", &["-x", "b,c"]) && !ask("/n/a -x", "/n/a", &["-x", "y"])
    );
    assert!(
        ask("/n/a -x *", "/n/a", &["-x", "/y z"]) && !ask("/n/a -x *", "/n/a", &["-y", "-x", "z"])
    );
    // Quotes behind anything else are an argument.
    assert!(
        ask("/n/a \"\" \"\"", "/n/a", &["\"\"", "\"\""]) && !ask("/n/a \"\" \"\"", "/n/a", &[])
    );
    // Bytes that are not text match themselves and one `?`.
    let rules = read(b"ua ALL=/n/\xff, /n/b \xfe?").unwrap();
    let (ua, zero) = (person("ua", 1, &[]), root());
    let wish = Wish {
        usual: Some(0),
        caller: &ua,
        target: &zero,
        group: None,
    };
    let bytes = |b: &[u8]| OsString::from_vec(b.to_vec());
    let allowed = |path: &[u8], args: &[OsString]| {
        let path = PathBuf::from(bytes(path));
        let grant = rules.decide(&wish, Task::Run(&path, &path, args));
        grant.unwrap().is_some()
    };
    assert!(
        allowed(b"/n/\xff", &[])
            && !allowed(b"/n/\xfe", &[])
            && !allowed("/n/\u{fffd}".as_bytes(), &[])
    );
    assert!(allowed(b"/n/b", &[bytes(b"\xfe\xfd")]) && !allowed(b"/n/b", &[bytes(b"\xfd\xfd")]));
}

#[test]
fn includes_are_read_in_place_and_in_order() {
    let dir = Dir::new("includes");
    fs::create_dir(dir.0.join("d")).unwrap();
    for (name, text) in [
        (
            "main",
            "ua ALL=/n/a\n#include \"part.%h\"\n@includedir d\n@includedir missing\nua ALL=!/n/z\n",
        ),
        ("part.box", "ua ALL=/n/b\n"),
        ("d/10", "ua ALL=/n/z\n"),
        ("d/9", "ua ALL=NOPASSWD: /n/z\n"),
        ("d/x.rpmsave", "bad"),
        ("d/x~", "bad"),
        ("loop", "@include loop\n"),
    ] {
        fs::write(dir.0.join(name), text).unwrap();
    }
    let load = |name: &str| {
        load(&dir.0.join(name), b"box.lan", &mut |path, directory| {
            if directory {
                return Ok(Vec::new());
            }
            fs::read(path).map_err(|e| format!(": {e}"))
        })
    };
    let rules = load("main").unwrap();
    let names: Vec<_> = rules
        .files
        .iter()
        .map(|f| {
            (
                f.path.strip_prefix(&dir.0).unwrap().to_str().unwrap(),
                f.directory,
            )
        })
        .collect();
    assert_eq!(
        names,
        [
            ("main", false),
            ("part.box", false),
            ("d/10", true),
            ("d/9", true)
        ]
    );
    let ua = person("ua", 2001, &[]);
    assert_eq!(decide(&rules, &ua, &root(), "/n/b", &[]), Some(true));
    assert_eq!(decide(&rules, &ua, &root(), "/n/z", &[]), None);
    let (files, errors) = load("loop").unwrap_err();
    assert!(
        files.len() == 129 && errors[0].why.contains("too many levels"),
        "{errors:?}"
    );
    // A bad line in one of them, or an include that is not there, costs that much.
    fs::write(dir.0.join("d/9"), "bad\nua ALL=/n/b\n@include nothing\n").unwrap();
    let rules = load("main").unwrap();
    let wrong: Vec<_> = rules.mistakes.iter().map(|e| &e.file).collect();
    assert_eq!(wrong, [&dir.0.join("d/9"), &dir.0.join("d/nothing")]);
    assert_eq!((rules.files.len(), rules.specs.len()), (4, 5));
    // So does one that cannot be read, as in the original.
    fs::create_dir(dir.0.join("d/nothing")).unwrap();
    assert_eq!(load("main").unwrap().mistakes[1].kind, Kind::Broken);
    assert_eq!(load("d/nothing").unwrap_err().1[0].kind, Kind::Stop);
}

#[test]
fn defaults_apply_in_order() {
    let rules = policy(
        "Defaults !env_reset, setenv, env_keep += \"EDITOR A_*\", env_keep -= PATH\n\
         Defaults secure_path=/bin:/sbin, timestamp_timeout=-1, passwd_tries = 1\n\
         Defaults timestamp_timeout=2.5, env_reset\n",
    );
    let d = rules.defaults(None);
    assert!(d.env_reset && d.setenv && d.passwd_tries == 1 && d.timestamp_timeout == 2.5);
    assert_eq!(d.secure_path.as_deref(), Some(&b"/bin:/sbin"[..]));
    assert!(
        d.keeps(b"EDITOR", b"")
            && d.keeps(b"A_b", b"x")
            && !d.keeps(b"PATH", b"")
            && !d.keeps(b"A", b"")
    );
    assert!(!d.keeps(b"EDITOR", b"() { :; }"));
    let shown = rules.settings[0].settings[2].shown();
    assert_eq!(shown, b"env_keep+=\"EDITOR A_*\"");
}

/// Each decision here is the reference's.
#[test]
fn aliases_stand_for_their_members() {
    let (ua, ub) = (person("ua", 2001, &[]), person("ub", 2002, &[]));
    let ask = |text: &str, who: &Person, command| decide(&policy(text), who, &root(), command, &[]);
    // A use may come first, an alias may have others in it, and each kind has
    // names of its own.
    let text = "A ALL = (A) NOPASSWD: A, !/n/c : ALL = B\nCmnd_Alias A = B, /n/c : B = /n/b\n\
                User_Alias A = B, \\\n ua : B = ux # note\nRunas_Alias A = root\n";
    assert_eq!(ask(text, &ua, "/n/b"), Some(true));
    assert_eq!(ask(text, &ua, "/n/c"), None);
    assert_eq!(ask(text, &ub, "/n/b"), None);
    // The last member that matches is the answer of the alias, and ! turns it.
    for (users, allowed) in [
        ("A", false),
        ("!A", true),
        ("ALL, A", false),
        ("ub, !A", true),
    ] {
        let text = format!("User_Alias A = ALL, !ua\n{users} ALL=ALL");
        assert_eq!(ask(&text, &ua, "/n/a").is_some(), allowed, "{text}");
    }
    let text = "Cmnd_Alias C = /n/a, !/n/b\nua ALL=ALL, !C";
    assert_eq!(ask(text, &ua, "/n/a"), None);
    assert!(ask(text, &ua, "/n/b").is_some() && ask(text, &ua, "/n/c").is_some());
    let unused = policy("User_Alias A = B\nHost_Alias B = x\nua ALL=ALL").unused;
    let shown: Vec<_> = unused.iter().map(|e| (e.at.unwrap(), &e.why[..])).collect();
    assert_eq!(
        shown,
        [
            ((1, 12), "unused User_Alias \"A\""),
            ((2, 12), "unused Host_Alias \"B\"")
        ]
    );
}

/// The host is box.lan.
#[test]
fn host_lists_choose_the_rules() {
    let ua = person("ua", 2001, &[]);
    for (hosts, allowed) in [
        ("box", true),
        ("Box", true),
        ("box.lan", true),
        ("box.la", false),
        ("b*", true),
        ("*.lan", true),
        ("box.*", true),
        ("lan", false),
        ("other, box", true),
        ("ALL, !box", false),
        ("H", true),
        ("!H", false),
        ("\"box\"", true),
    ] {
        let text = format!("Host_Alias H = other, b?x\nua H = /n/z\nua {hosts} = /n/a");
        let found = decide(&policy(&text), &ua, &root(), "/n/a", &[]);
        assert_eq!(found.is_some(), allowed, "{hosts}");
    }
}

/// Each answer is the reference's, on a machine with these interfaces.
#[test]
fn hosts_can_be_addresses_and_networks() {
    let ua = person("ua", 2001, &[]);
    let networks = [
        ("10.77.1.130", "255.255.255.128"),
        ("172.31.9.9", "255.255.255.255"),
        ("2001:db8:1::5", "ffff:ffff:ffff:ffff::"),
    ];
    for (hosts, allowed) in [
        ("10.77.1.130", true),
        ("10.77.1.128", true),
        ("10.77.1.0", false),
        ("10.77.1.129", false),
        ("10.77.1.0/24", true),
        ("10.77.1.5/24", true),
        ("10.77.1.130/255.255.255.255", true),
        ("10.0.0.0/255.0.255.0", false),
        ("11.0.0.0/8", false),
        ("172.31.9.0/24", true),
        ("\"10.77.1.130\"", false),
        ("10.77.1.13?", false),
        ("2001:db8:1::5", true),
        ("2001:DB8:1:0::5", true),
        ("2001:db8:1::", true),
        ("2001:db8:1::9", false),
        ("2001:db8:1::9/64", true),
        ("2001:db8:1::/ffff:ffff:ffff:ffff::", true),
        ("2001:db8:2::/48", false),
        ("::1", false),
        ("ALL, !10.0.0.0/8", false),
        ("ALL, !11.0.0.0/8", true),
    ] {
        let mut rules = policy(&format!("ua {hosts}=ALL"));
        assert_eq!(rules.addressed, !hosts.contains(['"', '?']), "{hosts}");
        rules.networks = networks
            .map(|(address, mask)| (address.parse().unwrap(), mask.parse().unwrap()))
            .into();
        let found = decide(&rules, &ua, &root(), "/n/a", &[]);
        assert_eq!(found.is_some(), allowed, "{hosts}");
        assert!(rules.knows(&ua) && !rules.knows(&root()));
    }
}

/// The caller cannot pick a reading of the characters in which a rule that
/// forbids something does not hold.
#[test]
fn a_character_is_one_in_utf8_and_in_bytes() {
    let (ua, zero) = (person("ua", 2001, &[]), root());
    let wish = Wish {
        usual: Some(0),
        caller: &ua,
        target: &zero,
        group: None,
    };
    let bytes = |b: &[u8]| OsString::from_vec(b.to_vec());
    for (rule, arg, forbidden) in [
        (&b"/n/a /n/?"[..], "/n/é".as_bytes(), true),
        (b"/n/a /n/??", "/n/é".as_bytes(), true),
        (b"/n/a /n/???", "/n/é".as_bytes(), false),
        (b"/n/a /n/?", b"/n/\xff", true),
        (b"/n/a /n/[!\xff]", b"/n/a", true),
        (b"/n/a ^/n/.$", "/n/é".as_bytes(), true),
        (b"/n/a ^/n/..$", "/n/é".as_bytes(), true),
        (b"/n/a ^/n/.$", b"/n/\xff", true),
        (b"/n/a ^/n/...$", "/n/é".as_bytes(), false),
    ] {
        let rules = read(&[b"ua ALL=ALL, !", rule].concat()).unwrap();
        let args = [bytes(arg)];
        let path = Path::new("/n/a");
        let found = rules.decide(&wish, Task::Run(path, path, &args));
        assert_eq!(
            found.unwrap().is_none(),
            forbidden,
            "{} {arg:?}",
            rule.escape_ascii()
        );
    }
}

/// Each decision is the reference's, but for wildcards, which do not match the
/// names `.` and `..` here.
#[test]
fn sudoedit_has_rules_of_its_own() {
    let (ua, zero) = (person("ua", 2001, &[]), root());
    let wish = Wish {
        usual: Some(0),
        caller: &ua,
        target: &zero,
        group: None,
    };
    for (rule, files, allowed) in [
        ("ALL", "/n/a", true),
        ("/usr/bin/sudoedit", "/n/a", true),
        ("sudoedit", "/n/a /n/b", true),
        ("sudoedit /n/a", "/n/a", true),
        ("sudoedit /n/a", "/n/b", false),
        ("sudoedit /n/a", "/n/a /n/a", false),
        ("sudoedit /n/a /n/b", "/n/a /n/b", true),
        ("sudoedit /n/*", "/n/a", true),
        ("sudoedit /n/*", "/n/a/b", false),
        ("sudoedit /n/*", "/n/..", false),
        ("sudoedit /n/*/b", "/n/../b", false),
        ("sudoedit \"\"", "/n/a", false),
        ("/n/*", "/n/a", false),
        ("ALL, !sudoedit", "/n/a", false),
    ] {
        let rules = policy(&format!("ua ALL={rule}"));
        let files: Vec<OsString> = files.split(' ').map(OsString::from).collect();
        let found = rules.decide(&wish, Task::Edit(&files));
        assert_eq!(found.unwrap().is_some(), allowed, "{rule}");
    }
    // The files it may open are no arguments of a program.
    let args = words(&["/n/a"]);
    let path = Path::new("/usr/bin/sudoedit");
    let rules = policy("ua ALL=sudoedit");
    let found = rules.decide(&wish, Task::Run(path, path, &args));
    assert!(found.unwrap().is_none());
}

#[test]
fn tags_and_settings_say_how_a_command_runs() {
    let (ua, zero) = (person("ua", 2001, &[]), root());
    let wish = Wish {
        usual: Some(0),
        caller: &ua,
        target: &zero,
        group: None,
    };
    let rules = policy(
        "Defaults noexec, sudoedit_follow, mail_always, mail_no_perms, lecture\n\
         ua ALL=/n/a, EXEC: NOFOLLOW: NOMAIL: /n/b, NOEXEC: MAIL: /n/c, NOINTERCEPT: !/n/d\n",
    );
    let ask = |command: &str| {
        let path = Path::new(command);
        let found = rules.last_match(&wish, Task::Run(path, path, &[]));
        let (grant, allowed) = found.unwrap().unwrap();
        let mut defaults = rules.defaults(None);
        assert_eq!(defaults.lecture, Lecture::Once);
        grant.mail(&mut defaults);
        (
            allowed,
            grant.noexec(&defaults),
            grant.follow(&defaults),
            [
                defaults.mail_always,
                defaults.mail_all_cmnds,
                defaults.mail_no_perms,
            ],
        )
    };
    assert_eq!(ask("/n/a"), (true, true, true, [true, false, true]));
    assert_eq!(ask("/n/b"), (true, false, false, [false; 3]));
    assert_eq!(ask("/n/c"), (true, true, false, [true; 3]));
    // A rule that forbids a command has tags too.
    assert_eq!(ask("/n/d"), (false, true, false, [true; 3]));
    assert_eq!(
        rules.specs[0].commands[3].tags.get(Tag::Intercept),
        Some(false)
    );
}

/// Entries hold in their order, and those for a command after all others.
/// The order is standard input, output, error, and the terminal's two ways.
#[test]
fn settings_and_tags_choose_what_is_logged() {
    let ua = person("ua", 2001, &[]);
    let root = root();
    let logs = |text: &str| {
        let rules = policy(text);
        let wish = Wish {
            usual: Some(0),
            caller: &ua,
            target: &root,
            group: None,
        };
        let task = Task::Run(Path::new("/n/a"), Path::new("/n/a"), &[]);
        let grant = rules.decide(&wish, task).unwrap().unwrap();
        let logs = grant.logs(&rules.defaults(None));
        logs.map(|on| if on { 'x' } else { '-' }).iter().collect::<String>()
    };
    for (text, streams) in [
        ("ua ALL=ALL", "-----"),
        ("Defaults log_input\nua ALL=ALL", "x--x-"),
        ("Defaults log_output, !log_stderr\nua ALL=ALL", "-x--x"),
        ("Defaults log_ttyout\nua ALL=LOG_INPUT: ALL", "x--xx"),
        ("Defaults log_ttyout\nua ALL=NOLOG_OUTPUT: ALL", "-----"),
        ("ua ALL=LOG_OUTPUT: /n/b, NOLOG_OUTPUT: /n/c, /n/a", "-----"),
        ("ua ALL=LOG_OUTPUT: /n/b, /n/a", "-xx-x"),
    ] {
        assert_eq!(logs(text), streams, "{text}");
    }
    let set = policy(
        "Defaults iolog_dir=/l/%h, iolog_file=%{seq}, iolog_mode=0640, iolog_user=al, maxseq=1000\n\
         Defaults !compress_io, iolog_flush, ignore_iolog_errors, !log_passwords\n\
         Defaults passprompt_regex+=\"(?i)PIN: a.b\", maxseq=9999999999999",
    );
    let set = set.defaults(None);
    assert_eq!((&set.iolog_dir[..], set.iolog_mode), (&b"/l/%h"[..], 0o640));
    assert_eq!(set.iolog_user.as_deref(), Some(&b"al"[..]));
    // The highest is ZZZZZZ.
    assert_eq!(set.maxseq, 2_176_782_335);
    let flags = [set.compress_io, set.iolog_flush, set.ignore_iolog_errors];
    assert_eq!((flags, set.log_passwords), ([false, true, true], false));
    assert_eq!(set.passprompt_regex.len(), 3);
}

#[test]
fn defaults_can_be_for_some_calls_only() {
    let ua = person("ua", 2001, &[("ops", 2100)]);
    for (text, asks) in [
        ("Defaults:ua !authenticate", false),
        ("Defaults:ub !authenticate", true),
        ("Defaults:!ub !authenticate", true),
        ("Defaults: %ops , ub !authenticate", false),
        ("Defaults>root !authenticate", false),
        ("Defaults>ub !authenticate", true),
        ("Defaults@box !authenticate", false),
        ("Defaults@other !authenticate", true),
        ("Defaults!/n/a !authenticate", false),
        ("Defaults!/n/b, C !authenticate", false),
        ("Defaults:ua !authenticate\nDefaults authenticate", true),
        (
            "Defaults!/n/a !authenticate\nDefaults:ua authenticate",
            false,
        ),
    ] {
        let text = format!("Cmnd_Alias C = /n/a\n{text}\nua ALL=ALL, C");
        assert_eq!(
            decide(&policy(&text), &ua, &root(), "/n/a", &[]),
            Some(asks),
            "{text}"
        );
    }
    // A tag is stronger than the setting.
    let text = "Defaults !authenticate\nua ALL=PASSWD: ALL";
    assert_eq!(decide(&policy(text), &ua, &root(), "/n/a", &[]), Some(true));
    let d = policy("Defaults umask=077, !listpw, verifypw=any, env_check+=X, !env_delete")
        .defaults(None);
    assert!(d.umask == Some(0o77) && d.listpw == Listing::Never && d.verifypw == Listing::Any);
    assert!(d.env_check.contains(&b"X".to_vec()) && d.env_delete.is_empty());
}

/// The settings that Debian ships.
#[test]
fn a_distribution_policy_reads() {
    let rules = policy(
        "Defaults\tenv_reset\nDefaults\tmail_badpass\nDefaults\tuse_pty\n\
         Defaults\tsecure_path=\"/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin\"\n\
         root\tALL=(ALL:ALL) ALL\n",
    );
    let defaults = rules.defaults(None);
    assert!(defaults.mail_badpass && defaults.use_pty);
    assert!(!policy("Defaults !use_pty\n").defaults(None).use_pty);
}
