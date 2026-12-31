//! What no captured case can show: our own version text, and a dump that goes into a file.
use std::process::Command;
use std::{env, fs};

/// The kernel says that it has five bytes of a dump, and then hands them over.
const DUMP: &str = "\
? 35142 657468300000000000000000000000003f000000000000000000000000000000
< 3f000000020000000700000005000000
? 35142 65746830000000000000000000000000400000000000000000000000050000000000000000
< 4000000002000000070000000500000068656c6c6f
";

#[test]
fn a_dump_goes_into_its_file() {
    let root = env::temp_dir().join(format!("ethtool-dump-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    fs::write(root.join("kernel"), DUMP).unwrap();
    let ran = Command::new(env!("CARGO_BIN_EXE_ethtool"))
        .args(["-w", "eth0", "data", "dump"])
        .current_dir(&root)
        .env("BU_NETCFG_ROOT", ".")
        .output()
        .unwrap();
    let file = fs::read(root.join("dump"));
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(ran.status.code(), Some(0));
    assert_eq!((ran.stdout, ran.stderr), (vec![], vec![]));
    assert_eq!(file.unwrap(), b"hello");
}

#[test]
fn the_version_is_our_own() {
    let ran = Command::new(env!("CARGO_BIN_EXE_ethtool")).arg("--version").output().unwrap();
    let line = concat!("ethtool (Wonderland) ", env!("CARGO_PKG_VERSION"), "\n");
    assert_eq!(String::from_utf8(ran.stdout).unwrap(), line);
}
