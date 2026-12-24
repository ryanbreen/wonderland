//! Names of real accounts. macOS keeps those of people out of /etc/passwd.
use std::{fs, os::unix::fs::MetadataExt, process::Command};

fn said(command: &mut Command) -> String {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{command:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim_end().to_owned()
}

#[test]
fn the_caller_by_name() {
    let path = std::env::temp_dir().join(format!("chown-names-{}", std::process::id()));
    fs::write(&path, "").unwrap();
    let (user, group) = (said(Command::new("id").arg("-un")), said(Command::new("id").arg("-gn")));
    let before = fs::metadata(&path).unwrap();
    for owner in [user.clone(), format!("{user}:{group}"), format!("{user}:"), format!(":{group}")] {
        said(Command::new(env!("CARGO_BIN_EXE_chown")).arg(owner).arg(&path));
    }
    let after = fs::metadata(&path).unwrap();
    assert_eq!(after.uid(), before.uid());
    assert_eq!(after.gid().to_string(), said(Command::new("id").arg("-g")));
    fs::remove_file(path).unwrap();
}
