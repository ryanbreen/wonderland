//! Status 125 is also what a failed container gives, so these outputs of
//! Debian 13's stdbuf are compared here and not in the suite.

use std::process::Command;

#[test]
fn wrong_modes_are_named() {
    let hint = "Try 'stdbuf --help' for more information.\n";
    for (args, message) in [
        (
            &["-o", "1Q", "true"][..],
            "stdbuf: invalid mode ‘1Q’: Value too large for defined data type\n".to_string(),
        ),
        (
            &["-o", "X", "true"],
            "stdbuf: invalid mode ‘X’\n".to_string(),
        ),
        (
            &["-i", "L", "true"],
            format!("stdbuf: line buffering stdin is meaningless\n{hint}"),
        ),
        (&["-o", "0"], format!("stdbuf: missing operand\n{hint}")),
        (&[], format!("stdbuf: missing operand\n{hint}")),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_stdbuf"))
            .env("LC_ALL", "C.UTF-8")
            .args(args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(125), "{args:?}");
        let text = String::from_utf8(output.stderr).unwrap();
        assert_eq!(text, message, "{args:?}");
    }
}
