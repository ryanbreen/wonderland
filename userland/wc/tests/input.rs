//! What wc does with a standard input that it cannot read. The expected
//! results are those of GNU wc 9.7 in the Debian 13 capture image.
use std::process::Command;

/// Run with a standard input that is closed, or that can only be written.
fn unreadable(redirect: &str, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new("sh")
        .args(["-c", &format!("exec \"$0\" \"$@\" {redirect}")])
        .arg(env!("CARGO_BIN_EXE_wc"))
        .args(args)
        .env_clear()
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

#[test]
fn an_input_that_cannot_be_read_is_an_error() {
    let unnamed = "wc: 'standard input': Bad file descriptor\n";
    let named = "wc: -: Bad file descriptor\n";
    let list = "wc: -: read error: Bad file descriptor\n";
    for (redirect, args, stdout, stderr) in [
        ("<&-", &[][..], "0 0 0\n", [unnamed, named].concat()),
        ("<&-", &["-l", "-"], "0 -\n", [named, named].concat()),
        ("0>/dev/null", &["-c"], "0\n", unnamed.to_owned()),
        ("0>/dev/null", &["-c", "-"], "0 -\n", named.to_owned()),
        ("<&-", &["--files0-from=-"], "", list.to_owned()),
        ("<&-", &["-c", "/dev/null"], "0 /dev/null\n", String::new()),
    ] {
        let status = Some(i32::from(!stderr.is_empty()));
        assert_eq!(
            unreadable(redirect, args),
            (status, stdout.to_owned(), stderr),
            "{args:?} {redirect}"
        );
    }
}
