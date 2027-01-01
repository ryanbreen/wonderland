//! What no recorded output can hold: a hash with a random salt, and the
//! methods that this mkpasswd does not have.
use std::io::Write;
use std::process::{Command, Output, Stdio};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_mkpasswd"))
        .env_remove("MKPASSWD_OPTIONS")
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn a_random_salt_gives_a_whole_hash() {
    let yescrypt = cfg!(any(target_os = "linux", target_os = "breenix")) && bu_crypt::has_yescrypt();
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
        (&[], if yescrypt { "$y$j9T$" } else { "$6$" }),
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
        (&["-m", "GOST-Yescrypt", "x"][..], "gost-yescrypt"),
        (&["-m", "sunmd5", "x"], "sunmd5"),
        (&["-S", "$md5$salt", "x"], "sunmd5"),
    ] {
        let output = run(args);
        let text = format!("Method '{name}' is not supported by this mkpasswd.\n");
        assert_eq!(String::from_utf8(output.stderr).unwrap(), text, "{args:?}");
        assert!(output.status.code() == Some(1) && output.stdout.is_empty(), "{args:?}");
        assert!(!String::from_utf8(run(&["-m", "help"]).stdout).unwrap().contains(name));
    }
}

/// The hashes are those of Debian 13's mkpasswd.
#[test]
fn yescrypt_needs_its_program() {
    if !bu_crypt::has_yescrypt() {
        let output = run(&["-m", "yescrypt", "x"]);
        assert!(output.status.code() == Some(1) && output.stdout.is_empty(), "{output:?}");
        assert!(output.stderr.starts_with(b"mkpasswd: /usr/libexec/yescrypt-hash is missing"), "{output:?}");
        return;
    }
    let made = run(&["-m", "yescrypt", "pw", "$y$j9T$abcd"]).stdout;
    assert_eq!(made, b"$y$j9T$abcd$m4rN8yJJ4tdD.J1IY61EvCGMH3ULkDSqWJ8omMKRyl0\n");
    for (args, start) in [(&["-m", "yescrypt"][..], "$y$j9T$"), (&["-m", "yescrypt", "-R", "1"], "$y$j75$")] {
        let made = String::from_utf8(run(&[args, &["pw"]].concat()).stdout).unwrap();
        assert!(made.starts_with(start), "{made}");
        assert!(bu_crypt::check(made.trim_end().as_bytes(), b"pw").matches, "{made}");
    }
    assert_eq!(run(&["-m", "yescrypt", "-R", "12", "pw"]).status.code(), Some(2));
    let given = |cost| run(&["-m", "yescrypt", "-R", cost, "-S", "$y$j9T$abcd", "pw"]);
    assert_eq!(given("5").stdout, b"$y$j9T$abcd$m4rN8yJJ4tdD.J1IY61EvCGMH3ULkDSqWJ8omMKRyl0\n");
    for cost in ["4", "6", "12"] {
        assert_eq!(given(cost).stderr, b"mkpasswd: conflicting rounds\n", "{cost}");
    }
}

/// The original makes the hash of an empty password here.
#[test]
fn an_input_without_a_byte_is_no_password() {
    for args in [&["-s"][..], &["-P", "0"], &[]] {
        let run = |input: Stdio| {
            let mut command = Command::new(env!("CARGO_BIN_EXE_mkpasswd"));
            command.env_remove("MKPASSWD_OPTIONS").args(["-5", "-S", "abcdefgh"]).args(args);
            command.stdin(input).output().unwrap()
        };
        let output = run(Stdio::null());
        assert!(output.status.code() == Some(1) && output.stdout.is_empty(), "{args:?} {output:?}");
        assert!(output.stderr.ends_with(b"mkpasswd: cannot read password\n"), "{args:?} {output:?}");
        // An empty line is an empty password.
        let (reader, mut writer) = std::io::pipe().unwrap();
        writer.write_all(b"\n").unwrap();
        drop(writer);
        assert_eq!(run(reader.into()).stdout, b"$1$abcdefgh$M55TzYaaccxVGbptZWaxX/\n", "{args:?}");
    }
}

#[test]
fn rounds_go_into_a_setting_that_names_none() {
    for (rounds, setting, start) in [
        ("1200", "$6$abcdefgh", Some("$6$rounds=1200$abcdefgh$")),
        ("1200", "$5$rounds=1200$abcdefgh", Some("$5$rounds=1200$abcdefgh$")),
        ("0", "$6$rounds=1300$abcdefgh", Some("$6$rounds=1300$abcdefgh$")),
        ("0", "$6$abcdefgh", Some("$6$abcdefgh$")),
        ("1200", "$6$rounds=1300$abcdefgh", None),
        ("999", "$6$abcdefgh", None),
        ("5", "$2b$05$abcdefghijklmnopqrstuu", Some("$2b$05$abcdefghijklmnopqrstuu")),
        ("6", "$7$BU..../....abcdefgh", Some("$7$BU..../....abcdefgh$")),
        ("7", "$7$BU..../....abcdefgh", None),
    ] {
        let output = run(&["-R", rounds, "-S", setting, "secret"]);
        let made = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.success(), start.is_some(), "{rounds} {setting}");
        assert!(made.starts_with(start.unwrap_or("")), "{rounds} {setting} {made}");
    }
}
