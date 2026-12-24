//! How much of standard input od reads. The expected results are those of GNU
//! od 9.7 in the Debian 13 capture image, run with the same input.
use std::{
    io::{Read, Write},
    process::Command,
};

#[test]
fn a_limit_leaves_the_rest_of_standard_input() {
    for (args, stdout, rest) in [
        (&["-An", "-c", "-N2"][..], "   A   B\n", "CDEFGH"),
        (&["-An", "-c", "-j1", "-N2"], "   B   C\n", "DEFGH"),
        (&["-An", "-c", "-N0"], "", "ABCDEFGH"),
        (&["-An", "-c"], "   A   B   C   D   E   F   G   H\n", ""),
    ] {
        for buffer in [None, Some("0"), Some("1")] {
            let case = format!("{args:?} with a buffer of {buffer:?}");
            let (mut left, mut right) = std::io::pipe().unwrap();
            right.write_all(b"ABCDEFGH").unwrap();
            drop(right);
            let mut command = Command::new(env!("CARGO_BIN_EXE_od"));
            command.args(args).env_clear().env("LC_ALL", "C");
            command.envs(buffer.map(|size| ("_STDBUF_I", size)));
            let out = command.stdin(left.try_clone().unwrap()).output().unwrap();
            assert!(out.status.success(), "{case}: {out:?}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), stdout, "{case}");
            let mut kept = String::new();
            left.read_to_string(&mut kept).unwrap();
            assert_eq!(kept, rest, "{case}");
        }
    }
}

/// Run with a standard input that is closed, or that can only be written.
fn unreadable(redirect: &str, args: &[&str]) -> (Option<i32>, String, String) {
    let out = Command::new("sh")
        .args(["-c", &format!("exec \"$0\" \"$@\" {redirect}")])
        .arg(env!("CARGO_BIN_EXE_od"))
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
    let unread = "od: 'standard input': Bad file descriptor\n";
    let closed = "od: standard input: Bad file descriptor\n";
    let short = "od: cannot skip past end of combined input\n";
    for (redirect, args, stdout, stderr) in [
        ("<&-", &[][..], "0000000\n", [unread, closed].concat()),
        ("<&-", &["-N0"], "0000000\n", closed.to_owned()),
        ("<&-", &["-S1"], "", [unread, closed].concat()),
        ("<&-", &["-j1"], "", [unread, short].concat()),
        ("0>/dev/null", &["-An"], "", unread.to_owned()),
        // A limit that ends before standard input leaves it alone.
        (
            "<&-",
            &["-N0", "/dev/null", "-"],
            "0000000\n",
            String::new(),
        ),
    ] {
        let status = Some(i32::from(!stderr.is_empty()));
        assert_eq!(
            unreadable(redirect, args),
            (status, stdout.to_owned(), stderr),
            "{args:?} {redirect}"
        );
    }
}
