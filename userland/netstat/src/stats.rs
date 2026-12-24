//! The counters of each protocol.
use super::*;

type Label = (&'static str, bool, &'static str);
/// What the reference calls a counter, by its protocol and the kernel's name
/// for it: whether it is shown at zero, and the text around the number. A
/// counter without text is left out, and one that is not here goes by the
/// kernel's name, unless it is zero.
const LABELS: &[(&str, &[Label])] = &[
    (
        "Ip",
        &[
            ("DefaultTTL", false, ""),
            ("InReceives", true, "# total packets received"),
            ("InHdrErrors", false, "# with invalid headers"),
            ("InAddrErrors", false, "# with invalid addresses"),
            ("ForwDatagrams", true, "# forwarded"),
            ("InUnknownProtos", false, "# with unknown protocol"),
            ("InDiscards", true, "# incoming packets discarded"),
            ("InDelivers", true, "# incoming packets delivered"),
            ("OutRequests", true, "# requests sent out"),
            ("OutDiscards", false, "# outgoing packets dropped"),
            ("OutNoRoutes", false, "# dropped because of missing route"),
            ("ReasmTimeout", false, "# fragments dropped after timeout"),
            ("ReasmReqds", false, "# reassemblies required"),
            ("ReasmOKs", false, "# packets reassembled ok"),
            ("ReasmFails", false, "# packet reassemblies failed"),
            ("FragOKs", false, "# outgoing packets fragmented ok"),
            (
                "FragFails",
                false,
                "# outgoing packets failed fragmentation",
            ),
            ("FragCreates", false, "# fragments created"),
        ],
    ),
    (
        "Icmp",
        &[
            ("InMsgs", true, "# ICMP messages received"),
            ("InErrors", true, "# input ICMP message failed"),
            ("InDestUnreachs", false, "destination unreachable: #"),
            ("InTimeExcds", false, "timeout in transit: #"),
            ("InParmProbs", false, "wrong parameters: #"),
            ("InSrcQuenchs", false, "source quenches: #"),
            ("InRedirects", false, "redirects: #"),
            ("InEchos", false, "echo requests: #"),
            ("InEchoReps", false, "echo replies: #"),
            ("InTimestamps", false, "timestamp request: #"),
            ("InTimestampReps", false, "timestamp reply: #"),
            ("InAddrMasks", false, "address mask request: #"),
            ("InAddrMaskReps", false, "address mask replies: #"),
            ("OutMsgs", true, "# ICMP messages sent"),
            ("OutErrors", true, "# ICMP messages failed"),
            ("OutDestUnreachs", false, "destination unreachable: #"),
            ("OutTimeExcds", false, "time exceeded: #"),
            ("OutParmProbs", false, "wrong parameters: #"),
            ("OutSrcQuenchs", false, "source quench: #"),
            ("OutRedirects", false, "redirect: #"),
            ("OutEchos", false, "echo requests: #"),
            ("OutEchoReps", false, "echo replies: #"),
            ("OutTimestamps", false, "timestamp requests: #"),
            ("OutTimestampReps", false, "timestamp replies: #"),
            ("OutAddrMasks", false, "address mask requests: #"),
            ("OutAddrMaskReps", false, "address mask replies: #"),
        ],
    ),
    (
        "Tcp",
        &[
            ("RtoAlgorithm", false, ""),
            ("RtoMin", false, ""),
            ("RtoMax", false, ""),
            ("MaxConn", false, ""),
            ("ActiveOpens", true, "# active connection openings"),
            ("PassiveOpens", true, "# passive connection openings"),
            ("AttemptFails", true, "# failed connection attempts"),
            ("EstabResets", true, "# connection resets received"),
            ("CurrEstab", true, "# connections established"),
            ("InSegs", true, "# segments received"),
            ("OutSegs", true, "# segments sent out"),
            ("RetransSegs", true, "# segments retransmitted"),
            ("InErrs", true, "# bad segments received"),
            ("OutRsts", true, "# resets sent"),
        ],
    ),
    (
        "Udp",
        &[
            ("InDatagrams", true, "# packets received"),
            ("NoPorts", true, "# packets to unknown port received"),
            ("InErrors", true, "# packet receive errors"),
            ("OutDatagrams", true, "# packets sent"),
            ("RcvbufErrors", true, "# receive buffer errors"),
            ("SndbufErrors", true, "# send buffer errors"),
        ],
    ),
    (
        "TcpExt",
        &[
            ("SyncookiesSent", false, "# SYN cookies sent"),
            ("SyncookiesRecv", false, "# SYN cookies received"),
            ("SyncookiesFailed", false, "# invalid SYN cookies received"),
            (
                "EmbryonicRsts",
                false,
                "# resets received for embryonic SYN_RECV sockets",
            ),
            (
                "PruneCalled",
                false,
                "# packets pruned from receive queue because of socket buffer overrun",
            ),
            ("RcvPruned", false, "# packets pruned from receive queue"),
            (
                "OfoPruned",
                false,
                "# packets dropped from out-of-order queue because of socket buffer overrun",
            ),
            (
                "OutOfWindowIcmps",
                false,
                "# ICMP packets dropped because they were out-of-window",
            ),
            (
                "LockDroppedIcmps",
                false,
                "# ICMP packets dropped because socket was locked",
            ),
            (
                "TW",
                false,
                "# TCP sockets finished time wait in fast timer",
            ),
            (
                "TWRecycled",
                false,
                "# time wait sockets recycled by time stamp",
            ),
            (
                "PAWSActive",
                false,
                "# active connections rejected because of time stamp",
            ),
            (
                "PAWSEstab",
                false,
                "# packets rejected in established connections because of timestamp",
            ),
            ("DelayedACKs", false, "# delayed acks sent"),
            (
                "DelayedACKLocked",
                false,
                "# delayed acks further delayed because of locked socket",
            ),
            (
                "DelayedACKLost",
                false,
                "Quick ack mode was activated # times",
            ),
            (
                "ListenOverflows",
                false,
                "# times the listen queue of a socket overflowed",
            ),
            ("ListenDrops", false, "# SYNs to LISTEN sockets dropped"),
            ("TCPHPHits", true, "# packet headers predicted"),
            (
                "TCPPureAcks",
                false,
                "# acknowledgments not containing data payload received",
            ),
            ("TCPHPAcks", false, "# predicted acknowledgments"),
            (
                "TCPRenoRecovery",
                false,
                "# times recovered from packet loss due to fast retransmit",
            ),
            (
                "TCPSACKReorder",
                false,
                "Detected reordering # times using SACK",
            ),
            (
                "TCPRenoReorder",
                false,
                "Detected reordering # times using reno fast retransmit",
            ),
            (
                "TCPTSReorder",
                false,
                "Detected reordering # times using time stamp",
            ),
            (
                "TCPFullUndo",
                false,
                "# congestion windows fully recovered without slow start",
            ),
            (
                "TCPPartialUndo",
                false,
                "# congestion windows partially recovered using Hoe heuristic",
            ),
            (
                "TCPLossUndo",
                false,
                "# congestion windows recovered without slow start after partial ack",
            ),
            (
                "TCPRenoFailures",
                false,
                "# timeouts after reno fast retransmit",
            ),
            ("TCPLossFailures", false, "# timeouts in loss state"),
            ("TCPFastRetrans", false, "# fast retransmits"),
            ("TCPSlowStartRetrans", false, "# retransmits in slow start"),
            (
                "TCPRcvCollapsed",
                false,
                "# packets collapsed in receive queue due to low socket buffer",
            ),
            (
                "TCPAbortOnData",
                false,
                "# connections reset due to unexpected data",
            ),
            (
                "TCPAbortOnClose",
                false,
                "# connections reset due to early user close",
            ),
            (
                "TCPAbortOnMemory",
                false,
                "# connections aborted due to memory pressure",
            ),
            (
                "TCPAbortOnTimeout",
                false,
                "# connections aborted due to timeout",
            ),
            (
                "TCPAbortOnLinger",
                false,
                "# connections aborted after user close in linger timeout",
            ),
            (
                "TCPAbortFailed",
                false,
                "# times unable to send RST due to no memory",
            ),
            ("TCPMemoryPressures", false, "TCP ran low on memory # times"),
        ],
    ),
    (
        "Ip6",
        &[
            ("InReceives", true, "# total packets received"),
            ("InHdrErrors", false, "# with invalid headers"),
            ("InTooBigErrors", false, "# with packets too big"),
            ("InNoRoutes", false, "# incoming packets with no route"),
            ("InAddrErrors", false, "# with invalid addresses"),
            ("InUnknownProtos", false, "# with unknown protocol"),
            ("InTruncatedPkts", false, "# with truncated packets"),
            ("InDiscards", true, "# incoming packets discarded"),
            ("InDelivers", true, "# incoming packets delivered"),
            ("OutForwDatagrams", true, "# forwarded"),
            ("OutRequests", true, "# requests sent out"),
            ("OutDiscards", false, "# outgoing packets dropped"),
            ("OutNoRoutes", false, "# dropped because of missing route"),
            ("ReasmTimeout", false, "# fragments dropped after timeout"),
            ("ReasmReqds", false, "# reassemblies required"),
            ("ReasmOKs", false, "# packets reassembled ok"),
            ("ReasmFails", false, "# packet reassemblies failed"),
            ("FragOKs", false, "# outgoing packets fragmented ok"),
            (
                "FragFails",
                false,
                "# outgoing packets failed fragmentation",
            ),
            ("FragCreates", false, "# fragments created"),
            ("InMcastPkts", false, "# incoming multicast packets"),
            ("OutMcastPkts", false, "# outgoing multicast packets"),
        ],
    ),
    (
        "Icmp6",
        &[
            ("InMsgs", true, "# ICMP messages received"),
            ("InErrors", true, "# input ICMP message failed"),
            ("OutMsgs", true, "# ICMP messages sent"),
            ("InDestUnreachs", false, "destination unreachable: #"),
            ("InPktTooBigs", false, "packets too big: #"),
            ("InTimeExcds", false, "received ICMPv6 time exceeded: #"),
            ("InParmProblems", false, "parameter problem: #"),
            ("InEchos", false, "echo requests: #"),
            ("InEchoReplies", false, "echo replies: #"),
            ("InGroupMembQueries", false, "group member queries: #"),
            ("InGroupMembResponses", false, "group member responses: #"),
            ("InGroupMembReductions", false, "group member reductions: #"),
            ("InRouterSolicits", false, "router solicits: #"),
            ("InRouterAdvertisements", false, "router advertisement: #"),
            ("InNeighborSolicits", false, "neighbour solicits: #"),
            (
                "InNeighborAdvertisements",
                false,
                "neighbour advertisement: #",
            ),
            ("InRedirects", false, "redirects: #"),
            ("OutDestUnreachs", false, "destination unreachable: #"),
            ("OutPktTooBigs", false, "packets too big: #"),
            ("OutTimeExcds", false, "sent ICMPv6 time exceeded: #"),
            ("OutParmProblems", false, "parameter problem: #"),
            ("OutEchos", false, "echo requests: #"),
            ("OutEchoReplies", false, "echo replies: #"),
            ("OutGroupMembQueries", false, "group member queries: #"),
            ("OutGroupMembResponses", false, "group member responses: #"),
            (
                "OutGroupMembReductions",
                false,
                "group member reductions: #",
            ),
            ("OutRouterSolicits", false, "router solicits: #"),
            ("OutNeighborSolicits", false, "neighbor solicits: #"),
            (
                "OutNeighborAdvertisements",
                false,
                "neighbor advertisements: #",
            ),
            ("OutRedirects", false, "redirects: #"),
        ],
    ),
    (
        "Udp6",
        &[
            ("InDatagrams", true, "# packets received"),
            ("NoPorts", true, "# packets to unknown port received"),
            ("InErrors", true, "# packet receive errors"),
            ("OutDatagrams", true, "# packets sent"),
        ],
    ),
    (
        "Sctp",
        &[
            ("CurrEstab", true, "# Current Associations"),
            ("ActiveEstabs", true, "# Active Associations"),
            ("PassiveEstabs", true, "# Passive Associations"),
            ("Aborteds", true, "# Number of Aborteds "),
            ("Shutdowns", true, "# Number of Graceful Terminations"),
            ("OutOfBlues", true, "# Number of Out of Blue packets"),
            (
                "ChecksumErrors",
                true,
                "# Number of Packets with invalid Checksum",
            ),
            ("OutCtrlChunks", true, "# Number of control chunks sent"),
            ("OutOrderChunks", true, "# Number of ordered chunks sent"),
            (
                "OutUnorderChunks",
                true,
                "# Number of Unordered chunks sent",
            ),
            ("InCtrlChunks", true, "# Number of control chunks received"),
            ("InOrderChunks", true, "# Number of ordered chunks received"),
            (
                "InUnorderChunks",
                true,
                "# Number of Unordered chunks received",
            ),
            ("FragUsrMsgs", true, "# Number of messages fragmented"),
            ("ReasmUsrMsgs", true, "# Number of messages reassembled "),
            ("OutSCTPPacks", true, "# Number of SCTP packets sent"),
            ("InSCTPPacks", true, "# Number of SCTP packets received"),
        ],
    ),
];

/// Whether an option for one protocol leaves this one in. Those that no option
/// names are always shown, except for the counters of each ICMP type.
fn wanted(o: &Options, protocol: &str) -> bool {
    let option = match protocol.trim_end_matches('6') {
        "Ip" | "Icmp" => "raw",
        "Tcp" | "TcpExt" => "tcp",
        "Udp" => "udp",
        "Sctp" => "sctp",
        _ => return true,
    };
    !o.protocols() || o.has(option)
}

struct Rows<'a> {
    w: &'a mut dyn Write,
    /// A list of ICMP types moves the lines after its heading to the right,
    /// up to the next counter with a text of its own.
    indent: usize,
}
impl Rows<'_> {
    fn heading(&mut self, protocol: &str) -> Result<()> {
        if protocol != "IcmpMsg" {
            self.indent = 4
        }
        writeln!(self.w, "{protocol}:")
    }
    fn row(&mut self, protocol: &str, prefix: &str, key: &str, value: u64) -> Result<()> {
        let labels = LABELS.iter().find(|(name, _)| *name == protocol);
        let label = labels.and_then(|(_, list)| list.iter().find(|(name, ..)| *name == key));
        let kind = match key {
            "InDestUnreachs" => "input",
            "OutDestUnreachs" => "output",
            _ => "",
        };
        if !kind.is_empty() && protocol.starts_with("Icmp") {
            writeln!(self.w, "{:1$}ICMP {kind} histogram:", "", self.indent)?;
            self.indent = 8;
        }
        match label {
            Some((_, _, "")) => Ok(()),
            Some((_, always, text)) => {
                if value == 0 && !always {
                    return Ok(());
                }
                if !text.ends_with(": #") {
                    self.indent = 4
                }
                let text = text.replacen('#', &value.to_string(), 1);
                writeln!(self.w, "{:1$}{text}", "", self.indent)
            }
            None if value == 0 => Ok(()),
            None => writeln!(self.w, "{:1$}{prefix}{key}: {value}", "", self.indent),
        }
    }
}
/// A counter is unsigned, and the kernel writes a few with a sign.
fn number(word: &str) -> Result<u64> {
    let value: i128 = word.parse().map_err(|_| invalid())?;
    Ok(value as u64)
}

pub fn print(n: &Net, o: &Options, w: &mut dyn Write) -> Result<()> {
    if !matches!(o.families[..], [] | ["inet"] | ["inet6"]) {
        let families = o.families.join(",");
        let text = "No statistics support for specified address family";
        writeln!(w, "netstat: {text}: {families}")?;
        w.flush()?;
        return Err(refuse("", 1));
    }
    let six = o.family("inet6");
    let mut rows = Rows { w, indent: 4 };
    if six {
        if matches!(n.table("snmp6"), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return missing("snmp6", &mut rows);
        }
        let digit = |name: &str| name.find('6').map(|at| at + 1);
        listed(n, "snmp6", &digit, &|p| wanted(o, p), &mut rows)?;
        // The kernel counts TCP for both families at once.
        return table(n, "snmp", &|p| p == "Tcp" && wanted(o, p), &mut rows);
    }
    table(n, "snmp", &|p| wanted(o, p), &mut rows)?;
    table(n, "netstat", &|p| wanted(o, p), &mut rows)?;
    if wanted(o, "Sctp") {
        let whole = |name: &str| name.starts_with("Sctp").then_some(4);
        listed(n, "sctp/snmp", &whole, &|_| true, &mut rows)?
    }
    Ok(())
}
fn missing(file: &str, rows: &mut Rows) -> Result<()> {
    rows.w.flush()?;
    let text = format!("cannot open /proc/net/{file}: No such file or directory\n");
    io::stderr().write_all(text.as_bytes())
}
fn text(n: &Net, file: &str, rows: &mut Rows) -> Result<String> {
    match n.table(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if file == "snmp" {
                missing(file, rows)?
            }
            Ok(String::new())
        }
        data => String::from_utf8(data?).map_err(|_| invalid()),
    }
}
/// A table with a line of names for each protocol, and below it a line of
/// values.
fn table(n: &Net, file: &str, wanted: &dyn Fn(&str) -> bool, rows: &mut Rows) -> Result<()> {
    let data = text(n, file, rows)?;
    let mut lines = data.lines();
    while let (Some(keys), Some(values)) = (lines.next(), lines.next()) {
        let (Some((protocol, keys)), Some((again, values))) =
            (keys.split_once(':'), values.split_once(':'))
        else {
            return Err(invalid());
        };
        if again != protocol {
            return Err(invalid());
        }
        if !wanted(protocol) {
            continue;
        }
        rows.heading(protocol)?;
        for (key, value) in keys.split_whitespace().zip(values.split_whitespace()) {
            rows.row(protocol, "", key, number(value)?)?
        }
    }
    Ok(())
}
/// A table with a line for each counter, whose name begins with its protocol:
/// `prefix` gives the length of that.
fn listed(
    n: &Net,
    file: &str,
    prefix: &dyn Fn(&str) -> Option<usize>,
    wanted: &dyn Fn(&str) -> bool,
    rows: &mut Rows,
) -> Result<()> {
    let data = text(n, file, rows)?;
    let mut last = "";
    for line in data.lines() {
        let mut f = line.split_whitespace();
        let (Some(name), Some(value)) = (f.next(), f.next()) else {
            return Err(invalid());
        };
        let Some(length) = prefix(name) else {
            continue;
        };
        let (protocol, key) = name.split_at(length);
        if !wanted(protocol) {
            continue;
        }
        if protocol != last {
            rows.heading(protocol)?;
            last = protocol
        }
        rows.row(protocol, protocol, key, number(value)?)?
    }
    Ok(())
}
