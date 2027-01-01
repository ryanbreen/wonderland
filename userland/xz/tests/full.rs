use std::{
    ffi::OsStr,
    io::Write,
    os::unix::ffi::OsStrExt,
    process::{Command, Output, Stdio},
};

fn xz(args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_xz"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn raw_dictionary_slide_preserves_position_bits() {
    let bytes: Vec<_> = (0..2_100_000).map(|n| (n % 251) as u8).collect();
    for filter in [
        "--lzma1=dict=4103,lp=2,lc=2,pb=4,mf=bt2",
        "--lzma2=dict=4103,pb=4,mf=hc3",
    ] {
        let frame = xz(&["-cFraw", "--delta=dist=256", filter], &bytes);
        assert!(frame.status.success(), "{:?}", frame.stderr);
        let decoded = xz(&["-dcFraw", "--delta=dist=256", filter], &frame.stdout);
        assert!(decoded.status.success() && decoded.stdout == bytes);
    }
}
#[test]
fn block_boundaries_and_checks() {
    let input = vec![42; 1300];
    let encoded = xz(
        &[
            "-zcT1",
            "--block-list=500,,0",
            "--block-size=300",
            "--check=sha256",
        ],
        &input,
    );
    assert!(encoded.status.success());
    let info = bu_xz::list(std::io::Cursor::new(encoded.stdout)).unwrap();
    assert_eq!(
        (info.blocks, info.unpacked, info.checks),
        (5, 1300, 1 << 10)
    );
}
#[test]
fn memory_and_version_reports() {
    let info = xz(
        &[
            "-M32MiB",
            "--memlimit-mt-decompress=8MiB",
            "--robot",
            "--info-memory",
        ],
        &[],
    );
    assert!(info.status.success());
    let fields: Vec<_> = std::str::from_utf8(&info.stdout)
        .unwrap()
        .split_whitespace()
        .map(|s| s.parse::<usize>().unwrap())
        .collect();
    assert_eq!(&fields[1..4], &[32 << 20, 32 << 20, 8 << 20]);
    assert!(xz(&["--robot", "-V"], &[])
        .stdout
        .starts_with(b"XZ_VERSION="));
    assert!(xz(&["-H"], &[]).stdout.windows(7).any(|w| w == b"--delta"));
}
#[test]
fn byte_suffix_and_environment_precedence() {
    let root = std::env::current_dir()
        .unwrap()
        .join(format!("target-byte-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("bytes.tmp");
    std::fs::write(&path, include_bytes!("../suite/inputs/flip.in")).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_xz"))
        .env("XZ_DEFAULTS", "-z -Flzma")
        .env("XZ_OPT", OsStr::from_bytes(b"-d -S.\xff"))
        .args(["-Fxz", "-S.tmp"])
        .arg(&path)
        .output()
        .unwrap();
    let data = std::fs::read(root.join("bytes"));
    std::fs::remove_dir_all(root).unwrap();
    assert!(result.status.success());
    let missing = Command::new(env!("CARGO_BIN_EXE_xz"))
        .arg("-dc")
        .arg(OsStr::from_bytes(b"missing.\xff"))
        .output()
        .unwrap();
    // xz(1) shows a byte that cannot be printed as a question mark.
    assert!(missing.stderr.starts_with(b"xz: missing.?: "));
    assert_eq!(
        data.unwrap(),
        &include_bytes!("../suite/inputs/encode-6.in")[..30]
    );
}
#[test]
fn header_crc_is_mandatory_even_with_ignore_check() {
    let mut frame = *include_bytes!("../suite/inputs/flip.in");
    frame[9] ^= 1;
    let test = xz(&["-t", "--ignore-check"], &frame);
    assert_eq!(test.status.code(), Some(1));
    assert_eq!(test.stderr, b"xz: (stdin): Compressed data is corrupt\n");
}

#[test]
fn format_errors_take_precedence_over_suffix_warnings() {
    let path = format!("target-nosuffix-{}", std::process::id());
    let run = |flag| xz(&[flag, &path], &[]);
    std::fs::write(&path, b"plain text without a compressed header").unwrap();
    let invalid = ["-d", "-dq", "-dQ"].map(run);
    std::fs::write(&path, include_bytes!("../suite/inputs/flip.in")).unwrap();
    let valid = run("-d");
    let no_warn = run("-dQ");
    std::fs::remove_file(&path).unwrap();
    for output in invalid {
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(
            output.stderr,
            format!("xz: {path}: File format not recognized\n").as_bytes()
        );
    }
    assert_eq!(valid.status.code(), Some(2));
    assert!(valid
        .stderr
        .ends_with(b"Filename has an unknown suffix, skipping\n"));
    assert!(no_warn.status.success());
    assert_eq!(no_warn.stderr, valid.stderr);
}

#[test]
fn force_keeps_the_old_file_when_nothing_can_be_converted() {
    let root = format!("target-old-{}", std::process::id());
    std::fs::create_dir(&root).unwrap();
    let (data, archive) = (format!("{root}/data"), format!("{root}/data.xz"));
    for (old, input, args) in [
        (&archive, &data, &["-f", "--arm=start=1", "--lzma2"][..]),
        (
            &archive,
            &data,
            &["-f", "--filters1=arm:start=1 lzma2", "--block-list=1:0"],
        ),
        (&data, &archive, &["-df"]),
    ] {
        std::fs::write(old, b"old").unwrap();
        std::fs::write(input, b"input").unwrap();
        let result = xz(&[args, &[input]].concat(), &[]);
        assert_eq!(result.status.code(), Some(1), "{args:?}");
        assert_eq!(std::fs::read(old).unwrap(), b"old", "{args:?}");
        assert_eq!(std::fs::read(input).unwrap(), b"input", "{args:?}");
        std::fs::remove_file(old).unwrap();
    }
    // What ends too early, or needs too much memory, shows that only on the way.
    std::fs::write(&data, vec![b'x'; 9 << 20]).unwrap();
    assert!(xz(&["-0f", &data], &[]).status.success());
    let packed = std::fs::read(&archive).unwrap();
    for (input, args) in [(&packed[..packed.len() - 20], &["-df"][..]), (&packed, &["-dfM100KiB"])] {
        std::fs::write(&data, b"old").unwrap();
        std::fs::write(&archive, input).unwrap();
        let result = xz(&[args, &[&archive]].concat(), &[]);
        assert_eq!(result.status.code(), Some(1), "{args:?}");
        assert_eq!(std::fs::read(&data).unwrap(), b"old", "{args:?}");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2, "{args:?}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn force_does_not_remove_source_through_link() {
    let root = std::env::current_dir()
        .unwrap()
        .join(format!("target-force-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let data = root.join("archive");
    let link = root.join("archive.xz");
    std::fs::write(&data, b"invalid").unwrap();
    std::os::unix::fs::symlink("archive", &link).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_xz"))
        .arg("-df")
        .arg(&link)
        .output()
        .unwrap();
    let bytes = std::fs::read(&data);
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(bytes.unwrap(), b"invalid");
}

/// XZ Utils 5.8.1 loses the first of two files whose results have one name.
#[test]
fn an_output_never_replaces_an_earlier_one() {
    use std::fs;
    let dir = std::env::temp_dir().join(format!("xz-shared-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("x.xz"), xz(&["-c"], b"one").stdout).unwrap();
    fs::write(dir.join("x.lzma"), xz(&["-cFlzma"], b"two").stdout).unwrap();
    fs::write(dir.join("x"), b"old").unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_xz"));
    let out = cmd.current_dir(&dir).args(["-df", "x.xz", "x.lzma"]).output().unwrap();
    let result = (fs::read(dir.join("x")).unwrap(), dir.join("x.lzma").exists());
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stderr.starts_with(b"xz: x: Made from an earlier file"), "{out:?}");
    assert_eq!(result, (b"one".to_vec(), true));
}

/// One bit is wrong in the middle of a block that went through the x86 filter. XZ Utils
/// 5.8.1 writes this text with addresses that the filter did not change back.
#[test]
fn all_code_before_damage_comes_out() {
    let code = include_bytes!("../suite/inputs/x86.in");
    let out = xz(&["-dc"], include_bytes!("damaged-code.xz"));
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(out.stderr, b"xz: (stdin): Compressed data is corrupt\n");
    assert_eq!(out.stdout.len(), 451);
    assert_eq!(out.stdout[..438], code[..438]);
}
