//! The suite runs where files keep no ACL. These cover edits of ACLs that
//! files keep, with results the reference (acl 2.3.2) printed on a filesystem
//! that keeps them, and the usage, help, and version output.
use super::*;
use bu_acl::{Entry, GROUP, USER};

fn acl(entries: &[(u16, u32, u16)]) -> Acl {
    let mut acl = Acl(entries.iter().map(|&(t, i, p)| Entry::new(t, i, p)).collect());
    acl.sort();
    acl
}

fn spec(text: &str, with_perms: bool) -> Vec<SpecEntry> {
    parse_spec(text.as_bytes(), with_perms, true).unwrap()
}

/// setfacl --test's form of an edit's result.
fn result(access: &Acl, default: &Acl, directory: bool, commands: &[Command], flags: &Flags) -> String {
    let (a, d) = edit(access, default, directory, commands, flags);
    let text = |changed: bool, acl: &Acl, prefix| if changed { short_text(acl, prefix, true) } else { "*".to_owned() };
    format!("{},{}", text(&a != access, &a, ""), text(&d != default, &d, "d:"))
}

/// f after `setfacl -m u:4321:rw,g:4322:x f` and `setfacl -m m::r f`.
fn masked_file() -> Acl {
    acl(&[(USER_OBJ, 0, 6), (USER, 4321, 6), (GROUP_OBJ, 0, 4), (GROUP, 4322, 1), (MASK, 0, 4), (OTHER, 0, 0)])
}

/// d after `setfacl -m d:u:4321:rx,g:4323:w d`.
fn directory() -> (Acl, Acl) {
    (
        acl(&[(USER_OBJ, 0, 7), (GROUP_OBJ, 0, 5), (GROUP, 4323, 2), (MASK, 0, 7), (OTHER, 0, 5)]),
        acl(&[(USER_OBJ, 0, 7), (USER, 4321, 5), (GROUP_OBJ, 0, 5), (MASK, 0, 5), (OTHER, 0, 5)]),
    )
}

#[test]
fn edits_recalculate_the_mask() {
    let flags = Flags::default();
    let none = Acl::default();
    let f = masked_file();
    assert_eq!(
        result(&f, &none, false, &[Command::Modify(spec("u:4324:r", true))], &flags),
        "u::rw-,u:4321:rw-,u:4324:r--,g::r--,g:4322:--x,m::rwx,o::---,*"
    );
    assert_eq!(
        result(&f, &none, false, &[Command::Remove(spec("u:4321", false))], &flags),
        "u::rw-,g::r--,g:4322:--x,m::r-x,o::---,*"
    );
    // With no named entry left, the mask stays and follows the owning group.
    assert_eq!(
        result(&f, &none, false, &[Command::Remove(spec("u:4321,g:4322", false))], &flags),
        "u::rw-,g::r--,m::r--,o::---,*"
    );
    assert_eq!(result(&f, &none, false, &[Command::RemoveAll], &flags), "u::rw-,g::r--,o::---,*");
    assert_eq!(
        result(&f, &none, false, &[Command::Modify(spec("u:4324:X", true))], &flags),
        "u::rw-,u:4321:rw-,u:4324:--x,g::r--,g:4322:--x,m::rwx,o::---,*"
    );
}

#[test]
fn default_acls_take_the_base_entries() {
    let flags = Flags::default();
    let (access, default) = directory();
    assert_eq!(result(&access, &default, true, &[Command::RemoveDefault], &flags), "*,");
    let plain = Acl::from_mode(0o755);
    assert_eq!(
        result(&plain, &Acl::default(), true, &[Command::Modify(spec("d:u:4321:rx,g:4323:w", true))], &flags),
        "u::rwx,g::r-x,g:4323:-w-,m::rwx,o::r-x,d:u::rwx,d:u:4321:r-x,d:g::r-x,d:m::r-x,d:o::r-x"
    );
    let file = Acl::from_mode(0o640);
    assert_eq!(
        result(&file, &Acl::default(), false, &[Command::Set(spec("u::rw,g::r,o::r,d:u::r", true))], &flags),
        "u::rw-,g::r--,o::r--,d:u::r--,d:g::r--,d:o::r--"
    );
}

#[test]
fn a_given_mask_stays_unless_asked() {
    let file = Acl::from_mode(0o640);
    let none = Acl::default();
    let modify = [Command::Modify(spec("u:4321:rwx,m::r", true))];
    assert_eq!(result(&file, &none, false, &modify, &Flags::default()), "u::rw-,u:4321:rwx,g::r--,m::r--,o::---,*");
    let force = Flags { force_mask: true, ..Flags::default() };
    assert_eq!(result(&file, &none, false, &modify, &force), "u::rw-,u:4321:rwx,g::r--,m::rwx,o::---,*");
    let no_mask = Flags { no_mask: true, ..Flags::default() };
    let g = Acl::from_mode(0o755);
    assert_eq!(
        result(&g, &none, false, &[Command::Modify(spec("u:5:rwx", true))], &no_mask),
        "u::rwx,u:5:rwx,g::r-x,m::r-x,o::r-x,*"
    );
    // Removing the mask names it, so none comes back and the check fails.
    let (a, _) = edit(&masked_file(), &none, false, &[Command::Remove(spec("m::", false))], &Flags::default());
    assert_eq!(a.check(), Err((bu_acl::Problem::Missing, 4)));
}

fn call(args: &[&str]) -> (u8, String, String) {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let status = run(&args, &mut Io { input: &mut &b""[..], out: &mut out, err: &mut err });
    (status, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

#[test]
fn usage_errors() {
    // bcapture leaves usage text to be written by hand; these are as the
    // reference wrote them, with no word about the option.
    let usage = "Usage: setfacl [-bkndRLP] { -m|-M|-x|-X ... } file ...\nTry `setfacl --help' for more information.\n";
    for args in [&[][..], &["-m"], &["f"], &["--test"], &["-m", "u:4321:r"], &["--bogus"], &["-q"], &["--test", "--set"]] {
        assert_eq!(call(args), (2, String::new(), usage.to_owned()), "{args:?}");
    }
}

#[test]
fn help_and_version() {
    let (status, out, _) = call(&["--help"]);
    assert_eq!(status, 0);
    assert!(out.starts_with("setfacl (Wonderland) "));
    assert!(out.contains("      --test              test mode (ACLs are not modified)\n"));
    for spelling in ["-v", "--version"] {
        let (status, out, _) = call(&[spelling]);
        assert_eq!(status, 0);
        assert!(out.starts_with("setfacl (Wonderland) "), "{spelling}");
    }
}

/// A scratch directory, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("setfacl-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        // -P follows no link anywhere in a path, and macOS keeps its
        // temporary directory under one.
        let dir = fs::canonicalize(&dir).unwrap();
        // The backups below name files by this path unescaped.
        assert!(dir.as_os_str().as_bytes().iter().all(|&b| b > b' ' && b != b'\\'), "{dir:?}");
        Scratch(dir)
    }
    fn file(&self, name: &str, mode: u32) -> PathBuf {
        let path = self.0.join(name);
        fs::write(&path, b"").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        path
    }
    fn path(&self, name: &str) -> String {
        self.0.join(name).to_str().unwrap().to_owned()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

#[test]
fn writes_the_bits_can_hold_change_the_mode() {
    // The suite's set-minimal and modify-minimal cases record only a silent
    // success; these check what they write.
    let s = Scratch::new("write");
    let g = s.file("g", 0o755);
    let f = s.file("f", 0o640);
    assert_eq!(call(&["--set", "u::r,g::-,o::-", &s.path("g")]), (0, String::new(), String::new()));
    assert_eq!(mode(&g), 0o400);
    assert_eq!(call(&["-m", "u::rwx,g::rwx,o::rwx", &s.path("f")]), (0, String::new(), String::new()));
    assert_eq!(mode(&f), 0o777);
}

#[test]
fn a_physical_restore_passes_over_links() {
    let s = Scratch::new("physical");
    let target = s.file("target", 0o600);
    std::os::unix::fs::symlink(&target, s.0.join("link")).unwrap();
    let backup = format!("# file: {}\nuser::rw-\ngroup::r--\nother::r--\n", s.path("link"));
    fs::write(s.0.join("backup"), backup).unwrap();
    assert_eq!(call(&["-P", &format!("--restore={}", s.path("backup"))]), (0, String::new(), String::new()));
    assert_eq!(mode(&target), 0o600);
    // Without -P the link is followed, as for an operand.
    assert_eq!(call(&[&format!("--restore={}", s.path("backup"))]), (0, String::new(), String::new()));
    assert_eq!(mode(&target), 0o644);
}

#[test]
fn a_physical_restore_follows_no_link_in_a_path() {
    // The backup's saved/ was replaced by a link to other/: with -P, its
    // block for saved/report must not change other/report.
    let s = Scratch::new("parent");
    fs::create_dir(s.0.join("other")).unwrap();
    let report = s.file("other/report", 0o600);
    std::os::unix::fs::symlink(s.0.join("other"), s.0.join("saved")).unwrap();
    let backup = format!("# file: {}\nuser::rw-\ngroup::r--\nother::---\n", s.path("saved/report"));
    fs::write(s.0.join("backup"), backup).unwrap();
    for test in [true, false] {
        let mut args = vec!["-P".to_owned(), format!("--restore={}", s.path("backup"))];
        if test {
            args.insert(0, "--test".to_owned());
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        assert_eq!(call(&args), (0, String::new(), String::new()), "{args:?}");
        assert_eq!(mode(&report), 0o600);
    }
    // A path with no link in it is restored.
    let backup = format!("# file: {}\nuser::rw-\ngroup::r--\nother::---\n", s.path("other/report"));
    fs::write(s.0.join("backup"), backup).unwrap();
    assert_eq!(call(&["-P", &format!("--restore={}", s.path("backup"))]), (0, String::new(), String::new()));
    assert_eq!(mode(&report), 0o640);
}

#[test]
fn a_refused_default_acl_leaves_the_mode() {
    // The access ACL is one the mode can hold, so it is written first, with
    // chmod; where the filesystem then refuses the default ACL, the
    // directory gets its mode back.
    let s = Scratch::new("default");
    let d = s.0.join("d");
    fs::create_dir(&d).unwrap();
    fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).unwrap();
    let backup = format!(
        "# file: {}\nuser::rwx\ngroup::r-x\nother::---\ndefault:user::rwx\ndefault:user:4321:r-x\ndefault:group::r-x\ndefault:mask::r-x\ndefault:other::---\n",
        s.path("d")
    );
    fs::write(s.0.join("backup"), backup).unwrap();
    for physical in [false, true] {
        fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).unwrap();
        let mut args = vec![format!("--restore={}", s.path("backup"))];
        if physical {
            args.push("-P".to_owned());
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (status, out, err) = call(&args);
        assert_eq!(out, "");
        if status == 0 {
            // A filesystem that keeps ACLs: both are written.
            assert!(matches!(bu_sys::acl::get(&d, true, true), Ok(Some(_))), "{err}");
            assert_eq!(mode(&d), 0o750);
        } else {
            assert_eq!(status, 1);
            assert!(err.starts_with(&format!("setfacl: {}: ", s.path("d"))), "{err}");
            assert_eq!(mode(&d), 0o700, "{args:?}");
        }
    }
}

#[test]
fn a_restore_decodes_escaped_names() {
    // getfacl writes `report ` as `report\040`; the block is that file's,
    // not its sibling's.
    let s = Scratch::new("escaped");
    let spaced = s.file("report ", 0o600);
    let plain = s.file("report", 0o600);
    let backup = format!("# file: {}\\040\nuser::rw-\ngroup::r--\nother::---\n", s.path("report"));
    fs::write(s.0.join("backup"), backup).unwrap();
    assert_eq!(call(&[&format!("--restore={}", s.path("backup"))]), (0, String::new(), String::new()));
    assert_eq!((mode(&spaced), mode(&plain)), (0o640, 0o600));
}

#[test]
fn a_refused_acl_leaves_the_mode() {
    // An extended ACL whose mask grants more than the owning group: the
    // mode's group bits would show the mask. Where the filesystem refuses
    // the ACL, the file keeps its mode, and its special bits are not set.
    let s = Scratch::new("refused");
    let f = s.file("f", 0o600);
    let backup = format!("# file: {}\n# flags: s--\nuser::rw-\nuser:4321:r--\ngroup::---\nmask::r--\nother::---\n", s.path("f"));
    fs::write(s.0.join("backup"), backup).unwrap();
    let (status, out, err) = call(&[&format!("--restore={}", s.path("backup"))]);
    assert_eq!(out, "");
    if status == 0 {
        // A filesystem that keeps ACLs: the ACL is stored, then the bits.
        assert!(matches!(bu_sys::acl::get(&f, false, true), Ok(Some(_))), "{err}");
        assert_eq!(mode(&f), 0o4640);
    } else {
        assert_eq!(status, 1);
        assert!(err.starts_with(&format!("setfacl: {}: ", s.path("f"))), "{err}");
        assert_eq!(mode(&f), 0o600);
    }
}
