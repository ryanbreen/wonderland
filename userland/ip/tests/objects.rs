//! What bcapture cannot capture: changes as they arrive, the tunnel devices
//! that its container may not make, and files that carry a sequence number.
//! The expected rows are those of iproute2 6.15.0.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn root(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap()
    }
    root
}
fn ip(root: &Path, args: &str, input: &[u8]) -> (Vec<u8>, String, Option<i32>) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ip"))
        .args(args.split(' '))
        .env("BU_NETCFG_ROOT", root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    let err = String::from_utf8(out.stderr).unwrap();
    (out.stdout, err, out.status.code())
}
fn shown(root: &Path, args: &str, input: &[u8]) -> String {
    let (out, err, status) = ip(root, args, input);
    assert_eq!((err.as_str(), status), ("", Some(0)), "{args}");
    String::from_utf8(out).unwrap()
}
/// What the kernel of the suite's `objects` network answered: test0 is
/// device 101.
fn kernel() -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/suite/fixtures/objects.json");
    let text = fs::read_to_string(path).unwrap();
    let (_, rest) = text.split_once(r#""path":"kernel","text":""#).unwrap();
    rest.split_once('"').unwrap().0.replace("\\n", "\n")
}

/// An address of a device, the end of the device and then of the address, a
/// new device, its address, and a neighbour of it.
const EVENTS: &str = "\
3c0000001400000000000000000000000218800065000000080001007f050001080002007f05000114000600ffffffffffffffff0000000000000000
40000000110000000000000000000000000001006500000082000000000000000a000300746573743000000008000400dc0500000a0001000200000000650000
3c0000001500000000000000000000000218800065000000080001007f050001080002007f05000114000600ffffffffffffffff0000000000000000
40000000100000000000000000000000000001006600000000000000000000000a000300746573743100000008000400dc0500000a0001000200000000660000
3c0000001400000000000000000000000218800066000000080001007f050001080002007f05000114000600ffffffffffffffff0000000000000000
300000001c0000000000000000000000020000006600000002000001080001007f0500090a0002000200000000090000
";

#[test]
fn a_change_is_shown_as_it_arrives() {
    let root = root("events", &[("kernel", &kernel()), ("events", EVENTS)]);
    let forever = "       valid_lft forever preferred_lft forever\n";
    let want = format!(
        "[ADDR]101: test0    inet 127.5.0.1/24 scope global \n{forever}\
         [LINK]Deleted 101: test0: <BROADCAST,NOARP> mtu 1500 \n    \
         link/ether 02:00:00:00:00:65\n\
         [ADDR]Deleted 101: test0    inet 127.5.0.1/24 scope global \n{forever}\
         [LINK]102: test1: <> mtu 1500 \n    \
         link/ether 02:00:00:00:00:66\n\
         [ADDR]102: test1    inet 127.5.0.1/24 scope global \n{forever}\
         [NEIGH]127.5.0.9 dev test1 lladdr 02:00:00:00:00:09 REACHABLE \n"
    );
    assert_eq!(shown(&root, "monitor label", b""), want);
    let got = shown(&root, "-ts monitor neigh dev test0", b"");
    assert_eq!(got.lines().count(), 6, "{got}");
    assert_eq!((&got[..1], &got[5..6], &got[27..30]), ("[", "-", "] 1"));
}

#[test]
fn tunnel_devices_are_read_from_sys() {
    let root = root(
        "tunnels",
        &[
            ("sys/class/net/lo/ifindex", "1\n"),
            ("sys/class/net/t0/ifindex", "9\n"),
            ("sys/class/net/t0/tun_flags", "0x1801\n"),
            ("sys/class/net/t0/owner", "-1\n"),
            ("sys/class/net/t0/group", "-1\n"),
            ("sys/class/net/a2/ifindex", "10\n"),
            ("sys/class/net/a2/tun_flags", "0x6902\n"),
            ("sys/class/net/a2/owner", "1000\n"),
            ("sys/class/net/a2/group", "2000\n"),
            ("proc/11/comm", "python3\n"),
            ("proc/11/fdinfo/3", "pos:\t0\nflags:\t0100002\niff:\ta2\n"),
        ],
    );
    let want = "t0: tun persist\n\
                a2: tap pi one_queue multi_queue vnet_hdr persist filter user 1000 group 2000\n";
    assert_eq!(shown(&root, "tuntap", b""), want);
    let details = shown(&root, "-o -d tuntap", b"");
    let row = "t0: tun persist\\\tAttached to processes:\n";
    assert_eq!(details.split_inclusive('\n').next(), Some(row));
    assert!(details.ends_with("\\\tAttached to processes:python3(11)\n"));
    let (_, err, status) = ip(&root, "tuntap add t1 mode tun", b"");
    assert!(err.contains("not supported"), "{err}");
    assert_ne!(status, Some(0));
}

#[test]
fn a_saved_file_reads_back() {
    let kernel = kernel();
    let root = root("saved", &[("kernel", &kernel)]);
    let (file, err, status) = ip(&root, "route save", b"");
    assert_eq!((err.as_str(), status), ("", Some(0)));
    // The number of a file of routes, and no sequence number or port.
    assert_eq!(file[..4], 0x4531_1224u32.to_ne_bytes());
    assert_eq!(file[12..20], [0; 8]);
    let routes = shown(&root, "route", b"");
    assert_eq!(shown(&root, "route showdump", &file), routes);
    let cut = &file[..file.len() - 4];
    let (_, err, status) = ip(&root, "route showdump", cut);
    assert_eq!(err, "The file ends inside a message.\n");
    assert_eq!(status, Some(2));
}

#[test]
fn a_process_belongs_to_the_vrf_of_its_control_group() {
    let root = root(
        "vrf",
        &[
            ("proc/7/cgroup", "0::/user/vrf/blue\n"),
            ("proc/8/cgroup", "0::/user\n"),
        ],
    );
    assert_eq!(shown(&root, "vrf identify 7", b""), "blue\n");
    assert_eq!(shown(&root, "vrf identify 8", b""), "");
}
