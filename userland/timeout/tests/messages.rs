//! Status 125 is also what a failed container gives, so these outputs of
//! Debian 13's timeout are compared here and not in the suite.

use std::process::Command;

#[test]
fn wrong_operands_are_named() {
    let hint = "Try 'timeout --help' for more information.\n";
    for (args, message) in [
        (&["1x", "true"][..], "timeout: invalid time interval ‘1x’\n"),
        (
            &["-k", "1y", "1", "true"],
            "timeout: invalid time interval ‘1y’\n",
        ),
        (
            &["-s", "FOO", "1", "true"],
            "timeout: ‘FOO’: invalid signal\n",
        ),
        (&["5"], ""),
        (&[], ""),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_timeout"))
            .env("LC_ALL", "C.UTF-8")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(125), "{args:?}");
        let text = String::from_utf8(output.stderr).unwrap();
        assert_eq!(text, format!("{message}{hint}"), "{args:?}");
    }
}
