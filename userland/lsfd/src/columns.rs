//! Every column of the listing, with what it shows.
use bu_table::{Column, Kind};

const fn left(name: &'static str) -> Column {
    Column::text(name)
}
const fn right(name: &'static str) -> Column {
    Column { right: true, ..Column::text(name) }
}
const fn number(name: &'static str) -> Column {
    Column::number(name, 0)
}
/// A path or the like, which gives way where the terminal is narrow.
const fn name(name: &'static str) -> Column {
    Column { cut: true, ..Column::text(name) }
}
const fn list(name: &'static str, kind: Kind) -> Column {
    Column { kind, ..Column::text(name) }
}

pub struct Known {
    pub column: Column,
    pub about: &'static str,
}

/// A number with a fraction. Its `Column` is that of any number.
const FLOATS: [&str; 2] = ["TIMERFD.INTERVAL", "TIMERFD.REMAINING"];

impl Known {
    pub fn kind(&self) -> bu_filter::Kind {
        match self.column.kind {
            _ if FLOATS.contains(&self.column.name) => bu_filter::Kind::Fraction,
            Kind::Number => bu_filter::Kind::Number,
            Kind::Flag => bu_filter::Kind::Flag,
            Kind::Text | Kind::Lines | Kind::Numbers => bu_filter::Kind::Text,
        }
    }
    pub fn type_name(&self) -> &'static str {
        match self.kind() {
            bu_filter::Kind::Text => "<string>",
            bu_filter::Kind::Number => "<integer>",
            bu_filter::Kind::Fraction => "<float>",
            bu_filter::Kind::Flag => "<boolean>",
        }
    }
}

macro_rules! known {
    ($($column:expr, $about:literal;)*) => { &[$(Known { column: $column, about: $about }),*] };
}

pub const COLUMNS: &[Known] = known! {
    right("AINODECLASS"), "class of anonymous inode";
    right("ASSOC"), "association between file and process";
    right("BLKDRV"), "block device driver name resolved by /proc/devices";
    number("BPF-MAP.ID"), "bpf map id associated with the fd";
    right("BPF-MAP.TYPE"), "bpf map type (decoded)";
    number("BPF-MAP.TYPE.RAW"), "bpf map type (raw)";
    number("BPF-PROG.ID"), "bpf program id associated with the fd";
    right("BPF-PROG.TAG"), "bpf program tag";
    right("BPF-PROG.TYPE"), "bpf program type (decoded)";
    number("BPF-PROG.TYPE.RAW"), "bpf program type (raw)";
    right("CHRDRV"), "character device driver name resolved by /proc/devices";
    left("COMMAND"), "command of the process opening the file";
    Column::flag("DELETED"), "reachability from the file system";
    right("DEV"), "ID of device containing file";
    right("DEVTYPE"), "device type (blk, char, or nodev)";
    list("ENDPOINTS", Kind::Lines), "IPC endpoints information communicated with the fd";
    number("EVENTFD.ID"), "eventfd ID";
    list("EVENTPOLL.TFDS", Kind::Numbers), "file descriptors targeted by the eventpoll file";
    number("FD"), "file descriptor for the file";
    right("FLAGS"), "flags specified when opening the file";
    number("FUID"), "user ID number of the file's owner";
    right("INET.LADDR"), "local IP address";
    right("INET.RADDR"), "remote IP address";
    right("INET6.LADDR"), "local IPv6 address";
    right("INET6.RADDR"), "remote IPv6 address";
    number("INODE"), "inode number";
    list("INOTIFY.INODES", Kind::Lines), "list of monitoring inodes (cooked)";
    list("INOTIFY.INODES.RAW", Kind::Lines), "list of monitoring inodes (raw, don't decode devices)";
    left("KNAME"), "name of the file (raw)";
    Column::flag("KTHREAD"), "opened by a kernel thread";
    right("MAJ:MIN"), "device ID for special, or ID of device containing file";
    number("MAPLEN"), "length of file mapping (in page)";
    right("MISCDEV"), "misc character device name resolved by /proc/misc";
    number("MNTID"), "mount id";
    right("MODE"), "access mode (rwx)";
    name("NAME"), "name of the file (cooked)";
    number("NETLINK.GROUPS"), "netlink multicast groups";
    number("NETLINK.LPORT"), "netlink local port id";
    right("NETLINK.PROTOCOL"), "netlink protocol";
    number("NLINK"), "link count";
    right("NS.NAME"), "name of the namespace (NS.TYPE:[INODE])";
    right("NS.TYPE"), "type of the namespace";
    right("OWNER"), "owner of the file";
    right("PACKET.IFACE"), "net interface associated with the packet socket";
    right("PACKET.PROTOCOL"), "L2 protocol associated with the packet socket";
    right("PARTITION"), "block device name resolved by /proc/partition";
    Column::number("PID", 5), "PID of the process opening the file";
    left("PIDFD.COMM"), "command of the process targeted by the pidfd";
    left("PIDFD.NSPID"), "NSpid field in fdinfo of the pidfd";
    Column::number("PIDFD.PID", 5), "PID of the process targeted by the pidfd";
    number("PING.ID"), "ICMP echo request ID";
    Column::number("POS", 5), "file position";
    number("PTMX.TTY-INDEX"), "tty index of the counterpart";
    number("RAW.PROTOCOL"), "protocol number of the raw socket";
    right("RDEV"), "device ID (if special file)";
    right("SIGNALFD.MASK"), "masked signals";
    Column::number("SIZE", 4), "file size";
    Column::flag("SOCK.LISTENING"), "listening socket";
    number("SOCK.NETNS"), "inode identifying network namespace where the socket belongs to";
    right("SOCK.PROTONAME"), "protocol name";
    right("SOCK.SHUTDOWN"), "shutdown state of socket ([-r?][-w?])";
    right("SOCK.STATE"), "state of socket";
    right("SOCK.TYPE"), "type of socket";
    right("SOURCE"), "file system, partition, or device containing file";
    right("STTYPE"), "file type (raw)";
    right("TCP.LADDR"), "local TCP address (INET address:TCP port)";
    right("TCP.RADDR"), "remote TCP address (INET address:TCP port)";
    number("TCP.LPORT"), "local TCP port";
    number("TCP.RPORT"), "remote TCP port";
    Column::number("TID", 5), "thread ID of the process opening the file";
    right("TIMERFD.CLOCKID"), "clockid";
    number("TIMERFD.INTERVAL"), "interval";
    number("TIMERFD.REMAINING"), "remaining time";
    right("TUN.IFACE"), "network interface behind the tun device";
    right("TYPE"), "file type (cooked)";
    right("UDP.LADDR"), "local UDP address (INET address:UDP port)";
    right("UDP.RADDR"), "remote UDP address (INET address:UDP port)";
    number("UDP.LPORT"), "local UDP port";
    number("UDP.RPORT"), "remote UDP port";
    right("UDPLITE.LADDR"), "local UDPLite address (INET address:UDPLite port)";
    right("UDPLITE.RADDR"), "remote UDPLite address (INET address:UDPLite port)";
    number("UDPLITE.LPORT"), "local UDPLite port";
    number("UDPLITE.RPORT"), "remote UDPLite port";
    number("UID"), "user ID number of the process";
    left("UNIX.PATH"), "filesystem pathname for UNIX domain socket";
    left("USER"), "user of the process";
    right("VSOCK.LADDR"), "local VSOCK address (CID:PORT)";
    right("VSOCK.RADDR"), "remote VSOCK address (CID:PORT)";
    number("VSOCK.LCID"), "local VSOCK context identifier";
    number("VSOCK.RCID"), "remote VSOCK context identifier";
    number("VSOCK.LPORT"), "local VSOCK port";
    number("VSOCK.RPORT"), "remote VSOCK port";
    right("XMODE"), "extended version of MODE (rwxD[Ll]m)";
};

pub fn find(word: &[u8]) -> Option<&'static Known> {
    COLUMNS.iter().find(|known| known.column.name.as_bytes().eq_ignore_ascii_case(word))
}
