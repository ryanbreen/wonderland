use super::*;

/// The records of a database that has nothing else.
fn decode(bytes: &[u8], name: &str) -> Option<Table> {
    let (rows, kept) = split(bytes, name);
    kept.is_empty().then_some(rows)
}
fn own_hash(new: &[u8]) -> Result<Vec<u8>> {
    passwords::Method::usual("passwd", Path::new("/"), &edit::Defaults::default()).hash(new)
}
#[test]
fn passwd_default_cost() {
    let secret = Secret(b"new\xffpassword".to_vec());
    let mut ask = |_: &str| Ok(Secret(secret.0.clone()));
    let field = passwords::new_password(6, None, &own_hash, &mut passwords::aloud, &mut ask).unwrap();
    assert!(usual(&field));
}

#[test]
fn chpasswd_default_cost() {
    let mut db = password_db();
    let args = Args(bu_opt::Parsed {
        options: vec![],
        operands: vec![],
    });
    passwords::batch_from(Path::new("/"), &mut db, &args, &b"ann:new\xffpassword\n"[..]).unwrap();
    assert!(usual(&db.passwords[0][1]));
}

/// Options come before login.defs, whose method counts for chpasswd with -P only.
#[test]
fn login_defs_names_the_method_and_its_rounds() {
    let mut config = edit::Defaults::default();
    config.parse(b"ENCRYPT_METHOD SHA256\nSHA_CRYPT_MIN_ROUNDS 6000\nSHA_CRYPT_MAX_ROUNDS 7000\n");
    let method = |tool: &str, options: &[(&'static str, &'static str)], c: &edit::Defaults| {
        let option = |&(name, value): &(&'static str, &'static str)| bu_opt::OptionValue {
            name,
            value: Some(OsStr::new(value)),
        };
        let args = Args(bu_opt::Parsed {
            options: options.iter().map(option).collect(),
            operands: vec![],
        });
        let hash = passwords::Method::asked(tool, &args, Path::new("/"), c).unwrap().hash(b"new").unwrap();
        let text = String::from_utf8(hash).unwrap();
        text.rsplitn(3, '$').last().unwrap().to_string()
    };
    assert_eq!(method("chgpasswd", &[], &config), "$5$rounds=7000");
    assert_eq!(method("chpasswd", &[("prefix", "/x")], &config), "$5$rounds=7000");
    // The original leaves this one to PAM, which has yescrypt.
    // FreeBSD has the method in login.conf(5).
    let own = match () {
        () if cfg!(target_os = "freebsd") => "$6$rounds=500000",
        () if yescrypt() => "$y$j9T",
        () => "$6$rounds=7000",
    };
    assert_eq!(method("chpasswd", &[], &config), own);
    let sha = ("crypt-method", "SHA512");
    assert_eq!(method("chgpasswd", &[sha], &config), "$6$rounds=7000");
    assert_eq!(method("chgpasswd", &[sha, ("sha-rounds", "2000")], &config), "$6$rounds=2000");
    let mut config = edit::Defaults::default();
    config.parse(b"ENCRYPT_METHOD YESCRYPT\n");
    for tool in ["chgpasswd", "gpasswd", "chpasswd"] {
        assert!(usual(format!("{}$", method(tool, &[], &config)).as_bytes()));
    }
    if yescrypt() {
        // The costs are Debian 13's. The rounds of the SHA methods say nothing about them.
        let own = ("crypt-method", "YESCRYPT");
        for (text, options, wanted) in [
            (&b"SHA_CRYPT_MIN_ROUNDS 500000\n"[..], &[own][..], "$y$j9T"),
            (b"SHA_CRYPT_MAX_ROUNDS 5000\nENCRYPT_METHOD YESCRYPT\n", &[], "$y$j9T"),
            (b"YESCRYPT_COST_FACTOR 1\n", &[own], "$y$j75"),
            (b"YESCRYPT_COST_FACTOR 7\n", &[own, ("sha-rounds", "2")], "$y$j85"),
            (b"YESCRYPT_COST_FACTOR 1\n", &[own, ("sha-rounds", "0")], "$y$j9T"),
        ] {
            let mut config = edit::Defaults::default();
            config.parse(text);
            assert_eq!(method("chgpasswd", options, &config), wanted, "{options:?}");
        }
    }
    let mut config = edit::Defaults::default();
    config.parse(b"MD5_CRYPT_ENAB yes\n");
    assert!(method("gpasswd", &[], &config).starts_with("$1"));
}

/// As Debian 13's passwd, chpasswd, and newusers do.
#[test]
fn every_program_takes_the_costs_of_login_defs() {
    let root = tree("costs", true);
    let defs = b"YESCRYPT_COST_FACTOR 2\nSHA_CRYPT_MAX_ROUNDS 7000\nENCRYPT_METHOD YESCRYPT\n";
    fs::write(root.join("etc/login.defs"), defs).unwrap();
    let wanted = match () {
        () if cfg!(target_os = "freebsd") => "$6$rounds=500000$",
        () if yescrypt() => "$y$j85$",
        () => "$6$rounds=7000$",
    };
    let none = Args(bu_opt::Parsed { options: vec![], operands: vec![] });
    let mut db = password_db();
    passwords::batch_from(&root, &mut db, &none, &b"ann:new-Word-1\n"[..]).unwrap();
    assert!(db.passwords[0][1].starts_with(wanted.as_bytes()), "chpasswd");
    let mut answers = [&b"new-Word-1"[..], b"New-word-2", b"New-word-2"].into_iter();
    renew_row(&root, &mut db, "ann", false, &mut |_| Ok(Secret(answers.next().unwrap().to_vec()))).unwrap();
    assert!(db.passwords[0][1].starts_with(wanted.as_bytes()), "passwd");
    db.passwords[0][1].clear();
    first_row(&root, &mut db, "ann", &Secret(b"New-word-3".to_vec())).unwrap();
    assert!(db.passwords[0][1].starts_with(wanted.as_bytes()), "the first password");
    fs::remove_dir_all(root).unwrap();
}

/// Another installation of Breenix needs the program for yescrypt itself. Every other system has the method
/// in its C library.
#[test]
fn a_hash_is_one_that_the_other_installation_can_check() {
    if !yescrypt() {
        return;
    }
    let root = tree("other", true);
    let option = |name, value| bu_opt::OptionValue { name, value: Some(OsStr::new(value)) };
    let start = |options: Vec<bu_opt::OptionValue<'static>>| {
        let mut db = password_db();
        let args = Args(bu_opt::Parsed { options, operands: vec![] });
        passwords::batch_from(&root, &mut db, &args, &b"ann:new-Word-1\n"[..])?;
        Ok::<_, Failure>(String::from_utf8_lossy(&db.passwords[0][1][..3]).into_owned())
    };
    assert_eq!(start(vec![]).unwrap(), "$y$");
    fs::create_dir_all(root.join("usr/libexec")).unwrap();
    fs::create_dir_all(root.join("usr/lib")).unwrap();
    fs::write(root.join("usr/lib/os-release"), "NAME=\"Breenix\"\nID=breenix\n").unwrap();
    assert_eq!(start(vec![]).unwrap(), "$6$");
    fs::write(root.join("etc/login.defs"), "ENCRYPT_METHOD YESCRYPT\n").unwrap();
    assert_eq!(start(vec![option("prefix", "/x")]).unwrap(), "$6$");
    let why = start(vec![option("crypt-method", "YESCRYPT")]).unwrap_err().to_string();
    assert!(why.ends_with(" has no /usr/libexec/yescrypt-hash"), "{why}");
    let program = root.join("usr/libexec/yescrypt-hash");
    fs::write(&program, "").unwrap();
    fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    assert_eq!(start(vec![]).unwrap(), "$y$");
    // A name that nobody knows gives SHA512 with -P, as the page says.
    fs::write(root.join("etc/login.defs"), "ENCRYPT_METHOD NONSENSE\n").unwrap();
    assert_eq!(start(vec![option("prefix", "/x")]).unwrap(), "$6$");
    fs::remove_dir_all(root).unwrap();
}

fn yescrypt() -> bool {
    cfg!(any(target_os = "linux", target_os = "breenix")) && bu_crypt::has_yescrypt()
}
/// Whether a hash is of the method for new passwords here.
fn usual(hash: &[u8]) -> bool {
    hash.starts_with(if yescrypt() { &b"$y$j9T$"[..] } else { b"$6$rounds=500000$" })
}

fn password_db() -> Db {
    Db {
        users: decode(b"ann:x:1:10::/:/bin/sh\n", "passwd").unwrap(),
        passwords: decode(b"ann:!:0::::::\n", "shadow").unwrap(),
        groups: decode(b"staff:x:10:\n", "group").unwrap(),
        ..Db::default()
    }
}

#[test]
fn renewal_default_cost() {
    let mut db = password_db();
    let old = Secret(b"old password".to_vec());
    let new = Secret(b"new\xffpassword".to_vec());
    db.passwords[0][1] = own_hash(&old.0).unwrap();
    let mut answers = [&old, &new, &new].into_iter();
    let mut ask = |_: &str| Ok(Secret(answers.next().unwrap().0.clone()));
    renew_row(Path::new("/"), &mut db, "ann", false, &mut ask).unwrap();
    assert!(usual(&db.passwords[0][1]));
    passwords::verify(&db.passwords[0][1], &new).unwrap();
}

/// An empty field would let anybody set the password, so nobody is asked for one.
#[test]
fn a_renewal_needs_a_password_and_quietly_gives_the_reason() {
    let mut db = password_db();
    db.passwords[0][1].clear();
    let before = db.clone();
    let mut ask = |_: &str| -> Result<Secret> { panic!("asked") };
    let why = renew_row(Path::new("/"), &mut db, "ann", true, &mut ask).unwrap_err();
    assert_eq!(why.to_string(), "The account has no password, and only root can give it one.");
    assert!(db == before);

    db.passwords[0][1] = own_hash(b"Old-word-1").unwrap();
    let mut answers = [&b"Old-word-1"[..], b"New-word-2", b"New-word-3"].into_iter();
    let mut ask = |_: &str| Ok(Secret(answers.next().unwrap().to_vec()));
    let why = renew_row(Path::new("/"), &mut db, "ann", true, &mut ask).unwrap_err();
    assert_eq!(why.to_string(), "Sorry, passwords do not match.");
}

/// Nothing says how old a password without an entry in shadow(5) is.
#[test]
fn a_minimum_age_holds_no_password_of_passwd() {
    let root = tree("undated", false);
    fs::write(root.join("etc/login.defs"), b"PASS_MIN_DAYS 5\n").unwrap();
    let mut db = password_db();
    db.passwords.clear();
    db.users[0][1] = own_hash(b"Old-word-1").unwrap();
    let mut answers = [&b"Old-word-1"[..], b"New-word-2", b"New-word-2"].into_iter();
    renew_row(&root, &mut db, "ann", false, &mut |_| Ok(Secret(answers.next().unwrap().to_vec()))).unwrap();
    let today = ac::today().to_string().into_bytes();
    assert_eq!(db.passwords[0][2..4], [today, b"5".to_vec()]);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_first_password_fills_only_an_install_lock_or_an_empty_field() {
    let new = Secret(b"first\xffpassword".to_vec());
    for field in [&b"!"[..], b""] {
        let mut db = password_db();
        db.passwords[0][1] = field.to_vec();
        db.passwords[0][2] = b"1".to_vec();
        first_row(Path::new("/"), &mut db, "ann", &new).unwrap();
        assert!(usual(&db.passwords[0][1]));
        passwords::verify(&db.passwords[0][1], &new).unwrap();
        assert_eq!(db.passwords[0][2], ac::today().to_string().into_bytes());
    }
    // A hash, an administrator's lock in front of one, `*`, and any other lock stay as they are.
    let set = own_hash(b"old password").unwrap();
    let locked = [&b"!"[..], &set].concat();
    for field in [set, locked, b"*".to_vec(), b"!!".to_vec(), b"!*".to_vec()] {
        let mut db = password_db();
        db.passwords[0][1] = field.clone();
        assert!(first_row(Path::new("/"), &mut db, "ann", &new).is_err());
        assert_eq!(db.passwords[0][1], field);
    }
    let mut db = password_db();
    assert!(first_row(Path::new("/"), &mut db, "ann", &Secret(b"short".to_vec())).is_err());
    assert_eq!(db.passwords[0][1], b"!");
    assert!(first_row(Path::new("/"), &mut db, "bob", &new).is_err());
}

#[test]
fn a_group_admin_cannot_delegate_or_change_another_login() {
    let mut db = Db {
        users: decode(
            b"ann:x:1001:10::/:/bin/sh\nbob:x:1002:10::/:/bin/sh\n",
            "passwd",
        )
        .unwrap(),
        passwords: decode(b"ann:!:1::::::\nbob:!:1::::::\n", "shadow").unwrap(),
        groups: decode(b"staff:x:10:\n", "group").unwrap(),
        secrets: Some(decode(b"staff:!:ann:\n", "gshadow").unwrap()),
        ..Db::default()
    };
    let add = Args(bu_opt::Parsed {
        options: vec![bu_opt::OptionValue {
            name: "add",
            value: Some(OsStr::new("bob")),
        }],
        operands: vec![],
    });
    assert!(groups::manage(Path::new("/"), &mut db, &add, 1002, b"staff").is_err());
    groups::manage(Path::new("/"), &mut db, &add, 1001, b"staff").unwrap();
    assert_eq!(db.groups[0][3], b"bob");
    let delegate = Args(bu_opt::Parsed {
        options: vec![bu_opt::OptionValue {
            name: "administrators",
            value: Some(OsStr::new("bob")),
        }],
        operands: vec![OsStr::new("bob")],
    });
    assert!(groups::manage(Path::new("/"), &mut db, &delegate, 1001, b"staff").is_err());
    assert!(target(&db, "passwd", &delegate, 1001).is_err());
    let lock = Args(bu_opt::Parsed {
        options: vec![bu_opt::OptionValue {
            name: "delete",
            value: None,
        }],
        operands: vec![],
    });
    assert!(passwords::change(Path::new("/"), &mut db, &lock, 1001, b"ann").is_err());
    assert_eq!(db.passwords[0][1], b"!");
}

const STEP: &str = "BU_SHADOW_KILL_STEP";
const ROOT: &str = "BU_SHADOW_KILL_ROOT";
const USERS: &[u8] = b"ann:x:1:10::/:/bin/sh\nbob:x:2:10::/:/bin/sh\ncat:x:3:10::/:/bin/sh\n";
/// The reader accepts a last record without its newline, and an undone edit
/// must not add one.
const TABLES: [(&str, u32, &[u8]); 4] = [
    ("passwd", 0o644, USERS),
    (
        "shadow",
        0o600,
        b"ann:!:1::::::\nbob:!:1::::::\ncat:!:1::::::",
    ),
    ("group", 0o644, b"staff:x:10:\nteam:x:11:\nwheel:x:12:"),
    ("gshadow", 0o600, b"staff:!::\nteam:!::\nwheel:!::"),
];

fn edited(old: &Db, group: bool) -> Db {
    let mut db = old.clone();
    if group {
        db.groups = decode(b"staff:x:10:\nnext:x:11:\nnew:x:13:\n", "group").unwrap();
        db.secrets = Some(decode(b"staff:!::\nnext:!::\nnew:!::\n", "gshadow").unwrap());
    } else {
        let rows = b"ann:x:1:10::/:/bin/sh\nnext:x:2:10::/:/bin/sh\nnew:x:4:10::/:/bin/sh\n";
        db.users = decode(rows, "passwd").unwrap();
        db.passwords = decode(b"ann:!:1::::::\nnext:!:1::::::\nnew:!:1::::::\n", "shadow").unwrap();
    }
    db
}

/// One vigr session adds bob to wheel in both files. The new gshadow starts with
/// the bytes of the old one, whose last record has no final newline.
fn joined(old: &Db) -> Db {
    let mut db = old.clone();
    db.groups[2][3] = b"bob".to_vec();
    db.secrets.as_mut().unwrap()[2][3] = b"bob".to_vec();
    db
}

/// The writer that `publish_and_die` starts. A normal run passes without it.
#[test]
fn a_writer_that_kills_itself() {
    let (Some(root), Ok(plan)) = (std::env::var_os(ROOT), std::env::var(STEP)) else {
        return;
    };
    ac::without_flushes();
    let (pair, stop) = plan.split_once(' ').unwrap();
    let (root, stop) = (PathBuf::from(root), stop.parse::<usize>().unwrap());
    let old = snapshot(&root).unwrap();
    let new = match pair {
        "joined" => joined(&old),
        _ => edited(&old, pair == "group"),
    };
    let mut at = 0;
    let mut step = |_: &'static str| {
        if at == stop {
            bu_sys::signal::kill(std::process::id() as i32, 9).unwrap();
            // The test runner has two threads, and this one must not go on.
            loop {
                std::thread::park()
            }
        }
        at += 1;
        Ok(())
    };
    guarded(&root, &old, |_| {
        publish_at(&root, &old, &new, &mut step)?;
        Ok(step("end").map_err(ioerr)?)
    })
    .unwrap()
}

/// Publish an edit that adds, deletes, and renames entries, from a process
/// that kills itself at one step. True means that it finished before that.
fn publish_and_die(root: &Path, group: bool, stop: usize) -> bool {
    use std::{os::unix::process::ExitStatusExt, process::Command};
    let pair = if group { "group" } else { "passwd" };
    // The cleaner holds the output pipe until it has finished.
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "commands::tests::a_writer_that_kills_itself"])
        .env(ROOT, root)
        .env(STEP, format!("{pair} {stop}"))
        .output()
        .unwrap();
    assert!(
        child.status.success() || child.status.signal() == Some(9),
        "{pair}, step {stop}: {child:?}"
    );
    child.status.success()
}

fn tree(label: &str, gshadow: bool) -> PathBuf {
    // These tests lose processes, and no test can lose the power.
    ac::without_flushes();
    let root = crate::tests::scratch(label);
    let etc = root.join("etc");
    let mode = |n| std::os::unix::fs::PermissionsExt::from_mode(n);
    fs::create_dir_all(&etc).unwrap();
    fs::set_permissions(&etc, mode(0o755)).unwrap();
    for (name, bits, data) in TABLES {
        if gshadow || name != "gshadow" {
            fs::write(etc.join(name), data).unwrap();
            fs::set_permissions(etc.join(name), mode(bits)).unwrap();
        }
    }
    root
}

/// What is in etc beside the databases and the old ones that each edit keeps.
fn names(root: &Path) -> Vec<String> {
    let database = |name: &str| TABLES.iter().any(|t| t.0 == name);
    fs::read_dir(root.join("etc"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != ".pwd.lock" && !database(name.trim_end_matches('-')))
        .collect()
}

fn original(root: &Path) -> bool {
    TABLES
        .iter()
        .all(|(name, _, data)| fs::read(root.join("etc").join(name)).unwrap() == *data)
}

/// The cleaner of a killed writer leaves both files old or both new.
#[test]
fn a_killed_publication_leaves_a_whole_pair() {
    for pair in ["passwd", "group", "first gshadow"] {
        let mut outcomes = Vec::new();
        for stop in 0.. {
            let root = tree("killed", pair != "first gshadow");
            let mut old = Db::load(&root).unwrap();
            let group = pair != "passwd";
            let new = edited(&old, group);
            let finished = publish_and_die(&root, group, stop);
            let now = Db::load(&root).unwrap();
            if now.secrets.is_some() {
                groups::protected(&mut old);
            }
            assert!(now == old || now == new, "{pair}, step {stop}");
            assert!(
                now == new || pair == "first gshadow" || original(&root),
                "{pair}, step {stop}: other bytes"
            );
            assert!(names(&root).is_empty(), "{pair}, step {stop}");
            if finished {
                for (name, _, data) in TABLES {
                    let kept = fs::read(root.join("etc").join(format!("{name}-"))).ok();
                    let mirror = pair == "first gshadow" && name == "gshadow";
                    let wanted = group == name.starts_with('g');
                    assert!(mirror || kept.as_deref() == wanted.then_some(data), "{pair}, {name}-");
                }
            }
            outcomes.push(now == new);
            fs::remove_dir_all(&root).unwrap();
            if finished {
                break;
            }
        }
        // Each rename and sync is a step. Only the rename that ends the commit
        // keeps the edit: the step after it, the end, and a run without a kill.
        assert!(outcomes.len() > 20, "{pair}: {outcomes:?}");
        assert!(outcomes.is_sorted(), "{pair}: {outcomes:?}");
        assert_eq!(
            outcomes.iter().filter(|new| **new).count(),
            3,
            "{pair}: {outcomes:?}"
        );
    }
}

/// A directory in place of a staged file makes the cleaner fail. The next
/// account command then starts from the original files.
#[test]
fn a_failed_rollback_is_left_to_the_next_writer() {
    for (group, blocked) in [(true, "passwd+"), (false, "gshadow+")] {
        let mut mixed = 0;
        for stop in 0.. {
            let root = tree("blocked", true);
            let blocked = root.join("etc").join(blocked);
            fs::create_dir(&blocked).unwrap();
            let finished = publish_and_die(&root, group, stop);
            let private = names(&root)
                .into_iter()
                .find(|name| name.starts_with(".account-edit-"));
            let old = Db::load(&root).unwrap();
            if !original(&root) && old != edited(&old, group) {
                mixed += 1;
                let private = root.join("etc").join(private.expect("no recovery state"));
                for (name, _, data) in TABLES {
                    let saved = fs::read(private.join(format!("original-{name}"))).unwrap();
                    assert_eq!(saved, data, "step {stop}, {name}");
                }
                fs::remove_dir(&blocked).unwrap();
                if mixed == 1 {
                    // A look without the lock never shows such a mixture.
                    assert!(peek(&root).unwrap() == snapshot(&root).unwrap());
                } else if stop % 2 == 0 {
                    snapshot(&root).unwrap();
                } else {
                    let a = Args(bu_opt::Parsed {
                        options: vec![],
                        operands: vec![],
                    });
                    // Not a valid name, so that only the undo changes a file.
                    crate::run("chage", &a, &root, b"-", false).unwrap_err();
                }
                assert!(original(&root), "step {stop}");
                assert!(names(&root).is_empty(), "step {stop}");
            }
            fs::remove_dir_all(&root).unwrap();
            if finished {
                break;
            }
        }
        assert!(mixed > 2, "{mixed}");
    }
}

const COMMAND: &str = "BU_SHADOW_COMMAND";

/// The whole command that `command` starts. A normal run passes without it.
#[test]
fn a_command_in_its_own_process() {
    let (Some(root), Ok(line)) = (std::env::var_os(ROOT), std::env::var(COMMAND)) else {
        return;
    };
    ac::without_flushes();
    let mut words = line.split(' ').map(OsString::from);
    let tool = words.next().unwrap().into_string().unwrap();
    let mut argv = vec![tool.clone().into(), "-R".into(), root];
    argv.extend(words);
    assert_eq!(crate::main(&tool, "0.0.0", argv.into_iter()), ExitCode::SUCCESS);
}

/// Run an account command, with an editor that leaves the file as it is.
fn attempt(root: &Path, line: &str) -> std::process::Output {
    std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "commands::tests::a_command_in_its_own_process"])
        .env(ROOT, root)
        .env(COMMAND, line)
        .env("VISUAL", "true")
        .output()
        .unwrap()
}

/// What a conversion says that fails. Its cleaner takes a lock of this process, so
/// it cannot start beside the threads of other tests.
fn refused(root: &Path, line: &str) -> String {
    let done = attempt(root, line);
    assert!(!done.status.success(), "{line}: {done:?}");
    String::from_utf8([done.stdout, done.stderr].concat()).unwrap()
}

/// Run an account command with SOURCE_DATE_EPOCH at day 2 and `input` on stdin.
fn pinned(root: &Path, line: &str, input: &[u8]) -> std::process::Output {
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "commands::tests::a_command_in_its_own_process"])
        .env(ROOT, root)
        .env(COMMAND, line)
        .env("SOURCE_DATE_EPOCH", "172800")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

/// A password that is in passwd(5) moves to the line that pwck adds, with the
/// aging of login.defs(5). A lock that another program holds comes before any
/// question.
#[test]
fn pwck_moves_a_password_to_the_line_that_it_adds() {
    let root = tree("pwck-add", true);
    let file = |name: &str| root.join("etc").join(name);
    let mut text = fs::read_to_string(file("passwd")).unwrap();
    let shadow = fs::read_to_string(file("shadow")).unwrap();
    text += "new:secret:7:0::/:\n";
    fs::write(file("passwd"), &text).unwrap();
    fs::write(file("login.defs"), "PASS_MAX_DAYS 90\n").unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o644);
    fs::set_permissions(file("login.defs"), mode).unwrap();
    fs::write(file("shadow.lock"), "1").unwrap();
    let held = pinned(&root, "pwck -q", b"y\n");
    assert!(!String::from_utf8_lossy(&held.stdout).contains("add user"));
    fs::remove_file(file("shadow.lock")).unwrap();
    let done = pinned(&root, "pwck -q", b"y\n");
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(said.contains("add user 'new' in /etc/shadow? pwck: the files"), "{said}");
    let now = |name| fs::read_to_string(file(name)).unwrap();
    assert_eq!(now("passwd"), text.replace("new:secret:", "new:x:"));
    assert_eq!(now("shadow"), format!("{shadow}\nnew:secret:2::90::::\n"));
    assert_eq!((now("passwd-"), now("shadow-")), (text, shadow));
    fs::remove_dir_all(&root).unwrap();
}

/// pwck -s keeps an entry of NIS and what is behind it in shadow too, where the
/// original sorts all of it. A home that is a file, or a shell that is a directory,
/// is as wrong as one that is not there.
#[test]
fn pwck_sorts_up_to_an_entry_of_nis_and_looks_at_kinds() {
    let root = tree("pwck-nis", true);
    let file = |name: &str| root.join("etc").join(name);
    let now = |name| fs::read_to_string(file(name)).unwrap();
    let user = |name: &str, id| format!("{name}:x:{id}:10::/etc/passwd:/etc\n");
    fs::write(file("passwd"), [user("c", 3), user("b", 2), user("a", 1)].concat()).unwrap();
    fs::write(file("shadow"), "c:!:1::::::\nb:!:1::::::\n+\na:!:1::::::\n").unwrap();
    assert!(pinned(&root, "pwck -s", b"").status.success());
    assert_eq!(now("passwd"), [user("a", 1), user("b", 2), user("c", 3)].concat());
    assert_eq!(now("shadow"), "b:!:1::::::\nc:!:1::::::\n+\na:!:1::::::\n");
    let said = pinned(&root, "pwck -r", b"");
    let text = String::from_utf8_lossy(&said.stdout);
    assert!(!said.status.success(), "{text}");
    for what in ["directory '/etc/passwd' is not a directory", "program '/etc' is a directory"] {
        assert!(text.contains(&format!("user 'a': {what}\n")), "{text}");
    }
    assert!(pinned(&root, "pwck -q -r", b"").status.success());
    fs::remove_dir_all(&root).unwrap();
}

/// SOURCE_DATE_EPOCH pins the change day only for a real user ID of 0, so a
/// caller who is not root cannot move the aging of a password with it. The options
/// of passwd that set no password leave the day alone.
#[test]
fn only_root_pins_the_change_day() {
    let real = bu_sys::user_ids().0;
    let root = tree("pinned", false);
    for (line, input) in [
        ("chpasswd -c SHA512 -s 1000", &b"ann:password1\n"[..]),
        ("passwd -l ann", b""),
        ("passwd -u ann", b""),
        ("passwd -d bob", b""),
    ] {
        let before = ac::today();
        let done = pinned(&root, line, input);
        let after = ac::today();
        assert!(done.status.success(), "{line}: {done:?}");
        let user = if line.starts_with("chpasswd") {
            "ann"
        } else {
            &line[10..]
        };
        let shadow = fs::read(root.join("etc/shadow")).unwrap();
        let row = shadow
            .split(|b| *b == b'\n')
            .find(|r| r.starts_with(format!("{user}:").as_bytes()))
            .unwrap();
        let day = parse::id(row.split(|b| *b == b':').nth(2).unwrap()).unwrap();
        if line.starts_with("passwd -d") {
            assert_eq!(day, 1, "{line}");
        } else if real == 0 {
            assert_eq!(day, 2, "{line}");
        } else {
            assert!(day == before || day == after, "{line}: day {day}");
        }
    }
    fs::remove_dir_all(&root).unwrap();
}

fn command(root: &Path, line: &str) {
    let done = attempt(root, line);
    assert!(done.status.success(), "{line}: {done:?}");
}

/// Kill a publication at each step, with a cleaner that cannot undo it. `then`
/// gets the writer, not yet reaped, and its private directory, whenever the
/// journal is pending. Returns how often.
fn lost(
    label: &str,
    group: bool,
    then: impl FnMut(usize, &Path, &mut std::process::Child, &Path),
) -> usize {
    let pair = if group { "group" } else { "passwd" };
    lost_from(label, pair, |_| (), then)
}

/// The same, from files that `prepare` changes in etc first.
fn lost_from(
    label: &str,
    pair: &str,
    prepare: impl Fn(&Path),
    mut then: impl FnMut(usize, &Path, &mut std::process::Child, &Path),
) -> usize {
    let mut pending = 0;
    for stop in 0.. {
        let root = tree(label, true);
        let etc = root.join("etc");
        prepare(&etc);
        let blocked = etc.join(if pair == "passwd" {
            "gshadow+"
        } else {
            "passwd+"
        });
        fs::create_dir(&blocked).unwrap();
        let mut writer = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "commands::tests::a_writer_that_kills_itself"])
            .env(ROOT, &root)
            .env(STEP, format!("{pair} {stop}"))
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        // The output ends when the writer and its cleaner have both exited.
        io::copy(writer.stdout.as_mut().unwrap(), &mut io::sink()).unwrap();
        fs::remove_dir(&blocked).unwrap();
        let private = names(&root)
            .into_iter()
            .find(|name| name.starts_with(".account-edit-"))
            .map(|name| etc.join(name));
        if let Some(private) = private {
            if private.join("publishing").exists() {
                then(pending, &root, &mut writer, &private);
                pending += 1;
            }
        }
        let finished = writer.wait().unwrap().success();
        fs::remove_dir_all(&root).unwrap();
        if finished {
            break;
        }
    }
    pending
}

/// The shadow file after `chage -M 30 ann`.
fn limited(shadow: &[u8]) -> Vec<u8> {
    let text = std::str::from_utf8(shadow).unwrap();
    assert!(text.starts_with("ann:!:1::::::\n"), "{text}");
    text.replacen("ann:!:1::::::", "ann:!:1::30::::", 1).into()
}

/// A process ID cannot tell whether a journal is pending. The dead writer may
/// not be reaped yet, and a live process may have its number.
#[test]
fn a_change_after_a_lost_edit_survives_the_undo() {
    for group in [true, false] {
        let pending = lost("later", group, |n, root, writer, private| {
            let state = ["not reaped", "gone", "alive"][n % 3];
            if state != "not reaped" {
                writer.wait().unwrap();
            }
            if state == "alive" {
                // The four locks are links to this file.
                let live = std::process::id();
                fs::write(private.join("pid"), format!("{live}\n")).unwrap();
                let name = format!(".account-edit-{live}");
                fs::rename(private, private.with_file_name(name)).unwrap();
            }
            command(root, "chage -M 30 ann");
            writer.wait().unwrap();
            command(root, "vipw");
            for (name, _, data) in TABLES {
                let mut want = data.to_vec();
                if name == "shadow" {
                    want = limited(data);
                    want.push(b'\n');
                }
                let now = fs::read(root.join("etc").join(name)).unwrap();
                assert!(
                    now == want,
                    "group {group}, {state}, {name}: {}",
                    String::from_utf8_lossy(&now)
                );
            }
            assert!(names(root).is_empty(), "group {group}, {state}");
        });
        assert!(pending >= 3, "{pending}");
    }
}

/// The boot-time merge of factory accounts publishes without a journal. It
/// must undo a lost edit first. Otherwise a later undo takes its accounts for
/// those of the lost edit, or finds other contents than it expects.
#[test]
fn a_factory_merge_after_a_lost_edit_keeps_every_account() {
    // With `next` there already, the merge writes what the lost edit would have.
    let same = [
        (
            "passwd",
            "ann:x:1:10::/:/bin/sh\nnext:x:2:10::/:/bin/sh\n",
            "new:x:4:10::/:/bin/sh\n",
        ),
        (
            "shadow",
            "ann:!:1::::::\nnext:!:1::::::\n",
            "new:!:1::::::\n",
        ),
    ];
    let users = std::str::from_utf8(TABLES[0].2).unwrap();
    let other = [
        ("passwd", users, "svc:x:5:10::/:/bin/sh\n"),
        (
            "shadow",
            "ann:!:1::::::\nbob:!:1::::::\ncat:!:1::::::\n",
            "svc:!:1::::::\n",
        ),
    ];
    for files in [same, other] {
        let prepare = |etc: &Path| {
            for (name, before, _) in files {
                fs::write(etc.join(name), before).unwrap()
            }
        };
        let pending = lost_from("factory", "passwd", prepare, |n, root, writer, _| {
            writer.wait().unwrap();
            let factory = root.join("usr/share/factory/etc");
            fs::create_dir_all(&factory).unwrap();
            for (name, _, row) in files {
                fs::write(factory.join(name), row).unwrap();
            }
            ac::reconcile_system(root, &mut || Ok(())).unwrap();
            command(root, "vipw");
            for (name, before, row) in files {
                let now = fs::read_to_string(root.join("etc").join(name)).unwrap();
                assert_eq!(now, format!("{before}{row}"), "{n}, {name}");
            }
            assert!(names(root).is_empty(), "{n}");
        });
        assert!(pending > 10, "{pending}");
    }
}

/// An editor that ignores the locks can still change a file of the set. The
/// undo then leaves the files alone, and the next writers name the conflict.
#[test]
fn a_conflict_keeps_the_journal_and_the_original_files() {
    let pending = lost("conflict", false, |n, root, writer, private| {
        writer.wait().unwrap();
        let file = |name: &str| root.join("etc").join(name);
        let passwd = fs::read(file("passwd")).unwrap();
        fs::write(file("shadow"), b"hand:!:1::::::\n").unwrap();
        for tool in ["chage -M 30 ann", "vipw"] {
            let done = attempt(root, tool);
            let error = String::from_utf8_lossy(&done.stderr);
            assert!(!done.status.success(), "{n}, {tool}");
            assert!(
                error.contains("shadow changed after a lost edit")
                    && error.contains(private.to_str().unwrap()),
                "{n}, {tool}: {error}"
            );
        }
        assert!(ac::reconcile_system(root, &mut || Ok(())).is_err(), "{n}");
        assert_eq!(
            fs::read(file("shadow")).unwrap(),
            b"hand:!:1::::::\n",
            "{n}"
        );
        assert!(fs::read(file("passwd")).unwrap() == passwd, "{n}");
        assert!(private.join("publishing").exists(), "{n}");
        for (name, _, data) in TABLES {
            let saved = fs::read(private.join(format!("original-{name}"))).unwrap();
            assert_eq!(saved, data, "{n}, {name}");
        }
        // The administrator puts the saved file back, and the undo finishes.
        fs::copy(private.join("original-shadow"), file("shadow")).unwrap();
        command(root, "vipw");
        assert!(original(root), "{n}");
        assert!(names(root).is_empty(), "{n}");
    });
    assert!(pending > 10, "{pending}");
}

/// A lost edit gives a user's subordinate IDs back with the account, wherever
/// it stopped, and a commit keeps them all away.
#[test]
fn a_lost_edit_covers_the_subordinate_ids() {
    let none = &mut ac::journal::no_hook;
    let ids = b"ann:100000:65536\nbob:165536:65536\n".to_vec();
    for (step, commit) in (0..=4).map(|step| (step, false)).chain([(4, true)]) {
        let root = tree("ranges-lost", true);
        let file = |name: &str| root.join("etc").join(name);
        for name in ["subuid", "subgid"] {
            fs::write(file(name), &ids).unwrap();
            let mode = std::os::unix::fs::PermissionsExt::from_mode(0o644);
            fs::set_permissions(file(name), mode).unwrap();
        }
        let old = Db::load(&root).unwrap();
        let mut new = edited(&old, false);
        for name in ["subuid", "subgid"] {
            let left = b"ann:100000:65536\n".to_vec();
            new.subids.insert(name, (ids.clone(), left));
        }
        let writes = new.writes(&root, &old).unwrap();
        assert_eq!(writes.len(), 4);
        ac::journal::open(&root, none).unwrap();
        ac::journal::begin(&root, &writes, none).unwrap();
        for (name, _, bytes, _) in &writes[..step] {
            fs::write(file(name), bytes).unwrap();
        }
        if commit {
            ac::journal::commit(&root, none).unwrap();
        }
        ac::journal::reclaim(&root, none).unwrap();
        for (name, _, now, before) in &writes {
            let want = if commit { now } else { before };
            assert!(fs::read(file(name)).unwrap() == *want, "{step}, {name}");
        }
        let left: Vec<_> = names(&root).into_iter().filter(|name| !name.starts_with("sub")).collect();
        assert!(left.is_empty(), "{step}: {left:?}");
        fs::remove_dir_all(&root).unwrap();
    }
}

/// A home moves before the databases change. A writer that is lost in between, or
/// before the commit, leaves an account whose home is where it says.
#[test]
fn a_lost_edit_gives_a_home_its_old_place_again() {
    let none = &mut ac::journal::no_hook;
    let steps = ["said", "moved", "begun", "published", "committed"];
    for (at, step) in steps.into_iter().enumerate() {
        let root = tree("moved", true);
        let (from, to) = (root.join("home/ann"), root.join("srv/ann"));
        fs::create_dir_all(from.join("inner")).unwrap();
        fs::create_dir(root.join("srv")).unwrap();
        let old = Db::load(&root).unwrap();
        let writes = edited(&old, false).writes(&root, &old).unwrap();
        ac::journal::open(&root, none).unwrap();
        if step == "said" {
            ac::journal::moving(&root, &from, &to).unwrap();
        } else {
            let mut made = ac::Made::default();
            made.move_home(&root, from.clone(), to.clone()).unwrap();
            // A lost process does not undo it itself.
            std::mem::forget(made);
        }
        if at > 1 {
            ac::journal::begin(&root, &writes, none).unwrap();
        }
        if at > 2 {
            ac::replace_set(&root, &writes, &mut || Ok(())).unwrap();
        }
        if at > 3 {
            ac::journal::commit(&root, none).unwrap();
        }
        ac::journal::reclaim(&root, none).unwrap();
        let committed = step == "committed";
        assert_eq!((from.join("inner").exists(), to.join("inner").exists()), (!committed, committed), "{step}");
        assert_eq!(original(&root), !committed, "{step}");
        assert!(names(&root).is_empty(), "{step}");
        fs::remove_dir_all(&root).unwrap();
    }
}

/// As for a home that is a mount point, the reason alone would not say what it is about.
#[test]
fn a_home_that_cannot_move_is_named_with_its_new_place() {
    let root = tree("unmoved", true);
    let (from, to) = (root.join("home/ann"), root.join("srv/ann"));
    for dir in [&from, &to.join("inner")] {
        fs::create_dir_all(dir).unwrap();
    }
    ac::journal::open(&root, &mut ac::journal::no_hook).unwrap();
    let why = ac::Made::default().move_home(&root, from.clone(), to.clone()).unwrap_err();
    let named = format!("cannot rename directory {} to {}: ", from.display(), to.display());
    assert!(why.starts_with(named.as_bytes()), "{why:?}");
    fs::remove_dir_all(&root).unwrap();
}

/// The locks of subuid and subgid are for an edit of those files alone, and their
/// staged files belong to whoever has the lock.
#[test]
fn the_lock_of_a_file_of_subordinate_ids_stops_an_edit_of_it() {
    let root = tree("ranges-lock", true);
    let file = |name: &str| root.join("etc").join(name);
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o644);
    fs::write(file("subgid"), "ann:100000:65536\n").unwrap();
    fs::set_permissions(file("subgid"), mode).unwrap();
    // Process 1 always runs.
    fs::write(file("subgid.lock"), "1").unwrap();
    fs::write(file("subgid+"), "theirs").unwrap();
    command(&root, "usermod -c x ann");
    for line in ["usermod -w 200000-200009 ann", "userdel ann"] {
        let done = attempt(&root, line);
        let said = String::from_utf8_lossy(&done.stderr);
        assert!(said.contains("subgid; try again later."), "{line}: {said}");
        assert!(file("subgid+").exists() && !file("shadow.lock").exists(), "{line}");
    }
    let users = fs::read(file("passwd")).unwrap();
    fs::remove_file(file("subgid.lock")).unwrap();
    command(&root, "userdel ann");
    assert_eq!(fs::read(file("passwd-")).unwrap(), users);
    assert_eq!(fs::read(file("subgid-")).unwrap(), b"ann:100000:65536\n");
    assert!(!file("subgid.lock").exists() && !file("subgid+").exists());
    fs::remove_dir_all(&root).unwrap();
}

/// An edit that does not change subuid or subgid does not read them either.
#[test]
fn other_edits_leave_the_subordinate_ids_alone() {
    let root = tree("ranges-mode", true);
    fs::write(root.join("etc/subuid"), "ann:100000:65536\n").unwrap();
    let mode = std::os::unix::fs::PermissionsExt::from_mode(0o600);
    fs::set_permissions(root.join("etc/subuid"), mode).unwrap();
    command(&root, "groupadd new");
    fs::remove_dir_all(&root).unwrap();
}

/// A command that another program's lock stops leaves that program's new files.
#[test]
fn a_refused_command_leaves_the_staged_files_of_another() {
    let root = tree("staged", true);
    let file = |name: &str| root.join("etc").join(name);
    // Process 1 always runs.
    fs::write(file("passwd.lock"), "1").unwrap();
    let staged = ["passwd+", "shadow+", "group+", "gshadow+", "subuid+", "subgid+"];
    for name in staged {
        fs::write(file(name), "theirs").unwrap();
    }
    // Nobody locks this one, so not even a command that succeeds takes its name.
    fs::create_dir_all(file("default")).unwrap();
    fs::write(file("default/useradd+"), "theirs").unwrap();
    let staged = [&staged[..], &["default/useradd+"]].concat();
    for (line, works) in [
        ("groupadd new", false),
        ("userdel ann", false),
        ("chage -M 30 ann", false),
        ("grpck -s", false),
        ("passwd -l ann", false),
        ("useradd -D -g no", false),
        ("useradd -D -b /srv", true),
    ] {
        assert_eq!(attempt(&root, line).status.success(), works, "{line}");
        for name in &staged {
            assert!(file(name).exists(), "{line} removed {name}");
        }
    }
    fs::remove_dir_all(&root).unwrap();
}

/// Where a writer of passwd and shadow stopped.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stopped {
    /// Some copies are whole and one is not, and no database is replaced.
    Copying,
    /// The copies and the new contents are whole, and no database is replaced.
    Copied,
    Half,
    /// The same, for the `joined` edit of gshadow and group.
    Joined,
    Whole,
    Committed,
    /// The release has deleted some of the copies.
    Released,
}

/// The state that a lost writer leaves, with the files that recovery must give.
fn stopped(label: &str, at: Stopped) -> (PathBuf, Vec<Vec<u8>>) {
    use Stopped::*;
    let none = &mut ac::journal::no_hook;
    let root = tree(label, true);
    let etc = root.join("etc");
    let old = Db::load(&root).unwrap();
    let new = match at {
        Joined => joined(&old),
        _ => edited(&old, false),
    };
    let writes = new.writes(&root, &old).unwrap();
    let private = ac::journal::open(&root, none).unwrap();
    ac::journal::begin(&root, &writes, none).unwrap();
    let replaced = match at {
        Copying | Copied => 0,
        Half | Joined => 1,
        Whole | Committed | Released => 2,
    };
    for (name, _, bytes, _) in &writes[..replaced] {
        fs::write(etc.join(name), bytes).unwrap();
    }
    if matches!(at, Copying | Copied) {
        fs::rename(private.join("publishing"), private.join("editing")).unwrap();
    }
    if at == Copying {
        for (name, ..) in &writes {
            fs::remove_file(private.join(format!("replacement-{name}"))).unwrap();
        }
        fs::write(private.join("editing"), b"").unwrap();
        fs::remove_file(private.join("original-passwd")).unwrap();
        fs::rename(private.join("original-group"), private.join("saving")).unwrap();
        fs::write(private.join("saving"), b"staff:").unwrap();
    }
    if matches!(at, Committed | Released) {
        ac::journal::commit(&root, none).unwrap();
    }
    if at == Released {
        fs::remove_file(etc.join("group.lock")).unwrap();
        fs::remove_file(private.join("original-shadow")).unwrap();
    }
    if matches!(at, Committed | Released) {
        (root.clone(), databases(&root))
    } else {
        (root, TABLES.map(|(_, _, data)| data.to_vec()).into())
    }
}

fn databases(root: &Path) -> Vec<Vec<u8>> {
    TABLES
        .iter()
        .map(|(name, ..)| fs::read(root.join("etc").join(name)).unwrap())
        .collect()
}

/// Return EIO from one step, or from that step and each one after it.
fn failing<'a>(
    stop: usize,
    lasting: bool,
    at: &'a mut usize,
    failed: &'a mut std::collections::BTreeSet<&'static str>,
) -> impl FnMut(&'static str) -> io::Result<()> + 'a {
    move |step| {
        *at += 1;
        if *at == stop || lasting && *at > stop {
            failed.insert(step);
            return Err(io::Error::from_raw_os_error(5));
        }
        Ok(())
    }
}

/// After a failure, the databases are right, or the four originals are still
/// saved and the journal still says so.
fn recoverable(root: &Path, want: &[Vec<u8>], context: &str) {
    if databases(root) == want {
        return;
    }
    let private = names(root)
        .into_iter()
        .find(|name| name.starts_with(".account-edit-"));
    let private = private.unwrap_or_else(|| panic!("{context}: the saved copies are lost"));
    let private = root.join("etc").join(private);
    assert!(private.join("publishing").exists(), "{context}");
    for (name, _, data) in TABLES {
        let saved = fs::read(private.join(format!("original-{name}"))).unwrap();
        assert!(saved == data, "{context}: saved {name}");
    }
}

/// Fails each step of recovery and release, once and from there on. The lookup
/// of the writer's PID file is one of them.
#[test]
fn an_error_at_any_step_of_recovery_loses_nothing() {
    use Stopped::*;
    let mut failed = std::collections::BTreeSet::new();
    let mut lost = Vec::new();
    for state in [Copying, Copied, Half, Committed, Released] {
        for lasting in [false, true] {
            for stop in 1.. {
                let (root, want) = stopped("error", state);
                let context = format!("{state:?}, step {stop}, lasting {lasting}");
                let mut at = 0;
                let done =
                    ac::journal::reclaim(&root, &mut failing(stop, lasting, &mut at, &mut failed));
                let finished = at < stop;
                let check = std::panic::catch_unwind(|| {
                    if finished {
                        done.unwrap();
                    } else {
                        recoverable(&root, &want, &context);
                        let why = done.expect_err(&context);
                        assert!(why.text().unwrap().contains("etc/.account-edit-"), "{context}: {why:?}");
                        ac::journal::reclaim(&root, &mut ac::journal::no_hook).unwrap();
                    }
                    assert!(databases(&root) == want, "{context}");
                    assert!(names(&root).is_empty(), "{context}: {:?}", names(&root));
                });
                if check.is_err() {
                    lost.push(context);
                }
                fs::remove_dir_all(&root).unwrap();
                if finished {
                    break;
                }
            }
        }
    }
    assert!(lost.is_empty(), "{} of the steps: {lost:#?}", lost.len());
    let kinds = [
        "list", "look up", "publish", "read", "rename", "sync", "unlink",
    ];
    assert_eq!(failed.into_iter().collect::<Vec<_>>(), kinds);
}

/// A commit that cannot read the files back does not keep the set, and it
/// leaves the files and the journal as they are.
#[test]
fn an_error_at_any_step_of_the_commit_loses_nothing() {
    for lasting in [false, true] {
        for stop in 1.. {
            let (root, original) = stopped("commit", Stopped::Whole);
            let new = databases(&root);
            let (mut at, mut failed) = (0, Default::default());
            let done =
                ac::journal::commit(&root, &mut failing(stop, lasting, &mut at, &mut failed));
            let finished = at < stop;
            assert_eq!(done.is_ok(), finished, "step {stop}");
            assert!(databases(&root) == new, "step {stop}");
            ac::journal::reclaim(&root, &mut ac::journal::no_hook).unwrap();
            // The last step follows the rename that decides the commit.
            let now = databases(&root);
            assert!(now == new || now == original && !finished, "step {stop}");
            assert!(names(&root).is_empty(), "step {stop}");
            fs::remove_dir_all(&root).unwrap();
            if finished {
                break;
            }
        }
    }
}

/// Each path under `dir`, with the bytes of the files.
fn contents(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(contents(&path));
            found.push((path, Vec::new()));
        } else if !path.ends_with(".pwd.lock") {
            let bytes = fs::read(&path).unwrap();
            found.push((path, bytes));
        }
    }
    found.sort();
    found
}

/// Recovery refuses a state that it cannot account for, and leaves it alone.
#[test]
fn an_unexpected_state_is_refused_and_left_as_it_is() {
    type Change = fn(&Path, &Path);
    let changes: [(&str, Stopped, Change); 18] = [
        ("a lock is gone", Stopped::Half, |etc, _| {
            fs::remove_file(etc.join("group.lock")).unwrap()
        }),
        ("every lock is gone", Stopped::Half, |etc, _| {
            for name in ["passwd", "shadow", "group", "gshadow"] {
                fs::remove_file(etc.join(format!("{name}.lock"))).unwrap()
            }
        }),
        ("the PID file is gone", Stopped::Half, |_, private| {
            fs::remove_file(private.join("pid")).unwrap()
        }),
        ("the journal is gone", Stopped::Half, |_, private| {
            fs::remove_file(private.join("publishing")).unwrap()
        }),
        ("a saved copy is gone", Stopped::Half, |_, private| {
            fs::remove_file(private.join("original-shadow")).unwrap()
        }),
        ("the new contents are gone", Stopped::Half, |_, private| {
            fs::remove_file(private.join("replacement-shadow")).unwrap()
        }),
        ("a file of the set changed", Stopped::Half, |etc, _| {
            fs::write(etc.join("passwd"), b"hand:x:9:10::/:/bin/sh\n").unwrap()
        }),
        ("another file changed", Stopped::Half, |etc, _| {
            fs::write(etc.join("group"), b"staff:x:10:\n").unwrap()
        }),
        ("a file is gone", Stopped::Half, |etc, _| {
            fs::remove_file(etc.join("gshadow")).unwrap()
        }),
        ("a change after the copies", Stopped::Copying, |etc, _| {
            fs::write(etc.join("shadow"), b"hand:!:1::::::\n").unwrap()
        }),
        (
            "a lock went during the copying",
            Stopped::Copying,
            |etc, _| fs::remove_file(etc.join("group.lock")).unwrap(),
        ),
        ("the first copy is gone", Stopped::Copying, |_, private| {
            fs::remove_file(private.join("original-shadow")).unwrap()
        }),
        (
            "no state file, and no edit published",
            Stopped::Copied,
            |_, private| fs::remove_file(private.join("editing")).unwrap(),
        ),
        ("the last copy is gone", Stopped::Copied, |_, private| {
            fs::remove_file(private.join("original-passwd")).unwrap()
        }),
        (
            "one of the new contents is gone",
            Stopped::Copied,
            |_, private| fs::remove_file(private.join("replacement-passwd")).unwrap(),
        ),
        ("a saved copy is cut short", Stopped::Half, |_, private| {
            fs::write(private.join("original-shadow"), b"ann:!").unwrap()
        }),
        ("two state files", Stopped::Half, |_, private| {
            fs::write(private.join("settled"), b"").unwrap()
        }),
        (
            "a whole set and no PID file",
            Stopped::Whole,
            |_, private| fs::remove_file(private.join("pid")).unwrap(),
        ),
    ];
    let mut wrong = Vec::new();
    for (what, state, change) in changes {
        let (root, _) = stopped("refused", state);
        let etc = root.join("etc");
        let private = etc.join(format!(".account-edit-{}", std::process::id()));
        change(&etc, &private);
        let before = contents(&etc);
        for tool in ["chage -M 30 ann", "vipw"] {
            let done = attempt(&root, tool);
            let error = String::from_utf8_lossy(&done.stderr);
            if done.status.success()
                || !error.contains(private.to_str().unwrap())
                || contents(&etc) != before
            {
                wrong.push(format!("{what}, {tool}"));
            }
        }
        fs::remove_dir_all(&root).unwrap();
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// An editor that ignores the locks can change a file before the commit.
#[test]
fn a_commit_refuses_files_that_do_not_read_back() {
    let (root, _) = stopped("unread", Stopped::Whole);
    let etc = root.join("etc");
    fs::write(etc.join("passwd"), b"hand:x:9:10::/:/bin/sh\n").unwrap();
    let before = contents(&etc);
    assert!(ac::journal::commit(&root, &mut ac::journal::no_hook).is_err());
    assert!(ac::journal::reclaim(&root, &mut ac::journal::no_hook).is_err());
    assert!(contents(&etc) == before);
    fs::remove_dir_all(&root).unwrap();
}

/// Recovery when its nth lookup says once that the file is absent. True in the
/// second place means that it did not get that far.
fn missed(root: &Path, nth: usize) -> (ac::Result<()>, bool) {
    let mut at = 0;
    let done = ac::journal::reclaim(root, &mut |step| {
        at += usize::from(step == "look up");
        if step == "look up" && at == nth {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(())
    });
    (done, at < nth)
}

/// The writer is killed, its cleaner cannot undo the edit, and then
/// `publishing` is deleted, or its lookup returns ENOENT.
#[test]
fn a_published_file_without_the_marker_is_refused() {
    let mut wrong = Vec::new();
    let mut half = 0;
    lost_from(
        "marker",
        "joined",
        |_| (),
        |n, root, writer, private| {
            writer.wait().unwrap();
            let etc = root.join("etc");
            let named = private.to_str().unwrap();
            let replaced = !original(root);
            half += usize::from(replaced && fs::read(etc.join("group")).unwrap() == TABLES[2].2);
            let mut before = contents(&etc);
            let listed = fs::read(private.join("publishing")).unwrap();
            assert!(listed.starts_with(b"original-shadow "), "{listed:?}");
            // Lookups of the private directory, the twelve possible files, and
            // the state file.
            let (done, _) = missed(root, 14);
            if !done.is_err_and(|why| why.text().unwrap().contains(named)) || contents(&etc) != before {
                wrong.push(format!("{n}, ENOENT"));
                return;
            }
            fs::remove_file(private.join("publishing")).unwrap();
            before.retain(|(path, _)| !path.ends_with("publishing"));
            let mut refused = |before: &[_], tool| {
                let done = attempt(root, tool);
                let error = String::from_utf8_lossy(&done.stderr);
                let kept = contents(&etc) == before;
                if done.status.success() || !error.contains(named) || !kept {
                    wrong.push(format!("{n}, {tool}"));
                    return false;
                }
                true
            };
            if !refused(&before, "chage -l ann") || !refused(&before, "vigr") {
                return;
            }
            // The administrator puts the saved files back. The journal is still
            // not whole, so the directory and the locks go by hand too.
            for name in ["gshadow", "group"] {
                let saved = fs::read(private.join(format!("original-{name}"))).unwrap();
                fs::write(etc.join(name), saved).unwrap();
            }
            if !refused(&contents(&etc), "chage -l ann") {
                return;
            }
            fs::rename(private, root.join("kept")).unwrap();
            for name in ["passwd", "shadow", "group", "gshadow"] {
                fs::remove_file(etc.join(format!("{name}.lock"))).unwrap();
            }
            command(root, "chage -l ann");
            assert!(original(root) && names(root).is_empty(), "{n}");
        },
    );
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(half > 0);
}

/// The state file and both new contents are deleted by hand, and
/// the old gshadow is the start of the published one.
#[test]
fn a_published_file_with_only_the_originals_left_is_refused() {
    let mut wrong = Vec::new();
    let mut half = 0;
    lost_from(
        "originals",
        "joined",
        |_| (),
        |n, root, writer, private| {
            writer.wait().unwrap();
            let etc = root.join("etc");
            let changed = |t: &(&str, u32, &[u8])| fs::read(etc.join(t.0)).unwrap() != t.2;
            if !changed(&TABLES[3]) || changed(&TABLES[2]) {
                return;
            }
            half += 1;
            for name in ["publishing", "replacement-group", "replacement-gshadow"] {
                fs::remove_file(private.join(name)).unwrap();
            }
            let before = contents(&etc);
            for tool in ["chage -l ann", "vigr"] {
                let done = attempt(root, tool);
                let error = String::from_utf8_lossy(&done.stderr);
                if done.status.success()
                    || !error.contains(private.to_str().unwrap())
                    || contents(&etc) != before
                {
                    wrong.push(format!("{n}, {tool}"));
                    return;
                }
            }
        },
    );
    assert!(wrong.is_empty(), "{} of {half}: {wrong:#?}", wrong.len());
    assert!(half > 0);
}

/// Remove each combination of the files in the journal of a pending set. The
/// files and what is left of the journal stay as they are.
#[test]
fn a_journal_without_some_of_its_files_is_refused() {
    let mut wrong = Vec::new();
    for replaced in [true, false] {
        let mut laid = None;
        for set in 1.. {
            let root = laid
                .take()
                .unwrap_or_else(|| stopped("subset", Stopped::Joined).0);
            let etc = root.join("etc");
            if !replaced {
                fs::write(etc.join("gshadow"), TABLES[3].2).unwrap();
            }
            let private = etc.join(format!(".account-edit-{}", std::process::id()));
            let aside = root.join("aside");
            fs::create_dir_all(&aside).unwrap();
            let mut files: Vec<_> = fs::read_dir(&private)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            files.sort();
            assert_eq!(files.len(), 8, "{files:?}");
            // Without any file there is no journal to keep.
            if set == (1 << files.len()) - 1 {
                fs::remove_dir_all(&root).unwrap();
                break;
            }
            let gone: Vec<_> = (0..files.len())
                .filter(|i| set >> i & 1 == 1)
                .map(|i| &files[i])
                .collect();
            for name in &gone {
                fs::rename(private.join(name), aside.join(name)).unwrap();
            }
            let before = contents(&etc);
            let done = ac::journal::reclaim(&root, &mut ac::journal::no_hook);
            let named = done.is_err_and(|why| why.text().unwrap().contains(private.to_str().unwrap()));
            if named && contents(&etc) == before {
                for name in &gone {
                    fs::rename(aside.join(name), private.join(name)).unwrap();
                }
                laid = Some(root);
            } else {
                wrong.push(format!("replaced {replaced}, without {gone:?}"));
                fs::remove_dir_all(&root).unwrap();
            }
        }
    }
    assert!(wrong.is_empty(), "{} not refused: {wrong:#?}", wrong.len());
}

/// Each lookup of recovery says once that a file is absent, for each state.
#[test]
fn a_file_that_a_lookup_misses_loses_nothing() {
    use Stopped::*;
    let mut lost = Vec::new();
    for state in [Copied, Half, Joined, Committed] {
        for nth in 1.. {
            let (root, want) = stopped("missed", state);
            let (_, finished) = missed(&root, nth);
            let context = format!("{state:?}, lookup {nth}");
            if std::panic::catch_unwind(|| recoverable(&root, &want, &context)).is_err() {
                lost.push(context);
            }
            fs::remove_dir_all(&root).unwrap();
            if finished {
                break;
            }
        }
    }
    assert!(lost.is_empty(), "{lost:#?}");
}

#[test]
fn batch_cost_and_opaque_bytes() {
    let root = tree("batch-cost", false);
    for (cmd, data) in [
        (
            "newusers",
            &b"ann:abcdefgh\xff:1:10:note\xfe:/:/bin/sh\n"[..],
        ),
        ("chgpasswd", b"staff:abcdefgh\xff\n"),
    ] {
        let result = pinned(&root, cmd, data);
        assert!(result.status.success(), "{cmd} {result:?}");
    }
    let db = snapshot(&root).unwrap();
    assert_eq!(db.users[0][4], b"note\xfe");
    let group = &db.secrets.as_ref().unwrap()[0][1];
    // The login.defs of an offline tree has a say in newusers, and this tree has none.
    assert!(db.passwords[0][1].starts_with(b"$6$rounds=500000$"));
    for field in [&db.passwords[0][1], group] {
        passwords::verify(field, &Secret(b"abcdefgh\xff".to_vec())).unwrap();
    }
    assert_ne!(group, &db.passwords[0][1]);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn roundtrip_without_a_previous_private_table() {
    let root = tree("roundtrip", true);
    for (tool, file, original) in [
        ("pw", "passwd", &b"ann:!:1:10:opaque\xff:/:/bin/sh\n"[..]),
        ("grp", "group", &b"staff:!:10:ann\n"[..]),
    ] {
        let plain = root.join("etc").join(file);
        let protected = root
            .join("etc")
            .join(if tool == "pw" { "shadow" } else { "gshadow" });
        fs::write(&plain, original).unwrap();
        fs::remove_file(&protected).unwrap();
        for action in ["conv", "unconv"] {
            let result = attempt(&root, &format!("{tool}{action}"));
            assert!(result.status.success(), "{result:?}");
            assert_eq!(protected.exists(), action == "conv");
        }
        assert_eq!(fs::read(plain).unwrap(), original);
    }
    fs::remove_dir_all(root).unwrap();
}

/// A home that cannot be made takes back the ones before it.
#[test]
fn a_failed_home_changes_no_account() {
    let root = tree("batch-homes", false);
    let lines = b"one:abcdefgh:::One:/one:/bin/sh\ntwo:abcdefgh:::Two:/no/two:/bin/sh\n";
    let result = pinned(&root, "newusers", lines);
    assert!(!result.status.success(), "{result:?}");
    assert!(!root.join("one").exists());
    let db = snapshot(&root).unwrap();
    assert!(lookup(&db.passwords, b"one").is_err());
    // A directory that is there will do, also at the end of a link, which
    // leads below the image, and nothing else.
    fs::write(root.join("file"), b"kept").unwrap();
    fs::create_dir(root.join("two")).unwrap();
    for (link, to) in [
        ("link", "/nowhere"),
        ("outside", "/usr"),
        ("inside", "/two"),
    ] {
        std::os::unix::fs::symlink(to, root.join(link)).unwrap();
    }
    let homes = [("file", false), ("link", false), ("outside", false)];
    let homes = homes.into_iter().chain([("inside", true), ("two", true)]);
    for (home, fine) in homes {
        let lines = format!("two:abcdefgh:::Two:/{home}:/bin/sh\n");
        let result = pinned(&root, "newusers", lines.as_bytes());
        assert_eq!(result.status.success(), fine, "{home}: {result:?}");
        let db = snapshot(&root).unwrap();
        assert_eq!(lookup(&db.passwords, b"two").is_ok(), fine, "{home}");
    }
    assert_eq!(fs::read(root.join("file")).unwrap(), b"kept");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn system_accounts_of_newusers_age_like_the_others() {
    let root = tree("system-age", false);
    fs::write(root.join("etc/login.defs"), b"PASS_MAX_DAYS 90\n").unwrap();
    let result = pinned(&root, "newusers -r", b"service::::Service:/:/bin/sh\n");
    assert!(result.status.success(), "{result:?}");
    let db = snapshot(&root).unwrap();
    // As in the original. useradd -r gives its accounts no days.
    assert_eq!(db.passwords[lookup(&db.passwords, b"service").unwrap()][4], b"90");
    fs::remove_dir_all(root).unwrap();
}

/// The files here lack user 1 and group 1, which this system has: another source of accounts.
#[test]
fn newusers_gives_no_user_id_that_another_source_has() {
    let root = tree("other-source", false);
    let input = root.join("input");
    let add = |line: &str| {
        fs::write(&input, line).unwrap();
        let mut db = snapshot(&root).unwrap();
        db.users.clear();
        db.groups.clear();
        db.others = crate::others::Others::of(Path::new("/"));
        let args = Args(bu_opt::Parsed { options: vec![], operands: vec![input.as_os_str()] });
        batch::users(&root, &mut db, &args).map(|_| (db.users, db.groups))
    };
    assert!(add("kim:x:1::::/bin/sh\n").is_err_and(|why| why.kind == Kind::IdTaken));
    // The group is there already, so the account joins it, and no second one gets its ID.
    let (users, groups) = add("kim:x:4000000001:1:::/bin/sh\n").ok().unwrap();
    assert_eq!((&users[0][3][..], groups.len()), (&b"1"[..], 0));
    fs::remove_dir_all(root).unwrap();
}

/// No copy of shadow stays, so nothing goes while a line that cannot move would
/// take a password with it.
#[test]
fn pwunconv_loses_no_password() {
    let root = tree("unconv-damaged", true);
    let file = |name: &str| root.join("etc").join(name);
    let ann = "ann:x:1:10::/:/bin/sh\n";
    for (passwd, shadow, why) in [
        (ann, "ann:secret:1:x:::::\n", "/etc/shadow has a damaged line of 'ann'"),
        (ann, "ann:secret:1\n", "/etc/shadow has a damaged line of 'ann'"),
        (ann, "ann:!:1::::::\nann:secret:1::::::\n", "/etc/shadow has a damaged line of 'ann'"),
        ("ann:x:one:10::/:/bin/sh\n", "ann:secret:1::::::\n", "/etc/passwd has a damaged line of 'ann'"),
    ] {
        fs::write(file("passwd"), passwd).unwrap();
        fs::write(file("shadow"), shadow).unwrap();
        let said = refused(&root, "pwunconv");
        assert!(said.contains(why), "{said}");
        assert_eq!(fs::read_to_string(file("passwd")).unwrap(), passwd);
        assert_eq!(fs::read_to_string(file("shadow")).unwrap(), shadow);
    }
    // A line that belongs to no entry of passwd, or to a password that is there, goes.
    fs::write(file("passwd"), "ann:own:1:10::/:/bin/sh\n").unwrap();
    fs::write(file("shadow"), "ann:secret:1:x:::::\ngone:!:1:x:::::\n").unwrap();
    convert::run(&root, "pwunconv", true).unwrap();
    assert_eq!(fs::read_to_string(file("passwd")).unwrap(), "ann:own:1:10::/:/bin/sh\n");
    assert!(!file("shadow").exists());
    fs::remove_dir_all(root).unwrap();
}

/// Without the password or the lock the account would be open to everybody for good.
#[test]
fn pwconv_keeps_what_shadow_has_behind_an_empty_field() {
    let root = tree("kept", false);
    let passwd = "ann::1:10::/:/bin/sh\nbob::2:10::/:/bin/sh\ncat::3:10::/:/bin/sh\n";
    let shadow = "ann:$6$a$b:5::::::\nbob:!:5::::::\ncat:*:5::::::\n";
    fs::write(root.join("etc/passwd"), passwd).unwrap();
    fs::write(root.join("etc/shadow"), shadow).unwrap();
    convert::run(&root, "pwconv", true).unwrap();
    assert_eq!(fs::read_to_string(root.join("etc/shadow")).unwrap(), shadow);
    let now = fs::read_to_string(root.join("etc/passwd")).unwrap();
    assert_eq!(now, passwd.replace("::1:", ":x:1:").replace("::2:", ":x:2:").replace("::3:", ":x:3:"));
    fs::remove_dir_all(root).unwrap();
}

/// pwconv makes shadow first, and pwunconv removes it last. A login works when one
/// of them stops between its two files, and the command can be repeated.
#[test]
fn a_login_finds_a_password_in_the_middle_of_a_conversion() {
    let root = tree("half-conv", true);
    let file = |name: &str| root.join("etc").join(name);
    let passwd = "ann:secret:1:10::/:/bin/sh\nbob:x:2:10::/:/bin/sh\ncat::3:10::/:/bin/sh\n\
                  dan:own:4:10::/:/bin/sh\n";
    fs::write(file("passwd"), passwd).unwrap();
    fs::write(file("shadow"), "ann:old:1:::::5:\nbob:hash:1::::::\ncat:hash:1::::::\n").unwrap();
    let password = |name: &str| {
        let db = ac::Database::read_for_login(&root).unwrap();
        assert!(db.account(name).is_some(), "{name}");
        let shadow = db.shadow(name).unwrap();
        (String::from_utf8(shadow.fields[1].to_vec()).unwrap(), shadow.expire)
    };
    let all = || ["ann", "bob", "cat", "dan"].map(password);
    let whole = [("secret", Some(5)), ("hash", None), ("hash", None), ("own", None)];
    assert_eq!(all(), whole.map(|(field, expire)| (field.to_string(), expire)));
    // A folder where the copy of the old passwd goes stops pwconv behind shadow.
    fs::write(file("passwd"), passwd.replace("bob:x:", "bob:hash:")).unwrap();
    fs::remove_file(file("shadow")).unwrap();
    fs::create_dir(file("passwd-")).unwrap();
    assert!(refused(&root, "pwconv").contains("cannot update /etc/passwd"));
    assert!(file("shadow").exists());
    assert_eq!(all().map(|(field, _)| field), ["secret", "hash", "", "own"]);
    fs::remove_dir(file("passwd-")).unwrap();
    convert::run(&root, "pwconv", true).unwrap();
    assert!(fs::read_to_string(file("passwd")).unwrap().starts_with("ann:x:"));
    assert_eq!(all().map(|(field, _)| field), ["secret", "hash", "", "own"]);
    fs::remove_dir_all(root).unwrap();
}

/// Without shadow and gshadow, a login still finds the password, and the user's
/// groups. A damaged line stays, and a user of two lines stops the conversion.
#[test]
fn a_login_finds_a_password_after_pwunconv() {
    let root = tree("live-unconv", true);
    let file = |name: &str| root.join("etc").join(name);
    fs::write(file("shadow"), "ann:secret:1::::::\n").unwrap();
    fs::write(file("gshadow"), "ann:$1$a::\nstaff:!::ann\n").unwrap();
    fs::write(file("group"), "ann:x:10:\nstaff:x:50:ann\n").unwrap();
    fs::write(file("passwd"), "ann:x:1:10::/:/bin/sh\njunk\nbob:x:2:10::/:/bin/sh\n").unwrap();
    for tool in ["pwunconv", "grpunconv"] {
        convert::run(&root, tool, true).unwrap();
    }
    let public = fs::read_to_string(file("passwd")).unwrap();
    assert!(public.starts_with("ann:secret:1:") && public.contains("\njunk\n"), "{public}");
    assert!(!file("shadow").exists() && !file("gshadow").exists());
    let db = ac::Database::read_for_login(&root).unwrap();
    assert_eq!(db.shadow("ann").unwrap().fields[1], b"secret");
    assert_eq!(db.shadow("bob").unwrap().fields[1], b"x");
    assert_eq!(db.account("ann").unwrap().groups, [10, 50]);
    // The hash in group stops no edit of the groups' members or of another group.
    fs::write(file("shadow"), "ann:secret:1::::::\nbob:!:1::::::\n").unwrap();
    fs::write(file("passwd"), "ann:x:1:10::/:/bin/sh\nbob:x:2:10::/:/bin/sh\n").unwrap();
    for name in ["shadow", "gshadow"] {
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o600);
        let _ = fs::set_permissions(file(name), mode);
    }
    command(&root, "groupadd new");
    assert!(fs::read_to_string(file("group")).unwrap().starts_with("ann:$1$a:10:\n"));
    fs::remove_file(file("shadow")).unwrap();
    fs::write(file("passwd"), format!("{public}ann:x:3:10:::\n")).unwrap();
    assert!(refused(&root, "pwconv").contains("more than one line of 'ann'"));
    assert!(!file("shadow").exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn accounts_without_shadow_can_change() {
    let root = tree("offline-unconv", true);
    convert::run(&root, "pwunconv", false).unwrap();
    // The accounts can still be changed, and the file of the days is not made.
    let mut db = Db::load(&root).unwrap();
    let old = db.clone();
    let user = db.users[0][0].clone();
    let at = db.password(&user, |_| unreachable!()).unwrap();
    db.passwords[at][1] = b"!new".to_vec();
    guarded(&root, &old, |_| publish(&root, &old, &db)).unwrap();
    let passwd = fs::read(root.join("etc/passwd")).unwrap();
    assert!(passwd.starts_with(&[&user[..], b":!new:"].concat()));
    assert!(!root.join("etc/shadow").exists());
    fs::remove_dir_all(root).unwrap();
}

/// The minimum age holds a password that is current, and no other.
#[test]
fn a_password_that_has_to_be_changed_can_be() {
    let today = ac::today();
    let hash = String::from_utf8(own_hash(b"Old-word-1").unwrap()).unwrap();
    for (last, min, max, inactive, taken) in [
        (today - 5, "20", "99999", "", false),
        (today - 5, "20", "3", "", true),
        (today - 5, "0", "3", "1", false),
        (0, "20", "99999", "", true),
        (today + 40, "0", "99999", "", true),
    ] {
        let line = format!("ann:{hash}:{last}:{min}:{max}:7:{inactive}::");
        let row: Row = line.split(':').map(|field| field.as_bytes().to_vec()).collect();
        let mut answers = [&b"Old-word-1"[..], b"New-word-2", b"New-word-2"].into_iter();
        let new = passwords::own(&row, true, &own_hash, &mut passwords::aloud, &mut |_| Ok(Secret(answers.next().unwrap().to_vec())));
        assert_eq!(new.is_ok(), taken, "{last} {min} {max}");
    }
}
