use super::*;
use std::os::unix::{ffi::OsStringExt, fs::PermissionsExt};

/// A name for a folder of this run in the build's own `tmp`, where one that a
/// killed run leaves is in nobody's way. The test program is two folders below.
pub(crate) fn scratch(label: &str) -> PathBuf {
    let program = std::env::current_exe().unwrap();
    let base = match program.ancestors().nth(3) {
        Some(build) => build.join("tmp"),
        None => std::env::temp_dir(),
    };
    fs::create_dir_all(&base).unwrap();
    base.join(format!("test-{label}-{}", std::process::id()))
}

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap()
    }
}
impl Fixture {
    fn new(label: &str) -> Self {
        let root = scratch(label);
        fs::create_dir(&root).unwrap();
        let f = Self(root);
        for dir in ["etc", "home", "bin"] {
            let p = f.0.join(dir);
            fs::create_dir(&p).unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
        }
        f.put("passwd", "a:x:1000:1000::/home/a:/bin/bsh\n");
        f.put("group", "a:x:1000:\n");
        f.put("shadow", "a:!:1:0:99999:7:::\n");
        f.put("shells", "/bin/bsh\n");
        fs::write(f.0.join("bin/bsh"), b"").unwrap();
        f
    }
    fn put(&self, n: &str, s: &str) {
        let p = self.0.join("etc").join(n);
        fs::write(&p, s).unwrap();
        fs::set_permissions(
            p,
            fs::Permissions::from_mode(if n == "shadow" { 0o600 } else { 0o644 }),
        )
        .unwrap();
    }
    fn cmd(&self, t: &str, argv: &[&[u8]]) -> Result<()> {
        let v: Vec<_> = argv
            .iter()
            .map(|x| OsString::from_vec(x.to_vec()))
            .collect();
        let args = Args(bu_opt::getopt_native(options::options(t).1, &v).unwrap());
        run(t, &args, &self.0, argv.last().unwrap(), false)
    }
}
#[test]
fn byte_comment() {
    let f = Fixture::new("comment");
    f.cmd("useradd", &[b"-c", b"Jos\xe9", b"jose"]).unwrap();
    assert!(fs::read(f.0.join("etc/passwd")).unwrap().contains(&0xe9));
    let db = ac::Database::read_for_login(&f.0).unwrap();
    assert!(db.account("a").is_some() && db.shadow("a").is_some());
    let factory = f.0.join("usr/share/factory/etc");
    fs::create_dir_all(&factory).unwrap();
    let system = b"svc:x:101:1000::/:/bin/bsh\n";
    fs::write(factory.join("passwd"), system).unwrap();
    ac::reconcile_system(&f.0, &mut || Ok(())).unwrap();
    let bytes = fs::read(f.0.join("etc/passwd")).unwrap();
    assert!(bytes.ends_with(system));
    let row = bytes
        .split(|&b| b == b'\n')
        .find(|r| r.starts_with(b"jose:"))
        .unwrap();
    assert_eq!(parse::Passwd::parse(row).unwrap().fields[4], b"Jos\xe9");
}

#[test]
fn late_write() {
    let f = Fixture::new("write");
    let shadow = f.0.join("etc/shadow");
    let before = fs::read(&shadow).unwrap();
    fs::create_dir(f.0.join("etc/passwd+")).unwrap();
    assert!(f.cmd("usermod", &[b"-l", b"renamed", b"a"]).is_err());
    assert_eq!(fs::read(shadow).unwrap(), before);
    assert!(!f.0.join("etc/shadow+").exists());
}

#[test]
fn unrelated_rows() {
    let f = Fixture::new("unrelated");
    f.put(
        "shadow",
        &"a:!:1:0:99999:7:::\nother:$5$salt$HASH:1:0:99999:7:::\n".replace("HASH", &"A".repeat(43)),
    );
    f.put("group", "a:x:1000:\nstaff:x:1100:absent\n");
    f.cmd("useradd", &[b"new"]).unwrap();
    assert!(f.cmd("useradd", &[b"absent"]).is_err());
    assert!(fs::read_to_string(f.0.join("etc/shadow"))
        .unwrap()
        .contains("other:$5$"));
    f.cmd("groupdel", &[b"staff"]).unwrap();
}

/// An edit writes back every other line as it was: hashes of methods that
/// nothing here can check, and lines that are no records.
#[test]
fn other_lines_keep_their_bytes() {
    let f = Fixture::new("bytes");
    let others = "y:$y$j9T$salt$hash:20000:0:99999:7:::\nweird line\n\
                  b:$2b$05$abcdefghij:1:0:99999:7::20000:9\nBig.Name:*:::::::\n";
    let users = "y:x:1001:1000::/home/y:/bin/bsh\n+::::::\n\
                 b:x:1001:1000:,,,::\nBig.Name:x:1003:1000::/:/bin/bsh\n";
    let own = "a:!:1:0:99999:7:::\n";
    f.put("shadow", &format!("{own}{others}"));
    f.put(
        "passwd",
        &format!("a:x:1000:1000::/home/a:/bin/bsh\n{users}"),
    );
    let shadow = f.0.join("etc/shadow");
    fs::set_permissions(&shadow, fs::Permissions::from_mode(0o640)).unwrap();
    f.cmd("usermod", &[b"-e", b"20001", b"-c", b"A", b"a"])
        .unwrap();
    assert_eq!(
        fs::read_to_string(&shadow).unwrap(),
        format!("a:!:1:0:99999:7::20001:\n{others}")
    );
    assert_eq!(
        fs::read_to_string(f.0.join("etc/passwd")).unwrap(),
        format!("a:x:1000:1000:A:/home/a:/bin/bsh\n{users}")
    );
    let mode = fs::metadata(&shadow).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    // The line behind a record that goes stays in its place.
    f.cmd("userdel", &[b"y"]).unwrap();
    f.cmd("usermod", &[b"-l", b"z", b"a"]).unwrap();
    let left = others.replace("y:$y$j9T$salt$hash:20000:0:99999:7:::\n", "");
    assert_eq!(fs::read_to_string(&shadow).unwrap(), format!("{left}z:!:1:0:99999:7::20001:\n"));
}

/// login.defs(5) takes -1, no limit, for an aging key it does not set, so
/// the new shadow row leaves those fields empty, as the reference does.
#[test]
fn unset_aging_keys_stay_empty() {
    let f = Fixture::new("aging");
    f.cmd("useradd", &[b"b"]).unwrap();
    fs::write(f.0.join("etc/login.defs"), b"PASS_MAX_DAYS 90\n").unwrap();
    f.cmd("useradd", &[b"c"]).unwrap();
    let shadow = fs::read(f.0.join("etc/shadow")).unwrap();
    let aging = |user: &[u8]| {
        let row = shadow
            .split(|b| *b == b'\n')
            .find(|r| r.starts_with(user))
            .unwrap();
        row.split(|b| *b == b':')
            .skip(3)
            .take(3)
            .map(<[u8]>::to_vec)
            .collect::<Vec<_>>()
    };
    assert_eq!(aging(b"b:"), [&b""[..], b"", b""]);
    assert_eq!(aging(b"c:"), [&b""[..], b"90", b""]);
}

/// The values of strtol(3), of which -1 is no limit. What is no number is none
/// either, and the entry stays one that can be read.
#[test]
fn aging_values() {
    let f = Fixture::new("values");
    let c = edit::Defaults::load(&f.0).unwrap();
    assert_eq!(c.days("PASS_MAX_DAYS"), b"");
    for (value, days) in [
        ("-1", ""),
        ("0", "0"),
        ("0x10", "16"),
        ("010", "8"),
        ("+5", "5"),
        ("08", ""),
        ("+-5", ""),
        ("-2", ""),
        ("none", ""),
        ("99999999999", ""),
    ] {
        f.put("login.defs", &format!("PASS_MAX_DAYS {value}\n"));
        let c = edit::Defaults::load(&f.0).unwrap();
        assert_eq!(c.days("PASS_MAX_DAYS"), days.as_bytes(), "{value}");
    }
    f.cmd("useradd", &[b"-K", b"PASS_MAX_DAYS=-1", b"b"])
        .unwrap();
    let shadow = fs::read(f.0.join("etc/shadow")).unwrap();
    assert!(shadow.ends_with(b"::::::\n"), "{}", shown(&shadow));
}

/// An empty shell is /bin/sh, so the account still logs in.
#[test]
fn an_empty_shell_keeps_the_account() {
    let f = Fixture::new("shell");
    f.cmd("usermod", &[b"-s", b"", b"-d", b"", b"a"]).unwrap();
    f.cmd("useradd", &[b"-s", b"", b"b"]).unwrap();
    let db = ac::Database::read_for_login(&f.0).unwrap();
    let (a, b) = (db.account("a").unwrap(), db.account("b").unwrap());
    assert_eq!((&a.home[..], &a.shell[..]), ("/", "/bin/sh"));
    assert_eq!((&b.home[..], &b.shell[..]), ("/home/b", "/bin/sh"));
}

/// userdel -r leaves a home that anybody else needs, by whatever name.
#[test]
fn a_home_in_use_stays() {
    let f = Fixture::new("shared");
    let uid = bu_sys::user_ids().1.max(1);
    let home = f.0.join("home/a");
    fs::create_dir(&home).unwrap();
    std::os::unix::fs::symlink("home", f.0.join("people")).unwrap();
    // This leads to the home of the offline tree, not to that of the system.
    std::os::unix::fs::symlink("/home/", f.0.join("root")).unwrap();
    std::os::unix::fs::symlink("../root", f.0.join("bin/up")).unwrap();
    if bu_sys::user_ids().1 == 0 {
        std::os::unix::fs::chown(&home, Some(uid), None).unwrap();
    }
    f.put("shadow", "a:!:1::::::\nb:!:1::::::\n");
    let other = |dir: &str| {
        let own = format!("a:x:{uid}:1000::/home/a:/bin/bsh");
        f.put("passwd", &format!("{own}\nb:x:1:1000::{dir}:/bin/bsh\n"));
        f.cmd("userdel", &[b"-r", b"a"])
    };
    for dir in [
        "/home/a",
        "/home/a/",
        "//home/a",
        "/people/a",
        "/home/a/b",
        "/people/a/b/c",
        "/root/a",
        "/bin/up/a/none",
    ] {
        let why = other(dir).unwrap_err().to_string();
        let place = home.display();
        assert_eq!(why, format!("shared home: user 'b' has a home in {place} too"), "{dir}");
        assert!(home.exists(), "{dir}");
    }
    other("/home/ab").unwrap();
    assert!(!home.exists());
}

/// The accounts of other sources have homes too, and one that cannot be asked takes nothing
/// away from what the others said.
#[test]
fn a_home_of_another_source_stays() {
    let f = Fixture::new("sources");
    let uid = bu_sys::user_ids().1.max(1);
    let home = f.0.join("home/a");
    fs::create_dir(&home).unwrap();
    if bu_sys::user_ids().1 == 0 {
        std::os::unix::fs::chown(&home, Some(uid), None).unwrap();
    }
    let db = Db::default();
    let removal = edit::Removal::find("userdel", &f.0, b"a", b"/home/a", uid).unwrap();
    let place = home.display();
    let user = |name: &str, home: &str| bu_sys::accounts::User {
        name: name.into(),
        uid: uid + 1,
        gid: 1,
        gecos: vec![],
        home: home.into(),
        shell: vec![],
    };
    for (users, unasked, wanted) in [
        (vec![], None, None),
        (vec![user("b", "/home/b")], None, None),
        (vec![user("a", "/home/a")], None, Some(format!("user 'a' has a home in {place} too"))),
        (vec![user("b", "/home/a/b")], Some("down".into()), Some(format!("user 'b' has a home in {place} too"))),
        (vec![], Some("down".into()), Some(format!("another user can have {place} too: down"))),
    ] {
        assert_eq!(removal.shares_home(&db, &f.0, true, &(users, unasked)).unwrap(), wanted.map(raw));
    }
}

/// The root directory stays, even if the account owns it. The account goes.
#[test]
fn the_root_directory_stays() {
    let f = Fixture::new("root");
    let uid = bu_sys::user_ids().1.max(1);
    let owned = bu_sys::user_ids().1 == uid;
    for home in ["", "/", "/home/.."] {
        let rows = format!("a:x:{uid}:1000::{home}:/bin/bsh\nb:x:1:1000::/:/bin/bsh\n");
        f.put("passwd", &rows);
        f.put("shadow", "a:!:1::::::\nb:!:1::::::\n");
        let done = f.cmd("userdel", &[b"-r", b"a"]);
        if home.is_empty() {
            done.unwrap();
        } else {
            let why = done.unwrap_err();
            let status = why.kind.status("userdel");
            let said = why.to_string().ends_with(" is the root directory, not removing");
            assert_eq!((said, status), (owned, 12), "{home}");
        }
        assert!(
            index(&Db::load(&f.0).unwrap().users, b"a").is_none(),
            "{home}"
        );
    }
}

/// An edit that was made without the lock does not undo a later one.
#[test]
fn changed_ranges_are_refused() {
    let f = Fixture::new("ranges");
    f.put("subuid", "a:100000:65536\n");
    let old = Db::load(&f.0).unwrap();
    let mut db = old.clone();
    let args = Args::none();
    edit::add(&mut db, &args, &f.0, b"b").unwrap();
    f.cmd("usermod", &[b"-v", b"300000-300009", b"a"]).unwrap();
    assert_eq!(
        db.writes(&f.0, &old).unwrap_err(),
        "account database changed".into()
    );
}

#[test]
fn system_round_trip() {
    let f = Fixture::new("system");
    f.cmd("useradd", &[b"-r", b"svc"]).unwrap();
    f.cmd("userdel", &[b"svc"]).unwrap();
    assert!(index(&Db::load(&f.0).unwrap().users, b"svc").is_none());
}
#[test]
fn existing_home() {
    let f = Fixture::new("existing");
    fs::create_dir(f.0.join("home/b")).unwrap();
    fs::create_dir(f.0.join("etc/skel")).unwrap();
    fs::write(f.0.join("etc/skel/default"), b"text").unwrap();
    f.cmd("useradd", &[b"-m", b"b"]).unwrap();
    assert!(!f.0.join("home/b/default").exists());
    assert!(index(&Db::load(&f.0).unwrap().users, b"b").is_some());
}
#[test]
fn above_gaps() {
    let f = Fixture::new("gaps");
    f.cmd("useradd", &[b"-u", b"1002", b"z"]).unwrap();
    f.cmd("useradd", &[b"b"]).unwrap();
    f.cmd("groupadd", &[b"team"]).unwrap();
    let db = Db::load(&f.0).unwrap();
    assert_eq!(db.users.last().unwrap()[2], b"1003");
    assert_eq!(db.groups.last().unwrap()[2], b"1004");
}

#[test]
fn move_and_remove() {
    let f = Fixture::new("move");
    let uid = bu_sys::user_ids().1.max(1);
    f.put("passwd", &format!("a:x:{uid}:1000::/home/a:/bin/bsh\n"));
    let home = f.0.join("home/a");
    let mail = f.0.join("var/mail/a");
    fs::create_dir(&home).unwrap();
    fs::write(home.join("kept"), b"contents").unwrap();
    fs::create_dir_all(mail.parent().unwrap()).unwrap();
    fs::write(&mail, b"mail").unwrap();
    if bu_sys::user_ids().1 == 0 {
        for p in [&home, &mail] {
            std::os::unix::fs::chown(p, Some(uid), None).unwrap();
        }
    }
    // A link of the writer above a home is no obstacle.
    std::os::unix::fs::symlink("/home", f.0.join("people")).unwrap();
    f.cmd("usermod", &[b"-d", b"/people/b", b"-m", b"a"])
        .unwrap();
    assert!(!home.exists());
    assert_eq!(fs::read(f.0.join("home/b/kept")).unwrap(), b"contents");
    // A new place whose parent does not exist is a move that fails.
    let failed = f.cmd("usermod", &[b"-d", b"/none/c", b"-m", b"a"]).unwrap_err();
    assert_eq!(failed.kind, Kind::Files);
    assert!(f.0.join("home/b/kept").exists());
    // A home in a place that others can change keeps the account and the mailbox.
    let above = |mode| {
        fs::set_permissions(f.0.join("home"), fs::Permissions::from_mode(mode)).unwrap();
    };
    above(0o777);
    f.cmd("userdel", &[b"-r", b"a"]).unwrap_err();
    assert!(mail.exists() && f.0.join("home/b/kept").exists());
    above(0o755);
    f.cmd("userdel", &[b"-r", b"a"]).unwrap();
    assert!(!mail.exists());
    assert!(!f.0.join("home/b").exists());
}

/// A second account with the user ID 0 can go, root and the last one cannot.
#[test]
fn somebody_stays_root() {
    let f = Fixture::new("toor");
    f.put("passwd", "root:x:0:0::/:/bin/bsh\ntoor:x:0:0::/:/bin/bsh\n");
    f.put("shadow", "root:!:1::::::\ntoor:!:1::::::\n");
    f.cmd("userdel", &[b"-f", b"root"]).unwrap_err();
    f.cmd("userdel", &[b"toor"]).unwrap();
    f.put("passwd", "toor:x:0:0::/:/bin/bsh\n");
    f.put("shadow", "toor:!:1::::::\n");
    f.cmd("userdel", &[b"-f", b"toor"]).unwrap_err();
}

#[test]
fn command_status() {
    let f = Fixture::new("status");
    let cases: &[(&str, &[&[u8]], u8)] = &[
        ("useradd", &[b"a"], 9),
        ("groupadd", &[b"a"], 9),
        ("useradd", &[b"-u", b"1000", b"b"], 4),
        ("groupadd", &[b"-g", b"1000", b"b"], 4),
        ("useradd", &[b"-g", b"missing", b"b"], 6),
        ("useradd", &[b"-u", b"abc", b"b"], 3),
        ("userdel", &[b"missing"], 6),
        ("usermod", &[b"missing"], 6),
        ("groupdel", &[b"missing"], 6),
        ("groupmod", &[b"missing"], 6),
        ("groupdel", &[b"a"], 8),
    ];
    for &(tool, args, status) in cases {
        let error = f.cmd(tool, args).unwrap_err();
        assert_eq!(error.kind.status(tool), status, "{tool}: {error}");
    }
    // An account whose primary group was removed can still be edited.
    f.cmd("groupdel", &[b"-f", b"a"]).unwrap();
    f.cmd("usermod", &[b"-c", b"new", b"a"]).unwrap();
    // The original's statuses for an option that it does not have.
    for (tool, status) in [
        ("grpck", 1),
        ("newgrp", 1),
        ("newusers", 1),
        ("passwd", 6),
        ("pwck", 1),
        ("pwconv", 2),
        ("sg", 1),
        ("useradd", 2),
        ("vipw", 2),
    ] {
        let argv = [tool, "--bogus"].into_iter().map(OsString::from);
        assert_eq!(main(tool, "0.0.0", argv), ExitCode::from(status), "{tool}");
    }
    let argv = ["adduser", "--bogus"].into_iter().map(OsString::from);
    assert_eq!(debian("adduser", "0.0.0", argv), ExitCode::from(51));
}

#[test]
fn every_value_of_an_option_must_be_right() {
    let f = Fixture::new("twice");
    for (tool, args) in [
        ("groupadd", &[&b"-g"[..], b"abc", b"-g", b"923", b"b"][..]),
        ("useradd", &[b"-u", b"x", b"-u", b"2000", b"b"]),
        ("usermod", &[b"-e", b"never", b"-e", b"2030-01-01", b"a"]),
        ("usermod", &[b"-d", b"home", b"-G", b"nosuch", b"nobody"]),
    ] {
        let error = f.cmd(tool, args).unwrap_err();
        assert_eq!(error.kind.status(tool), 3, "{tool}: {error}");
    }
    for args in [&[&b"-aG"[..], b"nosuch", b"-aG", b"a", b"a"][..], &[b"-G", b"nosuch"], &[b"-g", b"nosuch", b"nobody"]] {
        assert_eq!(f.cmd("usermod", args).unwrap_err().kind.status("usermod"), 6);
    }
    f.cmd("groupadd", &[b"-g", b"5", b"-g", b"923", b"b"]).unwrap();
    assert!(fs::read_to_string(f.0.join("etc/group")).unwrap().contains("b:x:923:"));
}

#[test]
fn the_lock_of_another_program_stops_a_change() {
    let f = Fixture::new("held");
    let own = format!("{}", std::process::id());
    // Process 1 always runs. The other number is over the kernel's limit.
    for (tool, args, lock, status) in [
        ("useradd", &[&b"b"[..]][..], "passwd.lock", 1),
        ("useradd", &[b"b"], "gshadow.lock", 10),
        ("usermod", &[b"-c", b"new", b"a"], "shadow.lock", 1),
        ("groupadd", &[b"b"], "group.lock", 10),
    ] {
        for text in ["1", "", "1\n", "junk"] {
            f.put(lock, text);
            let error = f.cmd(tool, args).unwrap_err();
            assert_eq!(error.kind.status(tool), status, "{tool} {text:?}: {error}");
            assert_eq!(fs::read_to_string(f.0.join("etc").join(lock)).unwrap(), text);
        }
        fs::remove_file(f.0.join("etc").join(lock)).unwrap();
        assert_eq!(fs::read(f.0.join("etc/passwd")).unwrap(), b"a:x:1000:1000::/home/a:/bin/bsh\n");
        assert_eq!(fs::read_dir(f.0.join("etc")).unwrap().count(), 5, "{tool} left a file");
    }
    for (name, text) in [("b", "2147483646"), ("c", &own)] {
        f.put("group.lock", text);
        f.cmd("useradd", &[name.as_bytes()]).unwrap();
        assert!(!f.0.join("etc/group.lock").exists());
    }
}

#[test]
fn failed_second_rename_restores_shadow() {
    let f = Fixture::new("rollback");
    let _lock = ac::Lock::acquire_prefix(&f.0).unwrap();
    let shadow = f.0.join("etc/shadow");
    let original = fs::read(&shadow).unwrap();
    let passwd = f.0.join("etc/passwd");
    fs::remove_file(&passwd).unwrap();
    fs::create_dir(passwd).unwrap();
    let writes = [
        ("shadow", 0o600, b"changed".to_vec(), original.clone()),
        ("passwd", 0o644, b"new".to_vec(), vec![]),
    ];
    assert!(ac::replace_set(&f.0, &writes, &mut || Ok(())).is_err());
    assert_eq!(fs::read(shadow).unwrap(), original);
    assert!(!f.0.join("etc/passwd+").exists());
}
