//! What sar(1) reports: where each report comes from, its columns, and its rows.
use super::*;
use cpu::{Ticks, Work};
use history::Record;
use source::sys;
use std::borrow::Cow;

/// One report.
pub(super) struct Activity {
    /// Its name among the reports, which is also its type in sadf's exports.
    pub kind: &'static str,
    /// The option that asks for it.
    pub option: &'static str,
    /// The heading of its items, such as DEV. Some reports have one row and no item.
    pub item: &'static str,
    /// The heading of what follows the values.
    pub tail: &'static str,
    /// The files that it needs, by the names that `gather` knows.
    pub sources: &'static [&'static str],
    pub columns: &'static str,
    rows: fn(&Interval) -> Vec<Row>,
}
const fn activity(
    [kind, option, item, tail]: [&'static str; 4],
    sources: &'static [&'static str],
    columns: &'static str,
    rows: fn(&Interval) -> Vec<Row>,
) -> Activity {
    Activity {
        kind,
        option,
        item,
        tail,
        sources,
        columns,
        rows,
    }
}
/// The counters of protocols, in the order of the columns of their reports.
pub(super) const IP: &str =
    "InReceives ForwDatagrams InDelivers OutRequests ReasmReqds ReasmOKs FragOKs FragCreates";
pub(super) const IP_ERRORS: &str = "InHdrErrors InAddrErrors InUnknownProtos InDiscards OutDiscards OutNoRoutes ReasmFails FragFails";
pub(super) const ICMP: &str = "InMsgs OutMsgs InEchos InEchoReps OutEchos OutEchoReps InTimestamps InTimestampReps OutTimestamps OutTimestampReps InAddrMasks InAddrMaskReps OutAddrMasks OutAddrMaskReps";
pub(super) const ICMP_ERRORS: &str = "InErrors OutErrors InDestUnreachs OutDestUnreachs InTimeExcds OutTimeExcds InParmProbs OutParmProbs InSrcQuenchs OutSrcQuenchs InRedirects OutRedirects";
pub(super) const TCP: &str = "ActiveOpens PassiveOpens InSegs OutSegs";
pub(super) const TCP_ERRORS: &str = "AttemptFails EstabResets RetransSegs InErrs OutRsts";
pub(super) const UDP: &str = "InDatagrams OutDatagrams NoPorts InErrors";
pub(super) const IP6: &str = "InReceives OutForwDatagrams InDelivers OutRequests ReasmReqds ReasmOKs InMcastPkts OutMcastPkts FragOKs FragCreates";
pub(super) const IP6_ERRORS: &str = "InHdrErrors InAddrErrors InUnknownProtos InTooBigErrors InDiscards OutDiscards InNoRoutes OutNoRoutes ReasmFails FragFails InTruncatedPkts";
pub(super) const ICMP6: &str = "InMsgs OutMsgs InEchos InEchoReplies OutEchoReplies InGroupMembQueries InGroupMembResponses OutGroupMembResponses InGroupMembReductions OutGroupMembReductions InRouterSolicits OutRouterSolicits InRouterAdvertisements InNeighborSolicits OutNeighborSolicits InNeighborAdvertisements OutNeighborAdvertisements";
pub(super) const ICMP6_ERRORS: &str = "InErrors InDestUnreachs OutDestUnreachs InTimeExcds OutTimeExcds InParmProblems OutParmProblems InRedirects OutRedirects InPktTooBigs OutPktTooBigs";
/// The reports in the order that they are shown.
/// The counters of paging, for `total`.
pub(super) const PAGING: [&str; 10] = [
    "pgpgin",
    "pgpgout",
    "pgfault",
    "pgmajfault",
    "pgfree",
    "pgscan_kswapd",
    "pgscan_direct*",
    "pgsteal_*",
    "pgpromote_success",
    "pgdemote_*",
];
/// A line of the files of NFS, and the place in it. The first number of a line for a version
/// is how many follow.
pub(super) type Call = (&'static str, usize);
/// The calls of a client and of a server, those of NFS versions 3 and 4 together.
pub(super) const NFS: [&[Call]; 6] = [
    &[("rpc", 0)],
    &[("rpc", 1)],
    &[("proc3", 7), ("proc4", 2)],
    &[("proc3", 8), ("proc4", 3)],
    &[("proc3", 5), ("proc4", 18)],
    &[("proc3", 2), ("proc4", 19)],
];
pub(super) const NFSD: [&[Call]; 11] = [
    &[("rpc", 0)],
    &[("rpc", 1)],
    &[("net", 0)],
    &[("net", 1)],
    &[("net", 2)],
    &[("rc", 0)],
    &[("rc", 1)],
    &[("proc3", 7), ("proc4ops", 26)],
    &[("proc3", 8), ("proc4ops", 39)],
    &[("proc3", 5), ("proc4ops", 4)],
    &[("proc3", 2), ("proc4ops", 10)],
];

pub(super) static ACTIVITIES: &[Activity] = &[
    activity(
        ["CPU", "-u", "CPU", ""],
        &["stat"],
        "%user %nice %system %iowait %steal %idle",
        processors,
    ),
    activity(["tasks", "-w", "", ""], &["stat"], "proc/s cswch/s", |i| {
        i.rates("stat", &["processes", "ctxt"])
    }),
    activity(["intr", "-I", "INTR", ""], &["stat", "interrupts"], "", interrupts),
    activity(["swap-pages", "-W", "", ""], &["vmstat"], "pswpin/s pswpout/s", |i| {
        i.rates("vmstat", &["pswpin", "pswpout"])
    }),
    activity(
        ["paging", "-B", "", ""],
        &["vmstat"],
        "pgpgin/s pgpgout/s fault/s majflt/s pgfree/s pgscank/s pgscand/s pgsteal/s pgprom/s pgdem/s",
        |i| {
            i.rates("vmstat", &PAGING)
        },
    ),
    activity(
        ["io", "-b", "", ""],
        &["diskstats", "physical", "io"],
        "tps rtps wtps dtps bread/s bwrtn/s bdscd/s",
        transfers,
    ),
    activity(
        ["memory", "-r", "", ""],
        &["meminfo"],
        "kbmemfree kbavail kbmemused %memused kbbuffers kbcached kbcommit %commit kbactive kbinact kbdirty",
        memory,
    ),
    activity(
        ["swap", "-S", "", ""],
        &["meminfo"],
        "kbswpfree kbswpused %swpused kbswpcad %swpcad",
        swap,
    ),
    activity(
        ["hugepages", "-H", "", ""],
        &["meminfo"],
        "kbhugfree kbhugused %hugused kbhugrsvd kbhugsurp",
        huge_pages,
    ),
    activity(
        ["kernel", "-v", "", ""],
        &["sys/fs/dentry-state", "sys/fs/file-nr", "sys/fs/inode-state", "sys/kernel/pty/nr"],
        "dentunusd file-nr inode-nr pty-nr",
        kernel_tables,
    ),
    activity(
        ["queue", "-q LOAD", "", ""],
        &["loadavg", "stat"],
        "runq-sz plist-sz ldavg-1 ldavg-5 ldavg-15 blocked",
        queue,
    ),
    activity(
        ["serial", "-y", "TTY", ""],
        &["tty/driver/serial"],
        "rcvin/s xmtin/s framerr/s prtyerr/s brk/s ovrun/s",
        serial,
    ),
    activity(
        ["DEV", "-d", "DEV", ""],
        &["diskstats"],
        "tps rkB/s wkB/s dkB/s areq-sz aqu-sz await %util",
        disk_devices,
    ),
    activity(
        ["IFACE", "-n DEV", "IFACE", ""],
        &["net/dev", "net/speed"],
        "rxpck/s txpck/s rxkB/s txkB/s rxcmp/s txcmp/s rxmcst/s %ifutil",
        interfaces,
    ),
    activity(
        ["net-edev", "-n EDEV", "IFACE", ""],
        &["net/dev"],
        "rxerr/s txerr/s coll/s rxdrop/s txdrop/s txcarr/s rxfram/s rxfifo/s txfifo/s",
        |i| i.interfaces(|rate| [2, 10, 13, 3, 11, 14, 5, 4, 12].map(rate).to_vec()),
    ),
    activity(
        ["net-nfs", "-n NFS", "", ""],
        &["net/rpc/nfs"],
        "call/s retrans/s read/s write/s access/s getatt/s",
        nfs,
    ),
    activity(
        ["net-nfsd", "-n NFSD", "", ""],
        &["net/rpc/nfsd"],
        "scall/s badcall/s packet/s udp/s tcp/s hit/s miss/s sread/s swrite/s saccess/s sgetatt/s",
        nfsd,
    ),
    activity(
        ["net-sock", "-n SOCK", "", ""],
        &["net/sockstat"],
        "totsck tcpsck udpsck rawsck ip-frag tcp-tw",
        |i| {
            let list = [
                ("sockets", "used"),
                ("TCP", "inuse"),
                ("UDP", "inuse"),
                ("RAW", "inuse"),
                ("FRAG", "inuse"),
                ("TCP", "tw"),
            ];
            i.sockets("net/sockstat", &list)
        },
    ),
    activity(
        ["net-ip", "-n IP", "", ""],
        &["net/snmp"],
        "irec/s fwddgm/s idel/s orq/s asmrq/s asmok/s fragok/s fragcrt/s",
        |i| i.protocol("Ip", IP),
    ),
    activity(
        ["net-eip", "-n EIP", "", ""],
        &["net/snmp"],
        "ihdrerr/s iadrerr/s iukwnpr/s idisc/s odisc/s onort/s asmf/s fragf/s",
        |i| i.protocol("Ip", IP_ERRORS),
    ),
    activity(
        ["net-icmp", "-n ICMP", "", ""],
        &["net/snmp"],
        "imsg/s omsg/s iech/s iechr/s oech/s oechr/s itm/s itmr/s otm/s otmr/s iadrmk/s iadrmkr/s oadrmk/s oadrmkr/s",
        |i| i.protocol("Icmp", ICMP),
    ),
    activity(
        ["net-eicmp", "-n EICMP", "", ""],
        &["net/snmp"],
        "ierr/s oerr/s idstunr/s odstunr/s itmex/s otmex/s iparmpb/s oparmpb/s isrcq/s osrcq/s iredir/s oredir/s",
        |i| i.protocol("Icmp", ICMP_ERRORS),
    ),
    activity(
        ["net-tcp", "-n TCP", "", ""],
        &["net/snmp"],
        "active/s passive/s iseg/s oseg/s",
        |i| i.protocol("Tcp", TCP),
    ),
    activity(
        ["net-etcp", "-n ETCP", "", ""],
        &["net/snmp"],
        "atmptf/s estres/s retrans/s isegerr/s orsts/s",
        |i| i.protocol("Tcp", TCP_ERRORS),
    ),
    activity(
        ["net-udp", "-n UDP", "", ""],
        &["net/snmp"],
        "idgm/s odgm/s noport/s idgmerr/s",
        |i| i.protocol("Udp", UDP),
    ),
    activity(
        ["net-sock6", "-n SOCK6", "", ""],
        &["net/sockstat6"],
        "tcp6sck udp6sck raw6sck ip6-frag",
        |i| {
            let list = ["TCP6", "UDP6", "RAW6", "FRAG6"].map(|name| (name, "inuse"));
            i.sockets("net/sockstat6", &list)
        },
    ),
    activity(
        ["net-ip6", "-n IP6", "", ""],
        &["net/snmp6"],
        "irec6/s fwddgm6/s idel6/s orq6/s asmrq6/s asmok6/s imcpck6/s omcpck6/s fragok6/s fragcr6/s",
        |i| i.protocol6("Ip6", IP6),
    ),
    activity(
        ["net-eip6", "-n EIP6", "", ""],
        &["net/snmp6"],
        "ihdrer6/s iadrer6/s iukwnp6/s i2big6/s idisc6/s odisc6/s inort6/s onort6/s asmf6/s fragf6/s itrpck6/s",
        |i| i.protocol6("Ip6", IP6_ERRORS),
    ),
    activity(
        ["net-icmp6", "-n ICMP6", "", ""],
        &["net/snmp6"],
        "imsg6/s omsg6/s iech6/s iechr6/s oechr6/s igmbq6/s igmbr6/s ogmbr6/s igmbrd6/s ogmbrd6/s irtsol6/s ortsol6/s irtad6/s inbsol6/s onbsol6/s inbad6/s onbad6/s",
        |i| i.protocol6("Icmp6", ICMP6),
    ),
    activity(
        ["net-eicmp6", "-n EICMP6", "", ""],
        &["net/snmp6"],
        "ierr6/s idtunr6/s odtunr6/s itmex6/s otmex6/s iprmpb6/s oprmpb6/s iredir6/s oredir6/s ipck2b6/s opck2b6/s",
        |i| i.protocol6("Icmp6", ICMP6_ERRORS),
    ),
    activity(
        ["net-udp6", "-n UDP6", "", ""],
        &["net/snmp6"],
        "idgm6/s odgm6/s noport6/s idgmer6/s",
        |i| i.protocol6("Udp6", UDP),
    ),
    activity(
        ["fchost", "-n FC", "", "FCHOST"],
        &["fc"],
        "fch_rxf/s fch_txf/s fch_rxw/s fch_txw/s",
        |i| {
            i.items("fc", |_, now, old| {
                Row::tailed(now[0], (1..5).map(|n| i.rate(now, old, n)).collect())
            })
        },
    ),
    activity(
        ["softnet", "-n SOFT", "CPU", ""],
        &["net/softnet_stat"],
        "total/s dropd/s squeezd/s rx_rps/s flw_lim/s blg_len",
        softnet,
    ),
    activity(["cpu-frequency", "-m CPU", "CPU", ""], &["mhz"], "MHz", |i| {
        i.mean("mhz", |now, _| [number(now.get(1)), 1.])
    }),
    activity(["fan", "-m FAN", "FAN", "DEVICE"], &["fan"], "rpm drpm", |i| {
        i.items("fan", |_, now, _| {
            let [speed, low] = [2, 3].map(|n| number(now.get(n)));
            Row::sensor(now, vec![speed, speed - low])
        })
    }),
    activity(["temperature", "-m TEMP", "TEMP", "DEVICE"], &["temp"], "degC %temp", |i| {
        i.items("temp", |_, now, _| Row::sensor(now, scaled(now)))
    }),
    activity(["voltage", "-m IN", "IN", "DEVICE"], &["in"], "inV %in", |i| {
        i.items("in", |_, now, _| Row::sensor(now, scaled(now)))
    }),
    activity(["cpu-weighted-frequency", "-m FREQ", "CPU", ""], &["freq"], "wghMHz", |i| {
        i.mean("freq", |now, old| {
            let spent = |n: usize| i.rate(now, old, n);
            let pairs = (1..now.len()).step_by(2);
            let time: f64 = pairs.clone().map(|n| spent(n + 1)).sum();
            let cycles: f64 = pairs.map(|n| number(now.get(n)) * spent(n + 1)).sum();
            [cycles / 1000., time]
        })
    }),
    activity(
        ["battery", "-m BAT", "BAT", "status"],
        &["battery"],
        "%cap cap/min",
        |i| {
            i.items("battery", |_, now, old| {
                let level = number(now.get(1));
                let before = old.map_or(0., |old| number(old.get(1)));
                let state = match now.get(2).copied().unwrap_or_default() {
                    b"Full" => "↑",
                    b"Charging" => "↗",
                    b"Not charging" => "→",
                    b"Discharging" => "↘",
                    _ => "?",
                };
                Row {
                    label: now[0].to_vec(),
                    values: vec![level, (level - before) * 60. / i.dt],
                    tail: state.into(),
                }
            })
        },
    ),
    activity(
        ["usb-devices", "-m USB", "BUS", "manufact                product"],
        &["usb"],
        "idvendor idprod maxpower",
        |i| {
            i.items("usb", |_, now, _| {
                let hex = |n: usize| {
                    let text = now.get(n).and_then(|text| std::str::from_utf8(text).ok());
                    text.and_then(|text| u32::from_str_radix(text, 16).ok()).map_or(0., f64::from)
                };
                let text = |n: usize| now.get(n).copied().unwrap_or_default();
                Row {
                    label: now[0].to_vec(),
                    values: vec![hex(1), hex(2), number(now.get(3))],
                    tail: [text(4), text(5)].join(&b'\t'),
                }
            })
        },
    ),
    activity(
        ["filesystems", "-F", "", "FILESYSTEM"],
        &["filesystems"],
        "MBfsfree MBfsused %fsused %ufsused Ifree Iused %Iused",
        filesystems,
    ),
    activity(
        ["psi-cpu", "-q CPU", "", ""],
        &["pressure/cpu"],
        "%scpu-10 %scpu-60 %scpu-300 %scpu",
        |i| i.pressure("pressure/cpu", &["some"]),
    ),
    activity(
        ["psi-io", "-q IO", "", ""],
        &["pressure/io"],
        "%sio-10 %sio-60 %sio-300 %sio %fio-10 %fio-60 %fio-300 %fio",
        |i| i.pressure("pressure/io", &["some", "full"]),
    ),
    activity(
        ["psi-mem", "-q MEM", "", ""],
        &["pressure/memory"],
        "%smem-10 %smem-60 %smem-300 %smem %fmem-10 %fmem-60 %fmem-300 %fmem",
        |i| i.pressure("pressure/memory", &["some", "full"]),
    ),
];

/// A list of an option, such as sda,sdb for --dev, or 0,2-4,8- for -P.
#[derive(Default)]
pub(super) struct Items {
    names: Vec<Vec<u8>>,
    ranges: Vec<(u32, u32)>,
}
impl Items {
    pub fn names(list: &[u8]) -> Self {
        Self {
            names: list.split(|&b| b == b',').map(<[u8]>::to_vec).collect(),
            ranges: Vec::new(),
        }
    }
    pub fn numbers(list: &[u8]) -> Self {
        let mut items = Self::default();
        for item in list.split(|&b| b == b',').filter(|item| !item.is_empty()) {
            let end = item.iter().position(|&b| b == b'-').unwrap_or(item.len());
            let (first, last) = item.split_at(end);
            let last = match last {
                b"" => parse(first).ok(),
                b"-" => Some(u32::MAX),
                _ => parse(&last[1..]).ok(),
            };
            match parse(first).ok().zip(last) {
                Some(range) => items.ranges.push(range),
                None => items.names.push(item.to_vec()),
            }
        }
        items
    }
    /// The processors of -P, where ALL is each of them and `all` them together.
    pub fn processors(list: &[u8]) -> Result<Self> {
        if list == b"ALL" {
            return Self::processors(b"all,0-");
        }
        let items = Self::numbers(list);
        let good = items.names.iter().all(|name| name == b"all")
            && items.ranges.iter().all(|(first, last)| first <= last);
        good.then_some(items).ok_or_else(bad)
    }
    pub fn has(&self, name: &[u8]) -> bool {
        let within = |n: u32| {
            self.ranges
                .iter()
                .any(|&(first, last)| (first..=last).contains(&n))
        };
        self.names.iter().any(|item| item == name) || parse(name).is_ok_and(within)
    }
}
/// Which reports and items the options ask for.
#[derive(Default)]
pub(super) struct Choice {
    /// The options of the reports, such as "-n IP".
    pub asked: BTreeSet<&'static str>,
    /// Those that -A or a keyword of several reports adds, where the system has them.
    pub added: BTreeSet<&'static str>,
    pub every: bool,
    pub all_cpu: bool,
    pub all_memory: bool,
    pub mounts: bool,
    /// -I SUM.
    pub sum: bool,
    pub cpus: Option<Items>,
    pub interrupts: Option<Items>,
    pub devices: Option<Items>,
    pub interfaces: Option<Items>,
    pub filesystems: Option<Items>,
    pub persistent: Option<Vec<u8>>,
    /// -z, which leaves out what did nothing.
    pub busy: bool,
    /// A report of this moment, which leaves out the partitions.
    pub live: bool,
}
impl Choice {
    pub fn list(&self) -> Vec<&'static Activity> {
        let asked = |a: &&Activity| {
            self.asked.contains(a.option) || self.added.contains(a.option) || self.every
        };
        let mut list: Vec<_> = ACTIVITIES.iter().filter(asked).collect();
        if list.is_empty() {
            list.push(&ACTIVITIES[0]);
        }
        list
    }
    /// Whether -z can leave out an item of a report at some times, so that each needs its
    /// heading.
    pub fn changes(&self, activity: &Activity) -> bool {
        const LISTS: [&str; 6] = [
            "serial",
            "DEV",
            "IFACE",
            "net-edev",
            "softnet",
            "filesystems",
        ];
        self.busy && LISTS.contains(&activity.kind)
    }
    /// Whether the memory has all of its columns.
    pub fn all_memory(&self) -> bool {
        self.all_memory || self.every
    }
    /// Whether an interrupt is shown, or their `sum`.
    pub fn interrupt(&self, name: &[u8]) -> bool {
        match &self.interrupts {
            Some(list) if list.has(name) => true,
            _ if self.sum => name == b"sum",
            list => list.is_none(),
        }
    }
    pub fn cpu(&self, id: &[u8]) -> bool {
        match &self.cpus {
            Some(cpus) => cpus.has(id),
            None => self.every || id == b"all",
        }
    }
}

#[derive(Default)]
pub(super) struct Row {
    pub label: Vec<u8>,
    /// What the system does not count is not a number.
    pub values: Vec<f64>,
    pub tail: Vec<u8>,
}
impl Row {
    fn new(label: &[u8], values: Vec<f64>) -> Self {
        Self {
            label: label.to_vec(),
            values,
            tail: Vec::new(),
        }
    }
    /// The names of a USB device's maker and of the device.
    pub fn usb_names(&self) -> (&[u8], &[u8]) {
        let end = self
            .tail
            .iter()
            .position(|&b| b == b'\t')
            .unwrap_or(self.tail.len());
        let (maker, device) = self.tail.split_at(end);
        (maker, device.get(1..).unwrap_or_default())
    }
    fn tailed(tail: &[u8], values: Vec<f64>) -> Self {
        Self {
            tail: tail.to_vec(),
            ..Self::new(b"", values)
        }
    }
    /// A row for a line of a hardware monitor: its number, its device, and the reading.
    fn sensor(line: &[&[u8]], values: Vec<f64>) -> Self {
        Self {
            tail: line.get(1).copied().unwrap_or_default().to_vec(),
            ..Self::new(line[0], values)
        }
    }
}
/// A report's rows for one interval.
pub(super) struct Table {
    pub activity: &'static Activity,
    pub columns: Cow<'static, str>,
    pub tail: &'static str,
    pub rows: Vec<Row>,
}
type Map = BTreeMap<Vec<u8>, Vec<u64>>;
/// The counters of a file by the words that start its lines.
pub(super) fn counters(data: &[u8]) -> Map {
    lines(data)
        .filter_map(|line| {
            let mut words = words(line);
            let name = words.next()?;
            let name = name.strip_suffix(b":").unwrap_or(name).to_vec();
            Some((name, words.map_while(|word| parse(word).ok()).collect()))
        })
        .collect()
}
/// Whether a table of interrupts has them for all processors together, and their sum.
pub(super) fn together(table: &[u8]) -> bool {
    table.starts_with(b"all\n")
}
/// The first number after a name, or for one that ends in * the sum of what starts with it.
pub(super) fn total(map: &Map, name: &str) -> Option<u64> {
    let first = |values: &Vec<u64>| values.first().copied();
    let Some(start) = name.strip_suffix('*') else {
        return map.get(name.as_bytes()).and_then(first);
    };
    let found = map
        .iter()
        .filter(|(key, _)| key.starts_with(start.as_bytes()));
    let found = found.filter_map(|(_, values)| first(values));
    found.reduce(u64::saturating_add)
}
/// The counters of a protocol in proc_net(5)'s snmp, which has a line of names and then one
/// of values.
pub(super) fn protocol(data: &[u8], protocol: &str) -> BTreeMap<Vec<u8>, u64> {
    let mut rows = lines(data).filter_map(|line| {
        let rest = line.strip_prefix(protocol.as_bytes())?;
        rest.strip_prefix(b":")
    });
    let (names, values) = (
        rows.next().unwrap_or_default(),
        rows.next().unwrap_or_default(),
    );
    words(names)
        .zip(words(values))
        .filter_map(|(name, value)| Some((name.to_vec(), parse(value).ok()?)))
        .collect()
}
/// How many sockets there are, from a line and the name of the number in it.
pub(super) fn sockets(data: &[u8], name: &str, key: &str) -> Option<u64> {
    let start = |line: &&[u8]| words(line).next() == Some(format!("{name}:").as_bytes());
    let line = lines(data).find(start)?;
    let mut words = words(line).skip_while(|word| *word != key.as_bytes());
    parse(words.nth(1)?).ok()
}
/// The serial ports that have hardware, with what each received, sent, and lost.
pub(super) fn ports(data: &[u8]) -> impl Iterator<Item = (Vec<u8>, [u64; 6])> + '_ {
    lines(data).filter_map(|line| {
        let mut fields = words(line);
        let port = fields.next()?.strip_suffix(b":")?.to_vec();
        let fields: Vec<_> = fields.collect();
        let count = |name: &str| {
            fields
                .iter()
                .find_map(|field| parse(field.strip_prefix(name.as_bytes())?).ok())
        };
        // A port without these has no hardware.
        count("tx:")?;
        Some((
            port,
            ["rx:", "tx:", "fe:", "pe:", "brk:", "oe:"].map(|name| count(name).unwrap_or(0)),
        ))
    })
}
/// The packets that each processor had from the network.
pub(super) fn queues(data: &[u8]) -> BTreeMap<u32, [u64; 6]> {
    lines(data)
        .enumerate()
        .map(|(place, line)| {
            let hex = |text: &[u8]| {
                std::str::from_utf8(text)
                    .ok()
                    .and_then(|text| u64::from_str_radix(text, 16).ok())
            };
            let fields: Vec<_> = words(line).map(|text| hex(text).unwrap_or(0)).collect();
            // An older kernel does not say whose line it is.
            let cpu = fields.get(12).map_or(place as u32, |&n| n as u32);
            let field = |n: usize| fields.get(n).copied().unwrap_or(0);
            (cpu, [0, 1, 2, 9, 10, 11].map(field))
        })
        .collect()
}
fn number(text: Option<&&[u8]>) -> f64 {
    let value = text.and_then(|text| parse(text).ok());
    value.filter(|n: &f64| n.is_finite()).unwrap_or(f64::NAN)
}
/// A sensor's value in units, and where it is between its limits.
fn scaled(line: &[&[u8]]) -> Vec<f64> {
    let [value, low, high] = [2, 3, 4].map(|n| number(line.get(n)));
    vec![value / 1000., ratio((value - low) * 100., high - low)]
}

/// Two readings, and the time between them.
pub(super) struct Interval<'a> {
    pub choice: &'a Choice,
    pub old: &'a Record,
    pub now: &'a Record,
    pub dt: f64,
    /// Whether this is the whole time, for the averages.
    pub whole: bool,
}
impl Interval<'_> {
    pub fn table(&self, activity: &'static Activity) -> Table {
        let choice = self.choice;
        let columns: Cow<str> = match activity.kind {
            "CPU" if choice.all_cpu => {
                "%usr %nice %sys %iowait %steal %irq %soft %guest %gnice %idle".into()
            }
            "memory" if choice.all_memory || choice.every => {
                let more = " kbanonpg kbslab kbkstack kbpgtbl kbvmused";
                [activity.columns, more].concat().into()
            }
            "intr" => {
                let cpus = self.interrupt_columns().into_iter();
                cpus.map(|(name, _)| name)
                    .collect::<Vec<_>>()
                    .join(" ")
                    .into()
            }
            _ => activity.columns.into(),
        };
        let mut rows = (activity.rows)(self);
        // A file that the older reading does not have says nothing about what the counters
        // gained since then. The disks that are hardware and the speeds are no counters.
        let mut counted = activity.sources.iter().filter(|source| {
            let there = |record: &Record| record.fields.contains_key(source.as_bytes());
            !matches!(**source, "physical" | "net/speed") && there(self.now) && !there(self.old)
        });
        if !self.since_boot() && counted.next().is_some() {
            for row in &mut rows {
                for (column, value) in columns.split_whitespace().zip(&mut row.values) {
                    if sar::rate(activity.kind, column) {
                        *value = f64::NAN;
                    }
                }
            }
        }
        Table {
            activity,
            columns,
            tail: match activity.kind {
                "filesystems" if choice.mounts => "MOUNTPOINT",
                _ => activity.tail,
            },
            rows,
        }
    }
    /// Whether there is no older reading, and all counters are from zero.
    fn since_boot(&self) -> bool {
        self.old.fields.is_empty()
    }
    /// What a counter gained in a second. One that only the new reading has is not a number.
    fn gained(&self, now: Option<u64>, old: Option<u64>) -> f64 {
        let old = old.or(self.since_boot().then_some(0));
        now.zip(old).map_or(f64::NAN, |(now, old)| {
            now.saturating_sub(old) as f64 / self.dt
        })
    }
    fn maps(&self, source: &str) -> [Map; 2] {
        [self.now, self.old].map(|record| counters(record.get(source.as_bytes())))
    }
    /// A row of rates, by names that `total` takes.
    fn rates(&self, source: &str, names: &[&str]) -> Vec<Row> {
        let maps = self.maps(source);
        let rate = |name: &&str| {
            let [now, old] = maps.each_ref().map(|map| total(map, name));
            self.gained(now, old)
        };
        vec![Row::new(b"", names.iter().map(rate).collect())]
    }
    fn protocol(&self, protocol: &str, names: &str) -> Vec<Row> {
        let read = |record: &Record| self::protocol(record.get(b"net/snmp"), protocol);
        let [now, old] = [self.now, self.old].map(read);
        let rate = |name: &str| {
            let [now, old] = [&now, &old].map(|map| map.get(name.as_bytes()).copied());
            self.gained(now, old)
        };
        vec![Row::new(b"", names.split(' ').map(rate).collect())]
    }
    fn protocol6(&self, protocol: &str, names: &str) -> Vec<Row> {
        let names: Vec<_> = names
            .split(' ')
            .map(|name| [protocol, name].concat())
            .collect();
        self.rates(
            "net/snmp6",
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    }
    fn sockets(&self, source: &str, list: &[(&str, &str)]) -> Vec<Row> {
        let data = self.now.get(source.as_bytes());
        let count = |&(name, key): &(&str, &str)| {
            self::sockets(data, name, key).map_or(f64::NAN, |n| n as f64)
        };
        vec![Row::new(b"", list.iter().map(count).collect())]
    }
    fn pressure(&self, source: &str, kinds: &[&str]) -> Vec<Row> {
        let read = |record: &Record, kind: &str| -> [f64; 4] {
            let data = record.get(source.as_bytes());
            let line = lines(data).find(|line| words(line).next() == Some(kind.as_bytes()));
            let mut values = words(line.unwrap_or_default()).skip(1);
            std::array::from_fn(|_| {
                let value = values.next()?;
                let start = value.iter().position(|&b| b == b'=')? + 1;
                parse(&value[start..]).ok()
            })
            .map(|value: Option<f64>| value.unwrap_or(f64::NAN))
        };
        let values = kinds.iter().flat_map(|kind| {
            let (now, old) = (read(self.now, kind), read(self.old, kind));
            let before = if old[3].is_nan() { 0. } else { old[3] };
            // The total is in microseconds.
            let share = (now[3] - before).max(0.) / self.dt / 10_000.;
            [now[0], now[1], now[2], share]
        });
        vec![Row::new(b"", values.collect())]
    }
    /// A row for each line of one of our own tables, whose fields have a tab between them,
    /// beside the older line of the same item.
    fn items(
        &self,
        source: &str,
        row: impl Fn(&Self, &[&[u8]], Option<&[&[u8]]>) -> Row,
    ) -> Vec<Row> {
        let [now, old] = [self.now, self.old].map(|record| {
            let split = |line| <[u8]>::split(line, |&b| b == b'\t').collect::<Vec<_>>();
            lines(record.get(source.as_bytes()))
                .map(split)
                .collect::<Vec<_>>()
        });
        now.iter()
            .map(|line| {
                let old = old.iter().find(|old| old[0] == line[0]);
                row(self, line, old.map(Vec::as_slice))
            })
            .collect()
    }
    fn rate(&self, now: &[&[u8]], old: Option<&[&[u8]]>, n: usize) -> f64 {
        let count = |line: &[&[u8]]| line.get(n).and_then(|text| parse::<u64>(text).ok());
        let old = old.and_then(count).unwrap_or(0);
        count(now).map_or(f64::NAN, |now| now.saturating_sub(old) as f64 / self.dt)
    }
    /// A mean for each processor, from its sum and weight, and that of all together.
    fn mean(
        &self,
        source: &str,
        value: impl Fn(&[&[u8]], Option<&[&[u8]]>) -> [f64; 2],
    ) -> Vec<Row> {
        let mut rows = self.items(source, |_, now, old| {
            Row::new(now[0], value(now, old).to_vec())
        });
        let sum = |n: usize| rows.iter().map(|row| row.values[n]).sum();
        rows.insert(0, Row::new(b"all", vec![sum(0), sum(1)]));
        for row in &mut rows {
            row.values = vec![ratio(row.values[0], row.values[1])];
        }
        rows.retain(|row| self.choice.cpu(&row.label));
        rows
    }
    fn interfaces(&self, values: impl Fn(&dyn Fn(usize) -> f64) -> Vec<f64>) -> Vec<Row> {
        let mut rows = Vec::new();
        let old = whole_counters(self.old, "net/dev");
        for (name, now) in &whole_counters(self.now, "net/dev") {
            if self
                .choice
                .interfaces
                .as_ref()
                .is_some_and(|list| !list.has(name))
            {
                continue;
            }
            let old = old.iter().find(|(key, _)| key == name);
            // An interface that went and came back counts from zero.
            let old = old.filter(|(_, old)| !restarted(now, old, &NET_PAIRS));
            let before = |n: usize| old.and_then(|(_, old)| old.get(n)).copied().unwrap_or(0);
            let rate = |n: usize| match now[n] {
                UNCOUNTED => f64::NAN,
                now => now.saturating_sub(before(n)) as f64 / self.dt,
            };
            let row = Row::new(name, values(&rate));
            if !self.choice.busy || row.values.iter().any(|&n| n > 0.) {
                rows.push(row);
            }
        }
        rows
    }
    /// The columns of the interrupt table: all processors together, and each with its places
    /// in a line of this reading and of the one before. A processor that came since then has
    /// no column yet.
    fn interrupt_columns(&self) -> Vec<(String, Place)> {
        let [now, old] = [self.now, self.old].map(|record| {
            let head = lines(record.get(b"interrupts")).next();
            words(head.unwrap_or_default()).collect::<Vec<_>>()
        });
        let mut columns = Vec::new();
        if self.choice.cpu(b"all") {
            columns.push(("all".to_owned(), Place::All));
        }
        let shown = |id: &[u8]| parse::<u32>(id).is_ok() && self.choice.cpu(id);
        for (i, name) in now.iter().enumerate() {
            let before = match old.is_empty() || old.get(i) == Some(name) {
                true => Some(i),
                false => old.iter().position(|old| old == name),
            };
            if let Some(before) = before.filter(|_| name.strip_prefix(b"CPU").is_some_and(shown)) {
                let name = String::from_utf8_lossy(name).into_owned();
                columns.push((name, Place::At([i, before])));
            }
        }
        if self.whole {
            // One that went is in the averages with what it did until then.
            for &id in self.now.past.interrupts.keys() {
                let name = format!("CPU{id}");
                let before = old.iter().position(|old| *old == name.as_bytes());
                if let Some(before) = before.filter(|_| shown(id.to_string().as_bytes())) {
                    columns.push((name, Place::Gone(id, before)));
                }
            }
            let id = |name: &str| {
                name.strip_prefix("CPU")
                    .and_then(|id| id.parse::<u32>().ok())
            };
            columns.sort_by_key(|(name, _)| id(name));
        }
        columns
    }
}
/// Where the counts of a column of interrupts are.
enum Place {
    /// All processors together.
    All,
    /// In the lines of this reading and of the one before.
    At([usize; 2]),
    /// A processor that went, by its number, and its place in the older line.
    Gone(u32, usize),
}
/// The counters that grow together, for `restarted`: the transfers and the sectors that a
/// disk read, wrote, and discarded, and the bytes and the packets of an interface.
const DISK_PAIRS: [(usize, usize); 3] = [(0, 2), (4, 6), (11, 13)];
const NET_PAIRS: [(usize, usize); 2] = [(0, 1), (8, 9)];
/// The counters of a source as the kernel shows them, by the names of the devices.
fn raw(record: &Record, source: &str) -> Vec<(Vec<u8>, Vec<u64>)> {
    let table = lines(record.get(source.as_bytes()));
    if source == "net/dev" {
        return table.filter_map(interface).collect();
    }
    table.filter_map(disk_counters).collect()
}
/// What `now` has to keep of the readings up to `old`, which came before it.
pub(super) fn past(old: &Record, now: &Record) -> history::Past {
    let mut past = history::Past::default();
    for (source, pairs) in [("diskstats", &DISK_PAIRS[..]), ("net/dev", &NET_PAIRS[..])] {
        let before: BTreeMap<_, _> = raw(old, source).into_iter().collect();
        for (name, now) in raw(now, source) {
            let Some(before) = before.get(&name).filter(|old| old.len() == now.len()) else {
                continue;
            };
            if restarted(&now, before, pairs) {
                continue;
            }
            let key = (source, name);
            let mut wraps = old.past.wraps.get(&key).cloned().unwrap_or_default();
            wraps.resize(now.len(), 0);
            for (count, (&now, &old)) in wraps.iter_mut().zip(now.iter().zip(before)) {
                *count += u64::from(wrapped(now, old));
            }
            if wraps.iter().any(|&count| count > 0) {
                past.wraps.insert(key, wraps);
            }
        }
    }
    let head = |record: &Record| -> Vec<Option<u32>> {
        let head = lines(record.get(b"interrupts")).next().unwrap_or_default();
        words(head)
            .map(|name| parse(name.strip_prefix(b"CPU")?).ok())
            .collect()
    };
    let (here, there) = (head(now), head(old));
    past.interrupts = old.past.interrupts.clone();
    past.interrupts.retain(|id, _| !here.contains(&Some(*id)));
    if there.iter().any(|id| !here.contains(id)) {
        for (name, counts) in counters(old.get(b"interrupts")) {
            for (id, count) in there.iter().zip(counts) {
                if let Some(id) = id.filter(|_| !here.contains(id)) {
                    let gone = past.interrupts.entry(id).or_default();
                    gone.insert(name.clone(), count);
                }
            }
        }
    }
    past
}
/// Whether a device was replaced, which starts all of its counters over. `pairs` are the
/// places of counters that only grow together, such as the bytes and the packets that an
/// interface sent. One that wraps goes back alone.
fn restarted(now: &[u64], old: &[u64], pairs: &[(usize, usize)]) -> bool {
    let back = |n: usize| now[n] < old[n];
    pairs.iter().any(|&(a, b)| back(a) && back(b))
}
/// Whether a counter went around. The kernel or a driver may keep only 32 bits of one, as the
/// kernel's iostats documentation says of the times of a disk.
fn wrapped(now: u64, old: u64) -> bool {
    const HALF: u64 = 1 << 31;
    now < HALF && (HALF..HALF * 2).contains(&old)
}
/// The counters of the devices of a source, each with the times that it went around.
fn whole_counters(record: &Record, source: &'static str) -> Vec<(Vec<u8>, Vec<u64>)> {
    let mut table = raw(record, source);
    for (name, counters) in &mut table {
        let wraps = record.past.wraps.get(&(source, name.clone()));
        for (counter, wraps) in counters.iter_mut().zip(wraps.into_iter().flatten()) {
            *counter = counter.saturating_add(wraps << 32);
        }
    }
    table
}
/// A counter that the system does not have, which is a - in its table.
const UNCOUNTED: u64 = u64::MAX;
/// A line of an interface with its counters, a name being all before the last colon.
pub(super) fn interface(line: &[u8]) -> Option<(Vec<u8>, Vec<u64>)> {
    let end = line.iter().rposition(|&b| b == b':')?;
    let values: Vec<_> = words(&line[end + 1..])
        .map_while(|n| match n {
            b"-" => Some(UNCOUNTED),
            n => parse(n).ok(),
        })
        .collect();
    (values.len() >= 16).then(|| (line[..end].trim_ascii().to_vec(), values))
}
/// A line of a disk with its counters.
fn disk_counters(line: &[u8]) -> Option<(Vec<u8>, Vec<u64>)> {
    let mut fields = words(line);
    let name = fields.nth(2)?;
    let values: Vec<u64> = fields.map_while(|n| parse(n).ok()).collect();
    Some((name.to_vec(), array::<17>(&values).to_vec()))
}
fn interfaces(i: &Interval) -> Vec<Row> {
    let speeds: BTreeMap<_, _> = lines(i.now.get(b"net/speed"))
        .map(|line| {
            let mut fields = line.split(|&b| b == b'\t');
            let mut next = || fields.next().unwrap_or_default();
            let name = next();
            // Megabits a second, and whether both directions have them.
            (
                name,
                (parse::<f64>(next()).unwrap_or(0.), next() == b"full"),
            )
        })
        .collect();
    let mut rows = i.interfaces(|rate| {
        let [received, sent] = [0, 8].map(rate);
        vec![rate(1), rate(9), received, sent, rate(6), rate(15), rate(7)]
    });
    for row in &mut rows {
        let [received, sent] = [row.values[2], row.values[3]];
        let used = match speeds.get(row.label.as_slice()) {
            Some(&(speed, full)) if speed > 0. => {
                let bytes = if full {
                    received.max(sent)
                } else {
                    received + sent
                };
                bytes * 8. / (speed * 1e6) * 100.
            }
            // A system that does not count all of these does not tell the speeds either.
            _ if row.values[4].is_nan() => f64::NAN,
            _ => 0.,
        };
        (row.values[2], row.values[3]) = (received / 1024., sent / 1024.);
        row.values.push(used);
    }
    rows
}
fn processors(i: &Interval) -> Vec<Row> {
    let table = |record: &Record, name: &[u8]| -> BTreeMap<Option<u32>, Ticks> {
        let rows = counters(record.get(name)).into_iter();
        rows.filter_map(|(name, ticks)| {
            let id = name.strip_prefix(b"cpu")?;
            let id = if id.is_empty() {
                None
            } else {
                Some(parse(id).ok()?)
            };
            Some((id, array(&ticks)))
        })
        .collect()
    };
    let (now, there) = (table(i.now, b"stat"), table(i.old, b"stat"));
    let (gone, mut old) = (table(i.now, history::GONE), table(i.old, history::GONE));
    let start = there.is_empty();
    old.extend(there.iter().map(|(&id, &ticks)| (id, ticks)));
    let mut works = BTreeMap::new();
    let mut sum = Work::default();
    for (&id, ticks) in &now {
        // A processor that came in this interval has no line yet.
        let zero = start.then_some(&[0; 10]);
        if let Some(before) = old.get(&id).or(zero) {
            let work = Work::between(before, ticks, i.dt);
            if id.is_some() {
                sum.add(&work);
            }
            works.insert(id, work);
        }
    }
    if i.whole {
        // One that went is in the averages with what it did until then.
        for (&id, before) in there.iter().filter(|(id, _)| !now.contains_key(id)) {
            let work = Work::between(before, gone.get(&id).unwrap_or(before), i.dt);
            sum.add(&work);
            works.insert(id, work);
        }
    }
    // The sum of the kernel also has those that went.
    if now.len() > 1 {
        works.insert(None, sum);
    }
    let mut rows = Vec::new();
    for (id, work) in works {
        let id = id.map_or("all".to_owned(), |id| id.to_string());
        if !i.choice.cpu(id.as_bytes()) {
            continue;
        }
        let values = if i.choice.all_cpu {
            let [usr, nice, sys, wait, irq, soft, steal, guest, gnice, idle] = work.shares();
            vec![usr, nice, sys, wait, steal, irq, soft, guest, gnice, idle]
        } else {
            work.compact().to_vec()
        };
        rows.push(Row::new(id.as_bytes(), values));
    }
    rows
}
fn interrupts(i: &Interval) -> Vec<Row> {
    let shown = |name: &[u8]| i.choice.interrupt(name);
    let [now, old] = i.maps("interrupts");
    let columns = i.interrupt_columns();
    let mut sum = vec![0.; columns.len()];
    let mut totals = [0; 2];
    let mut rows = Vec::new();
    let together = together(i.now.get(b"interrupts"));
    let mut own = None;
    for name in lines(i.now.get(b"interrupts"))
        .skip(1)
        .filter_map(|line| words(line).next())
    {
        let name = name.strip_suffix(b":").unwrap_or(name);
        let (Some(now), old) = (now.get(name), old.get(name)) else {
            continue;
        };
        let old: &[u64] = old.map_or(&[], |old| old);
        let change = |now: u64, old: u64| now.saturating_sub(old) as f64 / i.dt;
        let total = [now, old].map(|row| row.iter().fold(0, |sum: u64, &n| sum.saturating_add(n)));
        let at = |row: &[u64], n: usize| row.get(n).copied().unwrap_or(0);
        let values: Vec<f64> = columns
            .iter()
            .map(|(_, place)| match place {
                Place::At([n, before]) => change(at(now, *n), at(old, *before)),
                Place::Gone(id, before) => {
                    let last = i.now.past.interrupts.get(id).and_then(|row| row.get(name));
                    change(last.copied().unwrap_or(0), at(old, *before))
                }
                Place::All => change(total[0], total[1]),
            })
            .collect();
        if together && name == b"sum" {
            own = Some(total);
            continue;
        }
        for (sum, n) in totals.iter_mut().zip(total) {
            *sum = n.saturating_add(*sum);
        }
        sum.iter_mut().zip(&values).for_each(|(sum, n)| *sum += n);
        if shown(name) {
            rows.push(Row::new(name, values));
        }
    }
    let totals = own.unwrap_or(totals);
    for (sum, (_, place)) in sum.iter_mut().zip(&columns) {
        // All together have fewer when a processor went.
        if matches!(place, Place::All) {
            *sum = totals[0].saturating_sub(totals[1]) as f64 / i.dt;
        }
    }
    if now.is_empty() {
        // FreeBSD has only the sum.
        sum = i.rates("stat", &["intr"]).remove(0).values;
    }
    if shown(b"sum") {
        rows.insert(0, Row::new(b"sum", sum));
    }
    rows
}
/// The disks with what each did, in the kernel's order.
fn disk_table(i: &Interval) -> Vec<(Vec<u8>, Disk, Disk)> {
    let old: BTreeMap<_, _> = whole_counters(i.old, "diskstats").into_iter().collect();
    let now = whole_counters(i.now, "diskstats").into_iter();
    now.map(|(name, now)| {
        let now: Disk = array(&now);
        let before: Disk = old.get(&name).map(|old| array(old)).unwrap_or_default();
        let again = restarted(&now, &before, &DISK_PAIRS);
        let before = if again { Disk::default() } else { before };
        (name, now, delta(now, before))
    })
    .collect()
}
fn transfers(i: &Interval) -> Vec<Row> {
    // The files of sysstat have the sums, in the order of the columns.
    let sums = |r: &Record| {
        words(r.get(b"io"))
            .filter_map(|n| parse(n).ok())
            .collect::<Vec<_>>()
    };
    if i.now.fields.contains_key(b"io".as_slice()) {
        let gained = delta(array::<7>(&sums(i.now)), array(&sums(i.old)));
        return vec![Row::new(b"", gained.map(|n| n as f64 / i.dt).to_vec())];
    }
    let physical = i.now.fields.get(history::PHYSICAL);
    let table = disk_table(i);
    let names: BTreeSet<_> = table.iter().map(|(name, ..)| name.as_slice()).collect();
    let mut total = [0.; 7];
    for (name, _, d) in &table {
        // A partition's transfers are in its disk's counts too, and those of an array or
        // a logical volume are in the counts of the disks below it.
        let real = match physical {
            Some(list) => lines(list).any(|disk| disk == name),
            None => !disk::partition(name, |disk| names.contains(disk)),
        };
        if real {
            let [reads, writes, discards] = [d[0], d[4], d[11]];
            let counts = [reads, writes, discards, d[2], d[6], d[13]].map(|n| n as f64);
            let all = counts[..3].iter().sum();
            total
                .iter_mut()
                .zip([all].into_iter().chain(counts))
                .for_each(|(sum, n)| *sum += n / i.dt);
        }
    }
    vec![Row::new(b"", total.to_vec())]
}
fn disk_devices(i: &Interval) -> Vec<Row> {
    let table = disk_table(i);
    let names: BTreeSet<_> = table.iter().map(|(name, ..)| name.as_slice()).collect();
    let mut rows = Vec::new();
    for (name, now, d) in &table {
        let part = i.choice.live && disk::partition(name, |disk| names.contains(disk));
        let shown = match &i.choice.persistent {
            Some(kind) if kind == b"SID" => disk::stable(name),
            Some(kind) => disk::persistent(kind, name),
            None => None,
        };
        let name = shown.as_ref().unwrap_or(name);
        let listed = i.choice.devices.as_ref().is_none_or(|list| list.has(name));
        // A device that has done nothing since the start is left out.
        let used = [0, 4, 11].iter().any(|&n| now[n] > 0);
        let [tps, read, written, discarded] = rates(d, i.dt, 2.);
        if !listed || !used || part || i.choice.busy && tps == 0. {
            continue;
        }
        rows.push(Row::new(
            name,
            vec![
                tps,
                read,
                written,
                discarded,
                ratio(read + written + discarded, tps),
                d[10] as f64 / i.dt / 1000.,
                ratio(d[3] as f64 + d[7] as f64 + d[14] as f64, tps * i.dt),
                d[9] as f64 / i.dt / 10.,
            ],
        ));
    }
    rows
}
/// proc_meminfo(5) in kB, with what the system does not count as not a number.
fn meminfo(i: &Interval) -> impl Fn(&str) -> f64 {
    let map = counters(i.now.get(b"meminfo"));
    move |name| {
        let values = map.get(name.as_bytes());
        values
            .and_then(|values| values.first())
            .map_or(f64::NAN, |&n| n as f64)
    }
}
fn known(n: f64) -> f64 {
    if n.is_nan() {
        0.
    } else {
        n
    }
}
fn memory(i: &Interval) -> Vec<Row> {
    let get = meminfo(i);
    let [total, free, cached, buffers, slab] =
        ["MemTotal", "MemFree", "Cached", "Buffers", "Slab"].map(&get);
    let used = (total - free - known(cached) - known(buffers) - known(slab)).max(0.);
    let commit = get("Committed_AS");
    let mut values = vec![
        free,
        get("MemAvailable"),
        used,
        ratio(used * 100., total),
        buffers,
        cached,
        commit,
        commit * 100. / (total + known(get("SwapTotal"))),
        get("Active"),
        get("Inactive"),
        get("Dirty"),
    ];
    if i.choice.all_memory || i.choice.every {
        let more = [
            "AnonPages",
            "Slab",
            "KernelStack",
            "PageTables",
            "VmallocUsed",
        ];
        values.extend(more.map(&get));
    }
    vec![Row::new(b"", values)]
}
fn swap(i: &Interval) -> Vec<Row> {
    let get = meminfo(i);
    let [total, free, cached] = ["SwapTotal", "SwapFree", "SwapCached"].map(&get);
    let used = total - free;
    let share = if cached.is_nan() {
        cached
    } else {
        ratio(cached * 100., used)
    };
    let values = vec![free, used, ratio(used * 100., total), cached, share];
    vec![Row::new(b"", values)]
}
fn huge_pages(i: &Interval) -> Vec<Row> {
    let get = meminfo(i);
    let [total, free, reserved, surplus] = ["Total", "Free", "Rsvd", "Surp"]
        .map(|name| get(&format!("HugePages_{name}")) * get("Hugepagesize"));
    let used = total - free;
    let share = if used.is_nan() {
        used
    } else {
        ratio(used * 100., total)
    };
    vec![Row::new(b"", vec![free, used, share, reserved, surplus])]
}
fn kernel_tables(i: &Interval) -> Vec<Row> {
    let value =
        |source: &str, n: usize| number(words(i.now.get(source.as_bytes())).nth(n).as_ref());
    let used = |source: &str| value(source, 0) - value(source, 1);
    let values = vec![
        value("sys/fs/dentry-state", 1),
        used("sys/fs/file-nr"),
        used("sys/fs/inode-state"),
        value("sys/kernel/pty/nr", 0),
    ];
    vec![Row::new(b"", values)]
}
fn queue(i: &Interval) -> Vec<Row> {
    let load: Vec<_> = words(i.now.get(b"loadavg")).collect();
    let stat = counters(i.now.get(b"stat"));
    let count = |name: &str| {
        let values = stat.get(name.as_bytes());
        values
            .and_then(|values| values.first())
            .map_or(f64::NAN, |&n| n as f64)
    };
    let tasks = load
        .get(3)
        .and_then(|text| text.split(|&b| b == b'/').nth(1));
    let values = vec![
        count("procs_running"),
        number(tasks.as_ref()),
        number(load.first()),
        number(load.get(1)),
        number(load.get(2)),
        count("procs_blocked"),
    ];
    vec![Row::new(b"", values)]
}
fn serial(i: &Interval) -> Vec<Row> {
    let read = |record: &Record| ports(record.get(b"tty/driver/serial")).collect::<Vec<_>>();
    let old = read(i.old);
    let mut rows = Vec::new();
    for (port, now) in read(i.now) {
        let before = old
            .iter()
            .find(|(name, _)| *name == port)
            .map_or([0; 6], |(_, old)| *old);
        let change = delta(now, before);
        if !i.choice.busy || change.iter().any(|&n| n > 0) {
            rows.push(Row::new(&port, change.map(|n| n as f64 / i.dt).to_vec()));
        }
    }
    rows
}
fn nfs(i: &Interval) -> Vec<Row> {
    calls(i, "net/rpc/nfs", &NFS)
}
fn nfsd(i: &Interval) -> Vec<Row> {
    calls(i, "net/rpc/nfsd", &NFSD)
}
fn calls(i: &Interval, source: &str, list: &[&[Call]]) -> Vec<Row> {
    let [now, old] = i.maps(source);
    let count = |map: &Map, &(line, n): &Call| {
        let values = map.get(line.as_bytes());
        values
            .and_then(|values| values.get(n))
            .copied()
            .unwrap_or(0)
    };
    let sum = |list: &&[Call]| {
        let change = |item| count(&now, item).saturating_sub(count(&old, item));
        list.iter().map(|item| change(item) as f64).sum::<f64>() / i.dt
    };
    vec![Row::new(b"", list.iter().map(sum).collect())]
}
fn softnet(i: &Interval) -> Vec<Row> {
    let read = |record: &Record| queues(record.get(b"net/softnet_stat"));
    let (now, old) = (read(i.now), read(i.old));
    let mut all = vec![0.; 6];
    let mut rows = Vec::new();
    for (cpu, now) in &now {
        let mut values =
            delta(*now, old.get(cpu).copied().unwrap_or_default()).map(|n| n as f64 / i.dt);
        // The queue is as long as it is now.
        values[5] = now[5] as f64;
        all.iter_mut().zip(values).for_each(|(sum, n)| *sum += n);
        rows.push(Row::new(cpu.to_string().as_bytes(), values.to_vec()));
    }
    rows.insert(0, Row::new(b"all", all));
    rows.retain(|row| i.choice.cpu(&row.label));
    rows
}
fn filesystems(i: &Interval) -> Vec<Row> {
    let mut rows = i.items("filesystems", |_, now, _| {
        let name = now.get(usize::from(i.choice.mounts)).copied();
        let [blocks, free, available, files, spare] = [2, 3, 4, 5, 6].map(|n| number(now.get(n)));
        let used = blocks - free;
        let mb = |n: f64| n / 1024. / 1024.;
        Row::tailed(
            name.unwrap_or_default(),
            vec![
                mb(free),
                mb(used),
                ratio(used * 100., blocks),
                ratio((blocks - available) * 100., blocks),
                spare,
                files - spare,
                ratio((files - spare) * 100., files),
            ],
        )
    });
    rows.retain(|row| {
        i.choice
            .filesystems
            .as_ref()
            .is_none_or(|list| list.has(&row.tail))
    });
    rows
}

/// Reads a file that a report needs: one of proc(5) by its name, or one of our own tables,
/// which hold what is in many small files of sysfs(5). Its fields have a tab between them.
pub(super) fn gather(p: &Proc, source: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut line = |fields: &[&[u8]]| {
        out.extend(
            fields
                .join(&b'\t')
                .iter()
                .map(|&b| if b == b'\n' { b' ' } else { b }),
        );
        out.push(b'\n');
    };
    let folder = |path: &str| {
        let list = fs::read_dir(sys(p, path)).into_iter().flatten().flatten();
        list.map(|item| item.path())
    };
    let text = |path: &Path, name: &str| {
        let data = fs::read(path.join(name)).ok()?;
        Some(data.trim_ascii().to_vec())
    };
    let base = |path: &Path| path.file_name().unwrap_or_default().as_bytes().to_vec();
    match source {
        // A disk that is hardware has a link named device to it. Those that the kernel
        // makes of other disks or files, such as md0, dm-0, and loop0, have none.
        "physical" => {
            fs::read_dir(sys(p, "block")).ok()?;
            for path in folder("block").filter(|path| path.join("device").exists()) {
                // A slash in a name is a ! there.
                let name = base(&path);
                let name: Vec<_> = name
                    .iter()
                    .map(|&b| if b == b'!' { b'/' } else { b })
                    .collect();
                line(&[&name]);
            }
            return Some(out);
        }
        "net/speed" => {
            for path in folder("class/net") {
                let (Some(speed), Some(mode)) = (text(&path, "speed"), text(&path, "duplex"))
                else {
                    continue;
                };
                line(&[&base(&path), &speed, &mode]);
            }
        }
        "mhz" => {
            let data = p.read("cpuinfo").ok()?;
            let mut cpu = Vec::new();
            for row in lines(&data) {
                let Some(at) = row.iter().position(|&b| b == b':') else {
                    continue;
                };
                let (name, value) = (row[..at].trim_ascii(), row[at + 1..].trim_ascii());
                match name {
                    b"processor" => cpu = value.to_vec(),
                    b"cpu MHz" => line(&[&cpu, value]),
                    _ => (),
                }
            }
        }
        "freq" => {
            let mut cpus = Vec::new();
            for path in folder("devices/system/cpu") {
                let id = base(&path)
                    .strip_prefix(b"cpu")
                    .and_then(|id| parse::<u32>(id).ok());
                let times = text(&path, "cpufreq/stats/time_in_state");
                cpus.extend(id.zip(times));
            }
            cpus.sort();
            for (cpu, times) in cpus {
                let cpu = cpu.to_string();
                let mut fields = vec![cpu.as_bytes()];
                fields.extend(words(&times));
                line(&fields);
            }
        }
        "fan" | "temp" | "in" => {
            let mut monitors: Vec<_> = folder("class/hwmon").collect();
            monitors.sort();
            let mut count = if source == "in" { 0 } else { 1 };
            for path in monitors {
                let Some(name) = text(&path, "name") else {
                    continue;
                };
                let parent = fs::canonicalize(path.join("device")).ok();
                let place = parent.map_or(b"virtual-0".to_vec(), |parent| place(&parent));
                let device = [&name[..], b"-", &place].concat();
                let mut inputs: Vec<u32> = fs::read_dir(&path)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter_map(|item| {
                        let file = item.file_name();
                        let id = file.as_bytes().strip_prefix(source.as_bytes())?;
                        parse(id.strip_suffix(b"_input")?).ok()
                    })
                    .collect();
                inputs.sort();
                for input in inputs {
                    let value = |name: &str| text(&path, &format!("{source}{input}_{name}"));
                    let or = |value: Option<Vec<u8>>| value.unwrap_or_else(|| b"0".to_vec());
                    let Some(reading) = value("input") else {
                        continue;
                    };
                    let id = count.to_string();
                    count += 1;
                    line(&[
                        id.as_bytes(),
                        &device,
                        &reading,
                        &or(value("min")),
                        &or(value("max")),
                    ]);
                }
            }
        }
        "battery" => {
            for path in folder("class/power_supply") {
                let name = base(&path);
                let id = name
                    .strip_prefix(b"BAT")
                    .filter(|id| parse::<u32>(id).is_ok());
                if let Some((id, level)) = id.zip(text(&path, "capacity")) {
                    line(&[id, &level, &text(&path, "status").unwrap_or_default()]);
                }
            }
        }
        "usb" => {
            for path in folder("bus/usb/devices") {
                // An interface has a colon in its name, and a hub at the root is usbN.
                let name = base(&path);
                if name.contains(&b':') || name.starts_with(b"usb") {
                    continue;
                }
                let get = |file: &str| text(&path, file).unwrap_or_default();
                let power = get("bMaxPower");
                let digits = power.iter().take_while(|b| b.is_ascii_digit()).count();
                // The file has the units of USB 2, which are 2 mA.
                let power = 2 * parse::<u32>(&power[..digits]).unwrap_or(0);
                line(&[
                    &get("busnum"),
                    &get("idVendor"),
                    &get("idProduct"),
                    power.to_string().as_bytes(),
                    &get("manufacturer"),
                    &get("product"),
                ]);
            }
        }
        "fc" => {
            for path in folder("class/fc_host") {
                let count = |file: &str| {
                    let data = text(&path.join("statistics"), file)?;
                    let data = std::str::from_utf8(&data).ok()?;
                    u64::from_str_radix(data.trim_start_matches("0x"), 16).ok()
                };
                let counts = ["rx_frames", "tx_frames", "rx_words", "tx_words"]
                    .map(|file| count(file).unwrap_or(0).to_string());
                let mut fields = vec![base(&path)];
                fields.extend(counts.map(String::into_bytes));
                line(&fields.iter().map(Vec::as_slice).collect::<Vec<_>>());
            }
        }
        "filesystems" => {
            // Those of a system without proc(5) come from the system itself.
            let mounts = match p.read("self/mounts") {
                Ok(data) => bu_sys::Mount::parse(&data).ok()?,
                Err(_) => bu_sys::mounts().ok()?,
            };
            let mut seen = BTreeSet::new();
            for mount in mounts {
                let [device, folder, kind] =
                    [&mount.source, &mount.target, &mount.kind].map(|name| name.as_bytes());
                // What has no device, such as proc, holds no files of its own. A ZFS pool on
                // FreeBSD has a name without a slash before it.
                let pool = p.native() && kind == b"zfs";
                let own = pool || device.starts_with(b"/") && kind != b"autofs";
                if !own || seen.contains(device) {
                    continue;
                }
                let Ok(s) = bu_sys::statfs(Path::new(&mount.target)) else {
                    continue;
                };
                if s.f_blocks == 0 {
                    continue;
                }
                seen.insert(device.to_vec());
                let block = s.f_frsize as u128;
                let sizes = [s.f_blocks as u128, s.f_bfree as u128, s.f_bavail as u128]
                    .map(|n| (n * block).to_string());
                let files = [s.f_files as u128, s.f_ffree as u128].map(|n| n.to_string());
                let mut row = vec![device, folder];
                row.extend(sizes.iter().chain(&files).map(String::as_bytes));
                line(&row);
            }
        }
        _ => return p.read(source).ok(),
    }
    (!out.is_empty()).then_some(out)
}
/// Where a monitored device is, as in pci-0100, isa-0290, or virtual-0.
fn place(device: &Path) -> Vec<u8> {
    let bus = fs::canonicalize(device.join("subsystem")).unwrap_or_default();
    let bus = bus.file_name().unwrap_or_default().as_bytes().to_vec();
    let name = device.file_name().unwrap_or_default().as_bytes();
    let hex = |text: &[u8]| {
        let text = std::str::from_utf8(text).ok()?;
        u32::from_str_radix(text, 16).ok()
    };
    match &bus[..] {
        // DOMAIN:BUS:DEVICE.FUNCTION
        b"pci" => {
            let parts: Vec<_> = name.split(|b| b":.".contains(b)).filter_map(hex).collect();
            if let [domain, bus, slot, function] = parts[..] {
                let place = (domain << 16) + (bus << 8) + (slot << 3) + function;
                return format!("pci-{place:04x}").into_bytes();
            }
        }
        // NAME.NUMBER
        b"platform" => {
            let mut parts = name.rsplitn(2, |&b| b == b'.');
            let number = parts.next().filter(|_| name.contains(&b'.'));
            let number = number.and_then(|n| parse::<u32>(n).ok()).unwrap_or(0);
            return format!("isa-{number:04x}").into_bytes();
        }
        // BUS-ADDRESS
        b"i2c" => {
            let mut parts = name.split(|&b| b == b'-');
            let number = parts.next().and_then(|n| parse::<u32>(n).ok());
            if let Some((number, address)) = number.zip(parts.next().and_then(hex)) {
                return format!("i2c-{number}-{address:02x}").into_bytes();
            }
        }
        _ => (),
    }
    b"virtual-0".to_vec()
}
