//! Answers to ntpq: the control messages of RFC 9327.
use crate::{
    access::{self, words},
    clocks::Unit,
    config::{self, Command, Fault},
    daemon::{Daemon, NOWHERE},
    discipline::Clock,
    leap::date,
    packet::refid,
    peer::Peer,
    stamp::Stamp,
};
use std::net::{IpAddr, SocketAddr};

const HEADER: usize = 12;
/// The data of one packet. Longer answers have several.
const MOST: usize = 468;
/// Lines of an answer end near here, as far as single values allow it.
const WIDTH: usize = 72;
/// The seconds for which a nonce holds.
const FRESH: f64 = 16.0;
/// The most hosts that one MRU request gets, and the most packets.
const HOSTS: usize = 256;
const FRAGMENTS: usize = 32;

/// The error codes of RFC 9327 section 3.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wrong {
    Denied = 1,
    Opcode = 3,
    Association = 4,
    Variable = 5,
    Value = 6,
}

/// Values in the order in which they are sent, with the lines filled.
#[derive(Default)]
struct List {
    text: String,
    line: usize,
}
impl List {
    fn add(&mut self, item: &str) {
        if !self.text.is_empty() {
            if self.line + item.len() + 2 >= WIDTH {
                self.text.push_str(",\r\n");
                self.line = 0;
            } else {
                self.text.push_str(", ");
                self.line += 2;
            }
        }
        self.text.push_str(item);
        self.line += item.len();
    }
    fn end(mut self) -> Vec<u8> {
        if !self.text.is_empty() {
            self.text.push_str("\r\n");
        }
        self.text.into_bytes()
    }
}

/// One NAME or NAME=VALUE of a request.
fn items(data: &[u8]) -> impl Iterator<Item = (String, Option<String>)> + '_ {
    let text = String::from_utf8_lossy(data).into_owned();
    let parts: Vec<_> = text.split(',').map(|part| part.trim().to_owned()).collect();
    parts.into_iter().filter(|part| !part.is_empty()).map(|part| match part.split_once('=') {
        Some((name, value)) => (name.trim().into(), Some(value.trim().into())),
        None => (part, None),
    })
}
fn number(text: &str) -> Option<u64> {
    match text.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    }
}
/// A time as ntpq sends it back: 0xSECONDS.FRACTION in base 16.
fn stamp(text: &str) -> Option<Stamp> {
    let (whole, part) = text.strip_prefix("0x")?.split_once('.')?;
    let half = |text| u32::from_str_radix(text, 16).ok().map(u64::from);
    Some(Stamp(half(whole)? << 32 | half(part)?))
}

/// The variables of a system or a server that a plain request lists.
const SYSTEM: [&str; 24] = [
    "leap", "stratum", "precision", "rootdelay", "rootdisp", "rootdist", "refid", "reftime", "tc",
    "peer", "offset", "frequency", "sys_jitter", "clk_jitter", "clock", "processor", "system",
    "release", "version", "clk_wander", "daemon_version", "tai", "leapsec", "expire",
];
const PEER: [&str; 30] = [
    "srcadr", "srcport", "dstadr", "dstport", "leap", "hmode", "stratum", "ppoll", "hpoll",
    "precision", "rootdelay", "rootdisp", "refid", "reftime", "rec", "xmt", "reach", "unreach",
    "delay", "offset", "jitter", "dispersion", "keyid", "filtdelay", "filtoffset", "pmode",
    "filtdisp", "flash", "srchost", "ntscookies",
];

const CLOCK: [&str; 13] = [
    "name", "timecode", "poll", "noreply", "badformat", "baddata", "fudgetime1", "fudgetime2",
    "stratum", "refid", "flags", "device", "clock_var_list",
];
/// Whether a plain request lists it: a correction only when there is one.
fn is_said(unit: &Unit, name: &str) -> bool {
    match name {
        "fudgetime1" => unit.device.first() != 0.0,
        "fudgetime2" => unit.device.fudge.second.is_some(),
        name => name != "clock_var_list",
    }
}
/// NAME=VALUE for a variable of a reference clock.
fn clock_variable(unit: &Unit, name: &str) -> Option<String> {
    let device = &unit.device;
    let value = match name {
        "name" => format!("\"{}\"", device.name()),
        "timecode" => format!("\"{}\"", unit.timecode()),
        "poll" => unit.polls.to_string(),
        "noreply" => unit.silent.to_string(),
        "badformat" => unit.format.to_string(),
        "baddata" => unit.data.to_string(),
        "fudgetime1" => format!("{:.3}", device.first() * 1000.0),
        "fudgetime2" => format!("{:.3}", device.fudge.second.unwrap_or(0.0) * 1000.0),
        "stratum" => device.stratum().to_string(),
        "refid" => refid(device.refid(), device.stratum()),
        "flags" => {
            let bits = (1..=4).map(|n| u8::from(device.fudge.flag(n)) << (n - 1));
            bits.sum::<u8>().to_string()
        }
        "device" => format!("\"{}\"", device.text()),
        "clock_var_list" => format!("\"{}\"", CLOCK.join(",")),
        _ => return None,
    };
    Some(format!("{name}={value}"))
}

impl<C: Clock> Daemon<C> {
    /// The packets that answer a request. None at all is the answer to one
    /// that could make this host flood another.
    pub fn query(&mut self, from: SocketAddr, bytes: &[u8], flags: u16) -> Vec<Vec<u8>> {
        // A response, or a request in several parts, which no opcode needs.
        if bytes.len() < HEADER || bytes[1] & 0xe0 != 0 || bytes[8..10] != [0, 0] {
            self.served.malformed += 1;
            return Vec::new();
        }
        let field = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
        let (operation, association, count) = (bytes[1], field(6), usize::from(field(10)));
        let Some(data) = bytes.get(HEADER..HEADER + count) else {
            self.served.malformed += 1;
            return Vec::new();
        };
        let data = data.to_vec();
        // The code follows the data, which end at a word of four bytes.
        let size = HEADER + count.next_multiple_of(4);
        let key = if bytes.len() > size + 4 { self.keys.check(bytes, size) } else { None };
        let trusted = key.is_some() && key == self.keys.control;

        let mut status = match association {
            0 => self.status(),
            _ => self.peers.iter().find(|p| p.id == association).map_or(0, |p| match &p.clock {
                Some(unit) if operation == 4 => unit.status(),
                _ => p.status(),
            }),
        };
        let answer = match operation {
            1 | 2 if association != 0 => self.read_peer(association, &data),
            1 => Ok(self.associations()),
            2 => self.read_system(&data),
            4 => self.read_clock_variables(association, &data),
            8 | 11 if !trusted => Err(Wrong::Denied),
            8 if flags & access::NOMODIFY != 0 => Err(Wrong::Denied),
            8 => Ok(self.configure(from.ip(), &data)),
            11 => self.read_ordered(&data),
            10 if flags & access::NOMRULIST != 0 => Err(Wrong::Denied),
            10 => match self.read_recent(from.ip(), &data) {
                Some(answer) => answer,
                None => return Vec::new(),
            },
            12 => Ok(format!("nonce={}\r\n", self.nonce(from.ip(), Stamp::now())).into_bytes()),
            _ => Err(Wrong::Opcode),
        };
        let (error, data) = match answer {
            Ok(data) => (0, data),
            Err(wrong) => {
                status = (wrong as u16) << 8;
                (0x40, Vec::new())
            }
        };
        let mut parts: Vec<&[u8]> = data.chunks(MOST).collect();
        if parts.is_empty() {
            parts.push(&[]);
        }
        let last = parts.len() - 1;
        let mut out = Vec::new();
        for (index, part) in parts.into_iter().enumerate() {
            let more = if index < last { 0x20 } else { 0 };
            let mut packet = vec![
                self.system.leap << 6 | bytes[0] & 0x38 | 6,
                0x80 | error | more | operation,
                bytes[2],
                bytes[3],
            ];
            for field in [status, association, (index * MOST) as u16, part.len() as u16] {
                packet.extend(field.to_be_bytes());
            }
            packet.extend(part);
            let word = if key.is_some() { 8 } else { 4 };
            packet.resize(packet.len().next_multiple_of(word), 0);
            if let Some(key) = key {
                self.keys.sign(key, &mut packet);
            }
            out.push(packet);
        }
        out
    }

    /// Pairs of a number and a status, for each server.
    fn associations(&self) -> Vec<u8> {
        self.peers.iter().rev().flat_map(|p| [p.id, p.status()]).flat_map(u16::to_be_bytes).collect()
    }

    fn read_system(&self, data: &[u8]) -> Result<Vec<u8>, Wrong> {
        let mut list = List::default();
        let mut any = false;
        for (name, _) in items(data) {
            any = true;
            list.add(&self.system_variable(&name).ok_or(Wrong::Variable)?);
        }
        if !any {
            for name in SYSTEM {
                list.add(&self.system_variable(name).unwrap_or_default());
            }
            list.add("mintc=0");
            for (name, value, _) in self.variables.iter().filter(|(.., default)| *default) {
                list.add(&format!("{name}={value}"));
            }
        }
        Ok(list.end())
    }

    /// NAME=VALUE for a variable of this host.
    fn system_variable(&self, name: &str) -> Option<String> {
        let now = self.now();
        let system = &self.system;
        let ms = |seconds: f64| seconds * 1000.0;
        let peer = system.peer.and_then(|id| self.peers.iter().find(|p| p.id == id));
        let uname = |at: usize| {
            let fields = bu_sys::system_fields().ok();
            fields.map_or(String::new(), |f| f[at].to_string_lossy().into_owned())
        };
        let version = format!("ntpd (Wonderland) {}", env!("CARGO_PKG_VERSION"));
        let value = match name {
            "leap" => system.leap.to_string(),
            "stratum" => system.stratum.to_string(),
            "precision" => self.precision.to_string(),
            "rootdelay" => format!("{:.3}", ms(system.root_delay)),
            "rootdisp" => format!("{:.3}", ms(system.dispersion(now))),
            "rootdist" => {
                format!("{:.3}", ms(system.root_delay / 2.0 + system.dispersion(now)))
            }
            "refid" => refid(system.refid, system.stratum),
            "reftime" => system.reference.to_string(),
            "tc" => match system.reference.is_zero() {
                true => "0".into(),
                false => self.control.constant.to_string(),
            },
            "mintc" => "0".into(),
            "peer" => system.peer.unwrap_or(0).to_string(),
            "peeradr" => match peer.and_then(|p| p.address) {
                Some(address) => format!("\"{address}\""),
                None => format!("\"{NOWHERE}:0\""),
            },
            "peermode" => if peer.is_some() { "3" } else { "0" }.into(),
            "offset" => format!("{:.6}", ms(system.offset)),
            "frequency" => format!("{:.3}", self.control.frequency * 1e6),
            "sys_jitter" => format!("{:.6}", ms(system.jitter)),
            "clk_jitter" => format!("{:.6}", ms(self.control.jitter)),
            "clk_wander" => format!("{:.6}", self.control.wander * 1e6),
            "clock" => Stamp::now().to_string(),
            "processor" => format!("\"{}\"", uname(4)),
            "system" => format!("\"{}\"", uname(0)),
            "release" => format!("\"{}\"", uname(2)),
            "version" | "daemon_version" => format!("\"{version}\""),
            "tai" => self.leaps.tai(crate::daemon::unix()).to_string(),
            "leapsec" => date(self.leaps.last().0),
            "expire" => date(self.leaps.expires),
            "authdelay" => "0.000".into(),
            _ => return self.counter(name, now).or_else(|| self.own_variable(name)),
        };
        Some(format!("{name}={value}"))
    }
    fn own_variable(&self, name: &str) -> Option<String> {
        let (_, value, _) = self.variables.iter().find(|(own, ..)| own == name)?;
        Some(format!("{name}={value}"))
    }

    /// The counters that ntpq's sysstats and its likes show.
    fn counter(&self, name: &str, now: f64) -> Option<String> {
        use crate::config::Counters;
        let since = |what: Counters| (now - self.resets[what as usize]) as u64;
        let recent = &self.recent;
        let (keys, net) = (&self.keys.counts, &self.net.counts);
        let sum = |pair: [u64; 2]| pair[0] + pair[1];
        if let Some(rest) = name.strip_prefix("ss_") {
            let value = match rest {
                "uptime" => now as u64,
                "numctlreq" => self.control_requests,
                "reset" | "reset_r" => since(Counters::System),
                _ => {
                    // With _r is what came since the last reset.
                    let (rest, all) = match rest.strip_suffix("_r") {
                        Some(rest) => (rest, false),
                        None => (rest, true),
                    };
                    let of = |served: &crate::daemon::Served| {
                        Some(match rest {
                            "received" => served.received,
                            "thisver" => served.current,
                            "oldver" => served.older,
                            "ver1" => served.first,
                            "ver1client" => served.first_client,
                            "ver1zero" => served.first_zero,
                            "ver1symm" => served.first_symmetric,
                            "badformat" => served.malformed,
                            "badauth" => served.bad_auth,
                            "declined" => served.declined,
                            "restricted" => served.restricted,
                            "limited" => served.limited,
                            "kodsent" => served.kisses,
                            "processed" => served.processed,
                            _ => return None,
                        })
                    };
                    of(&self.served)? + if all { of(&self.earlier)? } else { 0 }
                }
            };
            return Some(format!("{name}={value}"));
        }
        // No time source here makes these, so they stay at nothing.
        const NOTHING: [&str; 2] = ["mssntp_", "kpps"];
        if NOTHING.iter().any(|start| name.starts_with(start)) {
            let real = name.starts_with("kpps") && name != "kppscalibdur";
            return Some(format!("{name}={}", if real { "0.000" } else { "0" }));
        }
        if let Some(rest) = name.strip_prefix("nts_") {
            return self.security(rest).map(|value| format!("{name}={value}"));
        }
        if name.starts_with('k') {
            return kernel(name);
        }
        let value = match name {
            "mru_enabled" => 3 * u64::from(self.monitor),
            // The table grows with its entries, so it has no size of its own.
            "mru_hashslots" => recent.hosts.capacity() as u64,
            "mru_depth" => recent.hosts.len() as u64,
            "mru_deepest" => recent.counts.deepest as u64,
            "mru_maxdepth" => recent.room.most as u64,
            "mru_mindepth" => recent.room.least as u64,
            "mru_maxage" => recent.room.oldest as u64,
            "mru_minage" => recent.room.youngest as u64,
            "mru_mem" => (recent.hosts.len() * access::ENTRY / 1024) as u64,
            "mru_maxmem" => (recent.room.most * access::ENTRY).div_ceil(1024) as u64,
            "mru_exists" => recent.counts.known,
            "mru_new" => recent.counts.new,
            "mru_recycleold" => recent.counts.recycled,
            "mru_recyclefull" => recent.counts.pushed,
            "mru_none" => recent.counts.refused,
            "mru_oldest_age" => recent.oldest_age(now) as u64,
            "iostats_reset" => since(Counters::Io),
            // Each packet is read into one buffer.
            "total_rbuf" | "free_rbuf" => 1,
            "used_rbuf" => 0,
            "io_dropped" => net.dropped,
            "io_ignored" => net.ignored,
            "io_received" => net.received,
            "io_sent" => net.sent,
            "io_sendfailed" => net.failed,
            "io_wakeups" => net.wakeups,
            "timerstats_reset" => since(Counters::Timer),
            "timer_overruns" => 0,
            "timer_xmts" => self.peers.iter().map(|p| p.counts.sent).sum(),
            "authreset" => since(Counters::Keys),
            "authkeys" => self.keys.len() as u64,
            "authfreek" => 0,
            "authklookups" => keys.lookups,
            "authknotfound" => keys.missing,
            "authencrypts" => sum(keys.made),
            "authdigestencrypts" => keys.made[0],
            "authcmacencrypts" => keys.made[1],
            "authdecrypts" => sum(keys.checked),
            "authdigestdecrypts" => keys.checked[0],
            "authdigestfails" => keys.failed[0],
            "authcmacdecrypts" => keys.checked[1],
            "authcmacfails" => keys.failed[1],
            _ => return None,
        };
        Some(format!("{name}={value}"))
    }

    /// What ntpq's nts shows.
    fn security(&self, name: &str) -> Option<String> {
        let (counts, cookies) = (&self.nts.counts, self.nts.cookies());
        if let Some(rest) = name.strip_prefix("ke_serves_") {
            let (class, what) = rest.split_once('_').unwrap_or((rest, ""));
            let class = ["good", "nossl", "bad"].iter().position(|own| *own == class)?;
            let (count, took, worked) = counts.given[class];
            return Some(match what {
                "" => count.to_string(),
                "wall" => format!("{took:.3}"),
                "cpu" => format!("{worked:.3}"),
                _ => return None,
            });
        }
        let value = match name {
            "client_send" => counts.client[0],
            "client_recv_good" => counts.client[1],
            "client_recv_bad" => counts.client[2],
            "server_send" => counts.server[0],
            "server_recv_good" => counts.server[1],
            "server_recv_bad" => counts.server[2],
            "cookie_make" => cookies.made,
            "cookie_not_server" => counts.strange,
            "cookie_decode_total" => cookies.read,
            "cookie_decode_current" => cookies.ages[0],
            "cookie_decode_old" => cookies.ages[1],
            "cookie_decode_old2" => cookies.ages[2],
            "cookie_decode_older" => cookies.ages[3],
            "cookie_decode_too_old" => cookies.old,
            "cookie_decode_error" => cookies.bad,
            "ke_probes_good" => counts.got[0],
            "ke_probes_bad" => counts.got[1],
            _ => return None,
        };
        Some(value.to_string())
    }

    fn read_peer(&self, id: u16, data: &[u8]) -> Result<Vec<u8>, Wrong> {
        let peer = self.peers.iter().find(|p| p.id == id).ok_or(Wrong::Association)?;
        let mut list = List::default();
        let mut any = false;
        for (name, _) in items(data) {
            any = true;
            list.add(&self.peer_variable(peer, &name).ok_or(Wrong::Variable)?);
        }
        if !any {
            for name in PEER.iter().filter_map(|name| self.peer_variable(peer, name)) {
                list.add(&name);
            }
        }
        Ok(list.end())
    }
    /// The variables of a reference clock: the first one without a number.
    fn read_clock_variables(&self, id: u16, data: &[u8]) -> Result<Vec<u8>, Wrong> {
        let mut clocks = self.peers.iter().filter(|p| id == 0 || p.id == id);
        let unit = clocks.find_map(|p| p.clock.as_ref()).ok_or(Wrong::Association)?;
        let mut list = List::default();
        let mut any = false;
        for (name, _) in items(data) {
            any = true;
            list.add(&clock_variable(unit, &name).ok_or(Wrong::Variable)?);
        }
        if !any {
            for name in CLOCK.iter().filter(|name| is_said(unit, name)) {
                list.add(&clock_variable(unit, name).unwrap_or_default());
            }
        }
        Ok(list.end())
    }
    /// NAME=VALUE for a variable of a server.
    fn peer_variable(&self, peer: &Peer, name: &str) -> Option<String> {
        let now = self.now();
        let last = &peer.last;
        let ms = |seconds: f64| seconds * 1000.0;
        let heard = peer.heard.is_some();
        let filter = |value: &dyn Fn(&crate::peer::Sample) -> f64| {
            let one = |sample| format!(" {:.2}", value(sample) * 1000.0);
            peer.filter.iter().map(one).collect::<String>()
        };
        let real = |sample: &crate::peer::Sample| sample.at.is_finite();
        let value = match name {
            // A pool has no address of its own but the one it was given as.
            "srcadr" => {
                let own = peer.address.map(|a| a.ip());
                own.or_else(|| bu_inet::parse_ip(&peer.source.host)).unwrap_or(NOWHERE).to_string()
            }
            "srchost" if peer.clock.is_some() => {
                peer.clock.as_ref().map_or(String::new(), |unit| format!("\"{}\"", unit.device.label()))
            }
            "srcport" => peer.address.map_or(peer.source.port, |a| a.port()).to_string(),
            "dstadr" => peer.local.map_or(NOWHERE, |a| a.ip()).to_string(),
            "dstport" => peer.local.map_or(0, |a| a.port()).to_string(),
            "leap" => last.leap.to_string(),
            "hmode" => "3".into(),
            "pmode" => if heard { "4" } else { "0" }.into(),
            "stratum" => last.stratum.to_string(),
            // Servers only give back what the request said, and that says
            // nothing.
            "ppoll" => "99".into(),
            "hpoll" => peer.hpoll.to_string(),
            "precision" => last.precision.to_string(),
            "rootdelay" => format!("{:.3}", ms(last.root_delay)),
            "rootdisp" => format!("{:.3}", ms(last.root_dispersion)),
            "refid" => refid(last.refid, last.stratum),
            "reftime" => last.reference.to_string(),
            "rec" => peer.received.to_string(),
            "xmt" => peer.sent.to_string(),
            "reach" => format!("{:#x}", peer.reach),
            "unreach" => peer.unreach.to_string(),
            "delay" => format!("{:.6}", ms(peer.delay)),
            "offset" => format!("{:.6}", ms(peer.offset)),
            "jitter" => format!("{:.6}", ms(peer.jitter)),
            "dispersion" => format!("{:.6}", ms(peer.dispersion)),
            "keyid" => peer.source.key.to_string(),
            "filtdelay" => filter(&|s| if real(s) { s.delay } else { 0.0 }),
            "filtoffset" => filter(&|s| s.offset),
            "filtdisp" => filter(&|s| s.dispersion_at(now)),
            "flash" => format!("{:#x}", peer.flash),
            "srchost" if bu_inet::parse_ip(&peer.source.host).is_none() => {
                format!("\"{}\"", String::from_utf8_lossy(&peer.source.host))
            }
            "ntscookies" => match (&peer.source.nts, &peer.nts) {
                (None, _) => "-1".into(),
                (_, session) => session.as_ref().map_or(0, |s| s.cookies.len()).to_string(),
            },
            "timerec" => ((now - peer.heard.unwrap_or(0.0)) as u64).to_string(),
            "timer" => ((peer.next - now).max(0.0) as u32).to_string(),
            "timereach" => ((now - peer.reached) as u64).to_string(),
            "sent" => peer.counts.sent.to_string(),
            "received" => peer.counts.received.to_string(),
            "badauth" => peer.counts.bad_auth.to_string(),
            "bogusorg" => peer.counts.bogus.to_string(),
            "oldpkt" => peer.counts.duplicate.to_string(),
            "seldisp" => peer.counts.far.to_string(),
            "selbroken" => peer.counts.broken.to_string(),
            "candidate" => u8::from(peer.selection >= crate::system::place::CANDIDATE).to_string(),
            _ => return None,
        };
        Some(format!("{name}={value}"))
    }

    /// A number that only its host was told, with the time at its front.
    fn nonce(&self, host: IpAddr, at: Stamp) -> String {
        let mut text = at.0.to_be_bytes().to_vec();
        let sum = self.sealed(&[&text[..], host.to_string().as_bytes()].concat());
        text.extend(&sum[..4]);
        bu_mac::hex(&text)
    }

    /// The hosts that asked, from the one that has been silent the longest.
    /// None at all when the nonce is wrong: the request can be forged.
    fn read_recent(&mut self, host: IpAddr, data: &[u8]) -> Option<Result<Vec<u8>, Wrong>> {
        let mut nonce = None;
        let (mut limit, mut fragments) = (HOSTS, FRAGMENTS);
        let mut wanted = Filter::default();
        // The entries that the asker has already, the newest first.
        let mut known: Vec<(Option<IpAddr>, Option<Stamp>)> = Vec::new();
        for (name, value) in items(data) {
            let Some(value) = value else { return Some(Err(Wrong::Variable)) };
            let plain = number(&value);
            let real = value.parse::<f64>().ok();
            let index = |start: &str| {
                name.strip_prefix(start).and_then(|n| n.parse::<usize>().ok()).filter(|n| *n < 16)
            };
            let good = match name.as_str() {
                "nonce" => {
                    nonce = Some(value);
                    true
                }
                "limit" => plain.map(|v| limit = (v as usize).clamp(1, HOSTS)).is_some(),
                "frags" => plain.map(|v| fragments = (v as usize).clamp(1, FRAGMENTS)).is_some(),
                "mincount" => plain.map(|v| wanted.count = v).is_some(),
                "mindrop" => plain.map(|v| wanted.dropped = v).is_some(),
                "minscore" => real.map(|v| wanted.score = v).is_some(),
                "maxlstint" => real.map(|v| wanted.newest = Some(v)).is_some(),
                "minlstint" => real.map(|v| wanted.oldest = v).is_some(),
                "resall" => plain.map(|v| wanted.all = v as u16).is_some(),
                "resany" => plain.map(|v| wanted.any = v as u16).is_some(),
                // RFC 9327: a port may follow, and has no effect.
                "laddr" => {
                    let ip = value.parse::<SocketAddr>().map(|a| a.ip()).ok();
                    let ip = ip.or_else(|| config::address(value.as_bytes()));
                    // ntpq asks again and again after a wrong value.
                    if ip.is_none() {
                        return Some(Err(Wrong::Variable));
                    }
                    // As in the original, an address that is not one of this
                    // host leaves nobody out.
                    wanted.local = ip.filter(|ip| self.net.has(*ip));
                    true
                }
                "recent" => plain.is_some(),
                _ => {
                    let (index, address) = match (index("addr."), index("last.")) {
                        (Some(index), _) => (index, true),
                        (_, Some(index)) => (index, false),
                        _ => return Some(Err(Wrong::Variable)),
                    };
                    known.resize(known.len().max(index + 1), (None, None));
                    if address {
                        let ip = value.parse::<SocketAddr>().map(|a| a.ip()).ok();
                        known[index].0 = ip.or_else(|| value.parse().ok());
                        known[index].0.is_some()
                    } else {
                        known[index].1 = stamp(&value);
                        known[index].1.is_some()
                    }
                }
            };
            if !good {
                return Some(Err(Wrong::Value));
            }
        }
        let now = Stamp::now();
        let nonce = nonce?;
        let at = Stamp(u64::from_str_radix(nonce.get(..16)?, 16).ok()?);
        let old = now.since(at);
        let own = self.nonce(host, at);
        if !(0.0..FRESH).contains(&old) || !bu_mac::same(own.as_bytes(), nonce.as_bytes()) {
            return None;
        }

        // Go on after the newest known entry that is still where it was.
        let recent = &self.recent;
        let mut start = 0;
        if !known.is_empty() {
            let place = known.iter().find_map(|(address, last)| {
                let address = (*address)?;
                let host = recent.hosts.get(&address)?;
                (Some(host.last) == *last).then_some(host.order)
            });
            match place {
                Some(place) => start = place + 1,
                None => return Some(Err(Wrong::Variable)),
            }
        }
        let mut list = List::default();
        list.add(&format!("nonce={}", self.nonce(host, now)));
        let mut index = 0;
        let mut whole = true;
        for (_, address) in recent.order.range(start..) {
            let host = &recent.hosts[address];
            if !wanted.takes(host, now) {
                continue;
            }
            if index == limit || list.text.len() + 250 > fragments * MOST {
                whole = false;
                break;
            }
            let address = SocketAddr::new(*address, host.port);
            for item in [
                format!("addr.{index}={address}"),
                format!("last.{index}={}", host.last),
                format!("first.{index}={}", host.first),
                format!("ct.{index}={}", host.count),
                format!("mv.{index}={}", host.kind),
                format!("rs.{index}={:#x}", host.flags),
                format!("sc.{index}={:.3}", host.score),
                format!("dr.{index}={}", host.dropped),
            ] {
                list.add(&item);
            }
            index += 1;
        }
        list.add(&format!("now={now}"));
        if whole {
            let newest = recent.order.last_key_value().map(|(_, ip)| recent.hosts[ip].last);
            list.add(&format!("last.newest={}", newest.unwrap_or_default()));
        }
        Some(Ok(list.end()))
    }

    /// The sockets, or the restrict list.
    fn read_ordered(&self, data: &[u8]) -> Result<Vec<u8>, Wrong> {
        let mut list = List::default();
        match data.trim_ascii() {
            b"" | b"ifstats" => {
                let now = self.now();
                for port in &self.net.ports {
                    let n = port.number;
                    let used = |p: &&Peer| p.local.is_some_and(|a| a.ip() == port.address.ip());
                    // The bits that ntpq shows: it is up, loops back, can
                    // broadcast, and stands for all addresses.
                    let flags = 1
                        | u16::from(port.is_loopback()) << 2
                        | u16::from(port.is_wildcard()) << 7;
                    for item in [
                        format!("addr.{n}={}", port.address),
                        format!("bcast.{n}="),
                        format!("name.{n}=\"{}\"", port.name),
                        format!("en.{n}={}", u8::from(!port.drop)),
                        format!("flags.{n}={flags:#x}"),
                        format!("rx.{n}={}", port.received),
                        format!("tx.{n}={}", port.sent),
                        format!("txerr.{n}={}", port.failed),
                        format!("pc.{n}={}", self.peers.iter().filter(used).count()),
                        format!("up.{n}={}", (now - port.since) as u64),
                    ] {
                        list.add(&item);
                    }
                }
            }
            b"addr_restrictions" => {
                for (n, rule) in self.access.rules.iter().enumerate() {
                    for item in [
                        format!("addr.{n}={}", rule.address),
                        format!("mask.{n}={}", rule.mask),
                        format!("hits.{n}={}", rule.hits),
                        format!("flags.{n}={}", words(rule.flags)),
                    ] {
                        list.add(&item);
                    }
                }
            }
            _ => return Err(Wrong::Variable),
        }
        Ok(list.end())
    }

    /// ntpq's :config: one or more lines of ntp.conf.
    fn configure(&mut self, host: IpAddr, data: &[u8]) -> Vec<u8> {
        let text = data.split(|b| *b == b'\n' || *b == 0).filter(|line| !line.is_empty());
        let mut out = Vec::new();
        for line in text {
            let shown = String::from_utf8_lossy(line).into_owned();
            self.log.say("MODE6", &format!("{host} config: {shown}"));
            let done = config::line(line).map_err(|fault| match fault {
                Fault::Syntax(column, _) => format!("column {} syntax error", column - 1),
                fault => fault.to_string(),
            });
            let done = done.and_then(|all| self.apply_all(all));
            if let Err(why) = done {
                self.log.say("MODE6", &format!("error in {host} config: {why}"));
                out.push(why);
            }
        }
        match out.is_empty() {
            true => b"Config Succeeded\r\n".to_vec(),
            false => (out.join("\r\n") + "\r\n").into_bytes(),
        }
    }
    fn apply_all(&mut self, commands: Vec<Command>) -> Result<(), String> {
        commands.into_iter().try_for_each(|command| self.apply(command))
    }
}

/// The hosts that a request for the MRU list is about.
#[derive(Default)]
struct Filter {
    count: u64,
    dropped: u64,
    score: f64,
    /// Seconds since the last packet, at least and at most.
    oldest: f64,
    newest: Option<f64>,
    all: u16,
    any: u16,
    /// The address here that they asked.
    local: Option<IpAddr>,
}
impl Filter {
    fn takes(&self, host: &access::Host, now: Stamp) -> bool {
        let silent = now.since(host.last);
        // Not every system tells to which address a packet came.
        self.local.is_none_or(|ip| ip == host.local || host.local.is_unspecified())
            && host.count >= self.count
            && host.dropped >= self.dropped
            && host.score >= self.score
            && silent >= self.oldest
            && self.newest.is_none_or(|most| silent <= most)
            && host.flags & self.all == self.all
            && (self.any == 0 || host.flags & self.any != 0)
    }
}

/// The kernel's own view of its clock, which any program can read.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn kernel(name: &str) -> Option<String> {
    use bu_sys::klog::{adjtimex, Timex};
    let mut t = Timex::default();
    adjtimex(&mut t).ok()?;
    let ms = |micros: i64| micros as f64 / 1000.0;
    let ppm = |scaled: i64| scaled as f64 / 65536.0;
    let nano = if t.status & Timex::NANO != 0 { 1000.0 } else { 1.0 };
    let value = match name {
        "koffset" => ms(t.offset) / nano,
        "kfreq" => ppm(t.frequency),
        "kmaxerr" => ms(t.max_error),
        "kesterr" => ms(t.estimated_error),
        "kstflags" => return Some(format!("{name}={}", t.status)),
        "ktimeconst" => t.constant as f64,
        "kprecis" => ms(t.precision),
        "kfreqtol" => ppm(t.tolerance),
        _ => return None,
    };
    Some(format!("{name}={value:.3}"))
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
fn kernel(_: &str) -> Option<String> {
    None
}
