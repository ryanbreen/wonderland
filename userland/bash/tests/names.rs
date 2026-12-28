//! The names that start bash in another way: login(1) puts a dash before it, and rbash is a link to it.
use std::{os::unix::process::CommandExt, process::Command};

#[test]
fn a_dash_begins_a_session_and_rbash_is_restricted() {
    let script = "echo $0; shopt -q login_shell && echo login; cd / && echo moved";
    for (name, said, status) in [
        ("bash", "bash\nmoved\n", 0),
        ("/bin/bash", "/bin/bash\nmoved\n", 0),
        ("-bash", "-bash\nlogin\nmoved\n", 0),
        ("rbash", "rbash\n", 1),
        ("/bin/rbash", "/bin/rbash\n", 1),
        ("-rbash", "-rbash\nlogin\n", 1),
    ] {
        let mut shell = Command::new(env!("CARGO_BIN_EXE_bash"));
        let out = shell.arg0(name).args(["--noprofile", "-c", script]).output().unwrap();
        assert_eq!(String::from_utf8(out.stdout).unwrap(), said, "{name}");
        assert_eq!(out.status.code(), Some(status), "{name}");
    }
}
