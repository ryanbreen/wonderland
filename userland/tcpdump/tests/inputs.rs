//! What is read stays whole, and what is written can be read again.
#![forbid(unsafe_code)]
use std::{
    fs::{self, File},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tcpdump-{name}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    dir
}
fn run(dir: &PathBuf, args: &[&str], input: impl Into<Stdio>) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tcpdump"))
        .args(args)
        .current_dir(dir)
        .stdin(input)
        .output()
        .unwrap()
}
/// A file with one packet of so many bytes.
fn file(link: u32, snap: u32, size: usize) -> Vec<u8> {
    let head = [0xa1b2_c3d4, 4 << 16 | 2, 0, 0, snap, link];
    let packet = [1, 0, size as u32, size as u32];
    let mut bytes: Vec<u8> = [&head[..], &packet]
        .concat()
        .iter()
        .flat_map(|n: &u32| n.to_le_bytes())
        .collect();
    bytes.resize(bytes.len() + size, 7);
    bytes
}

/// The file of `-E` is read with the rights that tcpdump starts with. What is wrong in it comes with
/// the first packet that needs it.
#[test]
fn keys_that_only_their_owner_reads() {
    let dir = folder("keys");
    let mode = |name: &str, mode| fs::set_permissions(dir.join(name), fs::Permissions::from_mode(mode)).unwrap();
    // ESP (RFC 4303) without a cipher: UDP from port 1000 to 2000, no padding, and what comes next.
    let mut packet = vec![0x45, 0, 0, 40, 0, 0, 0, 0, 64, 50, 0, 0, 192, 0, 2, 1, 192, 0, 2, 2];
    packet.extend([0, 0, 0x12, 0x34, 0, 0, 0, 1, 3, 0xe8, 7, 0xd0, 0, 8, 0, 0, 1, 2, 2, 17]);
    let mut bytes = file(101, 100, 40);
    bytes.truncate(40);
    bytes.extend(packet);
    fs::write(dir.join("esp"), bytes).unwrap();
    fs::write(dir.join("other"), file(1, 100, 60)).unwrap();
    fs::write(dir.join("good"), "0x1234@192.0.2.2 none:\n").unwrap();
    fs::write(dir.join("short"), "aes128:abc\n").unwrap();
    mode("", 0o755);
    ["good", "short"].map(|name| mode(name, 0o600));
    for (keys, file, status, out, said) in [
        ("file good", "esp", 0, "1000 > 2000: UDP, length 0", ""),
        ("file short", "esp", 0, "length 20\n", "short, line 1: the secret has 3 bytes, and not 16"),
        ("file none", "esp", 13, "length 20\n", "can't open none: No such file or directory"),
        ("file none", "other", 0, "length", ""),
    ] {
        let output = run(&dir, &["-n", "-E", keys, "-r", file], Stdio::null());
        let text = [&output.stdout, &output.stderr].map(|text| String::from_utf8_lossy(text));
        assert_eq!(output.status.code(), Some(status), "{keys}: {text:?}");
        assert!(text[0].contains(out) && text[1].contains(said), "{keys}: {text:?}");
        assert_eq!(text[1].lines().count(), 1 + usize::from(!said.is_empty()), "{keys}: {text:?}");
    }
    fs::remove_dir_all(dir).unwrap();
}

/// By any name: the list on standard input, a descriptor, the file of the expression, and a
/// file that comes later in the list.
#[test]
fn nothing_that_is_read_is_emptied() {
    let dir = folder("inputs");
    fs::write(dir.join("one"), file(1, 100, 60)).unwrap();
    fs::write(dir.join("two"), file(1, 100, 60)).unwrap();
    for (content, args) in [
        ("one\n", &["-V", "-", "-w", "it"][..]),
        ("one\n", &["-V", "it", "-w", "it"]),
        ("one\n", &["-V", "/dev/stdin", "-w", "it"]),
        ("ip\n", &["-F", "it", "-r", "one", "-w", "it"]),
        ("one\ntwo\n", &["-V", "it", "-w", "two"]),
    ] {
        fs::write(dir.join("it"), content).unwrap();
        let output = run(&dir, args, File::open(dir.join("it")).unwrap());
        let said = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {said}");
        assert!(said.ends_with("input file is output file\n"), "{said}");
        assert_eq!(fs::read(dir.join("it")).unwrap(), content.as_bytes());
        assert_eq!(fs::read(dir.join("two")).unwrap(), file(1, 100, 60));
    }
    // The new file is on the list itself: reading it while it grows would never end.
    fs::write(dir.join("it"), "one\nnew\n").unwrap();
    let output = run(&dir, &["-V", "it", "-w", "new"], Stdio::null());
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.ends_with("input file is output file\n"), "{said}");
    fs::remove_dir_all(dir).unwrap();
}

/// The snapshot length in the header is no less than any packet that follows, also one that
/// comes from a pipe or a descriptor.
#[test]
fn a_file_from_several_can_be_read_again() {
    const DBUS: u32 = 231;
    let dir = folder("lengths");
    let long = file(DBUS, 1 << 27, 1_000_000);
    fs::write(dir.join("short"), file(DBUS, 100, 60)).unwrap();
    fs::write(dir.join("long"), &long).unwrap();
    for name in ["long", "-", "/dev/stdin"] {
        fs::write(dir.join("list"), format!("short\n{name}\n")).unwrap();
        let args = ["-V", "list", "-w", "all"];
        let output = run(&dir, &args, File::open(dir.join("long")).unwrap());
        assert!(output.status.success(), "{name}: {output:?}");
        let output = run(&dir, &["-r", "all", "-w", "-"], Stdio::null());
        let all = output.stdout;
        assert_eq!(all.len(), 24 + 16 + 60 + 16 + 1_000_000, "{name}");
        assert_eq!(all[24 + 16 + 60..], long[24..], "{name}");
    }
    fs::remove_dir_all(dir).unwrap();
}
