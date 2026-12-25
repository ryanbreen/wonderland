//! The names that the kernel's numbers have, as util-linux 2.41.5 shows them.

/// proc_pid_net(5) and tcp(7), from 1.
pub const TCP: [&str; 12] = [
    "established",
    "syn-sent",
    "syn-recv",
    "fin-wait1",
    "fin-wait2",
    "time-wait",
    "close",
    "close-wait",
    "last-ack",
    "listen",
    "closing",
    "new-syn-recv",
];

/// The type of a socket(2), from 1.
pub fn socket(number: u64) -> Option<&'static str> {
    const NAMES: [&str; 6] = ["stream", "dgram", "raw", "rdm", "seqpacket", "dccp"];
    match number {
        10 => Some("packet"),
        n => NAMES.get(usize::try_from(n).ok()?.checked_sub(1)?).copied(),
    }
}

/// netlink(7).
pub fn netlink(number: u64) -> String {
    let name = match number {
        0 => "route",
        2 => "usersock",
        3 => "firewall",
        4 => "sock_diag",
        5 => "nflog",
        6 => "xfrm",
        7 => "selinux",
        8 => "iscsi",
        9 => "audit",
        10 => "fib_lookup",
        11 => "connector",
        12 => "netfilter",
        13 => "ip6_fw",
        14 => "dnrtmsg",
        15 => "kobject_uevent",
        16 => "generic",
        18 => "scsitransport",
        19 => "ecryptfs",
        20 => "rdma",
        21 => "crypto",
        22 => "smc",
        _ => return format!("unknown({number})"),
    };
    name.into()
}

/// The clocks of timerfd_create(2).
pub fn clock(number: u64) -> String {
    match number {
        0 => "realtime".into(),
        1 => "monotonic".into(),
        7 => "boottime".into(),
        8 => "realtime-alarm".into(),
        9 => "boottime-alarm".into(),
        n => format!("unknown({n})"),
    }
}

const MAPS: [&str; 34] = [
    "unspec",
    "hash",
    "array",
    "prog-array",
    "perf-event-array",
    "percpu-hash",
    "percpu-array",
    "stack-trace",
    "cgroup-array",
    "lru-hash",
    "lru-percpu-hash",
    "lpm-trie",
    "array-of-maps",
    "hash-of-maps",
    "devmap",
    "sockmap",
    "cpumap",
    "xskmap",
    "sockhash",
    "cgroup-storage",
    "reuseport-sockarray",
    "percpu-cgroup-storage",
    "queue",
    "stack",
    "sk-storage",
    "devmap-hash",
    "struct-ops",
    "ringbuf",
    "inode-storage",
    "task-storage",
    "bloom-filter",
    "user-ringbuf",
    "cgrp-storage",
    "arena",
];
const PROGRAMS: [&str; 33] = [
    "unspec",
    "socket_filter",
    "kprobe",
    "sched_cls",
    "sched_act",
    "tracepoint",
    "xdp",
    "perf_event",
    "cgroup_skb",
    "cgroup_sock",
    "lwt_in",
    "lwt_out",
    "lwt_xmit",
    "sock_ops",
    "sk_skb",
    "cgroup_device",
    "sk_msg",
    "raw_tracepoint",
    "cgroup_sock_addr",
    "lwt_seg6local",
    "lirc_mode2",
    "sk_reuseport",
    "flow_dissector",
    "cgroup_sysctl",
    "raw_tracepoint_writable",
    "cgroup_sockopt",
    "tracing",
    "struct_ops",
    "ext",
    "lsm",
    "sk_lookup",
    "syscall",
    "netfilter",
];
/// The type of a BPF map or program: bpf(2).
pub fn bpf(program: bool, number: u64) -> String {
    let names: &[&str] = if program { &PROGRAMS } else { &MAPS };
    let name = usize::try_from(number).ok().and_then(|n| names.get(n));
    name.map_or_else(|| format!("UNKNOWN({number})"), |name| (*name).into())
}

/// The protocol of a packet(7) socket.
pub fn ethernet(number: u64) -> &'static str {
    match number {
        0x1 => "802_3",
        0x2 => "ax25",
        0x3 => "all",
        0x4 => "802_2",
        0x5 => "snap",
        0x6 => "ddcmp",
        0x7 => "wan_ppp",
        0x8 => "ppp_mp",
        0x9 => "localtalk",
        0xc => "can",
        0xd => "canfd",
        0xe => "canxl",
        0x10 => "ppptalk",
        0x11 => "tr_802_2",
        0x15 => "mobitex",
        0x16 => "control",
        0x17 => "irda",
        0x18 => "econet",
        0x19 => "hdlc",
        0x1a => "arcnet",
        0x1b => "dsa",
        0x1c => "trailer",
        0x60 => "loop",
        0xf5 => "phonet",
        0xf6 => "ieee802154",
        0xf7 => "caif",
        0xf8 => "xdsa",
        0xf9 => "map",
        0xfa => "mctp",
        0x200 => "pup",
        0x201 => "pupat",
        0x600 => "802_3_min",
        0x800 => "ip",
        0x805 => "x25",
        0x806 => "arp",
        0x8ff => "bpq",
        0xa00 => "ieeepup",
        0xa01 => "ieeepupat",
        0x22eb => "erspan2",
        0x22f0 => "tsn",
        0x4305 => "batman",
        0x6000 => "dec",
        0x6001 => "dna_dl",
        0x6002 => "dna_rc",
        0x6003 => "dna_rt",
        0x6004 => "lat",
        0x6005 => "diag",
        0x6006 => "cust",
        0x6007 => "sca",
        0x6558 => "teb",
        0x8035 => "rarp",
        0x809b => "atalk",
        0x80f3 => "aarp",
        0x8100 => "8021q",
        0x8137 => "ipx",
        0x86dd => "ipv6",
        0x8808 => "pause",
        0x8809 => "slow",
        0x883e => "wccp",
        0x8847 => "mpls_uc",
        0x8848 => "mpls_mc",
        0x884c => "atmmpoa",
        0x8863 => "ppp_disc",
        0x8864 => "ppp_ses",
        0x886c => "link_ctl",
        0x8884 => "atmfate",
        0x888e => "pae",
        0x8892 => "profinet",
        0x8899 => "realtek",
        0x88a2 => "aoe",
        0x88a4 => "ethercat",
        0x88a8 => "8021ad",
        0x88b5 => "802_ex1",
        0x88be => "erspan",
        0x88c7 => "preauth",
        0x88ca => "tipc",
        0x88cc => "lldp",
        0x88e3 => "mrp",
        0x88e5 => "macsec",
        0x88e7 => "8021ah",
        0x88f5 => "mvrp",
        0x88f7 => "1588",
        0x88f8 => "ncsi",
        0x88fb => "prp",
        0x8902 => "cfm",
        0x8906 => "fcoe",
        0x890d => "tdls",
        0x8914 => "fip",
        0x8915 => "iboe",
        0x8917 => "80221",
        0x892f => "hsr",
        0x894f => "nsh",
        0x9000 => "loopback",
        0x9100 => "qinq1",
        0x9200 => "qinq2",
        0x9300 => "qinq3",
        0xdada => "edsa",
        0xdadb => "dsa_8021q",
        0xe001 => "dsa_a5psw",
        0xed3e => "ife",
        0xfbfb => "af_iucv",
        _ => "unknown",
    }
}

/// The flags of open(2), whose values proc_pid_fdinfo(5) gives. Four of them
/// differ between processors.
pub fn flags(value: u64) -> String {
    const OWN: [u64; 4] = if cfg!(target_arch = "aarch64") {
        [0o200000, 0o400000, 0o40000, 0o100000]
    } else {
        [0o40000, 0o100000, 0o200000, 0o400000]
    };
    let names = [
        ("wronly", 0o1),
        ("rdwr", 0o2),
        ("creat", 0o100),
        ("excl", 0o200),
        ("noctty", 0o400),
        ("trunc", 0o1000),
        ("append", 0o2000),
        ("nonblock", 0o4000),
        ("dsync", 0o10000),
        ("fasync", 0o20000),
        ("direct", OWN[0]),
        ("largefile", OWN[1]),
        ("directory", OWN[2]),
        ("nofollow", OWN[3]),
        ("noatime", 0o1000000),
        ("cloexec", 0o2000000),
        ("_sync", 0o4000000),
        ("path", PATH),
        ("_tmpfile", 0o20000000),
    ];
    let set: Vec<&str> = names.iter().filter(|(_, bit)| value & bit != 0).map(|(name, _)| *name).collect();
    set.join(",")
}
/// O_PATH, with which a descriptor can neither read nor write.
pub const PATH: u64 = 0o10000000;

/// The signals of a mask in proc_pid_fdinfo(5), where bit 0 is signal 1.
pub fn signals(mask: u64) -> String {
    let set = (0..64).filter(|bit| mask >> bit & 1 == 1).map(|bit| bit + 1);
    let named = set.map(|n| bu_privilege::signal_name(n).map_or_else(|| n.to_string(), Into::into));
    named.collect::<Vec<_>>().join(",")
}

/// The name of an errno that a look at a process's files can end with.
pub fn errno(number: i32) -> String {
    let name = match number {
        1 => "EPERM",
        2 => "ENOENT",
        3 => "ESRCH",
        5 => "EIO",
        6 => "ENXIO",
        12 => "ENOMEM",
        13 => "EACCES",
        20 => "ENOTDIR",
        22 => "EINVAL",
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        36 => "ENAMETOOLONG",
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        40 => "ELOOP",
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        107 => "ENOTCONN",
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        116 => "ESTALE",
        n => return n.to_string(),
    };
    name.into()
}
