//! ip stats: ip-stats(8), what the kernel and devices count for each link.
//! Attribute numbers and layouts are those of messages that the reference sent
//! and read.
use crate::args::*;
use crate::link::{both_ways, counter, pad, Column, Link};
use crate::out::Row;
use crate::{Ip, Json, Paint};
use bu_netcfg::kernel::{word, Attrs, Message, Request};
use bu_netcfg::{invalid, refuse, Result};

const HELP: &str = "Usage: ip stats [show [dev NAME] [GROUP]...]
       ip stats set dev NAME l3_stats {on | off}

  GROUP     group link |
            group {xstats | xstats_slave} [subgroup bridge [suite stp | suite mcast] |
                                           subgroup bond [suite 802.3ad]]... |
            group offload [subgroup cpu_hit | subgroup hw_stats_info |
                           subgroup l3_stats]... |
            group afstats [subgroup mpls]
";
pub const NEW: u16 = 92;
const GET: u16 = 94;
const SET: u16 = 95;
/// struct if_stats_msg: a family, the link, and a mask of attributes.
const HEADER: usize = 12;

/// The attributes of an answer. The bit before each number asks for it.
const LINK: u16 = 1;
const OWN: u16 = 2;
const PORT: u16 = 3;
const OFFLOAD: u16 = 4;
const FAMILIES: u16 = 5;

/// Adds one set of counters to a row, from the attribute that holds it.
type Print = fn(&Ip, &mut Row, &[u8]) -> Result<()>;
/// One set of counters: its group, subgroup, and suite, and its attribute.
struct Suite {
    names: [&'static str; 3],
    attr: u16,
    print: Print,
}
const fn suite(names: [&'static str; 3], attr: u16, print: Print) -> Suite {
    Suite { names, attr, print }
}
/// All of them, in the order in which they are shown.
const SUITES: [Suite; 11] = [
    suite(["offload", "hw_stats_info", ""], OFFLOAD, states),
    suite(["afstats", "mpls", ""], FAMILIES, mpls),
    suite(["link", "", ""], LINK, plain),
    suite(["offload", "l3_stats", ""], OFFLOAD, layer3),
    suite(["offload", "cpu_hit", ""], OFFLOAD, software),
    suite(["xstats_slave", "bond", "802.3ad"], PORT, bond),
    suite(["xstats", "bond", "802.3ad"], OWN, bond),
    suite(["xstats_slave", "bridge", "mcast"], PORT, multicast),
    suite(["xstats_slave", "bridge", "stp"], PORT, spanning_tree),
    suite(["xstats", "bridge", "mcast"], OWN, multicast),
    suite(["xstats", "bridge", "stp"], OWN, spanning_tree),
];
const LEVELS: [&str; 3] = ["group", "subgroup", "suite"];

impl Ip<'_> {
    pub fn stats(&mut self, mut words: Words) -> Result<()> {
        match words.next().unwrap_or(b"show") {
            b"show" => self.stats_show(words),
            b"set" => self.stats_set(words),
            b"help" => Err(refuse(HELP, 0)),
            other => {
                let text: [&[u8]; 3] = [
                    b"Command \"",
                    other,
                    b"\" is unknown, try \"ip stats help\".",
                ];
                Err(say(&text, 1))
            }
        }
    }

    fn stats_show(&mut self, mut words: Words) -> Result<()> {
        let mut device = None;
        let mut chosen = [false; SUITES.len()];
        // The names that the last selector has, and which suites it took.
        let mut names: Vec<&[u8]> = vec![];
        let mut taken = chosen;
        while let Some(key) = words.next() {
            if key == b"dev" {
                let name = words.value()?;
                let index = self.index(name)?;
                if device.is_some() {
                    return Err(garbage("dev", name));
                }
                device = Some(index);
                continue;
            }
            let Some(level) = LEVELS.iter().position(|l| l.as_bytes() == key) else {
                return Err(what(key));
            };
            let name = words.value()?;
            let bad = |rest: &str, of: &[u8]| {
                let text = format!("Error: {} ", LEVELS[level]);
                Err(say(&[text.as_bytes(), name, rest.as_bytes(), of], 22))
            };
            if names.len() < level {
                let above = LEVELS[level - 1];
                if names.is_empty() {
                    return bad(" requested without selecting a group first", b"");
                }
                return bad(
                    &format!(" requested without selecting a {above} first"),
                    b"",
                );
            }
            // A second subgroup adds to the first, and the first takes the
            // place of the whole group.
            if names.len() == level {
                for i in 0..SUITES.len() {
                    chosen[i] &= !taken[i];
                }
            }
            names.truncate(level);
            let fits = |s: &Suite, names: &[&[u8]]| {
                names.iter().zip(s.names).all(|(a, b)| *a == b.as_bytes())
            };
            let leaf = SUITES
                .iter()
                .find(|s| fits(s, &names) && s.names[level].is_empty());
            if leaf.is_some() {
                let above = format!(" requested inside leaf {} ", LEVELS[level - 1]);
                return bad(&above, names[level - 1]);
            }
            let above = names.last().map_or(&b"top-level"[..], |n| n);
            let missing = [
                format!("Error: no {} named ", LEVELS[level]).as_bytes(),
                name,
                b" found inside ",
                above,
            ]
            .concat();
            names.push(name);
            taken = [false; SUITES.len()];
            for (i, s) in SUITES.iter().enumerate() {
                if fits(s, &names) && !chosen[i] {
                    (chosen[i], taken[i]) = (true, true)
                }
            }
            if !SUITES.iter().any(|s| fits(s, &names)) {
                return Err(say(&[&missing], 22));
            }
        }
        if names.is_empty() {
            chosen = [true; SUITES.len()]
        }
        let list = SUITES.iter().zip(chosen).filter(|c| c.1).map(|c| c.0);
        let mask = list.clone().fold(0, |mask, s| mask | 1 << (s.attr - 1));
        for m in self.counted(device, mask)? {
            let attrs = Attrs::parse(m.body.get(HEADER..).ok_or_else(invalid)?)?;
            for s in list.clone() {
                let mut row = self.stats_title(&m)?;
                for (level, name) in LEVELS.iter().zip(s.names) {
                    if !name.is_empty() {
                        row.text(format!(" {level} {name}"));
                        row.put(level, name)
                    }
                }
                (s.print)(self, &mut row, attrs.get(s.attr).unwrap_or_default())?;
                self.out.emit(self.w, row)?
            }
            // With -oneline the end of a line parts them already.
            if device.is_none() && !self.out.json && !self.out.oneline {
                writeln!(self.w)?
            }
        }
        self.out.close(self.w)
    }
    /// `ip link xstats type KIND`: what a bridge or a bond counts, or its ports.
    pub fn link_xstats(&mut self, mut words: Words) -> Result<()> {
        match words.next() {
            None => return Err(refuse("xstats: missing argument\n", 1)),
            Some(b"help") => return self.usage("Usage: ... xstats type TYPE [ ARGS ]\n"),
            Some(b"type") => {}
            Some(word) => return Err(wrong(word, "unknown argument")),
        }
        let kind = words.value()?;
        let (master, own) = match kind.strip_suffix(b"_slave") {
            Some(master) => (master, PORT),
            None => (kind, OWN),
        };
        let shown = String::from_utf8_lossy(kind);
        let (prints, of, only): (&[Print], _, _) = match master {
            b"bridge" if own == PORT => (&[multicast, spanning_tree], BRIDGE_KIND, "igmp | stp"),
            b"bridge" => (&[multicast], BRIDGE_KIND, "igmp | stp"),
            b"bond" => (&[bond], BOND_KIND, "802.3ad"),
            _ => {
                let text = format!("xstats: link type {shown} doesn't support xstats\n");
                return Err(refuse(text, 1));
            }
        };
        let (mut prints, mut device) = (prints.to_vec(), None);
        while let Some(key) = words.next() {
            match (master, key) {
                (b"bridge", b"igmp" | b"mcast") => prints = vec![multicast],
                (b"bridge", b"stp") => prints = vec![spanning_tree],
                (b"bond", b"lacp" | b"802.3ad") => prints = vec![bond],
                (_, b"dev") => device = Some(self.index(words.value()?)?),
                (_, b"help") => {
                    let text = format!("Usage: ... {shown} [ {only} ] [ dev DEVICE ]\n");
                    return self.usage(&text);
                }
                _ => return Err(wrong(key, "unknown attribute")),
            }
        }
        for m in self.counted(device, 1 << (own - 1))? {
            let attrs = Attrs::parse(m.body.get(HEADER..).ok_or_else(invalid)?)?;
            let Some(data) = attrs.get(own) else {
                continue;
            };
            if Attrs::parse(data)?.get(of).is_none() {
                continue;
            }
            let name = self.link_name(word(&m.body, 4).ok_or_else(invalid)?)?;
            let mut row = self.out.row();
            row.text(pad(&name, 16));
            row.put("ifname", name);
            for print in &prints {
                print(self, &mut row, data)?;
                if row.text.last() == Some(&b'\n') {
                    row.text.pop();
                }
            }
            self.out.emit(self.w, row)?
        }
        self.out.close(self.w)
    }
    /// `ip link afstats`: what a family counts for each link, which is mpls alone.
    pub fn link_afstats(&mut self, mut words: Words) -> Result<()> {
        let mut device = None;
        while let Some(key) = words.next() {
            match key {
                b"dev" => {
                    let name = words.value()?;
                    let index = self.index(name)?;
                    once(&mut device, "dev", name, index)?
                }
                b"help" => return Err(crate::help::of(crate::help::Object::Link)),
                _ => return Err(unknown(key, "link")),
            }
        }
        for m in self.counted(device, 1 << (FAMILIES - 1))? {
            let attrs = Attrs::parse(m.body.get(HEADER..).ok_or_else(invalid)?)?;
            let mut counts = self.out.both();
            mpls(self, &mut counts, attrs.get(FAMILIES).unwrap_or_default())?;
            let Some((_, Json::Object(fields))) = counts.json.pop() else {
                continue;
            };
            let index = word(&m.body, 4).ok_or_else(invalid)?;
            let name = self.link_name(index)?;
            let mut row = self.out.row();
            row.text(format!("{index}:"));
            row.paint(Some(Paint::Name), &name);
            row.text("\n    mpls:");
            for b in counts.text {
                row.text([b]);
                if b == b'\n' {
                    row.text("    ")
                }
            }
            row.put("ifindex", index);
            row.put("ifname", name);
            row.json.extend(fields);
            self.out.emit(self.w, row)?
        }
        self.out.close(self.w)
    }
    fn usage(&mut self, text: &str) -> Result<()> {
        self.w.write_all(text.as_bytes())
    }
    /// The counters of one link or of all.
    fn counted(&mut self, device: Option<u32>, mask: u32) -> Result<Vec<Message>> {
        if !self.net.netlink() {
            return Err(unsupported());
        }
        match device {
            Some(index) => self.ask(Request::new(GET, 0, &header(index, mask))),
            None => {
                self.learn()?;
                self.dump(GET, &header(0, mask))
            }
        }
    }
    fn stats_title(&mut self, m: &Message) -> Result<Row> {
        let index = word(&m.body, 4).ok_or_else(invalid)?;
        let name = self.link_name(index)?;
        let mut row = self.out.row();
        row.text(format!("{index}: "));
        row.paint(Some(Paint::Name), &name);
        row.text(":");
        row.put("ifindex", index);
        row.put("ifname", name);
        Ok(row)
    }
    /// What `ip monitor` shows when a set is turned on or off.
    pub fn stats_event(&mut self, m: &Message) -> Result<()> {
        let attrs = Attrs::parse(m.body.get(HEADER..).ok_or_else(invalid)?)?;
        let mut row = self.stats_title(m)?;
        states(self, &mut row, attrs.get(OFFLOAD).unwrap_or_default())?;
        self.out.emit(self.w, row)
    }

    fn stats_set(&mut self, mut words: Words) -> Result<()> {
        let (mut device, mut on) = (None, None);
        while let Some(key) = words.next() {
            match key {
                b"dev" => {
                    let name = words.value()?;
                    let found = self.find(name)?.ok_or_else(|| no_device(name))?;
                    once(&mut device, "dev", name, Link::parse(&found)?.index)?
                }
                b"l3_stats" => {
                    let word = words.peek().unwrap_or_default();
                    let value = match words.value()? {
                        b"on" => true,
                        b"off" => false,
                        word => {
                            let text: &[u8] = b"Error: argument of \"l3_stats\" must be one of \
                                                \"off\", \"on\", not \"";
                            return Err(say(&[text, word, b"\""], 22));
                        }
                    };
                    once(&mut on, "l3_stats", word, value)?
                }
                _ => return Err(what(key)),
            }
        }
        let needed = |what: &str| say(&[b"Not enough information: ", what.as_bytes()], 255);
        let device = device.ok_or_else(|| needed("\"dev\" argument is required."))?;
        let on = on.ok_or_else(|| needed("stat type to toggle is required."))?;
        if !self.net.netlink() {
            return Err(unsupported());
        }
        const LAYER3: u16 = 2;
        let mut r = Request::new(SET, 0, &header(device, 0));
        r.attr(LAYER3, &[on.into()]);
        self.ask(r).map(|_| ())
    }
}
fn header(index: u32, mask: u32) -> Vec<u8> {
    [[0; 4], index.to_ne_bytes(), mask.to_ne_bytes()].concat()
}
fn what(word: &[u8]) -> std::io::Error {
    say(
        &[b"What is \"", word, b"\"?\n", HELP.trim_end().as_bytes()],
        22,
    )
}

fn plain(ip: &Ip, row: &mut Row, data: &[u8]) -> Result<()> {
    if !data.is_empty() {
        ip.counters(row, data, ip.opt.stats > 0 || ip.opt.details, None)
    }
    Ok(())
}
/// The packets that the kernel forwarded and the hardware did not.
fn software(ip: &Ip, row: &mut Row, data: &[u8]) -> Result<()> {
    const HIT: u16 = 1;
    match Attrs::parse(data)?.get(HIT) {
        Some(data) => plain(ip, row, data)?,
        None => row.text("\n"),
    }
    Ok(())
}
/// Whether the counters of layer 3 are asked for, and whether hardware has
/// them.
fn layer3_state(offload: &Attrs) -> Result<Option<[bool; 2]>> {
    const STATES: u16 = 2;
    const LAYER3: u16 = 3;
    let info = offload.nest(STATES)?;
    if info.get(LAYER3).is_none() {
        return Ok(None);
    }
    let state = info.nest(LAYER3)?;
    Ok(Some([1, 2].map(|attr| state.u8(attr).unwrap_or(0) != 0)))
}
fn state_text([asked, used]: [bool; 2]) -> String {
    let word = |on| if on { "on" } else { "off" };
    format!("{} used {}", word(asked), word(used))
}
fn state_json([asked, used]: [bool; 2]) -> Json {
    Json::Object(vec![("request", asked.into()), ("used", used.into())])
}
fn states(_: &Ip, row: &mut Row, data: &[u8]) -> Result<()> {
    if let Some(state) = layer3_state(&Attrs::parse(data)?)? {
        row.text(format!("\n    l3_stats {}", state_text(state)));
        row.put("info", Json::Object(vec![("l3_stats", state_json(state))]))
    }
    Ok(())
}
fn layer3(ip: &Ip, row: &mut Row, data: &[u8]) -> Result<()> {
    const COUNTERS: u16 = 3;
    let offload = Attrs::parse(data)?;
    if let Some(state) = layer3_state(&offload)? {
        row.text(format!(" {}", state_text(state)));
        row.put("info", state_json(state))
    }
    if let Some(data) = offload.get(COUNTERS) {
        narrow(ip, row, "stats64", data, ["mcast", "multicast"])
    }
    Ok(())
}
fn mpls(ip: &Ip, row: &mut Row, data: &[u8]) -> Result<()> {
    const COUNTERS: u16 = 1;
    let own = Attrs::parse(data)?.nest(MPLS.into())?;
    if let Some(data) = own.get(COUNTERS) {
        narrow(ip, row, "mpls_stats", data, ["noroute", "noroute"])
    }
    Ok(())
}
/// Counters of both ways in turn, and one more of what came in, with its
/// heading and its name in JSON.
fn narrow(ip: &Ip, row: &mut Row, key: &'static str, data: &[u8], last: [&'static str; 2]) {
    let list = |way: usize| {
        [
            ("bytes", 9, counter(data, 2 + way)),
            ("packets", 7, counter(data, way)),
            ("errors", 6, counter(data, 4 + way)),
            ("dropped", 7, counter(data, 6 + way)),
        ]
        .to_vec()
    };
    let (mut rx, tx) = (list(0), list(1));
    rx.push((last[0], 7, counter(data, 8)));
    let widths = ip.widths(&rx, &tx);
    ip.count_table(row, "RX:", &rx, &widths, "");
    ip.count_table(row, "TX:", &tx, &widths, "");
    let pairs = |list: Vec<Column>| list.iter().map(|c| (c.0, c.2)).collect::<Vec<_>>();
    rx[4].0 = last[1];
    row.put(key, both_ways(&pairs(rx), &pairs(tx)))
}

/// The kinds of link that count more, and what a bridge counts.
const BRIDGE_KIND: u16 = 1;
const BOND_KIND: u16 = 2;
/// The start of each line of these counters.
const MARGIN: &str = "\n                    ";

/// struct br_mcast_stats: most counters are for what came in, and then for
/// what went out.
fn multicast(_: &Ip, row: &mut Row, data: &[u8]) -> Result<()> {
    const MULTICAST: u16 = 2;
    let kind = Attrs::parse(data)?.nest(BRIDGE_KIND)?;
    let Some(data) = kind.get(MULTICAST) else {
        return Ok(());
    };
    let n = |at| counter(data, at);
    let mut json = vec![];
    // The versions of a protocol, by the places of their counters.
    let mut table = |row: &mut Row, title: &str, key, places: &[usize]| {
        const NAMES: [[&str; 3]; 2] = [["rx_v1", "rx_v2", "rx_v3"], ["tx_v1", "tx_v2", "tx_v3"]];
        let mut fields = vec![];
        row.text(format!("{MARGIN}{title}:"));
        for (way, word) in ["RX", "TX"].into_iter().enumerate() {
            row.text(format!("{MARGIN}  {word}:"));
            for (i, at) in places.iter().enumerate() {
                row.text(format!(" v{} {}", i + 1, n(at + way)));
                fields.push((NAMES[way][i], n(at + way).into()))
            }
        }
        json.push((key, Json::Object(fields)))
    };
    let ends = |row: &mut Row, name: &str, leaves: usize, errors: usize| {
        let (rx, tx) = (n(leaves), n(leaves + 1));
        row.text(format!("{MARGIN}{name} leaves: RX: {rx} TX: {tx}"));
        row.text(format!("{MARGIN}{name} parse errors: {}", n(errors)));
        let both = Json::Object(vec![("rx", rx.into()), ("tx", tx.into())]);
        (both, n(errors).into())
    };
    table(row, "IGMP queries", "igmp_queries", &[0, 2, 4]);
    table(row, "IGMP reports", "igmp_reports", &[8, 10, 12]);
    let igmp = ends(row, "IGMP", 6, 14);
    table(row, "MLD queries", "mld_queries", &[15, 17]);
    table(row, "MLD reports", "mld_reports", &[21, 23]);
    let mld = ends(row, "MLD", 19, 25);
    json.splice(
        2..2,
        [("igmp_leaves", igmp.0), ("igmp_parse_errors", igmp.1)],
    );
    json.extend([("mld_leaves", mld.0), ("mld_parse_errors", mld.1)]);
    row.text("\n");
    row.put("multicast", Json::Object(json));
    Ok(())
}
/// struct bridge_stp_xstats.
fn spanning_tree(_: &Ip, row: &mut Row, data: &[u8]) -> Result<()> {
    const TREE: u16 = 4;
    let kind = Attrs::parse(data)?.nest(BRIDGE_KIND)?;
    let Some(data) = kind.get(TREE) else {
        return Ok(());
    };
    let n = |at| counter(data, at);
    row.text(format!("{MARGIN}STP BPDU:  RX: {} TX: {}", n(2), n(3)));
    row.text(format!("{MARGIN}STP TCN:   RX: {} TX: {}", n(4), n(5)));
    row.text(format!(
        "{MARGIN}STP Transitions: Blocked: {} Forwarding: {}\n",
        n(0),
        n(1)
    ));
    let names = [
        ("rx_bpdu", 2),
        ("tx_bpdu", 3),
        ("rx_tcn", 4),
        ("tx_tcn", 5),
        ("transition_blk", 0),
        ("transition_fwd", 1),
    ];
    let fields = names.map(|(name, at)| (name, n(at).into()));
    row.put("stp", Json::Object(fields.into()));
    Ok(())
}
/// The counters of a bond for the Link Aggregation Control Protocol.
fn bond(_: &Ip, row: &mut Row, data: &[u8]) -> Result<()> {
    const LACP: u16 = 1;
    const COUNTS: [(&str, &str); 9] = [
        ("LACPDU Rx", "lacpdu_rx"),
        ("LACPDU Tx", "lacpdu_tx"),
        ("LACPDU Unknown type Rx", "lacpdu_unknown_rx"),
        ("LACPDU Illegal Rx", "lacpdu_illegal_rx"),
        ("Marker Rx", "marker_rx"),
        ("Marker Tx", "marker_tx"),
        ("Marker response Rx", "marker_response_rx"),
        ("Marker response Tx", "marker_response_tx"),
        ("Marker unknown type Rx", "marker_unknown_rx"),
    ];
    let kind = Attrs::parse(data)?.nest(BOND_KIND)?;
    if kind.get(LACP).is_none() {
        return Ok(());
    }
    let counts = kind.nest(LACP)?;
    let mut fields = vec![];
    for (attr, (title, key)) in COUNTS.into_iter().enumerate() {
        let n = counter(counts.get(attr as u16).unwrap_or_default(), 0);
        row.text(format!("{MARGIN}{title} {n}"));
        fields.push((key, n.into()))
    }
    row.text("\n");
    row.put("802.3ad", Json::Object(fields));
    Ok(())
}
