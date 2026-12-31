//! The pictures of sadf -g: a graph of 720 by 200 for each view of a report, in SVG 1.1.
use super::*;
use activity::Table;
use args::Extra;
use export::marked;

/// The room of a view, with the space around it, and of its graph.
const VIEW: [usize; 2] = [1050, 300];
const GAP: usize = 10;
const GRAPH: [usize; 2] = [720, 200];
/// Where the graph is in its view.
const PLACE: [usize; 2] = [70, 40];
/// How many times there are below a graph, but for the last.
const TIMES: u64 = 10;
const DAY: u64 = 86400;

/// The views of a report: the kind of the report, its title, and for each view its own title, a
/// % where its columns are parts of a whole that stand on one another, and the columns. A
/// column with a ! has whole numbers, and one that begins with MB is in kB in the report.
type Views = (&'static str, &'static str, &'static [[&'static str; 3]]);
#[rustfmt::skip]
const VIEWS: &[Views] = &[
    ("CPU", "CPU utilization", &[
        ["CPU utilization", "%", "%user %usr %nice %system %sys %iowait %steal %irq %soft %guest %gnice %idle"],
    ]),
    ("tasks", "Task creation and switching activity", &[
        ["Task creation", "", "proc/s"],
        ["Switching activity", "", "cswch/s"],
    ]),
    ("swap-pages", "Swap activity", &[["Swap activity", "", "pswpin/s pswpout/s"]]),
    ("paging", "Paging activity", &[
        ["Paging activity (1)", "", "pgpgin/s pgpgout/s"],
        ["Paging activity (2)", "", "fault/s majflt/s"],
        ["Paging activity (3)", "", "pgfree/s pgscank/s pgscand/s pgsteal/s"],
        ["Paging activity (4)", "", "pgprom/s pgdem/s"],
    ]),
    ("io", "I/O and transfer rate statistics", &[
        ["I/O and transfer rate statistics (1)", "", "tps rtps wtps dtps"],
        ["I/O and transfer rate statistics (2)", "", "bread/s bwrtn/s bdscd/s"],
    ]),
    ("memory", "Memory utilization", &[
        ["Memory utilization (1)", "", "MBmemfree MBavail MBmemused"],
        ["Memory utilization (2)", "%", "%memused"],
        ["Memory utilization (3)", "", "MBbuffers MBcached MBcommit"],
        ["Memory utilization (4)", "%", "%commit"],
        ["Memory utilization (5)", "", "MBactive MBinact MBdirty"],
        ["Memory utilization (6)", "", "MBanonpg MBslab MBkstack MBpgtbl MBvmused"],
    ]),
    ("swap", "Swap utilization", &[
        ["Swap utilization (1)", "", "MBswpfree MBswpused MBswpcad"],
        ["Swap utilization (2)", "%", "%swpused"],
        ["Swap utilization (3)", "%", "%swpcad"],
    ]),
    ("hugepages", "Huge pages utilization", &[
        ["Huge pages utilization (1)", "", "kbhugfree! kbhugused! kbhugrsvd! kbhugsurp!"],
        ["Huge pages utilization (2)", "%", "%hugused"],
    ]),
    ("kernel", "Kernel tables statistics", &[
        ["Kernel tables statistics (1)", "", "dentunusd! file-nr! inode-nr!"],
        ["Kernel tables statistics (2)", "", "pty-nr!"],
    ]),
    ("queue", "Queue length and load average statistics", &[
        ["Queue length", "", "runq-sz! blocked!"],
        ["Task list statistics", "", "plist-sz!"],
        ["Load average statistics", "", "ldavg-1 ldavg-5 ldavg-15"],
    ]),
    ("DEV", "Block devices statistics", &[
        ["Block devices statistics (1)", "", "tps"],
        ["Block devices statistics (2)", "", "rkB/s wkB/s dkB/s"],
        ["Block devices statistics (3)", "", "areq-sz aqu-sz"],
        ["Block devices statistics (4)", "", "await"],
        ["Block devices statistics (5)", "%", "%util"],
    ]),
    ("IFACE", "Network interfaces statistics", &[
        ["Network interfaces statistics (1)", "", "rxpck/s txpck/s"],
        ["Network interfaces statistics (2)", "", "rxkB/s txkB/s"],
        ["Network interfaces statistics (3)", "", "rxcmp/s txcmp/s rxmcst/s"],
        ["Network interfaces statistics (4)", "%", "%ifutil"],
    ]),
    ("net-edev", "Network interfaces errors statistics", &[
        ["Network interfaces errors statistics (1)", "", "rxerr/s txerr/s"],
        ["Network interfaces errors statistics (2)", "", "rxdrop/s txdrop/s"],
        ["Network interfaces errors statistics (3)", "", "rxfifo/s txfifo/s"],
        ["Network interfaces errors statistics (4)", "", "coll/s txcarr/s rxfram/s"],
    ]),
    ("net-nfs", "NFS client statistics", &[
        ["NFS client statistics (1)", "", "call/s retrans/s"],
        ["NFS client statistics (2)", "", "read/s write/s"],
        ["NFS client statistics (3)", "", "access/s getatt/s"],
    ]),
    ("net-nfsd", "NFS server statistics", &[
        ["NFS server statistics (1)", "", "scall/s badcall/s"],
        ["NFS server statistics (2)", "", "packet/s udp/s tcp/s"],
        ["NFS server statistics (3)", "", "hit/s miss/s"],
        ["NFS server statistics (4)", "", "sread/s swrite/s"],
        ["NFS server statistics (5)", "", "saccess/s sgetatt/s"],
    ]),
    ("net-sock", "IPv4 sockets statistics", &[
        ["IPv4 sockets statistics (1)", "", "totsck!"],
        ["IPv4 sockets statistics (2)", "", "tcpsck! udpsck! rawsck! ip-frag! tcp-tw!"],
    ]),
    ("net-ip", "IPv4 traffic statistics", &[
        ["IPv4 traffic statistics (1)", "", "irec/s fwddgm/s idel/s orq/s"],
        ["IPv4 traffic statistics (2)", "", "asmrq/s asmok/s"],
        ["IPv4 traffic statistics (3)", "", "fragok/s fragcrt/s"],
    ]),
    ("net-eip", "IPv4 traffic errors statistics", &[
        ["IPv4 traffic errors statistics (1)", "", "ihdrerr/s iadrerr/s iukwnpr/s"],
        ["IPv4 traffic errors statistics (2)", "", "idisc/s odisc/s"],
        ["IPv4 traffic errors statistics (3)", "", "onort/s asmf/s fragf/s"],
    ]),
    ("net-icmp", "ICMPv4 traffic statistics", &[
        ["ICMPv4 traffic statistics (1)", "", "imsg/s omsg/s"],
        ["ICMPv4 traffic statistics (2)", "", "iech/s iechr/s oech/s oechr/s"],
        ["ICMPv4 traffic statistics (3)", "", "itm/s itmr/s otm/s otmr/s"],
        ["ICMPv4 traffic statistics (4)", "", "iadrmk/s iadrmkr/s oadrmk/s oadrmkr/s"],
    ]),
    ("net-eicmp", "ICMPv4 traffic errors statistics", &[
        ["ICMPv4 traffic errors statistics (1)", "", "ierr/s oerr/s"],
        ["ICMPv4 traffic errors statistics (2)", "", "idstunr/s odstunr/s"],
        ["ICMPv4 traffic errors statistics (3)", "", "itmex/s otmex/s"],
        ["ICMPv4 traffic errors statistics (4)", "", "iparmpb/s oparmpb/s"],
        ["ICMPv4 traffic errors statistics (5)", "", "isrcq/s osrcq/s"],
        ["ICMPv4 traffic errors statistics (6)", "", "iredir/s oredir/s"],
    ]),
    ("net-tcp", "TCPv4 traffic statistics", &[
        ["TCPv4 traffic statistics (1)", "", "active/s passive/s"],
        ["TCPv4 traffic statistics (2)", "", "iseg/s oseg/s"],
    ]),
    ("net-etcp", "TCPv4 traffic errors statistics", &[
        ["TCPv4 traffic errors statistics (1)", "", "atmptf/s estres/s"],
        ["TCPv4 traffic errors statistics (2)", "", "retrans/s isegerr/s orsts/s"],
    ]),
    ("net-udp", "UDPv4 traffic statistics", &[
        ["UDPv4 traffic statistics (1)", "", "idgm/s odgm/s"],
        ["UDPv4 traffic statistics (2)", "", "noport/s idgmerr/s"],
    ]),
    ("net-sock6", "IPv6 sockets statistics", &[
        ["IPv6 sockets statistics", "", "tcp6sck! udp6sck! raw6sck! ip6-frag!"],
    ]),
    ("net-ip6", "IPv6 traffic statistics", &[
        ["IPv6 traffic statistics (1)", "", "irec6/s fwddgm6/s idel6/s orq6/s"],
        ["IPv6 traffic statistics (2)", "", "asmrq6/s asmok6/s"],
        ["IPv6 traffic statistics (3)", "", "imcpck6/s omcpck6/s"],
        ["IPv6 traffic statistics (4)", "", "fragok6/s fragcr6/s"],
    ]),
    ("net-eip6", "IPv6 traffic errors statistics", &[
        ["IPv6 traffic errors statistics (1)", "", "ihdrer6/s iadrer6/s iukwnp6/s i2big6/s"],
        ["IPv6 traffic errors statistics (2)", "", "idisc6/s odisc6/s"],
        ["IPv6 traffic errors statistics (3)", "", "inort6/s onort6/s"],
        ["IPv6 traffic errors statistics (4)", "", "asmf6/s fragf6/s itrpck6/s"],
    ]),
    ("net-icmp6", "ICMPv6 traffic statistics", &[
        ["ICMPv6 traffic statistics (1)", "", "imsg6/s omsg6/s"],
        ["ICMPv6 traffic statistics (2)", "", "iech6/s iechr6/s oechr6/s"],
        ["ICMPv6 traffic statistics (3)", "", "igmbq6/s igmbr6/s ogmbr6/s igmbrd6/s ogmbrd6/s"],
        ["ICMPv6 traffic statistics (4)", "", "irtsol6/s ortsol6/s irtad6/s"],
        ["ICMPv6 traffic statistics (5)", "", "inbsol6/s onbsol6/s inbad6/s onbad6/s"],
    ]),
    ("net-eicmp6", "ICMPv6 traffic errors statistics", &[
        ["ICMPv6 traffic errors statistics (1)", "", "ierr6/s"],
        ["ICMPv6 traffic errors statistics (2)", "", "idtunr6/s odtunr6/s"],
        ["ICMPv6 traffic errors statistics (3)", "", "itmex6/s otmex6/s"],
        ["ICMPv6 traffic errors statistics (4)", "", "iprmpb6/s oprmpb6/s"],
        ["ICMPv6 traffic errors statistics (5)", "", "iredir6/s oredir6/s"],
        ["ICMPv6 traffic errors statistics (6)", "", "ipck2b6/s opck2b6/s"],
    ]),
    ("net-udp6", "UDPv6 traffic statistics", &[
        ["UDPv6 traffic statistics (1)", "", "idgm6/s odgm6/s"],
        ["UDPv6 traffic statistics (2)", "", "noport6/s idgmer6/s"],
    ]),
    ("fchost", "Fibre Channel HBA statistics", &[
        ["Fibre Channel HBA statistics (1)", "", "fch_rxf/s fch_txf/s"],
        ["Fibre Channel HBA statistics (2)", "", "fch_rxw/s fch_txw/s"],
    ]),
    ("softnet", "Software-based network processing statistics", &[
        ["Software-based network processing statistics (1)", "", "total/s dropd/s"],
        ["Software-based network processing statistics (2)", "", "squeezd/s rx_rps/s flw_lim/s"],
        ["Software-based network processing statistics (3)", "", "blg_len!"],
    ]),
    ("cpu-frequency", "CPU clock frequency", &[["CPU clock frequency", "", "MHz"]]),
    ("fan", "Fans speed", &[["Fans speed", "", "rpm!"]]),
    ("temperature", "Devices temperature", &[
        ["Devices temperature (1)", "", "degC!"],
        ["Devices temperature (2)", "%", "%temp"],
    ]),
    ("voltage", "Voltage inputs statistics", &[
        ["Voltage inputs statistics (1)", "", "inV"],
        ["Voltage inputs statistics (2)", "%", "%in"],
    ]),
    ("battery", "Batteries capacity", &[["Batteries capacity", "%", "%cap!"]]),
    ("filesystems", "Filesystems statistics", &[
        ["Filesystems statistics (1)", "", "MBfsfree! MBfsused!"],
        ["Filesystems statistics (2)", "", "%ufsused %fsused"],
        ["Filesystems statistics (3)", "", "Ifree! Iused!"],
        ["Filesystems statistics (4)", "%", "%Iused"],
    ]),
    ("psi-cpu", "Pressure-stall CPU statistics", &[
        ["CPU pressure trends (some tasks)", "", "%scpu-10 %scpu-60 %scpu-300"],
        ["CPU stall time (some tasks)", "%", "%scpu"],
    ]),
    ("psi-io", "Pressure-stall I/O statistics", &[
        ["I/O pressure trends (some tasks)", "", "%sio-10 %sio-60 %sio-300"],
        ["I/O stall time (some tasks)", "%", "%sio"],
        ["I/O pressure trends (full)", "", "%fio-10 %fio-60 %fio-300"],
        ["I/O stall time (full)", "%", "%fio"],
    ]),
    ("psi-mem", "Pressure-stall memory statistics", &[
        ["Memory pressure trends (some tasks)", "", "%smem-10 %smem-60 %smem-300"],
        ["Memory stall time (some tasks)", "%", "%smem"],
        ["Memory pressure trends (full)", "", "%fmem-10 %fmem-60 %fmem-300"],
        ["Memory stall time (full)", "%", "%fmem"],
    ]),
];

/// The colors of a picture, as numbers such as 0xff0000.
struct Palette {
    graphs: Vec<u32>,
    /// Whether the first graph of each view has the first color.
    again: bool,
    grid: u32,
    header: u32,
    about: u32,
    ground: u32,
    other: u32,
    title: u32,
    warning: u32,
    axes: u32,
}
impl Palette {
    fn new(o: &Extra) -> Self {
        if o.gray {
            return Self {
                graphs: vec![
                    0x69_6969, 0xbe_bebe, 0, 0xa9_a9a9, 0x70_8090, 0xc0_c0c0, 0x80_8080, 0xd3_d3d3,
                    0x90_9090,
                ],
                again: true,
                grid: 0xbe_bebe,
                ground: 0xff_ffff,
                header: 0,
                about: 0,
                other: 0,
                title: 0,
                warning: 0,
                axes: 0,
            };
        }
        if o.custom {
            let value = env::var("S_COLORS_PALETTE").unwrap_or_default();
            return Self::custom(&value);
        }
        Self {
            graphs: vec![
                0x00_cc00, 0xff_00bf, 0x00_ffff, 0xff_0000, 0xe8_5f00, 0x4d_79ff, 0x2e_9e5b,
                0xa6_6ae0, 0xff_ff00, 0xa3_a35c, 0xd6_0093, 0x00_bfbf, 0xcc_3300, 0xe0_6c75,
                0xff_ffbf, 0x5b_9bbd,
            ],
            again: false,
            grid: 0x20_2020,
            header: 0xa5_2a2a,
            about: 0xff_ff00,
            ground: 0,
            other: 0x80_8080,
            title: 0xff_ff00,
            warning: 0xff_0000,
            axes: 0xff_ffff,
        }
    }
    /// The colors that sadf(1) names, and in their place those that a list such as
    /// `1=ff0000:K=ffffff` has. What is no color in it says nothing.
    fn custom(value: &str) -> Self {
        let mut p = Self {
            graphs: vec![
                0, 0x1a_1aff, 0x1a_ffb2, 0xb2_1aff, 0x1a_b2ff, 0xff_1a1a, 0xff_b31a, 0xb2_ff1a,
                0xef_efef, 0, 0x1a_1aff, 0x1a_ffb2, 0xb2_1aff, 0x1a_b2ff, 0xff_1a1a, 0xff_b31a,
            ],
            again: false,
            grid: 0xbe_bebe,
            header: 0,
            about: 0,
            ground: 0xff_ffff,
            other: 0,
            title: 0,
            warning: 0,
            axes: 0,
        };
        for part in value.split(':') {
            let Some((name, color)) = part.split_once('=') else {
                continue;
            };
            let digits = color.len() == 6 && color.bytes().all(|b| b.is_ascii_hexdigit());
            let (Ok(color), true) = (u32::from_str_radix(color, 16), digits) else {
                continue;
            };
            let place = match name {
                "G" => &mut p.grid,
                "H" => &mut p.header,
                "I" => &mut p.about,
                "K" => &mut p.ground,
                "L" => &mut p.other,
                "T" => &mut p.title,
                "W" => &mut p.warning,
                "X" => &mut p.axes,
                _ if name.len() == 1 => {
                    let place = usize::from_str_radix(name, 16).ok();
                    let Some(graph) = place.and_then(|n| p.graphs.get_mut(n)) else {
                        continue;
                    };
                    graph
                }
                _ => continue,
            };
            *place = color;
        }
        p
    }
}

/// The values of an item, such as a disk, at the end of an interval.
struct Point {
    /// The place of the interval among the readings.
    place: usize,
    values: Vec<f64>,
}
/// The items of a report in the order in which they came, with the names of their columns.
struct Report {
    views: &'static Views,
    columns: Vec<String>,
    items: Vec<(Vec<u8>, Vec<Point>)>,
    places: BTreeMap<Vec<u8>, usize>,
}
/// The readings of a file, which a picture needs all of before it can be drawn.
#[derive(Default)]
pub(super) struct Picture {
    /// The start and the end of each interval, and whether it goes on from the one before it.
    intervals: Vec<(u64, u64, bool)>,
    /// How far the clock was ahead of UTC from a time on, for the times below the graphs.
    ahead: Vec<(u64, i64)>,
    reports: Vec<Report>,
    broken: bool,
}
impl Picture {
    /// Nothing leads from the last reading to the next one.
    pub fn restart(&mut self) {
        self.broken = true;
    }
    /// The reports of the interval between two times, where the clock is so far ahead of UTC.
    pub fn reading(&mut self, [from, to]: [u64; 2], ahead: i64, tables: Vec<Table>) {
        if self.ahead.last().is_none_or(|(_, last)| *last != ahead) {
            self.ahead.push((to, ahead));
        }
        let place = self.intervals.len();
        let goes_on = !std::mem::take(&mut self.broken) && place > 0;
        self.intervals.push((from, to, goes_on));
        for table in tables {
            let kind = table.activity.kind;
            let Some(views) = VIEWS.iter().find(|(known, ..)| *known == kind) else {
                continue;
            };
            let known = self
                .reports
                .iter()
                .position(|report| report.views.0 == kind);
            let at = known.unwrap_or(self.reports.len());
            if known.is_none() {
                self.reports.push(Report {
                    views,
                    columns: table.columns.split_whitespace().map(String::from).collect(),
                    items: vec![],
                    places: BTreeMap::new(),
                });
            }
            let report = &mut self.reports[at];
            for row in table.rows {
                let name = match (&row.label[..], &row.tail[..]) {
                    ([], tail) => tail.to_vec(),
                    // What a battery does is no part of its name.
                    (label, _) if kind == "battery" => [b"BAT", label].concat(),
                    (label, []) => label.to_vec(),
                    (label, tail) => [label, tail].join(&b": "[..]),
                };
                let next = report.items.len();
                let at = *report.places.entry(name).or_insert_with_key(|name| {
                    report.items.push((name.clone(), vec![]));
                    next
                });
                report.items[at].1.push(Point {
                    place,
                    values: row.values,
                });
            }
        }
    }
    /// The picture, below a header such as that of sar. `about` is the host and the date.
    pub fn draw(
        &self,
        w: &mut impl Write,
        header: &[u8],
        about: [&[u8]; 2],
        zone: &str,
        o: &Extra,
    ) -> Result<()> {
        let palette = Palette::new(o);
        let mut top = 60;
        if o.showtoc {
            top += 20 * self.reports.len();
        }
        // The items that have a view to show, with those.
        let mut shown = vec![];
        let mut widest = 1;
        for report in &self.reports {
            for (n, (name, points)) in report.items.iter().enumerate() {
                let views = View::all(report, points, o, &palette);
                if !views.is_empty() {
                    widest = widest.max(views.len());
                    shown.push((report, n, name, points, views));
                }
            }
        }
        let [width, height] = VIEW;
        let rows = |views: &[View]| if o.packed { 1 } else { views.len() };
        let all: usize = shown.iter().map(|(.., views)| rows(views)).sum();
        let tall = top + all * (height + GAP);
        let wide = if o.packed { widest } else { 1 } * (width + GAP);
        let canvas = o.height.map_or(tall, |height| height.max(100) as usize);
        let other = palette.other;
        writeln!(
            w,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <svg xmlns=\"http://www.w3.org/2000/svg\" \
             xmlns:xlink=\"http://www.w3.org/1999/xlink\" version=\"1.1\" \
             width=\"{wide}\" height=\"{canvas}\" font-size=\"16\">"
        )?;
        write!(
            w,
            "<text x=\"0\" y=\"30\" fill=\"#{:06x}\">",
            palette.header
        )?;
        w.write_all(&marked(header))?;
        writeln!(w, "</text>")?;
        if o.showtoc {
            for (n, report) in self.reports.iter().enumerate() {
                let (kind, title, _) = report.views;
                let y = 60 + 20 * n;
                // A report of which nothing is shown leads nowhere.
                let first = shown.iter().find(|(own, ..)| own.views.0 == *kind);
                let link = first.map(|(_, n, ..)| format!("#{kind}-{n}"));
                if let Some(link) = &link {
                    write!(w, "<a xlink:href=\"{link}\">")?;
                }
                let title = String::from_utf8(marked(title.as_bytes())).map_err(|_| invalid())?;
                write!(
                    w,
                    "<text x=\"10\" y=\"{y}\" fill=\"#{other:06x}\">{title}</text>"
                )?;
                writeln!(w, "{}", if link.is_some() { "</a>" } else { "" })?;
            }
        }
        let clock = Clock::new(&self.intervals, &self.ahead, o.oneday);
        for (report, n, name, points, views) in &shown {
            let kind = report.views.0;
            if o.debug {
                writeln!(w, "<!-- {}, item {n} -->", sysstat::name(kind))?;
            }
            writeln!(w, "<g id=\"{kind}-{n}\" transform=\"translate(0,{top})\">")?;
            for (n, view) in views.iter().enumerate() {
                let place = match o.packed {
                    true => [n * (width + GAP), 0],
                    false => [0, n * (height + GAP)],
                };
                if o.debug {
                    writeln!(w, "<!-- view {}: {} -->", n + 1, view.title)?;
                }
                let info = o.showinfo.then_some(about);
                let pane = Pane {
                    palette: &palette,
                    clock: &clock,
                    intervals: &self.intervals,
                    zone,
                    info,
                };
                writeln!(w, "<g transform=\"translate({},{})\">", place[0], place[1])?;
                pane.draw(w, view, name, points)?;
                writeln!(w, "</g>")?;
            }
            writeln!(w, "</g>")?;
            top += rows(views) * (height + GAP);
        }
        if o.debug {
            writeln!(w, "<!-- the picture is {wide} by {tall} -->")?;
        }
        writeln!(w, "</svg>")
    }
}
/// A graph: a column of a report.
struct Graph {
    name: &'static str,
    column: usize,
    color: u32,
    whole: bool,
    /// What its values are divided by.
    unit: f64,
    /// How much larger -O autoscale draws it.
    factor: f64,
    least: f64,
    most: f64,
}
impl Graph {
    fn value(&self, point: &Point) -> Option<f64> {
        let value = *point.values.get(self.column)? / self.unit;
        value.is_finite().then_some(value)
    }
}
struct View {
    title: &'static str,
    /// Whether the values stand on one another, as parts of 100.
    parts: bool,
    graphs: Vec<Graph>,
    /// The value at the top of the graph.
    top: f64,
}
impl View {
    /// The views of an item, without those that the options leave out.
    fn all(report: &Report, points: &[Point], o: &Extra, palette: &Palette) -> Vec<Self> {
        let mut count = 0;
        let views = report.views.2.iter().filter_map(|&[title, parts, names]| {
            let mut view = Self {
                title,
                parts: parts == "%",
                graphs: vec![],
                top: 0.,
            };
            if palette.again {
                count = 0;
            }
            for name in names
                .split(' ')
                .filter(|name| o.showidle || *name != "%idle")
            {
                let whole = name.ends_with('!');
                let name = name.trim_end_matches('!');
                let own = |column: &String| match (name.strip_prefix("MB"), column) {
                    (Some(rest), column) if column.strip_prefix("kb") == Some(rest) => true,
                    _ => column == name,
                };
                let Some(column) = report.columns.iter().position(own) else {
                    continue;
                };
                let unit = if report.columns[column] == name {
                    1.
                } else {
                    1024.
                };
                let mut graph = Graph {
                    name,
                    column,
                    color: palette.graphs[count % palette.graphs.len()],
                    whole,
                    unit,
                    factor: 1.,
                    least: f64::INFINITY,
                    most: f64::NEG_INFINITY,
                };
                count += 1;
                let values = || points.iter().filter_map(|point| graph.value(point));
                let (least, most) = (
                    values().fold(f64::INFINITY, f64::min),
                    values().fold(f64::NEG_INFINITY, f64::max),
                );
                (graph.least, graph.most) = (least, most);
                view.graphs.push(graph);
            }
            let idle = |graph: &Graph| graph.most <= 0.;
            if view.graphs.is_empty() || o.skipempty && view.graphs.iter().all(idle) {
                return None;
            }
            let most = view
                .graphs
                .iter()
                .map(|graph| graph.most)
                .fold(0., f64::max);
            view.top = match (view.parts, most > 0.) {
                (true, _) => most.max(100.),
                (_, true) => most,
                _ => 1.,
            };
            if o.autoscale && !view.parts {
                for graph in view.graphs.iter_mut().filter(|graph| graph.most > 0.) {
                    while graph.most * graph.factor * 10. <= view.top {
                        graph.factor *= 10.;
                    }
                }
            }
            Some(view)
        });
        views.collect()
    }
}
/// The times below the graphs.
struct Clock<'a> {
    /// The first time, and how many seconds there are.
    from: u64,
    span: u64,
    ahead: &'a [(u64, i64)],
    count: u64,
}
impl<'a> Clock<'a> {
    fn new(intervals: &[(u64, u64, bool)], ahead: &'a [(u64, i64)], day: bool) -> Self {
        let first = intervals.iter().map(|(from, ..)| *from).min().unwrap_or(0);
        let last = intervals.iter().map(|(_, to, _)| *to).max().unwrap_or(0);
        let mut clock = Self {
            from: first,
            span: last.saturating_sub(first).max(1),
            ahead,
            count: TIMES,
        };
        if day {
            // From midnight on, and for as many days as the readings need.
            let since = clock.shown(first) % DAY;
            clock.from = first.saturating_sub(since);
            clock.span = last.saturating_sub(clock.from).max(1).div_ceil(DAY) * DAY;
            clock.count = 12;
        }
        clock
    }
    /// What the clock shows at a time, in seconds that count as those of UTC do.
    fn shown(&self, time: u64) -> u64 {
        let mut before = self.ahead.iter().rev();
        let ahead = before.find(|(from, _)| *from <= time);
        let ahead = ahead.or(self.ahead.first()).map_or(0, |(_, ahead)| *ahead);
        time.saturating_add_signed(ahead)
    }
    fn x(&self, time: u64) -> f64 {
        time.saturating_sub(self.from) as f64 / self.span as f64 * GRAPH[0] as f64
    }
}
/// What all views of a picture share.
struct Pane<'a> {
    palette: &'a Palette,
    clock: &'a Clock<'a>,
    intervals: &'a [(u64, u64, bool)],
    zone: &'a str,
    info: Option<[&'a [u8]; 2]>,
}
impl Pane<'_> {
    fn draw(&self, w: &mut impl Write, view: &View, item: &[u8], points: &[Point]) -> Result<()> {
        let (p, [width, height]) = (self.palette, VIEW);
        writeln!(
            w,
            "<rect width=\"{width}\" height=\"{height}\" fill=\"#{:06x}\"/>",
            p.ground
        )?;
        write!(
            w,
            "<text x=\"5\" y=\"20\" fill=\"#{:06x}\">{}",
            p.title, view.title
        )?;
        if !item.is_empty() {
            write!(w, " [")?;
            w.write_all(&marked(&clean(item)))?;
            write!(w, "]")?;
        }
        writeln!(w, "</text>")?;
        let some = points
            .iter()
            .any(|point| view.graphs.iter().any(|g| g.value(point).is_some()));
        if !some {
            return writeln!(
                w,
                "<text x=\"5\" y=\"50\" fill=\"#{:06x}\">No data</text>",
                p.warning
            );
        }
        writeln!(w, "<g font-size=\"12\">")?;
        self.legend(w, view)?;
        let ([left, over], [wide, tall]) = (PLACE, GRAPH);
        writeln!(w, "<g transform=\"translate({left},{})\">", over + tall)?;
        self.grid(w, view)?;
        if view.parts {
            self.bars(w, view, points)?;
        } else {
            self.lines(w, view, points)?;
        }
        writeln!(
            w,
            "<path d=\"M0,-{tall}V0H{wide}\" fill=\"none\" stroke=\"#{:06x}\" stroke-width=\"2\"/>",
            p.axes
        )?;
        writeln!(w, "</g>\n</g>")
    }
    /// The names of the graphs with the least and the most of each.
    fn legend(&self, w: &mut impl Write, view: &View) -> Result<()> {
        let x = PLACE[0] + GRAPH[0] + 5;
        let about = self.palette.about;
        writeln!(
            w,
            "<text x=\"{x}\" y=\"25\" fill=\"#{about:06x}\">(least, most)</text>"
        )?;
        for (n, graph) in view.graphs.iter().enumerate() {
            let (y, color, name) = (PLACE[1] + 15 * n, graph.color, graph.name);
            let factor = match graph.factor {
                1. => String::new(),
                factor => format!(" x{factor}"),
            };
            let [least, most] = [graph.least, graph.most].map(|value| match graph.whole {
                _ if !value.is_finite() => "-".to_string(),
                true => format!("{value:.0}"),
                false => format!("{value:.2}"),
            });
            writeln!(
                w,
                "<text x=\"{x}\" y=\"{y}\" fill=\"#{color:06x}\">{name}{factor} ({least}, {most})</text>"
            )?;
        }
        let Some(about) = self.info else {
            return Ok(());
        };
        for (n, text) in about.iter().enumerate() {
            let (x, y, color) = (
                VIEW[0] - 5,
                PLACE[1] + GRAPH[1] + 14 * n,
                self.palette.about,
            );
            write!(
                w,
                "<text x=\"{x}\" y=\"{y}\" text-anchor=\"end\" font-size=\"14\" fill=\"#{color:06x}\">"
            )?;
            w.write_all(&marked(&clean(text)))?;
            writeln!(w, "</text>")?;
        }
        Ok(())
    }
    fn grid(&self, w: &mut impl Write, view: &View) -> Result<()> {
        let (p, clock, [wide, tall]) = (self.palette, self.clock, GRAPH);
        let step = step(view.top);
        // How many places after the point a step needs.
        let places = if step >= 1. {
            0
        } else {
            (-step.log10()).ceil() as usize
        };
        let places = if step.fract() > 0. && step >= 1. {
            1
        } else {
            places.min(12)
        };
        let mut lines = String::new();
        writeln!(w, "<g fill=\"#{:06x}\" text-anchor=\"end\">", p.axes)?;
        for n in 0..=(view.top / step + 1e-9) as u32 {
            let value = f64::from(n) * step;
            let y = value / view.top * tall as f64;
            writeln!(
                w,
                "<text x=\"-5\" y=\"{:.1}\">{value:.places$}</text>",
                4. - y
            )?;
            if n > 0 {
                lines += &format!("M0,-{y:.1}H{wide}");
            }
        }
        writeln!(w, "</g>\n<g fill=\"#{:06x}\">", p.axes)?;
        for n in 0..=clock.count {
            let time = clock.from
                + (u128::from(clock.span) * u128::from(n) / u128::from(clock.count)) as u64;
            let x = wide as f64 * n as f64 / clock.count as f64;
            let text = export::at(clock.shown(time), "%T")?;
            writeln!(
                w,
                "<text transform=\"translate({x:.1},12) rotate(45)\">{text}</text>"
            )?;
            if n > 0 {
                lines += &format!("M{x:.1},0V-{tall}");
            }
        }
        writeln!(w, "</g>")?;
        let zone = String::from_utf8(marked(self.zone.as_bytes())).map_err(|_| invalid())?;
        writeln!(
            w,
            "<text x=\"-10\" y=\"30\" text-anchor=\"end\" fill=\"#{:06x}\">{zone}</text>",
            p.about
        )?;
        writeln!(
            w,
            "<path d=\"{lines}\" fill=\"none\" stroke=\"#{:06x}\"/>",
            p.grid
        )
    }
    /// The values of a view on one another, as wide as their intervals.
    fn bars(&self, w: &mut impl Write, view: &View, points: &[Point]) -> Result<()> {
        let mut base = vec![0.; points.len()];
        let scale = GRAPH[1] as f64 / view.top;
        for graph in &view.graphs {
            write!(w, "<path fill=\"#{:06x}\" d=\"", graph.color)?;
            for (point, base) in points.iter().zip(&mut base) {
                let (from, to, _) = self.intervals[point.place];
                let Some(value) = graph.value(point).filter(|value| *value > 0.) else {
                    continue;
                };
                // Counters that were not read at the same moment can have more than all.
                let low = *base * scale;
                *base = (*base + value).min(view.top);
                let high = *base * scale;
                let [x, end] = [from, to].map(|time| self.clock.x(time));
                write!(
                    w,
                    "M{x:.2},{:.2}V{:.2}H{end:.2}V{:.2}z",
                    0. - low,
                    0. - high,
                    0. - low
                )?;
            }
            writeln!(w, "\"/>")?;
        }
        Ok(())
    }
    /// The values of a view as lines, which end where the system or the item went away.
    fn lines(&self, w: &mut impl Write, view: &View, points: &[Point]) -> Result<()> {
        let scale = GRAPH[1] as f64 / view.top;
        for graph in &view.graphs {
            write!(
                w,
                "<path fill=\"none\" stroke=\"#{:06x}\" d=\"",
                graph.color
            )?;
            let mut last = None;
            for point in points {
                let Some(value) = graph.value(point) else {
                    continue;
                };
                let (from, to, goes_on) = self.intervals[point.place];
                let y = 0. - value.max(0.) * graph.factor * scale;
                let on = goes_on && point.place.checked_sub(1) == last;
                if !on {
                    // A reading alone is as long as its interval.
                    write!(w, "M{:.2},{y:.2}", self.clock.x(from))?;
                }
                write!(w, "L{:.2},{y:.2}", self.clock.x(to))?;
                last = Some(point.place);
            }
            writeln!(w, "\"/>")?;
        }
        Ok(())
    }
}
/// The space between two lines of the grid: 1, 2, 2.5, or 5 times a power of ten, so that there
/// are 3 to 5 lines.
fn step(top: f64) -> f64 {
    let size = 10f64.powf((top / 5.).log10().floor());
    let sizes = [1., 2., 2.5, 5., 10.].map(|n| n * size);
    let fits = |step: &f64| top / step <= 5. + 1e-9;
    sizes.into_iter().find(fits).unwrap_or(10. * size)
}
#[cfg(test)]
mod tests {
    use super::*;
    /// Each column of a view is one of its report.
    #[test]
    fn the_views_name_the_columns_of_the_reports() {
        for (kind, _, views) in VIEWS {
            let mut activities = activity::ACTIVITIES.iter();
            let activity = activities.find(|activity| activity.kind == *kind).unwrap();
            let own: Vec<_> = activity.columns.split_whitespace().collect();
            for name in views.iter().flat_map(|[.., names]| names.split(' ')) {
                let name = name.trim_end_matches('!');
                // -u ALL and -r ALL have columns of their own.
                let more =
                    "%usr %sys %irq %soft %guest %gnice MBanonpg MBslab MBkstack MBpgtbl MBvmused";
                let kb = name.replacen("MB", "kb", 1);
                let known = own.contains(&name) || own.contains(&&kb[..]);
                assert!(
                    known || more.split(' ').any(|n| n == name),
                    "{kind}: {name}"
                );
            }
        }
    }
    #[test]
    fn a_grid_has_round_steps() {
        for (top, expected) in [
            (100., 20.),
            (0.61, 0.2),
            (287.9, 100.),
            (1., 0.2),
            (12., 2.5),
        ] {
            assert!((step(top) - expected).abs() < 1e-9, "{top}: {}", step(top));
        }
        // No value leaves the grid without an end.
        for top in [f64::MIN_POSITIVE, 1e-300, 1e300, f64::MAX] {
            assert!((top / step(top)).is_finite(), "{top}");
        }
    }
}
