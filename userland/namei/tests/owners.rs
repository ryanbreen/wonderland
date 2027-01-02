use std::{
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    process::Command,
};

#[test]
fn long_listing_uses_local_accounts() {
    let path = "Cargo.toml";
    let m = fs::metadata(path).unwrap();
    let user = bu_sys::owner_name(m.uid()).unwrap_or_else(|| m.uid().to_string().into());
    let group = bu_sys::group_name(m.gid()).unwrap_or_else(|| m.gid().to_string().into());
    let mut expected = format!("f: {path}\n{} ", bu_sys::mode_string(m.mode())).into_bytes();
    expected.extend_from_slice(user.as_bytes());
    expected.push(b' ');
    expected.extend_from_slice(group.as_bytes());
    expected.extend_from_slice(format!(" {path}\n").as_bytes());
    let output = Command::new(env!("CARGO_BIN_EXE_namei"))
        .args(["-l", path])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, expected);
}

/// The columns are as wide as the names so far, and no name to come moves them.
#[test]
fn a_later_operand_leaves_the_columns_before_it() {
    let list = |paths: &[&str]| Command::new(env!("CARGO_BIN_EXE_namei")).arg("-l").args(paths).output().unwrap().stdout;
    assert!(list(&["/", "/dev/tty", "Cargo.toml"]).starts_with(&list(&["/"])));
}
