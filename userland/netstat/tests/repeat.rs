//! -c shows the same again, until the reader has had enough.
use std::{
    fs,
    io::{BufRead, BufReader},
    process::{Command, Stdio},
};

#[test]
fn a_continuous_listing_repeats() {
    let root = std::env::temp_dir().join(format!("netstat-repeat-{}", std::process::id()));
    fs::create_dir_all(root.join("proc/net")).unwrap();
    fs::write(root.join("proc/net/route"), "Iface\n").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_netstat"))
        .args(["-rnc"])
        .env("BU_NETCFG_ROOT", &root)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let headings = lines
        .map(Result::unwrap)
        .filter(|l| l == "Kernel IP routing table");
    assert_eq!(headings.take(2).count(), 2);
    child.kill().unwrap();
    child.wait().unwrap();
    fs::remove_dir_all(root).unwrap();
}
