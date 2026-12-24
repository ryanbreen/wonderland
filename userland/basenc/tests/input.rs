//! What basenc does with a standard input that it cannot read. The expected
//! results are those of GNU basenc 9.7 in the Debian 13 capture image.
use std::process::Command;

/// Run with a standard input that is closed, or that can only be written.
fn unreadable(redirect: &str, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new("sh")
        .args(["-c", &format!("exec \"$0\" \"$@\" {redirect}")])
        .arg(env!("CARGO_BIN_EXE_basenc"))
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
    for redirect in ["<&-", "0>/dev/null"] {
        for args in [&["--base64"][..], &["--z85", "-"], &["--base16", "-d"]] {
            let (status, out, err) = unreadable(redirect, args);
            assert_eq!((status, out.as_str()), (Some(1), ""), "{args:?}");
            assert_eq!(err, "basenc: read error: Bad file descriptor\n");
        }
    }
}
