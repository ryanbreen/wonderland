//! What no captured case can show: our own version text, a kernel without
//! netlink(7), and a write to a file of sysctl(8). One test also tries more
//! refused numbers than are worth a case each.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

/// A fixture root of its own for each test.
struct Root(PathBuf);
impl Root {
    fn new(name: &str, files: &[(&str, &str)]) -> Self {
        let root = env::temp_dir().join(format!("ip-{name}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for (path, text) in files {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        Self(root)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn ip(root: &Path, args: &[&str]) -> (String, String, Option<i32>) {
    let out = Command::new(env!("CARGO_BIN_EXE_ip"))
        .args(args)
        .env("BU_NETCFG_ROOT", root)
        .output()
        .unwrap();
    let text = |b| String::from_utf8(b).unwrap();
    (text(out.stdout), text(out.stderr), out.status.code())
}

#[test]
fn the_version_is_our_own() {
    let line = concat!("ip (Wonderland) ", env!("CARGO_PKG_VERSION"), "\n");
    for option in ["-V", "-Version"] {
        let got = ip(Path::new("/"), &[option]);
        assert_eq!(got, (line.into(), String::new(), Some(0)), "{option}");
    }
}

#[test]
fn the_arp_table_answers_for_ipv4_neighbours_alone() {
    let root = Root::new(
        "arp",
        &[
            (
                "proc/net/arp",
                "IP address HW type Flags HW address Mask Device\n\
                 127.0.0.1 0x1 0x6 02:00:00:00:00:03 * test0\n",
            ),
            (
                "proc/net/dev",
                "Inter-|\n face |\n test0: 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n",
            ),
            (
                "ioctl",
                "test0 3 43 1 1400 02:00:00:00:00:03 7f000001 ff000000 0\n",
            ),
        ],
    );
    let shown = |args: &[&str]| {
        let (out, err, status) = ip(&root.0, args);
        assert_eq!((err.as_str(), status), ("", Some(0)), "{args:?}");
        out
    };
    for args in [&["-j", "neigh", "show"][..], &["-4", "-j", "neigh", "show"]] {
        assert!(shown(args).contains("\"dst\":\"127.0.0.1\""), "{args:?}");
    }
    for args in [
        &["-6", "-j", "neigh", "show"][..],
        &["-j", "neigh", "show", "proxy"],
        &["-j", "neigh", "show", "master", "test0"],
    ] {
        assert_eq!(shown(args), "[]\n", "{args:?}");
    }
}

#[test]
fn the_ipv6_tables_answer_for_addresses_and_routes() {
    const NONE: &str = "00000000000000000000000000000000";
    const ROUTER: &str = "fe800000000000000000000000000002";
    const PREFIX: &str = "20010db8000000000000000000000000";
    const OWN: &str = "20010db8000000000000000000000007";
    let row = |to: &str, length: &str, via: &str, metric: &str, flags: &str| {
        format!("{to} {length} {NONE} 00 {via} {metric} 00000001 00000000 {flags}     test0\n")
    };
    let routes = [
        row(PREFIX, "40", NONE, "00000100", "00440001"),
        row(NONE, "00", ROUTER, "00000400", "00450003"),
        row(OWN, "80", NONE, "00000000", "80200001"),
        row("ff000000000000000000000000000000", "08", NONE, "00000100", "00000001"),
    ]
    .concat();
    let addresses = format!("{OWN} 03 40 00 00    test0\nfe80000000000000000000fffe000003 03 40 20 c0    test0\n");
    let device = "Inter-|\n face |\n test0: 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n";
    let files = [
        ("proc/net/ipv6_route", &routes[..]),
        ("proc/net/if_inet6", &addresses),
        ("proc/net/route", "Iface Destination Gateway Flags RefCnt Use Metric Mask MTU Window IRTT\n"),
        ("proc/net/dev", device),
        ("ioctl", "test0 3 43 1 1400 02:00:00:00:00:03 7f000001 ff000000 0\n"),
    ];
    let root = Root::new("six", &files);
    let shown = |args: &str| {
        let (out, err, status) = ip(&root.0, &args.split(' ').collect::<Vec<_>>());
        assert_eq!((err.as_str(), status), ("", Some(0)), "{args}");
        out
    };
    // What iproute2 prints of the same routes, without their lifetimes.
    let main = "2001:db8::/64 dev test0 proto kernel metric 256 pref medium\n\
                default via fe80::2 dev test0 proto ra metric 1024 pref medium\n";
    assert_eq!(shown("-6 route"), main);
    assert_eq!(shown("route"), "");
    assert_eq!(
        shown("-6 route show table local"),
        "local 2001:db8::7 dev test0 proto kernel metric 0 pref medium\n\
         multicast ff00::/8 dev test0 proto kernel metric 256 pref medium\n"
    );
    let addresses = shown("-6 -o addr show dev test0");
    let lines: Vec<_> = addresses.lines().collect();
    assert!(lines[0].contains("inet6 2001:db8::7/64 scope global dynamic"), "{addresses}");
    assert!(!lines[0].contains("forever"), "{addresses}");
    assert!(lines[1].contains("scope link tentative"), "{addresses}");
    assert!(lines[1].contains("valid_lft forever"), "{addresses}");
    // A kernel without IPv6 has neither table.
    for file in ["proc/net/ipv6_route", "proc/net/if_inet6"] {
        fs::remove_file(root.0.join(file)).unwrap();
    }
    assert_eq!(shown("-6 route"), "");
    assert_eq!(shown("route show table all"), "");
}

#[test]
fn flushing_the_route_cache_deletes_no_route() {
    const FLUSH: &str = "proc/sys/net/ipv4/route/flush";
    // The empty transcript refuses every request to the kernel.
    let root = Root::new("cache", &[("kernel", ""), (FLUSH, "")]);
    let said = "*** IPv4 routing cache is flushed.\n";
    let got = ip(&root.0, &["-s", "route", "flush", "cache"]);
    assert_eq!(got, (said.into(), String::new(), Some(0)));
    assert_eq!(fs::read_to_string(root.0.join(FLUSH)).unwrap(), "1\n");
    fs::remove_file(root.0.join(FLUSH)).unwrap();
    let refused = format!("Cannot open \"/{FLUSH}\": No such file or directory\n");
    let got = ip(&root.0, &["route", "flush", "table", "cache"]);
    assert_eq!(got, (String::new(), refused, Some(1)));
}

#[test]
fn a_number_too_great_for_its_field_is_refused() {
    // The empty transcript refuses every request to the kernel. The messages
    // are those of iproute2 6.15.0 for the same arguments.
    let root = Root::new("numbers", &[("kernel", "")]);
    for (command, word, why) in [
        (
            "route flush table 101 proto",
            "260",
            "invalid \"protocol\"\n",
        ),
        ("route flush table 101 scope", "256", "invalid \"scope\"\n"),
        (
            "route flush table 101 type",
            "257",
            "node type value is invalid\n",
        ),
        (
            "route flush table 101 tos",
            "0x100",
            "TOS value is invalid\n",
        ),
        (
            "route flush table 101 realms",
            "1/65541",
            "invalid realms\n",
        ),
        ("route flush table 101 realms", "65537/", "invalid realms\n"),
        ("route flush table 101 realms", "1//", "invalid realms\n"),
        (
            "route del 127.9.0.0/16 proto",
            "256",
            "\"protocol\" value is invalid\n",
        ),
        (
            "route del 127.9.0.0/16 scope",
            "509",
            "invalid \"scope\" value\n",
        ),
        (
            "route del 127.9.0.0/16 tos",
            "0x110",
            "\"tos\" value is invalid\n",
        ),
        (
            "route add 127.9.0.0/16 realms",
            "65536/5",
            "\"realm\" value is invalid\n",
        ),
        ("route get 127.9.0.1 tos", "0x110", "TOS value is invalid\n"),
        ("rule flush dsfield", "0x110", "TOS value is invalid\n"),
        (
            "rule del protocol",
            "256",
            "\"protocol\" value is invalid\n",
        ),
        ("rule add realms", "1/65537", "invalid realms\n"),
        ("addr flush scope", "510", "invalid \"scope\"\n"),
        ("addr flush proto", "256", "\"proto\" value is invalid\n"),
        ("addr add 127.9.0.1/8 scope", "256", "invalid scope value."),
        (
            "addr add 127.9.0.1/8 proto",
            "257",
            "\"proto\" value is invalid\n",
        ),
        ("neigh flush nud", "384", "nud state is bad"),
        ("neigh flush protocol", "260", "invalid \"protocol\"\n"),
        (
            "neigh add 127.9.0.1 protocol",
            "260",
            "\"protocol\" value is invalid\n",
        ),
        ("link add name test5 type vlan id", "65543", "id is invalid"),
    ] {
        let args: Vec<_> = command.split(' ').chain([word]).collect();
        let want = format!("Error: argument \"{word}\" is wrong: {why}\n");
        let got = ip(&root.0, &args);
        assert_eq!(got, (String::new(), want, Some(255)), "{args:?}");
    }
}

#[test]
fn a_fixture_leaves_the_namespaces_of_the_host() {
    let empty = Root::new("no-names", &[]);
    let root = Root::new("names", &[("run/netns/one", ""), ("run/netns/two", "")]);
    let nothing = |out: &str| (out.to_owned(), String::new(), Some(0));
    for words in ["-all netns delete", "-all netns exec touch ran", "netns"] {
        let args: Vec<_> = words.split(' ').collect();
        assert_eq!(ip(&empty.0, &args), nothing(""), "{words}");
    }
    assert_eq!(ip(&root.0, &["netns"]), nothing("one\ntwo\n"));
    let ran = root.0.join("ran");
    let touch = ran.to_str().unwrap();
    for args in [
        &["-all", "netns", "delete"][..],
        &["netns", "delete", "one"],
        &["netns", "exec", "one", "touch", touch],
        &["-all", "netns", "exec", "touch", touch],
        &["-n", "one", "netns", "identify"],
        &["netns", "add", "three"],
        &["netns", "attach", "three", "1"],
        &["netns", "set", "one", "5"],
    ] {
        let (_, err, status) = ip(&root.0, args);
        assert!(err.contains("not supported"), "{args:?}: {err}");
        assert_ne!(status, Some(0), "{args:?}");
    }
    assert!(!ran.exists());
    assert_eq!(ip(&root.0, &["netns"]), nothing("one\ntwo\n"));
}

#[test]
fn a_line_of_a_batch_has_no_options() {
    // iproute2 6.15.0 says the same.
    let root = Root::new("lines", &[("kernel", ""), ("lines", "-4 addr show lo\n")]);
    let file = root.0.join("lines");
    let file = file.to_str().unwrap();
    let want = format!("Object \"-4\" is unknown, try \"ip help\".\nCommand failed {file}:1\n");
    assert_eq!(ip(&root.0, &["-b", file]), (String::new(), want, Some(1)));
}

/// A host without these requests says so, as the page has it, and not that a kernel refused.
#[cfg(target_os = "macos")]
#[test]
fn a_host_without_netlink_says_so_of_a_proxy() {
    for command in [
        "neigh add proxy 192.0.2.1",
        "neigh del proxy 192.0.2.1",
        "neigh get proxy 192.0.2.1",
        "neigh show proxy",
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_ip"))
            .args(command.split(' '))
            .env_remove("BU_NETCFG_ROOT")
            .output()
            .unwrap();
        let err = String::from_utf8(out.stderr).unwrap();
        let want = "network configuration is not supported on this host";
        assert!(err.contains(want), "{command}: {err}");
        assert!(out.stdout.is_empty() && !out.status.success(), "{command}");
    }
}

#[test]
fn a_closed_pipe_ends_it_quietly() {
    use std::os::unix::process::ExitStatusExt;
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = Command::new(env!("CARGO_BIN_EXE_ip"))
        .arg("-V")
        .stdout(writer)
        .output()
        .unwrap();
    // 13 is SIGPIPE on every system.
    assert_eq!((out.status.signal(), out.stderr), (Some(13), Vec::new()));
}
