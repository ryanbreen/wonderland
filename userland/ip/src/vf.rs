//! The virtual functions of a network device, which it lends to virtual
//! machines: the vf words of ip-link(8), and their rows in the list of links.
//! Attribute numbers and layouts are those of messages that the reference sent
//! and read.
use crate::args::*;
use crate::kinds::{tag, tag_name};
use crate::link::{counter, hardware_text, hexadecimal, scaled, Link};
use crate::out::{Fields, Json, Row};
use crate::{names, Ip, Paint};
use bu_netcfg::kernel::{word, Attrs, Request};
use bu_netcfg::Result;

/// The attributes of a link: how many functions it has, and their list.
const COUNT: u16 = 21;
const LIST: u16 = 22;
/// One function in the list, and what each has. Every value starts with the
/// number of the function, but for the broadcast address.
const FUNCTION: u16 = 1;
const ADDRESS: u16 = 1;
const VLAN: u16 = 2;
const TOTAL: u16 = 3;
const SPOOF: u16 = 4;
const STATE: u16 = 5;
const RATE: u16 = 6;
const RSS: u16 = 7;
const STATS: u16 = 8;
const TRUST: u16 = 9;
const NODE: u16 = 10;
const PORT: u16 = 11;
const VLANS: u16 = 12;
const BROADCAST: u16 = 13;
/// The most bytes of an address, which each one is filled up to.
const LONGEST_ADDRESS: usize = 32;
const PLAIN_TAG: u16 = 0x8100;
const STATES: [&str; 3] = ["auto", "enable", "disable"];

/// What `vf NUMBER` and the words after it change.
#[derive(Default)]
pub struct Change {
    number: u32,
    settings: Vec<(u16, Vec<u8>)>,
    address: usize,
    /// The least and the greatest rate, in megabits for each second.
    least: Option<u32>,
    most: Option<u32>,
    total: Option<u32>,
}
impl Change {
    pub fn read(words: &mut Words) -> Result<Self> {
        let number = words.number("Invalid \"vf\" value\n")?;
        let mut c = Change {
            number,
            ..Self::default()
        };
        let mut first = true;
        while let Some(key) = words.peek() {
            let known: &[&[u8]] = &[
                b"mac",
                b"vlan",
                b"rate",
                b"max_tx_rate",
                b"min_tx_rate",
                b"spoofchk",
                b"query_rss",
                b"trust",
                b"state",
                b"node_guid",
                b"port_guid",
            ];
            if !known.contains(&key) {
                break;
            }
            words.next();
            first = false;
            c.setting(key, words)?
        }
        // The other words of the line are settings of the device itself.
        if first {
            return Err(incomplete());
        }
        Ok(c)
    }
    fn setting(&mut self, key: &[u8], words: &mut Words) -> Result<()> {
        let mut rate = |what: &str| words.number(&format!("Invalid \"{what}\" value\n"));
        match key {
            b"rate" => self.total = Some(rate("rate")?),
            b"max_tx_rate" => self.most = Some(rate("max tx rate")?),
            b"min_tx_rate" => self.least = Some(rate("min tx rate")?),
            b"mac" => {
                let mut address = hardware(words.value()?)?;
                self.address = address.len();
                address.resize(LONGEST_ADDRESS.max(address.len()), 0);
                self.push(ADDRESS, address)
            }
            b"vlan" => self.vlan(words)?,
            b"state" => {
                let word = words.value()?;
                let state = STATES.iter().position(|s| s.as_bytes() == word);
                let state = state.ok_or_else(|| wrong(word, "Invalid \"state\" value\n"))?;
                self.push(STATE, (state as u32).to_ne_bytes())
            }
            b"node_guid" | b"port_guid" => {
                let word = words.value()?;
                let bad = || wrong(word, "Invalid GUID format\n");
                let id = hardware(word).map_err(|_| bad())?;
                let id: [u8; 8] = id.try_into().map_err(|_| bad())?;
                let attr = if key == b"node_guid" { NODE } else { PORT };
                let id = u64::from_be_bytes(id).to_ne_bytes();
                self.push(attr, [&[0; 4][..], &id].concat())
            }
            _ => {
                let (attr, name) = match key {
                    b"spoofchk" => (SPOOF, "spoofchk"),
                    b"query_rss" => (RSS, "query_rss"),
                    _ => (TRUST, "trust"),
                };
                let on = u32::from(words.off_on(name)?);
                self.push(attr, on.to_ne_bytes())
            }
        }
        Ok(())
    }
    fn vlan(&mut self, words: &mut Words) -> Result<()> {
        let id = words.value()?;
        let why = "Invalid \"vlan\" value\n";
        let id = number(id)
            .filter(|n| *n < 1 << 12)
            .ok_or_else(|| wrong(id, why))?;
        let (mut priority, mut protocol) = (0, None);
        loop {
            match words.peek() {
                Some(b"qos") if priority == 0 && protocol.is_none() => {
                    words.next();
                    let word = words.value()?;
                    let n = number(word).filter(|n| *n < 1 << 3);
                    priority = n.ok_or_else(|| wrong(word, "Invalid \"qos\" value\n"))?
                }
                Some(b"proto") if protocol.is_none() => {
                    words.next();
                    let word = words.value()?;
                    protocol = Some(tag(word).ok_or_else(|| wrong(word, "protocol is invalid\n"))?)
                }
                _ => break,
            }
        }
        let value = [id.to_ne_bytes(), priority.to_ne_bytes()].concat();
        match protocol {
            None | Some(PLAIN_TAG) => self.push(VLAN, value),
            Some(protocol) => {
                let number = self.number.to_ne_bytes();
                let mut r = Request::new(0, 0, &[]);
                let tag = [&protocol.to_be_bytes()[..], &[0; 2]].concat();
                r.attr(1, &[&number[..], &value, &tag].concat());
                self.settings.push((VLANS, r.header().to_vec()))
            }
        }
        Ok(())
    }
    fn push(&mut self, attr: u16, value: impl AsRef<[u8]>) {
        let value = [&self.number.to_ne_bytes()[..], value.as_ref()].concat();
        self.settings.push((attr, value))
    }

    /// The functions of one request. A rate that is not named stays as the
    /// device has it.
    pub fn request(list: &[Self], link: Option<&Link>, r: &mut Request) -> Result<()> {
        if list.is_empty() {
            return Ok(());
        }
        let known = link.map_or(Ok(Attrs::default()), |l| l.attrs.nest(LIST))?;
        let mut rates = vec![];
        for c in list {
            let length = link.and_then(|l| Some(l.attrs.get(crate::link::ADDRESS)?.len()));
            if let Some(wanted) = length.filter(|&n| c.address != 0 && c.address != n) {
                let text = format!(
                    "Invalid address length {} - must be {wanted} bytes",
                    c.address
                );
                return Err(say(&[text.as_bytes()], 1));
            }
            if c.least.or(c.most).is_none() {
                rates.push(c.total.map(|n| (TOTAL, vec![c.number, n])));
                continue;
            }
            let (mut least, mut most) = (0, 0);
            for (_, function) in &known.0 {
                let now = Attrs::parse(function)?;
                let now = now.get(RATE).unwrap_or_default();
                if word(now, 0) == Some(c.number) {
                    (least, most) = (word(now, 4).unwrap_or(0), word(now, 8).unwrap_or(0))
                }
            }
            let most = c.most.or(c.total).unwrap_or(most);
            rates.push(Some((RATE, vec![c.number, c.least.unwrap_or(least), most])))
        }
        r.nest(LIST, false, |r| {
            for (c, rate) in list.iter().zip(rates) {
                r.nest(FUNCTION, false, |r| {
                    for (attr, value) in &c.settings {
                        r.attr(*attr, value);
                    }
                    if let Some((attr, words)) = rate {
                        let words: Vec<_> = words.iter().flat_map(|n| n.to_ne_bytes()).collect();
                        r.attr(attr, &words);
                    }
                });
            }
        });
        Ok(())
    }
}

impl Ip<'_> {
    /// The rows of the functions of a link, after its own.
    pub fn functions(&mut self, row: &mut Row, l: &Link) -> Result<()> {
        let count = l.attrs.u32(COUNT).unwrap_or(0) as usize;
        if count == 0 {
            return Ok(());
        }
        let mut list = vec![];
        let known = l.attrs.nest(LIST)?.0;
        for (_, function) in known.iter().take(count) {
            list.push(self.function(row, l, &Attrs::parse(function)?)?)
        }
        if known.len() < count {
            let name = String::from_utf8_lossy(l.name());
            bu_sys::eprintln!("Truncated VF list: {name}")
        }
        row.put("vfinfo_list", Json::Array(list));
        Ok(())
    }
    fn function(&mut self, row: &mut Row, l: &Link, a: &Attrs) -> Result<Json> {
        let mut json: Fields = vec![];
        // The words of a value, after the number of the function.
        let words = |attr, at: usize| word(a.get(attr)?, 4 + 4 * at);
        let number = a.u32(ADDRESS).unwrap_or(0);
        let kind = match names::hardware(l.kind).filter(|_| !self.opt.numeric) {
            Some(name) => name.into(),
            None => format!("[{}]", l.kind),
        };
        row.text(format!("\n    vf {number}     link/{kind} "));
        json.push(("vf", number.into()));
        json.push(("link_type", kind.into()));
        // An address has as many bytes as the one of the link.
        let length = l.attrs.get(crate::link::ADDRESS).map_or(0, <[u8]>::len);
        let mut address = |row: &mut Row, lead: &str, key, value: Option<&[u8]>| {
            let Some(value) = value else { return };
            let text = hardware_text(l.kind, &value[..length.min(value.len())]);
            row.text(lead);
            row.paint(Some(Paint::Mac), &text);
            json.push((key, text.into()))
        };
        address(row, "", "address", a.get(ADDRESS).and_then(|v| v.get(4..)));
        address(row, " brd ", "broadcast", a.get(BROADCAST));
        let mut vlan = |id: u32, priority: u32, protocol: u16| {
            let mut json: Fields = vec![];
            if id != 0 {
                row.text(format!(", vlan {id}"));
                json.push(("vlan", id.into()))
            }
            if priority != 0 {
                row.text(format!(", qos {priority}"));
                json.push(("qos", priority.into()))
            }
            if protocol != PLAIN_TAG {
                let name = tag_name(protocol, false);
                row.text(format!(", vlan protocol {name}"));
                json.push(("protocol", name.into()))
            }
            json
        };
        match a.get(VLANS) {
            Some(list) => {
                let mut objects = vec![];
                for (_, v) in Attrs::parse(list)?.0 {
                    let field = |at| word(v, at).unwrap_or(0);
                    let protocol = v.get(12..14).and_then(|b| b.try_into().ok());
                    let protocol = protocol.map_or(PLAIN_TAG, u16::from_be_bytes);
                    objects.push(Json::Object(vlan(field(4), field(8), protocol)))
                }
                json.push(("vlan_list", Json::Array(objects)))
            }
            None => {
                let field = |at| words(VLAN, at).unwrap_or(0);
                json.extend(vlan(field(0), field(1), PLAIN_TAG))
            }
        }
        if let Some(n) = words(TOTAL, 0).filter(|&n| n != 0) {
            row.text(format!(", tx rate {n} (Mbps)"));
            json.push(("tx_rate", n.into()))
        }
        if let (Some(least), Some(most)) = (words(RATE, 0), words(RATE, 1)) {
            for (name, n) in [("max", most), ("min", least)] {
                if n != 0 {
                    row.text(format!(", {name}_tx_rate {n}Mbps"))
                }
            }
            let both = vec![("max_tx", most.into()), ("min_tx", least.into())];
            json.push(("rate", Json::Object(both)))
        }
        // All bits stand for a driver that does not say.
        let switch = |attr| words(attr, 0).filter(|&n| n != u32::MAX).map(|n| n != 0);
        let mut show = |row: &mut Row, attr, text: &str, key| {
            if let Some(on) = switch(attr) {
                row.text(format!(", {text} {}", if on { "on" } else { "off" }));
                json.push((key, Json::Bool(on)))
            }
        };
        show(row, SPOOF, "spoof checking", "spoofchk");
        for (attr, text, key) in [
            (NODE, "NODE_GUID", "node guid"),
            (PORT, "PORT_GUID", "port guid"),
        ] {
            let id = a.get(attr).and_then(|v| v.get(8..16)?.try_into().ok());
            if let Some(id) = id.map(u64::from_ne_bytes) {
                let id = hexadecimal(&id.to_be_bytes());
                row.text(format!(", {text} "));
                row.text(&id);
                json.push((key, id.into()))
            }
        }
        if let Some(n) = words(STATE, 0) {
            let name = STATES.get(n as usize).copied().unwrap_or("unknown");
            row.text(format!(", link-state {name}"));
            json.push(("link_state", name.into()))
        }
        let mut show = |row: &mut Row, attr, text: &str, key| {
            if let Some(on) = switch(attr) {
                row.text(format!(", {text} {}", if on { "on" } else { "off" }));
                json.push((key, Json::Bool(on)))
            }
        };
        show(row, TRUST, "trust", "trust");
        show(row, RSS, "query_rss", "query_rss_en");
        if let Some(stats) = a.get(STATS).filter(|_| self.opt.stats > 0) {
            json.push(("stats", self.function_stats(row, &Attrs::parse(stats)?)))
        }
        Ok(Json::Object(json))
    }
    fn function_stats(&self, row: &mut Row, a: &Attrs) -> Json {
        const RX: [(u16, &str, &str, usize); 5] = [
            (2, "bytes  ", "bytes", 10),
            (0, "packets  ", "packets", 8),
            (5, "mcast   ", "multicast", 7),
            (4, "bcast   ", "broadcast", 7),
            (7, "dropped ", "dropped", 8),
        ];
        const TX: [(u16, &str, &str, usize); 3] = [
            (3, "bytes  ", "tx_bytes", 10),
            (1, "packets   ", "tx_packets", 8),
            (8, "dropped ", "dropped", 8),
        ];
        let mut side = |title: &str, columns: &'static [(u16, &str, &'static str, usize)]| {
            let (mut heading, mut values) = (String::new(), String::new());
            let mut json: Fields = vec![];
            for &(attr, name, key, width) in columns {
                // An older kernel counts no packets that were dropped.
                let value = a.get(attr);
                if value.is_none() && key == "dropped" {
                    heading.truncate(heading.trim_end().len() + 1);
                    continue;
                }
                let n = counter(value.unwrap_or_default(), 0);
                heading.push_str(name);
                let text = scaled(n, self.opt.human, self.opt.iec);
                values.push_str(&format!("{text:>width$} "));
                json.push((key, n.into()))
            }
            row.text(format!("\n    {title}: {heading}\n    {values}"));
            Json::Object(json)
        };
        let (rx, tx) = (side("RX", &RX), side("TX", &TX));
        Json::Object(vec![("rx", rx), ("tx", tx)])
    }
}
