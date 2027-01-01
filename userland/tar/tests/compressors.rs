//! tar compresses as gzip, bzip2, xz, and zstd do, so their variables reach it.
use std::{
    fs,
    process::{Command, Output},
};

fn run(dir: &std::path::Path, variable: (&str, &str), args: &[&str]) -> Output {
    let mut tar = Command::new(env!("CARGO_BIN_EXE_tar"));
    for name in ["GZIP", "BZIP2", "BZIP", "XZ_DEFAULTS", "XZ_OPT"] {
        tar.env_remove(name);
    }
    for name in ["ZSTD_CLEVEL", "ZSTD_NBTHREADS"] {
        tar.env_remove(name);
    }
    tar.env(variable.0, variable.1).env("LC_ALL", "C");
    tar.current_dir(dir).args(args).output().unwrap()
}

fn create(dir: &std::path::Path, variable: (&str, &str), args: &[&str]) -> (Vec<u8>, String) {
    let out = run(dir, variable, args);
    let said = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(0), "{variable:?}: {said}");
    (out.stdout, said)
}

/// The formats keep the level in a byte of their own (RFC 1952 section 2.3.1, the bzip2
/// file header, the dictionary of an .xz block, and the window of RFC 8878 section 3.1.1.1.2).
#[test]
fn variables_choose_the_level() {
    let dir = std::env::temp_dir().join(format!("tar-variables-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let text: String = (0..20_000).map(|n| format!("{}\n", n * n % 9973)).collect();
    fs::write(dir.join("numbers"), text).unwrap();
    let make = |name, value, flag| create(&dir, (name, value), &["-c", flag, "-f-", "numbers"]);
    for (level, mark) in [("-1", 4), ("-9", 2)] {
        let (packed, said) = make("GZIP", level, "-z");
        assert_eq!(packed[8], mark, "GZIP={level}");
        assert!(said.starts_with("gzip: warning: GZIP environment variable is deprecated"));
    }
    let (_, said) = create(&dir, ("GZIP", "-v"), &["-czf-", "-T", "/dev/null"]);
    assert_eq!(said.lines().nth(1), Some(" 99.7%"));
    assert_eq!(make("BZIP2", "-1", "-j").0[..4], *b"BZh1");
    assert_eq!(make("BZIP", "-3", "-j").0[..4], *b"BZh3");
    // A bzip2 that these keep from packing leaves an empty archive and a failure.
    for (value, said) in [
        ("-ct", "bzip2: -c and -t cannot be used together.\n"),
        ("-d", "bzip2: (stdin) is not a bzip2 file.\n"),
        (
            "numbers",
            "bzip2: numbers: tar takes no file name from BZIP2 or BZIP\n",
        ),
    ] {
        let out = run(&dir, ("BZIP2", value), &["-cjf-", "numbers"]);
        assert_eq!(
            (out.status.code(), out.stdout.len()),
            (Some(2), 0),
            "{value}"
        );
        let err = String::from_utf8(out.stderr).unwrap();
        assert!(err.starts_with(said), "{value}: {err}");
    }
    // The header of the block follows 12 bytes: its size, 0xc0 for two sizes that it gives,
    // the sizes, the filter 0x21 with one byte, and the dictionary, here 256 KiB and 64 MiB.
    for (level, dictionary) in [("-0", 12), ("-9", 28)] {
        let (packed, _) = make("XZ_OPT", level, "-J");
        assert_eq!(packed[13], 0xc0, "XZ_OPT={level}");
        let filter = packed[14..].windows(2).position(|w| w == [0x21, 1]);
        assert_eq!(
            packed[14 + filter.unwrap() + 2],
            dictionary,
            "XZ_OPT={level}"
        );
    }
    // Behind the magic number and a byte of flags stands the window: 512 KiB and 8 MiB.
    for (level, window) in [("1", 0x48), ("19", 0x68)] {
        let (packed, _) = make("ZSTD_CLEVEL", level, "--zstd");
        assert_eq!(packed[5], window, "ZSTD_CLEVEL={level}");
    }
    let (_, said) = make("ZSTD_CLEVEL", "x", "--zstd");
    let word = "Ignore environment variable setting ZSTD_CLEVEL=x: not a valid integer value \n";
    assert_eq!(said, word);
    fs::remove_dir_all(dir).unwrap();
}
