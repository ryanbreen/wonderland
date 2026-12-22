//! The suite holds what is the same on every filesystem: the refused ACLs
//! and missing files. These cover the listing of ACLs that files keep, as the
//! reference (acl 2.3.2) printed it on a filesystem that keeps them, the
//! usage errors, and the help and version output.
use super::*;
use bu_acl::{Entry, GROUP, GROUP_OBJ, MASK, OTHER, USER, USER_OBJ};

fn acl(entries: &[(u16, u32, u16)]) -> Acl {
    let mut acl = Acl(entries.iter().map(|&(t, i, p)| Entry::new(t, i, p)).collect());
    acl.sort();
    acl
}

#[test]
fn listings_show_both_lists_of_a_directory() {
    let file = acl(&[(USER_OBJ, 0, 6), (USER, 4321, 6), (GROUP_OBJ, 0, 4), (GROUP, 4322, 1), (MASK, 0, 4), (OTHER, 0, 0)]);
    assert_eq!(listing(&file, &Acl::default()), " [u::rw-,u:4321:rw-,g::r--,g:4322:--x,m::r--,o::---]\n");
    let access = acl(&[(USER_OBJ, 0, 7), (GROUP_OBJ, 0, 5), (GROUP, 4323, 2), (MASK, 0, 7), (OTHER, 0, 5)]);
    let default = acl(&[(USER_OBJ, 0, 7), (USER, 4321, 5), (GROUP_OBJ, 0, 5), (MASK, 0, 5), (OTHER, 0, 5)]);
    assert_eq!(
        listing(&access, &default),
        " [u::rwx,g::r-x,g:4323:-w-,m::rwx,o::r-x/u::rwx,u:4321:r-x,g::r-x,m::r-x,o::r-x]\n"
    );
    assert_eq!(listing(&Acl::from_mode(0o755), &Acl::default()), " [u::rwx,g::r-x,o::r-x]\n");
}

fn call(args: &[&str]) -> (u8, String, String) {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let status = run(&args, &mut out, &mut err);
    (status, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
}

#[test]
fn usage_errors() {
    // bcapture leaves usage text to be written by hand; these are as the
    // reference wrote them, to the standard error with status 1.
    for args in [
        &[][..],
        &["-l"],
        &["u::rwx,g::r-x,o::r-x"],
        &["-b", "u::rwx,g::r-x,o::r-x", "missing"],
        &["-d", "u::rwx,g::r-x,o::r-x"],
        &["-l", "-R", "f"],
        &["-R", "-D", "f"],
        &["-lb", "f"],
        &["--", "-l"],
    ] {
        assert_eq!(call(args), (1, String::new(), USAGE.to_owned()), "{args:?}");
    }
    assert_eq!(call(&["-z", "f"]), (1, String::new(), format!("chacl: invalid option -- 'z'\n{USAGE}")));
    assert_eq!(call(&["--bogus"]), (1, String::new(), format!("chacl: invalid option -- '-'\n{USAGE}")));
}

#[test]
fn a_walk_passes_over_links_below_the_top() {
    // tree/link points at a file outside the tree; -r must not write it.
    let root = std::env::temp_dir().join(format!("chacl-walk-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("tree")).unwrap();
    fs::write(root.join("tree/f"), b"").unwrap();
    fs::write(root.join("outside"), b"").unwrap();
    std::os::unix::fs::symlink(root.join("outside"), root.join("tree/link")).unwrap();
    let tree = root.join("tree");
    let (status, out, err) = call(&["-r", "u::rwx,g::r-x,o::r--", tree.to_str().unwrap()]);
    let outside = bu_sys::acl::get(&root.join("outside"), false, true);
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(out, "");
    // Where files keep no ACL each write fails and is counted; none of them
    // is the link's.
    assert!(!err.contains("link"), "{err}");
    assert_eq!(usize::from(status), err.lines().count(), "{err}");
    assert!(!matches!(outside, Ok(Some(_))), "{outside:?}");
}

#[test]
fn help_and_version() {
    let (status, out, _) = call(&["--help"]);
    assert_eq!(status, 0);
    assert!(out.starts_with("chacl (Wonderland) "));
    assert!(out.contains("\tchacl -b acl dacl pathname...\n"));
    let (status, out, _) = call(&["--version"]);
    assert_eq!(status, 0);
    assert!(out.starts_with("chacl (Wonderland) "));
}
