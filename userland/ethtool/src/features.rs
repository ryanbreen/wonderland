//! -k and -K: what a port does for the packets that pass it.
use crate::json::{Json, Object};
use crate::kernel::{cmd, Ask, Bits, Change, Reply, Tool, COMPACT};
use crate::old::FEATURES;
use crate::params::Page;
use crate::words::{Reader, Words};
use bu_netcfg::{refuse, Result};

/// Older names, each for one of the kernel's features or for several: the name,
/// the short one, and a pattern in which `*` stands for anything.
const GROUPS: [(&str, &str, &str); 12] = [
    ("rx-checksumming", "rx", "rx-checksum"),
    ("tx-checksumming", "tx", "tx-checksum-*"),
    ("scatter-gather", "sg", "tx-scatter-gather*"),
    ("tcp-segmentation-offload", "tso", "tx-tcp*-segmentation"),
    ("generic-segmentation-offload", "gso", "tx-generic-segmentation"),
    ("generic-receive-offload", "gro", "rx-gro"),
    ("large-receive-offload", "lro", "rx-lro"),
    ("rx-vlan-offload", "rxvlan", "rx-vlan-hw-parse"),
    ("tx-vlan-offload", "txvlan", "tx-vlan-hw-insert"),
    ("ntuple-filters", "ntuple", "rx-ntuple-filter"),
    ("receive-hashing", "rxhash", "rx-hashing"),
    // The kernel no longer has this one.
    ("udp-fragmentation-offload", "ufo", ""),
];
const SHOWN: usize = 11;
fn member(pattern: &str, name: &[u8]) -> bool {
    match pattern.split_once('*') {
        None => !name.is_empty() && pattern.as_bytes() == name,
        Some((start, end)) => {
            name.len() >= start.len() + end.len()
                && name.starts_with(start.as_bytes())
                && name.ends_with(end.as_bytes())
        }
    }
}

struct Feature {
    name: Vec<u8>,
    active: bool,
    wanted: bool,
    fixed: bool,
}
impl Feature {
    fn end(&self) -> &'static str {
        match (self.fixed, self.wanted == self.active, self.wanted) {
            (true, ..) => " [fixed]",
            (_, true, _) => "",
            (.., true) => " [requested on]",
            (.., false) => " [requested off]",
        }
    }
    fn json(&self) -> Object {
        let mut o = Object::new();
        o.put("active", self.active);
        o.put("fixed", self.fixed);
        o.put("requested", self.wanted);
        o
    }
}
fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}
pub fn page(tool: &mut Tool, reply: &Reply) -> Result<Page> {
    let a = reply.attrs()?;
    let mut set = |kind| -> Result<Bits> {
        a.get(kind)
            .map(|data| tool.bits(None, FEATURES, data))
            .transpose()
            .map(Option::unwrap_or_default)
    };
    let (can, wanted, active, never) = (set(2)?, set(3)?, set(4)?, set(5)?);
    let names = tool.names(None, FEATURES)?;
    if let Some(why) = tool.unnamed() {
        tool.say(&why)
    }
    let list: Vec<Feature> = names
        .iter()
        .enumerate()
        .filter(|(_, name)| !name.is_empty())
        .map(|(i, name)| Feature {
            name: name.clone(),
            active: active.has(i as u32),
            wanted: wanted.has(i as u32),
            fixed: !can.has(i as u32) || never.has(i as u32),
        })
        .collect();
    let mut p = Page {
        text: format!("Features for {}:\n", String::from_utf8_lossy(&reply.dev)),
        json: Object::of(&reply.dev),
    };
    let line = |p: &mut Page, start: &str, name: &str, f: &Feature| {
        p.text.push_str(&format!("{start}{name}: {}{}\n", on_off(f.active), f.end()));
        p.json.put(name, f.json())
    };
    let (mut grouped, mut rest): (Vec<Vec<&Feature>>, Vec<&Feature>) = (vec![vec![]; SHOWN], vec![]);
    for f in &list {
        match GROUPS[..SHOWN].iter().position(|g| member(g.2, &f.name)) {
            Some(i) => grouped[i].push(f),
            None => rest.push(f),
        }
    }
    for ((name, ..), members) in GROUPS.iter().zip(&grouped).filter(|_| !list.is_empty()) {
        if let [one] = members[..] {
            line(&mut p, "", name, one);
            continue;
        }
        let on = members.iter().any(|f| f.active);
        p.text.push_str(&format!("{name}: {}\n", on_off(on)));
        let mut o = Object::new();
        o.put("active", on);
        o.put("fixed", Json::Null);
        o.put("requested", Json::Null);
        p.json.put(*name, o);
        for f in members {
            line(&mut p, "\t", &String::from_utf8_lossy(&f.name), f)
        }
    }
    for f in rest {
        line(&mut p, "", &String::from_utf8_lossy(&f.name), f)
    }
    Ok(p)
}
/// -k.
pub fn show(tool: &mut Tool, words: Words) -> Result<()> {
    let mut reader = Reader::new(&tool.option, words);
    if reader.next()?.is_some() {
        return Err(reader.unknown());
    }
    let replies = tool.get(Ask::new(cmd::FEATURES).flags(COMPACT), 1)?;
    crate::params::pages(tool, &replies, page)
}
/// -K. The kernel answers with what it did not do, and with what changed.
pub fn change(tool: &mut Tool, words: Words) -> Result<()> {
    let asked = Reader::new(&tool.option, words).switches("")?;
    let names = tool.names(None, FEATURES)?;
    let mut list: Vec<(Vec<u8>, bool)> = vec![];
    for (name, on) in asked {
        let group = GROUPS.iter().find(|g| g.0.as_bytes() == name || g.1.as_bytes() == name);
        match group {
            Some((.., pattern)) => {
                let members = names.iter().filter(|n| member(pattern, n));
                list.extend(members.map(|n| (n.clone(), on)))
            }
            None => list.push((name, on)),
        }
    }
    let unnamed = tool.unnamed();
    if let Some(why) = &unnamed {
        tool.say(why)
    }
    let request = Change::Named(list.clone());
    let ask = Ask::new(cmd::FEATURES_SET).flags(COMPACT).with(|r| request.put(r, 3));
    let status = if tool.has(cmd::FEATURES_SET)? { 92 } else { 1 };
    let replies = tool.get(ask, status)?;
    let Some(reply) = replies.first() else {
        return Ok(());
    };
    const MALFORMED: &[u8] = b"malformed diff info from kernel\n";
    if let Some(why) = unnamed {
        return Err(refuse([MALFORMED, &why].concat(), status));
    }
    let a = reply.attrs()?;
    let mut set = |kind| -> Result<Bits> {
        a.get(kind)
            .map(|data| tool.bits(None, FEATURES, data))
            .transpose()
            .map(Option::unwrap_or_default)
    };
    let (refused, changed) = (set(3)?, set(4)?);
    if refused.size == 0 || changed.size == 0 {
        tool.say(MALFORMED);
        return Ok(());
    }
    let asked = |name: &[u8]| list.iter().rev().find(|l| l.0 == name).map(|l| l.1);
    let expected = refused.list.is_empty() && changed.list.iter().all(|b| asked(&b.name) == Some(b.on));
    if !expected {
        let mut text = b"Actual changes:\n".to_vec();
        let mut lines: Vec<_> = changed
            .list
            .iter()
            .map(|b| {
                let end = if asked(&b.name).is_some() { "" } else { " [not requested]" };
                (b.index, &b.name, format!("{}{end}", on_off(b.on)))
            })
            .collect();
        for b in &refused.list {
            lines.retain(|l| l.0 != b.index);
            let end = format!("{} [requested {}]", on_off(!b.on), on_off(b.on));
            lines.push((b.index, &b.name, end))
        }
        lines.sort();
        for (_, name, end) in lines {
            text.extend([name, &b": "[..], end.as_bytes(), b"\n"].concat())
        }
        tool.out.write_all(&text)?
    }
    // Nothing that was asked was done, or no name was one of the kernel's.
    let mut known = list.iter().filter(|l| names.contains(&l.0));
    if known.all(|l| refused.list.iter().any(|b| b.name == l.0)) {
        return Err(refuse("Could not change any device features\n", 1));
    }
    Ok(())
}
