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
