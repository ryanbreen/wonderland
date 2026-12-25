//! What no recorded output can hold: a hash with a random salt, and the
//! methods that this mkpasswd does not have.
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mkpasswd"))
        .env_remove("MKPASSWD_OPTIONS")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn a_random_salt_gives_a_whole_hash() {
    for (args, start) in [
        (&["-m", "scrypt", "-R", "6"][..], "$7$BU..../...."),
        (&["-m", "bcrypt"], "$2b$05$"),
        (&["-m", "bcrypt-a", "-R", "4"], "$2a$05$"),
        (&["-m", "sha512crypt", "-R", "7"], "$6$rounds=1000$"),
        (&["-m", "sha256crypt"], "$5$"),
        (&["-m", "md5crypt"], "$1$"),
        (&["-m", "bsdicrypt"], "_J9.."),
        (&["-m", "bsdicrypt", "-R", "2"], "_1..."),
        (&["-m", "descrypt"], ""),
        (&["-m", "nt"], "$3$$"),
        (&[], "$6$"),
    ] {
        let hash = || {
            let output = run(&[args, &["secret"]].concat());
            assert!(output.status.success(), "{args:?} {output:?}");
            String::from_utf8(output.stdout).unwrap().trim_end().to_string()
        };
        // bcrypt has unused bits in its salt, which a wrong one can set.
        for _ in 0..if start.starts_with("$2") { 8 } else { 1 } {
            let made = hash();
            assert!(made.starts_with(start), "{args:?} {made}");
            assert!(bu_crypt::check(made.as_bytes(), b"secret").matches, "{made}");
        }
        assert_eq!(hash() == hash(), args.contains(&"nt"), "{args:?}");
    }
}

#[test]
fn a_method_that_is_not_here_is_an_error() {
    for (args, name) in [
        (&["-m", "yescrypt", "x"][..], "yescrypt"),
        (&["-m", "GOST-Yescrypt", "x"], "gost-yescrypt"),
        (&["-m", "sunmd5", "x"], "sunmd5"),
        (&["x", "$y$j9T$salt"], "yescrypt"),
        (&["-S", "$md5$salt", "x"], "sunmd5"),
    ] {
        let output = run(args);
        let text = format!("Method '{name}' is not supported by this mkpasswd.\n");
        assert_eq!(String::from_utf8(output.stderr).unwrap(), text, "{args:?}");
        assert!(output.status.code() == Some(1) && output.stdout.is_empty(), "{args:?}");
        assert!(!String::from_utf8(run(&["-m", "help"]).stdout).unwrap().contains(name));
    }
}
