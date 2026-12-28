//! teapot answers to nginx too. Its messages then begin with that name, and still say whose it is.
use std::{os::unix::process::CommandExt, process::Command};

#[test]
fn messages_begin_with_the_name_that_was_given() {
    for (name, option, start) in [
        ("nginx", "-v", "nginx version: teapot/"),
        ("teapot", "-v", "teapot version: teapot/"),
        ("/usr/sbin/nginx", "-x", "nginx: invalid option"),
        ("teapot", "-x", "teapot: invalid option"),
        ("nginx", "--version", "teapot (Wonderland) "),
    ] {
        let mut server = Command::new(env!("CARGO_BIN_EXE_teapot"));
        let out = server.arg0(name).arg(option).output().unwrap();
        let said = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
        assert!(said.starts_with(start), "{name} {option}: {said}");
    }
}
