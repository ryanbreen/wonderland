//! The counters of a sample beside those of the sample before it, as sadf -r shows them.
use super::*;
use activity::Choice;
use history::Record;
use std::fmt::Write as _;
use store::{Item, Sample};

/// The fields of a report that has one line: a name and the place of its number among those
/// of an item, after `:` for a counter, which is shown beside its last number, and after `=`
/// for an amount.
#[rustfmt::skip]
const LINES: [(&str, &str); 36] = [
    ("tasks", "proc/s:1 cswch/s:0"),
    ("swap-pages", "pswpin/s:0 pswpout/s:1"),
    ("paging", "pgpgin/s:0 pgpgout/s:1 fault/s:2 majflt/s:3 pgfree/s:4 pgscank/s:5 pgscand/s:6 pgsteal/s:7 pgprom/s:8 pgdem/s:9"),
    ("io", "tps:0 rtps:1 wtps:2 dtps:5 bread/s:3 bwrtn/s:4 bdscd/s:6"),
    ("memory", "kbmemfree=0 kbavail=16 kbttlmem=3 kbbuffers=1 kbcached=2 kbcommit=7 kbactive=8 kbinact=9 kbdirty=10"),
    ("memory+", " kbanonpg=11 kbslab=12 kbkstack=13 kbpgtbl=14 kbvmused=15"),
    ("swap", "kbswpfree=4 kbttlswp=5 kbswpcad=6"),
    ("hugepages", "kbhugfree=0 hugtotal=1 kbhugrsvd=2 kbhugsurp=3"),
    ("kernel", "dentunusd=2 file-nr=0 inode-nr=1 pty-nr=3"),
    ("queue", "runq-sz=0 plist-sz=2 ldavg-1=3 ldavg-5=4 ldavg-15=5 blocked=1"),
    ("net-nfs", "call/s:0 retrans/s:1 read/s:2 write/s:3 access/s:4 getatt/s:5"),
    ("net-nfsd", "scall/s:0 badcall/s:1 packet/s:2 udp/s:3 tcp/s:4 hit/s:5 miss/s:6 sread/s:7 swrite/s:8 saccess/s:9 sgetatt/s:10"),
    ("net-sock", "totsck=0 tcpsck=1 udpsck=3 rawsck=4 ip-frag=5 tcp-tw=2"),
    ("net-ip", "irec/s:0 fwddgm/s:1 idel/s:2 orq/s:3 asmrq/s:4 asmok/s:5 fragok/s:6 fragcrt/s:7"),
    ("net-eip", "ihdrerr/s:0 iadrerr/s:1 iukwnpr/s:2 idisc/s:3 odisc/s:4 onort/s:5 asmf/s:6 fragf/s:7"),
    ("net-icmp", "imsg/s:0 omsg/s:1 iech/s:2 iechr/s:3 oech/s:4 oechr/s:5 itm/s:6 itmr/s:7 otm/s:8 otmr/s:9 iadrmk/s:10 iadrmkr/s:11 oadrmk/s:12 oadrmkr/s:13"),
    ("net-eicmp", "ierr/s:0 oerr/s:1 idstunr/s:2 odstunr/s:3 itmex/s:4 otmex/s:5 iparmpb/s:6 oparmpb/s:7 isrcq/s:8 osrcq/s:9 iredir/s:10 oredir/s:11"),
    ("net-tcp", "active/s:0 passive/s:1 iseg/s:2 oseg/s:3"),
    ("net-etcp", "atmptf/s:0 estres/s:1 retrans/s:2 isegerr/s:3 orsts/s:4"),
    ("net-udp", "idgm/s:0 odgm/s:1 noport/s:2 idgmerr/s:3"),
    ("net-sock6", "tcp6sck=0 udp6sck=1 raw6sck=2 ip6-frag=3"),
    ("net-ip6", "irec6/s:0 fwddgm6/s:1 idel6/s:2 orq6/s:3 asmrq6/s:4 asmok6/s:5 imcpck6/s:6 omcpck6/s:7 fragok6/s:8 fragcr6/s:9"),
    ("net-eip6", "ihdrer6/s:0 iadrer6/s:1 iukwnp6/s:2 i2big6/s:3 idisc6/s:4 odisc6/s:5 inort6/s:6 onort6/s:7 asmf6/s:8 fragf6/s:9 itrpck6/s:10"),
    ("net-icmp6", "imsg6/s:0 omsg6/s:1 iech6/s:2 iechr6/s:3 oechr6/s:4 igmbq6/s:5 igmbr6/s:6 ogmbr6/s:7 igmbrd6/s:8 ogmbrd6/s:9 irtsol6/s:10 ortsol6/s:11 irtad6/s:12 inbsol6/s:13 onbsol6/s:14 inbad6/s:15 onbad6/s:16"),
    ("net-eicmp6", "ierr6/s:0 idtunr6/s:1 odtunr6/s:2 itmex6/s:3 otmex6/s:4 iprmpb6/s:5 oprmpb6/s:6 iredir6/s:7 oredir6/s:8 ipck2b6/s:9 opck2b6/s:10"),
    ("net-udp6", "idgm6/s:0 odgm6/s:1 noport6/s:2 idgmer6/s:3"),
    ("psi-cpu", "%scpu-10=1 %scpu-60=2 %scpu-300=3 %scpu:0"),
    ("psi-io", "%sio-10=2 %sio-60=3 %sio-300=4 %sio:0 %fio-10=5 %fio-60=6 %fio-300=7 %fio:1"),
    ("psi-mem", "%smem-10=2 %smem-60=3 %smem-300=4 %smem:0 %fmem-10=5 %fmem-60=6 %fmem-300=7 %fmem:1"),
    // And those of reports with a line for each item.
    ("serial", "rcvin/s:0 xmtin/s:1 framerr/s:2 prtyerr/s:3 brk/s:4 ovrun/s:5"),
    ("DEV", "tps:0 rkB/s:3 wkB/s:4 dkB/s:5 rd_ticks:6 wr_ticks:7 dc_ticks:12 tot_ticks:8 aqu-sz:9"),
    ("IFACE", "rxpck/s:0 txpck/s:1 rxkB/s:2 txkB/s:3 rxcmp/s:4 txcmp/s:5 rxmcst/s:6 speed=7"),
    ("net-edev", "rxerr/s:1 txerr/s:2 coll/s:0 rxdrop/s:3 txdrop/s:4 txcarr/s:8 rxfram/s:7 rxfifo/s:5 txfifo/s:6"),
    ("fchost", "fch_rxf/s:0 fch_txf/s:1 fch_rxw/s:2 fch_txw/s:3"),
    ("softnet", "total/s:0 dropd/s:1 squeezd/s:2 rx_rps/s:3 flw_lim/s:4 blg_len=5"),
    ("filesystems", "f_bfree=1 f_blocks=0 f_bavail=2 Ifree=4 f_files=3"),
];

/// The lines of an interval.
pub(super) struct Lines<'a> {
    pub old: Sample<'a>,
    pub now: Sample<'a>,
    pub choice: &'a Choice,
    /// Whether the lines are to say which counters went back, and which devices came.
    pub debug: bool,
}
impl<'a> Lines<'a> {
    pub fn new(old: &'a Record, now: &'a Record, choice: &'a Choice, debug: bool) -> Self {
        // All that the record has. The options choose among it.
        let [old, now] = [old, now].map(|record| Sample::new(record, true));
        Self {
            old,
            now,
            choice,
            debug,
        }
    }
    fn counter(&self, line: &mut String, name: &str, old: u64, now: u64) {
        let back = if self.debug && now < old {
            " [DEC]"
        } else {
            ""
        };
        let _ = write!(line, " {name}{back}; {old}; {now};");
    }
    fn numbers(&self, line: &mut String, kind: &str, old: &Item, now: &Item) {
        let fields = LINES.iter().find(|(known, _)| *known == kind);
        for field in fields.map_or("", |(_, fields)| fields).split_whitespace() {
            if let Some((name, n)) = field.split_once('=') {
                let n = n.parse().map_or(0, |n| now.number(n));
                let _ = write!(line, " {name}; {n};");
            } else if let Some((name, n)) = field.split_once(':') {
                let n = n.parse().unwrap_or(0);
                self.counter(line, name, old.number(n), now.number(n));
            }
        }
    }
    /// Whether a device is one that was registered again, with counters that begin at 0.
    fn again(&self, kind: &str, old: &Item, now: &Item) -> bool {
        let back = |&n: &usize| now.number(n) < old.number(n);
        match kind {
            "DEV" => [0, 3, 4, 5].iter().all(back),
            "IFACE" => (0..7).any(|n| back(&n)),
            // Errors of reception alone can go back.
            "net-edev" => (0..9).any(|n| n != 1 && back(&n)),
            _ => false,
        }
    }
    /// The lines of a report, without their time.
    pub fn report(&self, kind: &str) -> Vec<String> {
        // The swap space is in the report of the memory.
        let of = if kind == "swap" { "memory" } else { kind };
        let ((now, parts), (old, own)) = (self.now.items(of), self.old.items(of));
        let nothing = Item::default();
        match kind {
            "intr" => return self.interrupts(&old, &now, [own, parts]),
            "cpu-weighted-frequency" => return self.states(&old, &now, [own, parts]),
            _ => (),
        }
        let quoted = |text: &[u8]| String::from_utf8_lossy(&clean(text)).into_owned();
        let mut lines = vec![];
        for (n, item) in now.iter().enumerate() {
            let mut before = old.get(n).unwrap_or(&nothing);
            let mut line = String::new();
            // The processors come after all of them together.
            let cpu = n.checked_sub(1).map_or("all".into(), |cpu| cpu.to_string());
            let id = n as i64 - 1;
            // A processor that is off line, or whose clock did not tick.
            let still = kind == "CPU" && n > 0 && before.same(item);
            let mark = match (item.idle(), still) {
                _ if !self.debug || before.idle() => "",
                (true, _) => " [OFF]",
                (_, true) => " [TLS]",
                _ => "",
            };
            match kind {
                "CPU" | "softnet" | "cpu-frequency" => {
                    let away = item.idle() && before.idle();
                    if !self.choice.cpu(cpu.as_bytes()) || away || kind == "softnet" && n == 0 {
                        continue;
                    }
                    line = format!(" CPU{mark}; {id};");
                    match kind {
                        "CPU" => self.ticks(&mut line, before, item),
                        "softnet" => self.numbers(&mut line, kind, before, item),
                        _ => {
                            let _ = write!(line, " MHz; {};", item.number(0));
                        }
                    }
                }
                "DEV" | "IFACE" | "net-edev" | "fchost" => {
                    let same = |old: &&Item| match kind {
                        "DEV" => [10, 11].iter().all(|&n| old.number(n) == item.number(n)),
                        _ => old.name() == item.name(),
                    };
                    let known = old.iter().find(same);
                    let again = known.is_some_and(|old| self.again(kind, old, item));
                    let mark = match known {
                        _ if !self.debug => "",
                        None => " [NEW]",
                        Some(_) if again => " [BCK]",
                        Some(_) => "",
                    };
                    before = known.filter(|_| !again).unwrap_or(&nothing);
                    let (list, title) = match kind {
                        "DEV" => (&self.choice.devices, "DEV"),
                        "fchost" => (&None, "FCHOST"),
                        _ => (&self.choice.interfaces, "IFACE"),
                    };
                    let numbers = [10, 11].map(|n| item.number(n));
                    let name = match kind {
                        "DEV" => self.now.disk(numbers),
                        _ => item.name(),
                    };
                    if list.as_ref().is_some_and(|list| !list.has(name)) {
                        continue;
                    }
                    if kind == "DEV" {
                        let [major, minor] = numbers;
                        line = format!(" major; {major}; minor; {minor};");
                    }
                    let _ = write!(line, " {title}{mark}; {};", quoted(name));
                    self.numbers(&mut line, kind, before, item);
                    if kind == "IFACE" {
                        let _ = write!(line, " duplex; {};", item.byte_at(76));
                    }
                }
                "serial" => {
                    let same = |old: &&Item| old.number(6) == item.number(6);
                    before = old.iter().find(same).unwrap_or(&nothing);
                    line = format!(" TTY; {};", item.number(6));
                    self.numbers(&mut line, kind, before, item);
                }
                "fan" | "temperature" | "voltage" => {
                    let (title, first, names) = match kind {
                        "fan" => ("FAN", 1, &["rpm", "rpm_min"][..]),
                        "voltage" => ("IN", 0, &["inV", "in_min", "in_max"][..]),
                        _ => ("TEMP", 1, &["degC", "temp_min", "temp_max"][..]),
                    };
                    let device = quoted(item.name());
                    line = format!(" {title}; {}; DEVICE; {device};", n + first);
                    for (n, name) in names.iter().enumerate() {
                        let value = f64::from_bits(item.number(n));
                        let _ = write!(line, " {name}; {value:.6};");
                    }
                }
                "battery" => {
                    let [id, state] = [0, 2].map(|at| item.byte_at(at));
                    let same = |old: &&Item| old.byte_at(0) == id;
                    before = old.iter().find(same).unwrap_or(&nothing);
                    line = format!(" BAT; {id};");
                    self.counter(&mut line, "%cap", before.byte_at(1), item.byte_at(1));
                    let _ = write!(line, " status; {state}");
                    if let (true, Some(name)) = (self.debug, sysstat::STATES.get(state as usize)) {
                        let _ = write!(line, " [{name}]");
                    }
                    line.push(';');
                }
                "usb-devices" => {
                    let [maker, product] = [0, 1].map(|n| quoted(item.text_of(n)));
                    let [bus, vendor, id, power] = [0, 1, 2, 3].map(|n| item.number(n));
                    line = format!(" manufact; \"{maker}\"; product; \"{product}\"; BUS; {bus}; idvendor; {vendor:x}; idprod; {id:x}; maxpower; {power};");
                }
                "filesystems" => {
                    let mounts = self.choice.mounts;
                    let title = if mounts { "MOUNTPOINT" } else { "FILESYSTEM" };
                    let name = item.text_of(mounts.into());
                    let list = self.choice.filesystems.as_ref();
                    if list.is_some_and(|list| !list.has(name)) {
                        continue;
                    }
                    line = format!(" {title}; \"{}\";", quoted(name));
                    self.numbers(&mut line, kind, before, item);
                }
                _ => {
                    self.numbers(&mut line, kind, before, item);
                    if kind == "memory" && self.choice.all_memory() {
                        self.numbers(&mut line, "memory+", before, item);
                    }
                }
            }
            lines.push(line);
        }
        lines
    }
    /// The time of a processor. That of guests is in the user's too.
    fn ticks(&self, line: &mut String, old: &Item, now: &Item) {
        let sums: &[(&str, &[usize], Option<usize>)] = match self.choice.all_cpu {
            true => &[
                ("%usr", &[0], Some(8)),
                ("%nice", &[1], Some(9)),
                ("%sys", &[2], None),
                ("%iowait", &[4], None),
                ("%steal", &[5], None),
                ("%irq", &[6], None),
                ("%soft", &[7], None),
                ("%guest", &[8], None),
                ("%gnice", &[9], None),
                ("%idle", &[3], None),
            ],
            false => &[
                ("%user", &[0], None),
                ("%nice", &[1], None),
                ("%system", &[2, 6, 7], None),
                ("%iowait", &[4], None),
                ("%steal", &[5], None),
                ("%idle", &[3], None),
            ],
        };
        for (name, places, without) in sums {
            let [old, now] = [old, now].map(|item| {
                let sum = |sum: u64, &n: &usize| sum.saturating_add(item.number(n));
                let without = without.map_or(0, |n| item.number(n));
                places.iter().fold(0, sum).saturating_sub(without)
            });
            self.counter(line, name, old, now);
        }
    }
    /// A line for each interrupt, with what each processor had of it.
    fn interrupts(&self, old: &[Item], now: &[Item], [own, parts]: [usize; 2]) -> Vec<String> {
        let at = |items: &[Item], cpu: usize, part: usize, parts: usize| {
            let item = items.get(cpu * parts + part);
            item.map_or(0, |item| item.number(0))
        };
        let mut lines = vec![];
        for (part, item) in now.iter().take(parts).enumerate() {
            let name = item.name();
            if !self.choice.interrupt(name) {
                continue;
            }
            let mut line = format!(" INTR; {};", String::from_utf8_lossy(&clean(name)));
            let before = old.iter().take(own).position(|old| old.name() == name);
            for cpu in 0..now.len() / parts {
                let title = match cpu.checked_sub(1) {
                    None => "all".to_owned(),
                    Some(cpu) => cpu.to_string(),
                };
                if self.choice.cpu(title.as_bytes()) {
                    let old = before.map_or(0, |part| at(old, cpu, part, own));
                    let start = if cpu == 0 { "" } else { "CPU" };
                    let title = format!("{start}{title}");
                    self.counter(&mut line, &title, old, at(now, cpu, part, parts));
                }
            }
            lines.push(line);
        }
        lines
    }
    /// The time that each processor was in each of its frequencies.
    fn states(&self, old: &[Item], now: &[Item], [own, parts]: [usize; 2]) -> Vec<String> {
        let mut lines = vec![];
        for (cpu, states) in now.chunks(parts).enumerate() {
            let id = cpu as i64 - 1;
            let name = if cpu == 0 {
                "all".into()
            } else {
                id.to_string()
            };
            if !self.choice.cpu(name.as_bytes()) {
                continue;
            }
            let mut line = format!(" CPU; {id};");
            for (part, state) in states.iter().enumerate() {
                let old = old.get(cpu * own + part).filter(|_| part < own);
                let old = old.map_or(0, |old| old.number(0));
                let _ = write!(line, " freq; {};", state.number(1));
                self.counter(&mut line, "tminst", old, state.number(0));
            }
            lines.push(line);
        }
        lines
    }
}
