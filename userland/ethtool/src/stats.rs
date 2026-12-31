//! -S and --phy-statistics: the counters of a driver and of its PHY, and those
//! that the standards name. -T and its kin: time stamps.
use crate::json::{Json, Object};
use crate::kernel::{cmd, number, Ask, Change, Reply, Tool, STATS};
use crate::old::{self, call};
use crate::params::source;
use crate::words::{Reader, Words};
use bu_netcfg::kernel::{strerror, Attrs};
use bu_netcfg::{refuse, Result};

/// The names of the groups of standard counters.
const GROUPS: u32 = 16;
/// -S and --phy-statistics.
pub fn counters(tool: &mut Tool, words: Words, phy: bool) -> Result<()> {
    if !phy && !words.is_empty() {
        return standard(tool, words);
    }
    if tool.all {
        return Err(refuse("ioctl-only request, wildcard dump not supported\n", 1));
    }
    if tool.json {
        return Err(refuse(
            "ethtool: parameter '--json' can be used only with netlink\n",
            1,
        ));
    }
    let (title, set, request) = if phy {
        ("PHY", old::PHY_COUNTERS, call::PHY_STATISTICS)
    } else {
        ("NIC", old::COUNTERS, call::STATISTICS)
    };
    let dev = tool.dev.clone();
    let names = match old::try_strings(tool, &dev, set)? {
        Ok(names) => names,
        Err(e) => {
            let why = strerror(e.0.errno);
            return Err(refuse(format!("Cannot get stats strings information: {why}\n"), 96));
        }
    };
    if names.is_empty() {
        return Err(refuse("no stats available\n", 94));
    }
    let mut data = old::record(&[request, names.len() as u32], 8 + 8 * names.len());
    if let Err(e) = old::run(tool, &dev, &mut data)? {
        let why = strerror(e.0.errno);
        return Err(refuse(format!("Cannot get stats information: {why}\n"), 97));
    }
    let mut text = format!("{title} statistics:\n").into_bytes();
    for (name, value) in names.iter().zip(data[8..].chunks_exact(8)) {
        let value = number(Some(value)).unwrap_or(0);
        text.extend([b"     ", &name[..], b": "].concat());
        text.extend(format!("{value}\n").bytes())
    }
    tool.out.write_all(&text)
}
/// Which groups -S asks for, and from which layer.
fn standard(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    let mut ask = Ask::new(cmd::STATISTICS);
    let mut chosen = false;
    while let Some(name) = reader.next()? {
        ask = match name {
            b"--all-groups" | b"--groups" => {
                if chosen {
                    return Err(reader.say(format!(
                        "duplicate parameter '{}'",
                        String::from_utf8_lossy(name)
                    )));
                }
                chosen = true;
                let groups = if name == b"--all-groups" {
                    // The kernel refuses a bit past those that it has.
                    let known = tool.names(None, GROUPS)?.len().min(32) as u32;
                    Change::Value(vec![(!0u32).unbounded_shr(32 - known)], None)
                } else {
                    let mut names = vec![reader.value()?.to_vec()];
                    while let Some(word) = reader.peek().filter(|w| !w.starts_with(b"--")) {
                        names.push(word.into());
                        reader.word();
                    }
                    Change::ExactNames(names)
                };
                ask.with(|r| groups.put(r, 3))
            }
            b"--src" => {
                let n = source(&mut reader)?;
                ask.with(|r| {
                    r.u32(5, n);
                })
            }
            _ => return Err(reader.unknown()),
        }
    }
    let replies = tool.get(ask, 1)?;
    for reply in &replies {
        let (text, object) = groups(tool, reply)?;
        if tool.json {
            tool.emit(object)
        } else {
            if tool.all {
                writeln!(tool.out)?
            }
            tool.out.write_all(text.as_bytes())?
        }
    }
    Ok(())
}
fn groups(tool: &mut Tool, reply: &Reply) -> Result<(String, Object)> {
    let dev = String::from_utf8_lossy(&reply.dev);
    let mut text = format!("Standard stats for {dev}:\n");
    let mut object = Object::of(&reply.dev);
    let name = |names: &[Vec<u8>], i: usize| match names.get(i).filter(|n| !n.is_empty()) {
        Some(name) => String::from_utf8_lossy(name).into_owned(),
        None => i.to_string(),
    };
    for (_, group) in reply.attrs()?.0.into_iter().filter(|x| x.0 == 4) {
        let group = Attrs::parse(group)?;
        let (Some(id), Some(set)) = (group.u32(2), group.u32(3)) else {
            continue;
        };
        let title = name(&tool.names(None, GROUPS)?, id as usize);
        let names = tool.names(None, set)?;
        let mut one = Object::new();
        for (_, counter) in group.0.iter().filter(|x| x.0 == 4) {
            for (kind, value) in Attrs::parse(counter)?.0 {
                let Some(value) = number(Some(value)) else {
                    continue;
                };
                let counter = name(&names, kind as usize);
                text.push_str(&format!("{title}-{counter}: {value}\n"));
                one.put(counter, value)
            }
        }
        for (kind, way) in [(5, "rx"), (6, "tx")] {
            let mut list = vec![];
            for (_, bucket) in group.0.iter().filter(|x| x.0 == kind) {
                let b = Attrs::parse(bucket)?;
                let (low, high) = (b.u32(7).unwrap_or(0), b.u32(8).unwrap_or(0));
                let count = number(b.get(9)).unwrap_or(0);
                // The first bucket has whatever is short, and the last has no end.
                let sizes = match (low, high) {
                    (0, high) => high.to_string(),
                    (low, 0) => format!("{low}toMax"),
                    (low, high) => format!("{low}to{high}"),
                };
                text.push_str(&format!("{way}-{title}-etherStatsPkts{sizes}Octets: {count}\n"));
                let mut o = Object::new();
                o.put("low", low);
                o.put("high", high);
                o.put("val", count);
                list.push(o)
            }
            if !list.is_empty() {
                one.put(format!("{way}-pktsNtoM"), list.into_iter().collect::<Json>())
            }
        }
        object.put(title, one)
    }
    Ok((text, object))
}

/// Sets of strings about time stamps: how they are made, for what is sent, for
/// what is received, and the options of a port's clock.
const WAYS: u32 = 12;
const SENT: u32 = 13;
const RECEIVED: u32 = 14;
const FLAGS: u32 = 22;
/// `index N qualifier precise|approx`: one of the clocks of a port.
fn clock(reader: &mut Reader, ask: Ask, kind: u16) -> Result<Ask> {
    let mut parts = vec![];
    while let Some(name) = reader.next()? {
        parts.push(match name {
            b"index" => (1, reader.u32()?),
            b"qualifier" => (2, reader.one_of(&[("precise", 0), ("approx", 1)])?),
            _ => return Err(reader.unknown()),
        })
    }
    if parts.is_empty() {
        return Ok(ask);
    }
    Ok(ask.with(|r| {
        r.nest(kind, true, |r| {
            for (kind, n) in parts {
                r.u32(kind, n);
            }
        });
    }))
}
fn provider(text: &mut String, data: Option<&[u8]>) -> Result<bool> {
    let Some(data) = data else {
        return Ok(false);
    };
    let a = Attrs::parse(data)?;
    if let Some(n) = a.u32(1) {
        text.push_str(&format!("Hardware timestamp provider index: {n}\n"))
    }
    if let Some(n) = a.u32(2) {
        let name = match n {
            0 => "Precise (IEEE 1588 quality)",
            1 => "Approximate",
            _ => "unsupported",
        };
        text.push_str(&format!("Hardware timestamp provider qualifier: {name}\n"))
    }
    Ok(true)
}
/// A title, and what is on under it.
fn list(tool: &mut Tool, text: &mut String, title: &str, set: u32, data: Option<&[u8]>) -> Result<()> {
    let bits = data.map(|d| tool.bits(None, set, d)).transpose()?.unwrap_or_default();
    text.push_str(title);
    if bits.on().next().is_none() {
        text.push_str(" none\n");
        return Ok(());
    }
    text.push('\n');
    for b in bits.on() {
        text.push_str(&format!("\t{}\n", String::from_utf8_lossy(&b.name)))
    }
    Ok(())
}
/// -T.
pub fn stamps(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    let mut ask = clock(&mut reader, Ask::new(cmd::TSINFO), 7)?;
    if tool.stats {
        ask = ask.flags(STATS)
    }
    for reply in &tool.get(ask, 1)? {
        let a = reply.attrs()?;
        let dev = String::from_utf8_lossy(&reply.dev);
        let mut text = format!("Time stamping parameters for {dev}:\n");
        list(tool, &mut text, "Capabilities:", WAYS, a.get(2))?;
        if !provider(&mut text, a.get(7))? {
            let clock = a.u32(5).map_or_else(|| "none".into(), |n| n.to_string());
            text.push_str(&format!("PTP Hardware Clock: {clock}\n"))
        }
        list(tool, &mut text, "Hardware Transmit Timestamp Modes:", SENT, a.get(3))?;
        list(tool, &mut text, "Hardware Receive Filter Modes:", RECEIVED, a.get(4))?;
        if let Some(data) = a.get(6) {
            let counts = Attrs::parse(data)?;
            let mut title = "Statistics:\n";
            for (kind, name) in [(1, "tx_pkts"), (2, "tx_lost"), (3, "tx_err")] {
                if let Some(n) = number(counts.get(kind)) {
                    text.push_str(&format!("{title}  {name}: {n}\n"));
                    title = ""
                }
            }
        }
        if tool.all {
            writeln!(tool.out)?
        }
        tool.out.write_all(text.as_bytes())?
    }
    Ok(())
}
/// --get-hwtimestamp-cfg and --set-hwtimestamp-cfg.
pub fn stamping(tool: &mut Tool, words: Words, change: bool) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    let ask = if change {
        clock(&mut reader, Ask::new(cmd::TSCONFIG_SET), 2)?
    } else {
        if reader.next()?.is_some() {
            return Err(reader.unknown());
        }
        Ask::new(cmd::TSCONFIG)
    };
    for reply in &tool.get(ask, 1)? {
        let a = reply.attrs()?;
        let dev = String::from_utf8_lossy(&reply.dev);
        let mut text = format!("Time stamping configuration for {dev}:\n");
        provider(&mut text, a.get(2))?;
        list(tool, &mut text, "Hardware Transmit Timestamp Mode:", SENT, a.get(3))?;
        list(tool, &mut text, "Hardware Receive Filter Mode:", RECEIVED, a.get(4))?;
        list(tool, &mut text, "Hardware Flags:", FLAGS, a.get(5))?;
        if tool.all {
            writeln!(tool.out)?
        }
        tool.out.write_all(text.as_bytes())?
    }
    Ok(())
}
