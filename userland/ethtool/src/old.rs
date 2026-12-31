//! The older calls: SIOCETHTOOL of netdevice(7), a record for each question
//! and change. Where the kernel has no generic netlink family for a port's
//! settings, or the family lacks a request, the answers of these calls are
//! put in the form of its messages, so one printer serves both.
use crate::kernel::{cmd, number, put_u8, Ask, Bits, Change, Fail, Reply, Tool};
use crate::sets;
use bu_netcfg::kernel::{word, Attrs, Request};
use bu_netcfg::Result;

/// Numbers of the calls.
pub mod call {
    pub const SETTINGS: u32 = 1;
    pub const SETTINGS_SET: u32 = 2;
    pub const DRIVER: u32 = 3;
    pub const REGISTERS: u32 = 4;
    pub const WOL: u32 = 5;
    pub const WOL_SET: u32 = 6;
    pub const DEBUG: u32 = 7;
    pub const DEBUG_SET: u32 = 8;
    pub const RESTART: u32 = 9;
    pub const LINK: u32 = 10;
    pub const EEPROM: u32 = 11;
    pub const EEPROM_SET: u32 = 12;
    pub const COALESCE: u32 = 14;
    pub const COALESCE_SET: u32 = 15;
    pub const RINGS: u32 = 16;
    pub const RINGS_SET: u32 = 17;
    pub const PAUSE: u32 = 18;
    pub const PAUSE_SET: u32 = 19;
    pub const TEST: u32 = 26;
    pub const STRINGS: u32 = 27;
    pub const IDENTIFY: u32 = 28;
    pub const STATISTICS: u32 = 29;
    pub const PERMANENT: u32 = 32;
    pub const PRIVATE: u32 = 39;
    pub const PRIVATE_SET: u32 = 40;
    pub const FLOW_HASH: u32 = 41;
    pub const FLOW_HASH_SET: u32 = 42;
    pub const RING_COUNT: u32 = 45;
    pub const RULE_COUNT: u32 = 46;
    pub const RULE: u32 = 47;
    pub const RULES: u32 = 48;
    pub const RULE_DELETE: u32 = 49;
    pub const RULE_INSERT: u32 = 50;
    pub const FLASH: u32 = 51;
    pub const RESET: u32 = 52;
    pub const SET_SIZES: u32 = 55;
    pub const FEATURES: u32 = 58;
    pub const FEATURES_SET: u32 = 59;
    pub const CHANNELS: u32 = 60;
    pub const CHANNELS_SET: u32 = 61;
    pub const DUMP_SET: u32 = 62;
    pub const DUMP_FLAG: u32 = 63;
    pub const DUMP_DATA: u32 = 64;
    pub const TIMESTAMPS: u32 = 65;
    pub const MODULE_INFO: u32 = 66;
    pub const MODULE_EEPROM: u32 = 67;
    pub const EEE: u32 = 68;
    pub const EEE_SET: u32 = 69;
    pub const RSS: u32 = 70;
    pub const RSS_SET: u32 = 71;
    pub const TUNABLE: u32 = 72;
    pub const TUNABLE_SET: u32 = 73;
    pub const PHY_STATISTICS: u32 = 74;
    pub const PER_QUEUE: u32 = 75;
    pub const LINK_SETTINGS: u32 = 76;
    pub const LINK_SETTINGS_SET: u32 = 77;
    pub const PHY_TUNABLE: u32 = 78;
    pub const PHY_TUNABLE_SET: u32 = 79;
    pub const FEC: u32 = 80;
    pub const FEC_SET: u32 = 81;
}
/// Sets of strings that belong to a port.
pub const TESTS: u32 = 0;
pub const COUNTERS: u32 = 1;
pub const PRIVATE: u32 = 2;
pub const FEATURES: u32 = 4;
pub const HASHES: u32 = 5;
pub const PHY_COUNTERS: u32 = 7;
/// Sets of strings that every port shares.
pub const MODES: u32 = 9;
const CLASSES: u32 = 10;
const WAKES: u32 = 11;

/// What a call that failed was to do.
pub fn what(cmd: u8) -> &'static str {
    match cmd {
        cmd::LINKMODES | cmd::LINKINFO => "get device settings",
        cmd::LINKMODES_SET | cmd::LINKINFO_SET => "set new settings",
        cmd::LINKSTATE => "get link status",
        cmd::DEBUG => "get message level",
        cmd::DEBUG_SET => "set new msglvl",
        cmd::WOL => "get wake-on-lan settings",
        cmd::WOL_SET => "set new wake-on-lan settings",
        cmd::FEATURES => "get device features",
        cmd::FEATURES_SET => "set device features",
        cmd::PRIVFLAGS => "get private flags",
        cmd::PRIVFLAGS_SET => "set private flags",
        cmd::RINGS => "get device ring settings",
        cmd::RINGS_SET => "set device ring parameters",
        cmd::CHANNELS => "get device channel parameters",
        cmd::CHANNELS_SET => "set device channel parameters",
        cmd::COALESCE => "get device coalesce settings",
        cmd::COALESCE_SET => "set device coalesce parameters",
        cmd::PAUSE => "get device pause settings",
        cmd::PAUSE_SET => "set device pause parameters",
        cmd::EEE => "get EEE settings",
        cmd::EEE_SET => "set EEE settings",
        cmd::FEC => "get FEC settings",
        cmd::FEC_SET => "set FEC settings",
        cmd::TSINFO => "get device time stamping settings",
        cmd::MODULE_EEPROM => "get module EEPROM information",
        cmd::RSS => "get RX flow hash configuration",
        _ => "use the option without the kernel's generic netlink",
    }
}

/// Words of a record, with the number of its call first.
pub fn record(words: &[u32], bytes: usize) -> Vec<u8> {
    let mut data: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
    data.resize(bytes.max(data.len()), 0);
    data
}
pub fn at(data: &[u8], offset: usize) -> u32 {
    word(data, offset).unwrap_or(0)
}
fn put(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_ne_bytes())
}
/// Make a call about a port. The number of an error is the kernel's refusal.
pub fn run(
    tool: &mut Tool,
    dev: &[u8],
    record: &mut [u8],
) -> Result<std::result::Result<(), Fail>> {
    let what = at(record, 0);
    let asked = record.len();
    let done = tool.net.port(dev, record);
    if tool.debug & 6 != 0 {
        let how = match &done {
            Ok(()) => "done".into(),
            Err(e) => e.to_string(),
        };
        tool.say(format!("call {what} of SIOCETHTOOL, {asked} bytes: {how}\n").as_bytes())
    }
    match done {
        Ok(()) => Ok(Ok(())),
        Err(e) => match e.raw_os_error() {
            Some(errno) => Ok(Err(Fail::of(errno))),
            None => Err(e),
        },
    }
}
macro_rules! check {
    ($call:expr) => {
        if let Err(e) = $call? {
            return Ok(Err(e));
        }
    };
}
/// How many strings a set of a port has.
pub fn count(tool: &mut Tool, dev: &[u8], set: u32) -> Result<std::result::Result<u32, Fail>> {
    let mut sizes = record(&[call::SET_SIZES, 0, 1 << set, 0, 0], 24);
    check!(run(tool, dev, &mut sizes));
    // The call puts back only the sets that the port has.
    let has = at(&sizes, 8) & 1 << set != 0;
    Ok(Ok(if has { at(&sizes, 16) } else { 0 }))
}
/// The most strings of one set, and the most counters: no port has as many.
const MOST: u32 = 1 << 20;
pub fn strings(tool: &mut Tool, dev: &[u8], set: u32) -> Result<Vec<Vec<u8>>> {
    match try_strings(tool, dev, set)? {
        Ok(list) => Ok(list),
        Err(e) => Err(tool.refusal(cmd::STRSET, &e, 1)?),
    }
}
pub fn try_strings(
    tool: &mut Tool,
    dev: &[u8],
    set: u32,
) -> Result<std::result::Result<Vec<Vec<u8>>, Fail>> {
    const LENGTH: usize = 32;
    let n = match count(tool, dev, set)? {
        Ok(n) => n.min(MOST),
        Err(e) => return Ok(Err(e)),
    };
    if n == 0 {
        return Ok(Ok(vec![]));
    }
    let mut data = record(&[call::STRINGS, set, n], 12 + LENGTH * n as usize);
    check!(run(tool, dev, &mut data));
    let n = at(&data, 8).min(n) as usize;
    let one = |s: &[u8]| s.split(|&b| b == 0).next().unwrap_or_default().to_vec();
    Ok(Ok(data[12..].chunks(LENGTH).take(n).map(one).collect()))
}

/// The simple records: a word for each attribute, in the attributes' order,
/// after the word with the call's number.
fn plain(cmd: u8) -> Option<(u32, usize, std::ops::RangeInclusive<u16>)> {
    Some(match cmd {
        cmd::COALESCE => (call::COALESCE, 92, 2..=23),
        cmd::COALESCE_SET => (call::COALESCE_SET, 92, 2..=23),
        cmd::RINGS => (call::RINGS, 36, 2..=9),
        cmd::RINGS_SET => (call::RINGS_SET, 36, 2..=9),
        cmd::CHANNELS => (call::CHANNELS, 36, 2..=9),
        cmd::CHANNELS_SET => (call::CHANNELS_SET, 36, 2..=9),
        cmd::PAUSE => (call::PAUSE, 16, 2..=4),
        cmd::PAUSE_SET => (call::PAUSE_SET, 16, 2..=4),
        _ => return None,
    })
}
/// The attributes of a plain record.
pub fn plain_attrs(cmd: u8, data: &[u8]) -> Vec<u8> {
    let mut r = Request::new(0, 0, &[]);
    if let Some((_, _, attrs)) = plain(cmd) {
        for kind in attrs {
            let value = at(data, 4 * (kind as usize - 1));
            if cmd == cmd::PAUSE || cmd == cmd::COALESCE && matches!(kind, 11 | 12) {
                put_u8(&mut r, kind, (value != 0) as u8)
            } else {
                r.u32(kind, value);
            }
        }
    }
    r.message().body
}
/// Change a plain record as a request's attributes say. False when it has one
/// that the call does not know.
pub fn plain_change(cmd: u8, attrs: &[u8], data: &mut [u8]) -> Result<bool> {
    let Some((_, _, known)) = plain(cmd) else {
        return Ok(false);
    };
    for (kind, value) in Attrs::parse(attrs)?.0 {
        if !known.contains(&kind) {
            return Ok(false);
        }
        put(
            data,
            4 * (kind as usize - 1),
            number(Some(value)).unwrap_or(0) as u32,
        )
    }
    Ok(true)
}

fn reply(dev: &[u8], fill: impl FnOnce(&mut Request)) -> Result<Reply> {
    let mut r = Request::new(0, 0, &[0, 1, 0, 0]);
    r.nest(1, true, |r| {
        r.name(2, dev);
    });
    fill(&mut r);
    Reply::of(&r.message())
}
/// Every bit of a set of this size.
fn full(size: u32) -> Vec<u32> {
    (0..size.div_ceil(32))
        .map(|i| {
            let left = size - 32 * i;
            if left >= 32 {
                u32::MAX
            } else {
                (1 << left) - 1
            }
        })
        .collect()
}
/// A change as it falls on `now`, or none when it has a name nobody knows.
fn applied(
    tool: &mut Tool,
    dev: Option<&[u8]>,
    set: u32,
    change: &[u8],
    now: &[u32],
) -> Result<Option<Vec<u32>>> {
    let bits: Bits = tool.bits(dev, set, change)?;
    let mut out = now.to_vec();
    if bits.whole {
        out.fill(0)
    }
    let names = tool.names(dev, set)?;
    for b in &bits.list {
        let index = if b.name.is_empty() {
            b.index as usize
        } else {
            match names.iter().position(|n| *n == b.name) {
                Some(i) => i,
                None => return Ok(None),
            }
        };
        let Some(word) = out.get_mut(index / 32) else {
            return Ok(None);
        };
        let bit = 1 << (index % 32);
        *word = if b.on { *word | bit } else { *word & !bit }
    }
    Ok(Some(out))
}

/// struct ethtool_link_settings, and the three masks of link modes after it,
/// or what the older record of the first 32 modes gives in its place.
struct Link {
    data: [u8; 48],
    supported: Vec<u32>,
    advertised: Vec<u32>,
    partner: Vec<u32>,
    old: bool,
}
impl Link {
    const SPEED: usize = 4;
    const DUPLEX: usize = 8;
    const PORT: usize = 9;
    const PHY: usize = 10;
    const AUTONEG: usize = 11;
    const MDIX: usize = 13;
    const MDIX_CONTROL: usize = 14;
    const WORDS: usize = 15;
    const TRANSCEIVER: usize = 16;
    const MASTER: usize = 17;
    const MASTER_STATE: usize = 18;

    fn read(tool: &mut Tool, dev: &[u8]) -> Result<std::result::Result<Self, Fail>> {
        // The first call tells how many words a mask has, as a negative number,
        // and the count holds where the call has an error as well.
        let mut first = record(&[call::LINK_SETTINGS], 48);
        let told = run(tool, dev, &mut first)?.is_ok();
        let count = first[Self::WORDS] as i8;
        if told || count < 0 {
            let words = count.unsigned_abs() as usize;
            let mut data = record(&[call::LINK_SETTINGS], 48 + 12 * words);
            data[Self::WORDS] = words as u8;
            check!(run(tool, dev, &mut data));
            let mask = |i: usize| (0..words).map(|w| at(&data, 48 + 4 * (i * words + w))).collect();
            return Ok(Ok(Self {
                supported: mask(0),
                advertised: mask(1),
                partner: mask(2),
                data: data[..48].try_into().unwrap(),
                old: false,
            }));
        }
        // struct ethtool_cmd.
        let mut old = record(&[call::SETTINGS], 44);
        check!(run(tool, dev, &mut old));
        let mut data = [0; 48];
        let speed = u32::from(u16::from_ne_bytes([old[12], old[13]]));
        let high = u32::from(u16::from_ne_bytes([old[28], old[29]]));
        put(&mut data, Self::SPEED, high << 16 | speed);
        for (to, from) in [
            (Self::DUPLEX, 14),
            (Self::PORT, 15),
            (Self::PHY, 16),
            (Self::TRANSCEIVER, 17),
            (Self::AUTONEG, 18),
            (Self::MDIX, 30),
            (Self::MDIX_CONTROL, 31),
        ] {
            data[to] = old[from]
        }
        Ok(Ok(Self {
            data,
            supported: vec![at(&old, 4)],
            advertised: vec![at(&old, 8)],
            partner: vec![at(&old, 32)],
            old: true,
        }))
    }
    fn write(&self, tool: &mut Tool, dev: &[u8]) -> Result<std::result::Result<(), Fail>> {
        if self.old {
            let d = &self.data;
            let speed = at(d, Self::SPEED).to_ne_bytes();
            let mut old = record(&[call::SETTINGS_SET, self.supported[0], self.advertised[0]], 44);
            let low = if cfg!(target_endian = "little") { 0 } else { 2 };
            old[12..14].copy_from_slice(&speed[low..low + 2]);
            old[28..30].copy_from_slice(&speed[2 - low..4 - low]);
            for (from, to) in [
                (Self::DUPLEX, 14),
                (Self::PORT, 15),
                (Self::PHY, 16),
                (Self::TRANSCEIVER, 17),
                (Self::AUTONEG, 18),
                (Self::MDIX, 30),
                (Self::MDIX_CONTROL, 31),
            ] {
                old[to] = d[from]
            }
            return run(tool, dev, &mut old);
        }
        let mut data = self.data.to_vec();
        put(&mut data, 0, call::LINK_SETTINGS_SET);
        data[Self::WORDS] = self.supported.len() as u8;
        for mask in [&self.supported, &self.advertised, &self.partner] {
            data.extend(mask.iter().flat_map(|w| w.to_ne_bytes()))
        }
        run(tool, dev, &mut data)
    }
}
/// The speed and the duplex in the name of a link mode, such as 100baseT/Full.
fn mode(name: &str) -> Option<(u32, u8)> {
    let digits = name.find("base")?;
    let duplex = match name.rsplit_once('/')?.1 {
        "Half" => 0,
        "Full" => 1,
        _ => return None,
    };
    Some((name[..digits].parse().ok()?, duplex))
}

/// Answer a request of the family with the older calls.
pub fn answer(
    tool: &mut Tool,
    dev: &[u8],
    ask: &Ask,
) -> Result<std::result::Result<Vec<Reply>, Fail>> {
    if tool.all {
        return Err(bu_netcfg::refuse(
            "netlink interface initialization failed, wildcard dump not supported\n",
            1,
        ));
    }
    let given = Attrs::parse(&ask.attrs)?;
    let one = |r: Result<Reply>| Ok(Ok(vec![r?]));
    let done = |r: Result<std::result::Result<(), Fail>>| Ok(r?.map(|()| vec![]));
    let two = |v: u32, on: u32| vec![Change::Sized(32, vec![v], vec![on])];
    match ask.cmd {
        cmd::LINKMODES => {
            let link = match Link::read(tool, dev)? {
                Ok(l) => l,
                Err(e) => return Ok(Err(e)),
            };
            let (d, size) = (&link.data, 32 * link.supported.len() as u32);
            one(reply(dev, |r| {
                put_u8(r, 2, d[Link::AUTONEG]);
                let ours = Change::Sized(size, link.advertised.clone(), link.supported.clone());
                ours.put(r, 3);
                if link.partner.iter().any(|w| *w != 0) {
                    Change::Sized(size, link.partner.clone(), link.partner.clone()).put(r, 4)
                }
                r.u32(5, at(d, Link::SPEED));
                put_u8(r, 6, d[Link::DUPLEX]);
                for (kind, at) in [(7, Link::MASTER), (8, Link::MASTER_STATE)] {
                    if d[at] != 0 {
                        put_u8(r, kind, d[at])
                    }
                }
            }))
        }
        cmd::LINKINFO => {
            let link = match Link::read(tool, dev)? {
                Ok(l) => l,
                Err(e) => return Ok(Err(e)),
            };
            one(reply(dev, |r| {
                let places = [Link::PORT, Link::PHY, Link::MDIX, Link::MDIX_CONTROL, Link::TRANSCEIVER];
                for (kind, at) in (2..).zip(places) {
                    put_u8(r, kind, link.data[at])
                }
            }))
        }
        cmd::LINKINFO_SET | cmd::LINKMODES_SET => {
            let mut link = match Link::read(tool, dev)? {
                Ok(l) => l,
                Err(e) => return Ok(Err(e)),
            };
            let info = ask.cmd == cmd::LINKINFO_SET;
            let mut advertise = false;
            for (kind, value) in &given.0 {
                let n = number(Some(value)).unwrap_or(0) as u32;
                let place = match (info, kind) {
                    (true, 2) => Link::PORT,
                    (true, 3) => Link::PHY,
                    (true, 5) => Link::MDIX_CONTROL,
                    (false, 2) => Link::AUTONEG,
                    (false, 6) => Link::DUPLEX,
                    // 0 says that the port has no such roles.
                    (false, 7) if link.data[Link::MASTER] != 0 => Link::MASTER,
                    (false, 5) => {
                        put(&mut link.data, Link::SPEED, n);
                        continue;
                    }
                    (false, 3) => {
                        advertise = true;
                        let now = link.advertised.clone();
                        match applied(tool, None, MODES, value, &now)? {
                            Some(v) => link.advertised = v,
                            None => return Ok(Err(Fail::of(22))),
                        }
                        continue;
                    }
                    _ => return Ok(Err(Fail::unsupported())),
                };
                link.data[place] = n as u8
            }
            // With negotiation on, a speed or a duplex picks what is advertised.
            let (speed, duplex) = (given.u32(5), given.u8(6));
            if !info && !advertise && link.data[Link::AUTONEG] != 0 {
                let names = tool.names(None, MODES)?;
                for (i, name) in names.iter().enumerate().take(32 * link.supported.len()) {
                    let Some((s, d)) = std::str::from_utf8(name).ok().and_then(mode) else {
                        continue;
                    };
                    let bit = 1 << (i % 32);
                    let wanted = speed.is_none_or(|v| v == s) && duplex.is_none_or(|v| v == d);
                    let supported = link.supported[i / 32] & bit != 0;
                    let word = &mut link.advertised[i / 32];
                    *word = if wanted && supported { *word | bit } else { *word & !bit };
                }
            }
            done(link.write(tool, dev))
        }
        cmd::LINKSTATE => {
            let mut data = record(&[call::LINK], 8);
            check!(run(tool, dev, &mut data));
            one(reply(dev, |r| put_u8(r, 2, (at(&data, 4) != 0) as u8)))
        }
        cmd::DEBUG => {
            let mut data = record(&[call::DEBUG], 8);
            check!(run(tool, dev, &mut data));
            one(reply(dev, |r| two(at(&data, 4), 0x7fff)[0].put(r, 2)))
        }
        cmd::DEBUG_SET => {
            let mut data = record(&[call::DEBUG], 8);
            check!(run(tool, dev, &mut data));
            let bits = given.get(2).unwrap_or_default();
            let Some(v) = applied(tool, None, CLASSES, bits, &[at(&data, 4)])? else {
                return Ok(Err(Fail::of(22)));
            };
            done(run(tool, dev, &mut record(&[call::DEBUG_SET, v[0]], 8)))
        }
        cmd::WOL => {
            let mut data = record(&[call::WOL], 20);
            check!(run(tool, dev, &mut data));
            let (can, on) = (at(&data, 4), at(&data, 8));
            one(reply(dev, |r| {
                two(on, can)[0].put(r, 2);
                // A password, for ports that wake for a packet that has one.
                if can & 1 << 6 != 0 {
                    r.attr(3, &data[12..18]);
                }
            }))
        }
        cmd::WOL_SET => {
            let mut data = record(&[call::WOL], 20);
            check!(run(tool, dev, &mut data));
            if let Some(bits) = given.get(2) {
                match applied(tool, None, WAKES, bits, &[at(&data, 8)])? {
                    Some(v) => put(&mut data, 8, v[0]),
                    None => return Ok(Err(Fail::of(22))),
                }
            }
            if let Some(secret) = given.get(3).and_then(|s| s.get(..6)) {
                data[12..18].copy_from_slice(secret)
            }
            put(&mut data, 0, call::WOL_SET);
            done(run(tool, dev, &mut data))
        }
        cmd::FEATURES => {
            let state = match features(tool, dev)? {
                Ok(s) => s,
                Err(e) => return Ok(Err(e)),
            };
            one(reply(dev, |r| {
                for (kind, v) in (2..).zip(&state.words) {
                    Change::Sized(state.size, v.clone(), full(state.size)).put(r, kind)
                }
            }))
        }
        cmd::FEATURES_SET => {
            let before = match features(tool, dev)? {
                Ok(s) => s,
                Err(e) => return Ok(Err(e)),
            };
            let bits = given.get(3).unwrap_or_default();
            let zero = vec![0; before.words[0].len()];
            let ones = vec![u32::MAX; zero.len()];
            // What stays as it is with either start is not part of the change.
            let (Some(low), Some(high)) = (
                applied(tool, Some(dev), FEATURES, bits, &zero)?,
                applied(tool, Some(dev), FEATURES, bits, &ones)?,
            ) else {
                return Ok(Err(Fail::of(22)));
            };
            let valid: Vec<u32> = low.iter().zip(&high).map(|(l, h)| !(l ^ h)).collect();
            let mut data = record(&[call::FEATURES_SET, valid.len() as u32], 8);
            for (v, want) in valid.iter().zip(&low) {
                data.extend(v.to_ne_bytes());
                data.extend(want.to_ne_bytes())
            }
            check!(run(tool, dev, &mut data));
            let after = match features(tool, dev)? {
                Ok(s) => s,
                Err(e) => return Ok(Err(e)),
            };
            let (was, is) = (&before.words[2], &after.words[2]);
            let missed: Vec<u32> = (0..is.len()).map(|i| (is[i] ^ low[i]) & valid[i]).collect();
            let changed: Vec<u32> = was.iter().zip(is).map(|(a, b)| a ^ b).collect();
            one(reply(dev, |r| {
                Change::Sized(after.size, low.clone(), missed).put(r, 3);
                Change::Sized(after.size, is.clone(), changed).put(r, 4);
            }))
        }
        cmd::PRIVFLAGS | cmd::PRIVFLAGS_SET => {
            let names = match try_strings(tool, dev, PRIVATE)? {
                Ok(names) if !names.is_empty() => names,
                Ok(_) => return Ok(Err(Fail::unsupported())),
                Err(e) => return Ok(Err(e)),
            };
            let mut data = record(&[call::PRIVATE], 8);
            check!(run(tool, dev, &mut data));
            let now = at(&data, 4);
            if ask.cmd == cmd::PRIVFLAGS {
                return one(reply(dev, |r| {
                    r.nest(2, true, |r| {
                        r.u32(2, names.len() as u32);
                        r.nest(3, true, |r| {
                            for (i, name) in names.iter().enumerate().take(32) {
                                r.nest(1, true, |r| {
                                    r.u32(1, i as u32).name(2, name);
                                    if now >> i & 1 != 0 {
                                        r.attr(3, b"");
                                    }
                                });
                            }
                        });
                    });
                }));
            }
            let bits = given.get(2).unwrap_or_default();
            let Some(v) = applied(tool, Some(dev), PRIVATE, bits, &[now])? else {
                return Ok(Err(Fail::of(22)));
            };
            done(run(tool, dev, &mut record(&[call::PRIVATE_SET, v[0]], 8)))
        }
        cmd::EEE => {
            let mut data = record(&[call::EEE], 40);
            check!(run(tool, dev, &mut data));
            one(reply(dev, |r| {
                two(at(&data, 8), at(&data, 4))[0].put(r, 2);
                two(at(&data, 12), at(&data, 12))[0].put(r, 3);
                for (kind, at_) in [(4, 16), (5, 20), (6, 24)] {
                    put_u8(r, kind, (at(&data, at_) != 0) as u8)
                }
                r.u32(7, at(&data, 28));
            }))
        }
        cmd::EEE_SET => {
            let mut data = record(&[call::EEE], 40);
            check!(run(tool, dev, &mut data));
            for (kind, value) in &given.0 {
                let place = match kind {
                    2 => {
                        match applied(tool, None, MODES, value, &[at(&data, 8)])? {
                            Some(v) => put(&mut data, 8, v[0]),
                            None => return Ok(Err(Fail::of(22))),
                        }
                        continue;
                    }
                    5 => 20,
                    6 => 24,
                    7 => 28,
                    _ => return Ok(Err(Fail::unsupported())),
                };
                put(&mut data, place, number(Some(value)).unwrap_or(0) as u32)
            }
            put(&mut data, 0, call::EEE_SET);
            done(run(tool, dev, &mut data))
        }
        cmd::FEC => {
            let mut data = record(&[call::FEC], 16);
            check!(run(tool, dev, &mut data));
            let (active, configured) = (at(&data, 4), at(&data, 8));
            let on = |bits: u32| FEC.iter().filter(move |f| bits & f.0 != 0);
            one(reply(dev, |r| {
                r.nest(2, true, |r| {
                    r.attr(1, b"").nest(3, true, |r| {
                        for f in on(configured) {
                            r.nest(1, true, |r| {
                                r.u32(1, f.1).name(2, f.2.as_bytes());
                            });
                        }
                    });
                });
                put_u8(r, 3, (configured & FEC_AUTO != 0) as u8);
                if let Some(f) = on(active).next() {
                    r.u32(4, f.1);
                }
            }))
        }
        cmd::FEC_SET => {
            let bits = tool.bits(None, MODES, given.get(2).unwrap_or_default())?;
            let mut value = if given.u8(3) == Some(1) { FEC_AUTO } else { 0 };
            for b in &bits.list {
                match FEC.iter().find(|f| f.2.as_bytes() == b.name) {
                    Some(f) => value |= f.0,
                    None => return Ok(Err(Fail::of(22))),
                }
            }
            done(run(tool, dev, &mut record(&[call::FEC_SET, 0, value], 16)))
        }
        cmd::TSINFO => {
            let mut data = record(&[call::TIMESTAMPS], 44);
            check!(run(tool, dev, &mut data));
            one(reply(dev, |r| {
                for (kind, place) in [(2, 4), (3, 12), (4, 28)] {
                    let bits = at(&data, place);
                    two(bits, bits)[0].put(r, kind)
                }
                let clock = at(&data, 8);
                if clock as i32 >= 0 {
                    r.u32(5, clock);
                }
            }))
        }
        cmd::MODULE_EEPROM => {
            // The older call has a module's pages one after another.
            let mut info = record(&[call::MODULE_INFO], 44);
            check!(run(tool, dev, &mut info));
            let n = |kind| given.u32(kind).unwrap_or(0);
            let page = u32::from(given.u8(4).unwrap_or(0));
            let start = match given.u8(6) {
                Some(0x51) => 256,
                _ => 128 * page,
            } + n(2);
            let length = n(3).min(256);
            if start + length > at(&info, 8) || given.u8(5).unwrap_or(0) != 0 {
                return Ok(Err(Fail::of(22)));
            }
            let words = [call::MODULE_EEPROM, 0, start, length];
            let mut data = record(&words, 16 + length as usize);
            check!(run(tool, dev, &mut data));
            one(reply(dev, |r| {
                r.attr(7, &data[16..]);
            }))
        }
        cmd::RSS => {
            let context = given.u32(2).unwrap_or(0);
            let mut sizes = record(&[call::RSS, context], 24);
            check!(run(tool, dev, &mut sizes));
            let (table, key) = (at(&sizes, 8).min(MOST), at(&sizes, 12).min(MOST));
            let bytes = 24 + 4 * table as usize + key as usize;
            let mut data = record(&[call::RSS, context, table, key], bytes);
            check!(run(tool, dev, &mut data));
            let (indirection, secret) = data[24..].split_at(4 * table as usize);
            one(reply(dev, |r| {
                r.u32(3, data[16].into());
                r.attr(4, indirection).attr(5, secret);
                r.u32(6, data[17].into());
            }))
        }
        c => {
            let get = match c {
                cmd::COALESCE_SET => cmd::COALESCE,
                cmd::RINGS_SET => cmd::RINGS,
                cmd::CHANNELS_SET => cmd::CHANNELS,
                cmd::PAUSE_SET => cmd::PAUSE,
                c => c,
            };
            let Some((number, bytes, _)) = plain(get) else {
                return Ok(Err(Fail::unsupported()));
            };
            let mut data = record(&[number], bytes);
            check!(run(tool, dev, &mut data));
            if get == c {
                let attrs = plain_attrs(c, &data);
                return one(reply(dev, |r| {
                    r.raw(&attrs);
                }));
            }
            if !plain_change(c, &ask.attrs, &mut data)? {
                return Ok(Err(Fail::unsupported()));
            }
            put(&mut data, 0, plain(c).map_or(0, |p| p.0));
            done(run(tool, dev, &mut data))
        }
    }
}
const FEC_AUTO: u32 = 2;
/// Encodings of forward error correction: the older call's bit, and the
/// number and name of the link mode.
const FEC: [(u32, u32, &str); 4] = [
    (4, sets::FEC_NONE, "None"),
    (8, sets::FEC_RS, "RS"),
    (16, sets::FEC_BASER, "BASER"),
    (32, sets::FEC_LLRS, "LLRS"),
];
/// The features of a port: which it can change, wants, and has, and which
/// nobody can.
struct Features {
    size: u32,
    words: [Vec<u32>; 4],
}
fn features(tool: &mut Tool, dev: &[u8]) -> Result<std::result::Result<Features, Fail>> {
    let size = match count(tool, dev, FEATURES)? {
        Ok(n) => n.min(MOST),
        Err(e) => return Ok(Err(e)),
    };
    if size == 0 {
        return Ok(Err(Fail::unsupported()));
    }
    let blocks = size.div_ceil(32);
    let mut data = record(&[call::FEATURES, blocks], 8 + 16 * blocks as usize);
    check!(run(tool, dev, &mut data));
    let words = [0, 1, 2, 3].map(|field| {
        let block = |b| at(&data, 8 + 16 * b + 4 * field);
        (0..blocks as usize).map(block).collect()
    });
    Ok(Ok(Features { size, words }))
}
