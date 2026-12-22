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
