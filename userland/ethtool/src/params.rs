//! Parameters that are a list of numbers and switches: pauses, rings,
//! channels, interrupt coalescing, energy efficiency, error correction, and a
//! driver's own flags.
use crate::json::{Json, Object};
use crate::kernel::{cmd, number, put_u8, Ask, Change, Reply, Tool, COMPACT, STATS};
use crate::old::MODES;
use crate::settings::{digits, rows};
use crate::words::{Reader, Words};
use bu_netcfg::kernel::Attrs;
use bu_netcfg::{refuse, Result};

/// How a parameter's value is written.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Number,
    Switch,
    /// Whether headers and data are split: 0 is for the driver to say.
    Split,
}
use Kind::*;
/// A parameter: its name for the option that sets it, its attribute, and its
/// kind.
type Parameter = (&'static str, u16, Kind);
const PAUSE: [Parameter; 3] = [("autoneg", 2, Switch), ("rx", 3, Switch), ("tx", 4, Switch)];
const CHANNELS: [Parameter; 4] = [
    ("rx", 6, Number),
    ("tx", 7, Number),
    ("other", 8, Number),
    ("combined", 9, Number),
];
const RINGS: [Parameter; 10] = [
    ("rx", 6, Number),
    ("rx-mini", 7, Number),
    ("rx-jumbo", 8, Number),
    ("tx", 9, Number),
    ("rx-buf-len", 10, Number),
    ("tcp-data-split", 11, Split),
    ("cqe-size", 12, Number),
    ("tx-push", 13, Switch),
    ("rx-push", 14, Switch),
    ("tx-push-buf-len", 15, Number),
];
pub const COALESCE: [(&str, u16, bool); 27] = [
    ("adaptive-rx", 11, true),
    ("adaptive-tx", 12, true),
    ("rx-usecs", 2, false),
    ("rx-frames", 3, false),
    ("rx-usecs-irq", 4, false),
    ("rx-frames-irq", 5, false),
    ("tx-usecs", 6, false),
    ("tx-frames", 7, false),
    ("tx-usecs-irq", 8, false),
    ("tx-frames-irq", 9, false),
    ("stats-block-usecs", 10, false),
    ("pkt-rate-low", 13, false),
    ("rx-usecs-low", 14, false),
    ("rx-frames-low", 15, false),
    ("tx-usecs-low", 16, false),
    ("tx-frames-low", 17, false),
    ("pkt-rate-high", 18, false),
    ("rx-usecs-high", 19, false),
    ("rx-frames-high", 20, false),
    ("tx-usecs-high", 21, false),
    ("tx-frames-high", 22, false),
    ("sample-interval", 23, false),
    ("cqe-mode-tx", 24, true),
    ("cqe-mode-rx", 25, true),
    ("tx-aggr-max-bytes", 26, false),
    ("tx-aggr-max-frames", 27, false),
    ("tx-aggr-time-usecs", 28, false),
];
/// Read parameters as attributes, in the order that they stand.
fn read(reader: &mut Reader, cmd: u8, table: &[Parameter]) -> Result<Ask> {
    let mut ask = Ask::new(cmd);
    while let Some(name) = reader.next()? {
        let Some((_, kind, how)) = table.iter().find(|p| p.0.as_bytes() == name) else {
            return Err(reader.unknown());
        };
        match how {
            Number => {
                let n = reader.u32()?;
                ask = ask.with(|r| {
                    r.u32(*kind, n);
                })
            }
            Switch => {
                let on = reader.on_off()?;
                ask = ask.with(|r| put_u8(r, *kind, on.into()))
            }
            Split => {
                let n = reader.one_of(&[("auto", 0), ("off", 1), ("on", 2)])?;
                ask = ask.with(|r| put_u8(r, *kind, n))
            }
        }
    }
    Ok(ask)
}
pub fn coalesce_request(reader: &mut Reader) -> Result<Ask> {
    let table: Vec<Parameter> = COALESCE
        .iter()
        .map(|(name, kind, switch)| (*name, *kind, if *switch { Switch } else { Number }))
        .collect();
    read(reader, cmd::COALESCE_SET, &table)
}
/// -A, -L, -G, and -C.
pub fn change(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    let (ask, status) = match tool.option.as_str() {
        "-A" | "--pause" => (read(&mut reader, cmd::PAUSE_SET, &PAUSE)?, 76),
        "-L" | "--set-channels" => (read(&mut reader, cmd::CHANNELS_SET, &CHANNELS)?, 1),
        "-G" | "--set-ring" => (read(&mut reader, cmd::RINGS_SET, &RINGS)?, 81),
        _ => (coalesce_request(&mut reader)?, 1),
    };
    tool.get(ask, status).map(drop)
}

/// Text and JSON of one port, built together.
#[derive(Default)]
pub struct Page {
    pub text: String,
    pub json: Object,
}
fn on_off(n: u64) -> &'static str {
    if n != 0 {
        "on"
    } else {
        "off"
    }
}
impl Page {
    pub fn new(title: &str, dev: &[u8]) -> Self {
        Self {
            text: format!("{title} for {}:\n", String::from_utf8_lossy(dev)),
            json: Object::of(dev),
        }
    }
    /// A line with a value, or n/a. JSON leaves out what there is not.
    pub fn number(&mut self, title: &str, key: &str, v: Option<u64>) {
        match v {
            Some(v) => {
                self.text.push_str(&format!("{title}{v}\n"));
                self.json.put(key, v)
            }
            None => self.text.push_str(&format!("{title}n/a\n")),
        }
    }
    pub fn switch(&mut self, title: &str, key: &str, v: Option<u64>, end: &str) {
        self.text.push_str(&format!("{title}{}{end}", v.map_or("n/a", on_off)));
        if let Some(v) = v {
            self.json.put(key, v != 0)
        }
    }
    /// A page about one port ends with a blank line where others would follow.
    pub fn end(&mut self, tool: &Tool) {
        if !tool.all {
            self.text.push('\n')
        }
    }
    /// Counters with a title before the first that there is.
    pub fn counters(&mut self, a: &Attrs, first: u16, names: &[&str]) {
        let mut object = Object::new();
        for (kind, name) in (first..).zip(names) {
            if let Some(v) = number(a.get(kind)) {
                if object.0.is_empty() {
                    self.text.push_str("Statistics:\n")
                }
                self.text.push_str(&format!("  {name}: {v}\n"));
                object.put(*name, v)
            }
        }
        if !object.0.is_empty() {
            self.json.put("statistics", object)
        }
    }
}
/// Write a page for each reply. A blank line comes before each when they are
/// about every port.
pub fn pages(
    tool: &mut Tool,
    replies: &[Reply],
    mut page: impl FnMut(&mut Tool, &Reply) -> Result<Page>,
) -> Result<()> {
    for reply in replies {
        let page = page(tool, reply)?;
        if tool.json {
            tool.emit(page.json)
        } else {
            if tool.all {
                writeln!(tool.out)?
            }
            tool.out.write_all(page.text.as_bytes())?
        }
    }
    Ok(())
}

pub fn rings(reply: &Reply) -> Result<Page> {
    let a = reply.attrs()?;
    let n = |kind| number(a.get(kind));
    let mut p = Page::new("Ring parameters", &reply.dev);
    p.text.push_str("Pre-set maximums:\n");
    for (title, key, kind) in [
        ("RX:\t\t\t", "rx-max", 2),
        ("RX Mini:\t\t", "rx-mini-max", 3),
        ("RX Jumbo:\t\t", "rx-jumbo-max", 4),
        ("TX:\t\t\t", "tx-max", 5),
        ("TX push buff len:\t", "tx-push-buff-max-len", 16),
    ] {
        p.number(title, key, n(kind))
    }
    p.text.push_str("Current hardware settings:\n");
    for (title, key, kind) in [
        ("RX:\t\t\t", "rx", 6),
        ("RX Mini:\t\t", "rx-mini", 7),
        ("RX Jumbo:\t\t", "rx-jumbo", 8),
        ("TX:\t\t\t", "tx", 9),
        ("RX Buf Len:\t\t", "rx-buf-len", 10),
        ("CQE Size:\t\t", "cqe-size", 12),
    ] {
        p.number(title, key, n(kind))
    }
    p.switch("TX Push:\t\t", "tx-push", n(13), "\n");
    p.switch("RX Push:\t\t", "rx-push", n(14), "\n");
    p.number("TX push buff len:\t", "tx-push-buf-len", n(15));
    // 0 says that the driver does not tell.
    let split = match n(11) {
        None | Some(0) => None,
        Some(1) => Some("off".to_string()),
        Some(2) => Some("on".to_string()),
        Some(n) => Some(format!("unknown({n})")),
    };
    p.text.push_str(&format!("TCP data split:\t\t{}\n", split.as_deref().unwrap_or("n/a")));
    if let Some(split) = split {
        p.json.put("tcp-data-split", split)
    }
    Ok(p)
}
pub fn channels(reply: &Reply) -> Result<Page> {
    let a = reply.attrs()?;
    let mut p = Page::new("Channel parameters", &reply.dev);
    for (title, first) in [("Pre-set maximums:\n", 2), ("Current hardware settings:\n", 6)] {
        p.text.push_str(title);
        for (kind, name) in (first..).zip(["RX:\t\t", "TX:\t\t", "Other:\t\t", "Combined:\t"]) {
            p.number(name, name, number(a.get(kind)))
        }
    }
    Ok(p)
}
/// The lines of -c, for the port or for one of its queues.
pub fn coalescing(p: &mut Page, a: &Attrs) {
    let n = |kind| number(a.get(kind));
    p.switch("Adaptive RX: ", "adaptive-rx", n(11), "  ");
    p.switch("TX: ", "adaptive-tx", n(12), "\n");
    for (title, key, kind) in [
        ("stats-block-usecs:\t", "stats-block-usecs", 10),
        ("sample-interval:\t", "sample-interval", 23),
        ("pkt-rate-low:\t\t", "pkt-rate-low", 13),
        ("pkt-rate-high:\t\t", "pkt-rate-high", 18),
    ] {
        p.number(title, key, n(kind))
    }
    for (names, first) in [
        (["rx-usecs", "rx-frames", "rx-usecs-irq", "rx-frames-irq"], 2),
        (["tx-usecs", "tx-frames", "tx-usecs-irq", "tx-frames-irq"], 6),
        (["rx-usecs-low", "rx-frame-low", "tx-usecs-low", "tx-frame-low"], 14),
        (["rx-usecs-high", "rx-frame-high", "tx-usecs-high", "tx-frame-high"], 19),
    ] {
        p.text.push('\n');
        for (kind, key) in (first..).zip(names) {
            p.number(&format!("{key}:\t"), key, n(kind))
        }
    }
    p.text.push('\n');
    p.switch("CQE mode RX: ", "cqe-mode-rx", n(25), "  ");
    p.switch("TX: ", "cqe-mode-tx", n(24), "\n");
    p.text.push('\n');
    for (kind, key) in (26..).zip(["tx-aggr-max-bytes", "tx-aggr-max-frames", "tx-aggr-time-usecs"]) {
        p.number(&format!("{key}:\t"), key, n(kind))
    }
    p.text.push('\n')
}
pub fn coalesce(reply: &Reply) -> Result<Page> {
    let mut p = Page::new("Coalesce parameters", &reply.dev);
    coalescing(&mut p, &reply.attrs()?);
    Ok(p)
}
/// Whether pauses are received and sent, by what both ends advertise: IEEE
/// 802.3, annex 28B, table 28B-3.
fn negotiated(ours: (bool, bool), theirs: (bool, bool)) -> (bool, bool) {
    let ((pause, asym), (their_pause, their_asym)) = (ours, theirs);
    if pause && their_pause {
        (true, true)
    } else if asym && their_asym {
        (pause, their_pause)
    } else {
        (false, false)
    }
}
pub fn pause(tool: &mut Tool, reply: &Reply, ask: bool) -> Result<Page> {
    let a = reply.attrs()?;
    let n = |kind| number(a.get(kind));
    let mut p = Page::new("Pause parameters", &reply.dev);
    p.switch("Autonegotiate:\t", "autonegotiate", n(2), "\n");
    p.switch("RX:\t\t", "rx", n(3), "\n");
    p.switch("TX:\t\t", "tx", n(4), "\n");
    if ask && n(2).is_some_and(|n| n != 0) {
        let modes = Ask::new(cmd::LINKMODES).flags(COMPACT);
        match tool.ask_of(&reply.dev, false, modes)? {
            Ok(list) => {
                if let Some(modes) = list.first() {
                    let a = modes.attrs()?;
                    let mut side = |kind| -> Result<Option<(bool, bool)>> {
                        let Some(data) = a.get(kind) else {
                            return Ok(None);
                        };
                        let bits = tool.bits(None, MODES, data)?;
                        let has = |name: &[u8]| bits.on().any(|b| b.name == name);
                        Ok(Some((has(b"Pause"), has(b"Asym_Pause"))))
                    };
                    if let (Some(ours), Some(theirs)) = (side(3)?, side(4)?) {
                        let (rx, tx) = negotiated(ours, theirs);
                        let mut o = Page::default();
                        o.switch("RX negotiated: ", "rx", Some(rx.into()), "\n");
                        o.switch("TX negotiated: ", "tx", Some(tx.into()), "\n");
                        p.text.push_str(&o.text);
                        p.json.put("negotiated", o.json)
                    }
                }
            }
            Err(e) => {
                let why = tool.reason(cmd::LINKMODES, &e)?;
                tool.say(&why)
            }
        }
    }
    if let Some(data) = a.get(5) {
        let names = ["tx_pause_frames", "rx_pause_frames", "tx_pause_storm_events"];
        p.counters(&Attrs::parse(data)?, 2, &names)
    }
    p.end(tool);
    Ok(p)
}
/// Which layer's counters are meant, for a port that has two.
pub fn source(reader: &mut Reader) -> Result<u32> {
    reader.one_of(&[("aggregate", 0), ("emac", 1), ("pmac", 2)])
}
/// -a, -g, -l, -c, --show-eee, --show-fec, and --show-priv-flags.
pub fn show(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    let asked = match tool.option.as_str() {
        "-a" | "--show-pause" => cmd::PAUSE,
        "-g" | "--show-ring" => cmd::RINGS,
        "-l" | "--show-channels" => cmd::CHANNELS,
        "-c" | "--show-coalesce" => cmd::COALESCE,
        "--show-eee" => cmd::EEE,
        "--show-fec" => cmd::FEC,
        _ => cmd::PRIVFLAGS,
    };
    let mut ask = Ask::new(asked);
    if tool.stats && matches!(asked, cmd::PAUSE | cmd::FEC) {
        ask = ask.flags(STATS)
    }
    while let Some(name) = reader.next()? {
        if asked != cmd::PAUSE || name != b"--src" {
            return Err(reader.unknown());
        }
        let source = source(&mut reader)?;
        ask = ask.with(|r| {
            r.u32(6, source);
        })
    }
    let replies = tool.get(ask, 1);
    // Its list has an empty page where no port has the settings.
    if asked == cmd::EEE && tool.json && replies.as_ref().map_or(true, |r| r.is_empty()) {
        tool.emit(Object::new())
    }
    pages(tool, &replies?, |tool, reply| page(tool, asked, reply, true))
}
/// The page of one of these messages. `ask` permits a second question.
pub fn page(tool: &mut Tool, asked: u8, reply: &Reply, ask: bool) -> Result<Page> {
    match asked {
        cmd::PAUSE => pause(tool, reply, ask),
        cmd::RINGS => rings(reply),
        cmd::CHANNELS => channels(reply),
        cmd::COALESCE => coalesce(reply),
        cmd::EEE => efficiency(tool, reply),
        cmd::FEATURES => crate::features::page(tool, reply),
        cmd::FEC => correction(tool, reply),
        _ => flags(tool, reply),
    }
}
fn flags(tool: &mut Tool, reply: &Reply) -> Result<Page> {
    let mut p = Page::new("Private flags", &reply.dev);
    if let Some(data) = reply.attrs()?.get(2) {
        let bits = tool.bits(Some(&reply.dev), crate::old::PRIVATE, data)?;
        for b in &bits.list {
            let name = String::from_utf8_lossy(&b.name);
            p.text.push_str(&format!("{name}: {}\n", on_off(b.on.into())))
        }
    }
    Ok(p)
}
/// --set-priv-flags.
pub fn change_flags(tool: &mut Tool, words: Words) -> Result<()> {
    let list = Reader::new(&tool.option, words).switches("")?;
    let ask = Ask::new(cmd::PRIVFLAGS_SET).with(|r| Change::Named(list).put(r, 2));
    tool.get(ask, 1).map(drop)
}

fn efficiency(tool: &mut Tool, reply: &Reply) -> Result<Page> {
    let a = reply.attrs()?;
    let mut p = Page::new("EEE settings", &reply.dev);
    let mut side = |kind| -> Result<_> {
        a.get(kind).map(|data| tool.bits(None, MODES, data)).transpose()
    };
    let (ours, theirs) = (side(2)?, side(3)?);
    let (Some(ours), Some(active), Some(enabled)) = (ours, a.u8(4), a.u8(5)) else {
        return Err(refuse("Malformed response from kernel\n", 1));
    };
    if ours.list.is_empty() {
        p.text.push_str("\tEEE status: not supported\n");
        p.json.put("status", "not supported");
        return Ok(p);
    }
    let (status, word) = match (enabled != 0, active != 0) {
        (false, _) => ("disabled", "disabled"),
        (true, true) => ("enabled - active", "active"),
        (true, false) => ("enabled - inactive", "inactive"),
    };
    p.text.push_str(&format!("\tEEE status: {status}\n"));
    p.json.put("status", word);
    if a.u8(6).is_some_and(|n| n != 0) {
        let n = a.u32(7).unwrap_or(0);
        p.text.push_str(&format!("\tTx LPI: {n} (us)\n"));
        p.json.put("tx-lpi", n)
    } else {
        p.text.push_str("\tTx LPI: disabled\n")
    }
    let all: Vec<_> = ours.list.iter().map(|b| (b.index, &b.name[..])).collect();
    let on: Vec<_> = ours.on().map(|b| (b.index, &b.name[..])).collect();
    let theirs = theirs.unwrap_or_default();
    let peer: Vec<_> = theirs.on().map(|b| (b.index, &b.name[..])).collect();
    for (title, key, width, list) in [
        ("Supported EEE link modes:", "supported-eee-link-modes", 27, all),
        ("Advertised EEE link modes:", "advertised-eee-link-modes", 28, on),
        (
            "Link partner advertised EEE link modes:",
            "link-partner-advertised-eee-link-modes",
            41,
            peer,
        ),
    ] {
        p.text.push_str(&rows(title, width, &list));
        p.json.put(key, list.iter().map(|m| m.1).collect::<Json>())
    }
    Ok(p)
}
/// --set-eee.
pub fn change_efficiency(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    if words.is_empty() {
        return Err(reader.missing());
    }
    let mut ask = Ask::new(cmd::EEE_SET);
    while let Some(name) = reader.next()? {
        ask = match name {
            b"eee" => {
                let on = reader.on_off()?;
                ask.with(|r| put_u8(r, 5, on.into()))
            }
            b"tx-lpi" => {
                let on = reader.on_off()?;
                ask.with(|r| put_u8(r, 6, on.into()))
            }
            b"tx-timer" => {
                let n = reader.u32()?;
                ask.with(|r| {
                    r.u32(7, n);
                })
            }
            b"advertise" => {
                let set = match reader.peek().and_then(digits) {
                    Some(set) => {
                        reader.word();
                        set
                    }
                    None if reader.peek().is_none() => return reader.value().map(drop),
                    None => Change::Named(reader.switches("advertise")?),
                };
                ask.with(|r| set.put(r, 2))
            }
            _ => return Err(reader.unknown()),
        }
    }
    tool.get(ask, 76).map(drop)
}

/// The encodings, by the names of their link modes, as the page has them.
fn code(name: &[u8]) -> String {
    match name {
        b"BASER" => "BaseR".into(),
        b"None" => "Off".into(),
        name => String::from_utf8_lossy(name).into_owned(),
    }
}
fn correction(tool: &mut Tool, reply: &Reply) -> Result<Page> {
    let a = reply.attrs()?;
    let mut p = Page::new("FEC parameters", &reply.dev);
    let mut list = vec![];
    if a.u8(3) == Some(1) {
        list.push("Auto".to_string())
    }
    if let Some(data) = a.get(2) {
        list.extend(tool.bits(None, MODES, data)?.on().map(|b| code(&b.name)))
    }
    if list.is_empty() {
        list.push("None".into())
    }
    let active = match a.u32(4) {
        Some(n) => {
            let names = tool.names(None, MODES)?;
            names.get(n as usize).map_or_else(|| n.to_string(), |n| code(n))
        }
        None => "None".into(),
    };
    p.text.push_str(&format!(
        "Supported/Configured FEC encodings: {}\nActive FEC encoding: {active}\n",
        list.join(" ")
    ));
    p.json.put("config", list.into_iter().collect::<Json>());
    p.json.put("active", [active].into_iter().collect::<Json>());
    if let Some(data) = a.get(5) {
        let stats = Attrs::parse(data)?;
        let mut object = Object::new();
        for (kind, key) in [(2, "corrected_blocks"), (3, "uncorrectable_blocks"), (4, "corrected_bits")] {
            // The total, then a count for each lane.
            let counts: Vec<u64> = stats
                .get(kind)
                .unwrap_or_default()
                .chunks_exact(8)
                .filter_map(|c| number(Some(c)))
                .collect();
            let Some((total, lanes)) = counts.split_first() else {
                continue;
            };
            if object.0.is_empty() {
                p.text.push_str("Statistics:\n")
            }
            p.text.push_str(&format!("  {key}: {total}\n"));
            let mut one = Object::new();
            one.put("total", *total);
            for (i, lane) in lanes.iter().enumerate() {
                p.text.push_str(&format!("    Lane {i}: {lane}\n"))
            }
            if !lanes.is_empty() {
                one.put("lanes", lanes.iter().copied().collect::<Json>())
            }
            object.put(key, one)
        }
        if !object.0.is_empty() {
            p.json.put("statistics", object)
        }
    }
    Ok(p)
}
/// --set-fec.
pub fn change_correction(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    if words.is_empty() {
        return Err(reader.missing());
    }
    if reader.next()? != Some(b"encoding") {
        return Err(reader.unknown());
    }
    let (mut auto, mut names) = (false, vec![]);
    let mut word = Some(reader.value()?);
    while let Some(w) = word {
        match &w.to_ascii_uppercase()[..] {
            b"AUTO" => auto = true,
            b"OFF" => names.push(b"None".to_vec()),
            name => names.push(name.to_vec()),
        }
        word = reader.word()
    }
    let ask = Ask::new(cmd::FEC_SET).with(|r| {
        Change::ExactNames(names).put(r, 2);
        put_u8(r, 3, auto.into())
    });
    tool.get(ask, 83).map(drop)
}
