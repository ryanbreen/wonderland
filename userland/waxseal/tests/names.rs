//! waxseal answers to certbot too. Its messages then begin with that name, and still say whose it is.
use std::{os::unix::process::CommandExt, process::Command};

#[test]
fn messages_begin_with_the_name_that_was_given() {
    for (name, option, start) in [
        ("certbot", "--version", "certbot: waxseal (Wonderland) "),
        ("/usr/bin/certbot", "--help", "usage: certbot ["),
        ("waxseal", "--help", "usage: waxseal ["),
    ] {
        let mut client = Command::new(env!("CARGO_BIN_EXE_waxseal"));
        let out = client.arg0(name).arg(option).output().unwrap();
        let said = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
        assert!(said.starts_with(start), "{name} {option}: {said}");
    }
}
