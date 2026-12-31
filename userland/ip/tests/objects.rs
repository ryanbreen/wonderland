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
        .env("TZ", "UTC0")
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
    let got = shown(&root, "-ts monitor link address neigh dev test0", b"");
    assert_eq!(got.lines().count(), 6, "{got}");
    assert_eq!((&got[..1], &got[5..6], &got[27..30]), ("[", "-", "] 1"));
}

/// Routes of test0, device 101, and test1, device 102: by a next hop on each,
/// by two on test1, by a gateway on test0, and a blackhole.
const ROUTES: &str = "\
5000000018000200000000000000000002100000fe0300010000000008000f00fe000000080001007f4d0000240009001000000066000000080005007f0600091000000065000000080005007f050009
5000000018000200000000000000000002100000fe0300010000000008000f00fe000000080001007f4e0000240009001000000066000000080005007f0600091000000066000000080005007f060008
3c00000018000200000000000000000002100000fe0300010000000008000f00fe000000080001007f4f0000080005007f0500090800040065000000
2c00000018000200000000000000000002100000fe0300060000000008000f00fe000000080001007f500000
";

#[test]
fn a_device_is_watched_in_the_next_hops_of_a_route_too() {
    // The transcript has no device 102, so its arrival comes first.
    let events = [EVENTS.lines().nth(3).unwrap(), ROUTES].join("\n");
    let root = root("hops", &[("kernel", &kernel()), ("events", &events)]);
    let want = "127.77.0.0/16 \n\
                \tnexthop via 127.6.0.9 dev test1 weight 1 \n\
                \tnexthop via 127.5.0.9 dev test0 weight 1 \n\
                127.79.0.0/16 via 127.5.0.9 \n\
                blackhole 127.80.0.0/16 \n";
    assert_eq!(shown(&root, "monitor route dev test0", b""), want);
}
/// Debian's goes on with the old name.
#[test]
fn a_device_that_was_renamed_has_its_new_name() {
    // test0 becomes moved, and gets an address.
    let renamed = EVENTS
        .lines()
        .nth(3)
        .unwrap()
        .replace("0000010066000000", "0000010065000000")
        .replace("0a000300746573743100", "0a0003006d6f76656400");
    let address = EVENTS.lines().next().unwrap();
    let events = format!("{renamed}\n{address}\n");
    let root = root("renamed", &[("kernel", &kernel()), ("events", &events)]);
    let want = "101: moved    inet 127.5.0.1/24 scope global \n       \
                valid_lft forever preferred_lft forever\n";
    assert_eq!(shown(&root, "monitor address", b""), want);
}
/// Debian's takes the number alone, and protocol 0 for every one, so a flush
/// deletes more than was asked for.
#[test]
fn every_selector_of_a_next_hop_counts() {
    let root = root("selectors", &[("kernel", &kernel())]);
    let one = "id 1 via 127.5.0.3 dev test0 scope link \n";
    assert_eq!(shown(&root, "nexthop show id 1 dev test0", b""), one);
    assert_eq!(shown(&root, "nexthop show id 5 dev test0", b""), "");
    let unspecified = shown(&root, "nexthop show protocol 0", b"");
    assert!(unspecified.starts_with(one), "{unspecified}");
    assert!(!unspecified.contains("static"), "{unspecified}");
    // The transcript has no request that deletes one.
    for words in ["id 5 dev test0", "id 1 protocol static", "id 2 protocol 0"] {
        let got = shown(&root, &format!("nexthop flush {words}"), b"");
        assert_eq!(got, "Nothing to flush\n", "{words}");
    }
}
#[test]
fn restore_takes_no_filter() {
    let root = root("whole", &[("kernel", &kernel())]);
    let (_, err, status) = ip(&root, "route restore table 100", b"");
    let want = "Error: \"table\" is garbage: restore takes the whole file.\n";
    assert_eq!((err.as_str(), status), (want, Some(255)));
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

/// The answers of a kernel with VRFs, which is Debian's 6.12: v0 is the VRF of
/// table 10, and d0 is in it.
#[test]
fn a_vrf_selects_its_table_and_its_links() {
    let root = root("vrfs", &[("kernel", include_str!("vrf.kernel"))]);
    for (args, want) in [
        (
            "route show vrf v0",
            "192.0.2.0/24 dev d0 proto kernel scope link src 192.0.2.1 \n\
             blackhole 198.51.100.0/24 \n",
        ),
        (
            "route show vrf v0 type local",
            "local 192.0.2.1 dev d0 proto kernel scope host src 192.0.2.1 \n",
        ),
        (
            "route get 192.0.2.7 vrf v0",
            "192.0.2.7 dev d0 table 10 src 192.0.2.1 uid 0 \n    cache \n",
        ),
        (
            "neigh show vrf v0",
            "192.0.2.7 dev d0 lladdr 02:00:00:00:00:07 PERMANENT \n",
        ),
        ("vrf show v0", "v0 10\n"),
    ] {
        assert_eq!(shown(&root, args, b""), want, "{args}");
    }
    for (link, want) in [
        ("v0", "    vrf table 10 addrgenmode eui64 "),
        ("d0", "    vrf_slave table 10 addrgenmode none "),
    ] {
        let got = shown(&root, &format!("-d link show {link}"), b"");
        assert!(got.contains(want), "{got}");
    }
}

/// Debian's shows the time of the lost requests as 0.000usec.
#[test]
fn what_tcp_remembers_of_a_host_is_shown() {
    let answers = include_str!("tcp_metrics.kernel");
    let root = root("remembered", &[("kernel", answers)]);
    let want = "\
192.0.2.4 age 1.504sec cwnd 10 rtt 3us rttvar 3us source 192.0.2.1
192.0.2.4 age 0.215sec cwnd 10 rtt 877us rttvar 855us fo_mss 1460 \
fo_syn_drops 1/0.216sec ago fo_cookie 9295bacddcbc22e7 source 192.0.2.3
192.0.2.2 age 1.505sec cwnd 10 rtt 23us rttvar 25us source 192.0.2.1
2001:db8:5::2 age 1.504sec cwnd 10 rtt 23us rttvar 26us source 2001:db8:5::1
192.0.2.5 age 1.504sec ssthresh 20 cwnd 33 reordering 7 rtt 35002us \
rttvar 39981us source 192.0.2.1
";
    assert_eq!(shown(&root, "tcp_metrics", b""), want);
}

/// Debian's shows the word, and a batch from a boot script writes it to a log.
#[test]
fn an_error_does_not_show_a_key() {
    let root = root("keys", &[("kernel", "")]);
    let long = format!("0x{}", "5ec2e7".repeat(12));
    for (words, what) in [
        (
            "auth-trunc hmac(sha256) 96 0x5ec2e75ec2e75ec2e7",
            "ALGO-TRUNC-LEN value",
        ),
        (
            "aead rfc4106(gcm(aes)) 128 0x5ec2e75ec2e75ec2e7",
            "ALGO-ICV-LEN value",
        ),
        ("enc cbc(aes) 0x5ec2e7x", "ALGO-KEYMAT value"),
        (&format!("enc {long}"), "ALGO-NAME value"),
        (
            "auth hmac(sha1) 96 0x5ec2e75ec2e75ec2e7",
            "the word after ALGORITHM",
        ),
    ] {
        let line = format!("xfrm state add src 192.0.2.1 dst 192.0.2.2 proto esp spi 1 {words}\n");
        let (_, err, status) = ip(&root, "-batch -", line.as_bytes());
        assert_eq!(status, Some(255), "{err}");
        assert!(err.starts_with(&format!("Error: {what} is ")), "{err}");
        assert!(!err.contains("5ec2e7"), "{err}");
    }
}

/// A state, an acquire, an expiry, a change of a replay window, and a report,
/// as Debian's shows them; but nokeys hides the keys here, as in a list.
#[test]
fn what_ipsec_says_is_shown() {
    let root = root(
        "ipsec",
        &[("kernel", ""), ("events", include_str!("xfrm.events"))],
    );
    let want = include_str!("xfrm.text");
    assert_eq!(shown(&root, "-s xfrm monitor", b""), want);
    let hidden = want.replace("0x6162 (20 bits)", "<<Keys hidden>>");
    assert_eq!(shown(&root, "-s xfrm monitor nokeys", b""), hidden);
}

/// A fixture's file of the suite.
fn fixture(name: &str) -> String {
    let path = format!("{}/suite/fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
    let text = fs::read_to_string(path).unwrap();
    let (_, rest) = text.split_once(r#""path":"kernel","text":""#).unwrap();
    rest.split_once('"').unwrap().0.replace("\\n", "\n")
}

#[test]
fn a_damaged_answer_ends_in_an_error_at_most() {
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    for (name, args) in [
        ("macsec-show-stats", "-s macsec show"),
        ("mptcp-endpoints", "mptcp endpoint show"),
        ("mptcp-limits", "mptcp limits"),
        ("l2tp-tunnels", "l2tp show tunnel"),
        ("fou", "fou show"),
        ("tunnels-show-gre", "-d link show g0"),
        ("tunnels-show-gre", "-s tunnel show g0"),
        ("tunnels-show-gre6", "-6 tunnel show g1"),
        ("tunnels-show-erspan", "-d link show e0"),
        ("tunnels-show-amt", "-d link show a0"),
        ("macsec-link-show-xpn", "-d link show m1"),
    ] {
        let whole = fixture(name);
        for round in 0..24 {
            let mut text = whole.clone().into_bytes();
            // The bytes of an answer after its header.
            let starts: Vec<_> = whole.match_indices("\n< ").map(|(at, _)| at + 3).collect();
            for _ in 0..1 + round % 4 {
                let start = starts[random() % starts.len()];
                let len = text[start..].iter().position(|&b| b == b'\n').unwrap();
                if len > 40 {
                    text[start + 32 + random() % (len - 32)] = b"0123456789abcdef"[random() % 16]
                }
            }
            let root = root(
                "damaged",
                &[("kernel", std::str::from_utf8(&text).unwrap())],
            );
            let (out, err, status) = ip(&root, args, b"");
            assert!(
                matches!(status, Some(0 | 1 | 2 | 255)),
                "{args}: {status:?} {err}"
            );
            assert!(
                out.len() < 1 << 20 && !err.contains("panicked"),
                "{args}: {err}"
            );
        }
    }
}

/// A connection that begins, a flow that ends, a listener, and an event of a
/// number without a name.
const MPTCP: &str = "\
5c0000002800000000000000000000000101000008000100faa1edfe050004000000000005000300000000000600020002000000080005000a010002080007000a0100090600090004d2000006000a00005000000500120001000000
740000002800000000000000000000000b01000008000100faa1edfe060002000200000005000300010000000500040002000000080005000a010002080007000a0100090600090004d2000006000a000050000005000b000000000005000c006800000008001000010000000800110001000000
2c0000002800000000000000000000000f0100000600020002000000060009001f900000080005000a010002
1c0000002800000000000000000000006301000008000100faa1edfe
";

#[test]
fn what_multipath_tcp_does_is_shown() {
    let family = "> 16 24000000100005000100000000000000030100000d0002006d707463705f706d00000000\n\
        < 88000000100002000100000000000000010100000d0002006d707463705f706d00000000060001002800000008000300010000000800040000000000080005000900000044000700200001000800020005000000120001006d707463705f706d5f636d6473000000200002000800020006000000140001006d707463705f706d5f6576656e747300\n< 240000000200000101000000000000000000000024000000100005000100000000000000\n";
    let root = root("mptcp", &[("kernel", family), ("events", MPTCP)]);
    let want = "\
[         CREATED] token=feeda1fa remid=0 locid=0 saddr4=10.1.0.2 daddr4=10.1.0.9 sport=1234 dport=80
[       SF_CLOSED] token=feeda1fa remid=2 locid=1 saddr4=10.1.0.2 daddr4=10.1.0.9 sport=1234 dport=80 \
backup=0 error=104 reset_reason=1 reset_flags=0x1
[LISTENER_CREATED] saddr4=10.1.0.2 sport=8080
[UNKNOWN 99]
";
    assert_eq!(shown(&root, "mptcp monitor", b""), want);
}
