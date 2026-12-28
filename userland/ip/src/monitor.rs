//! ip monitor: ip-monitor(8). The kernel tells the multicast groups of
//! rtnetlink(7) about each change, in the messages that the lists show.
//! `ip monitor file` shows the messages that a program saved.
use crate::args::*;
use crate::{
    addr, addrlabel, link, mroute, neigh, netconf, netns, nexthop, route, rule, stats, Ip,
};
use bu_netcfg::kernel::{messages, strerror, word, Attrs, Message, Netlink};
use bu_netcfg::{refuse, Result};
use bu_time::{Timestamp, Zone};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;

/// A time in a saved file: seconds and microseconds.
const TIME: u16 = 15;
const NEW_PREFIX: u16 = 52;
const NEW_GROUP_ADDRESS: u16 = 56;
const NEW_ANYCAST: u16 = 60;

/// What may be watched, with its groups. An object goes by any prefix of its
/// name, and by the first name in this list that has the prefix.
const OBJECTS: [(&str, &[u32]); 13] = [
    ("link", &[LINKS]),
    ("address", &[5, 9]),
    ("acaddress", &[39]),
    ("route", &[7, 11, 27]),
    ("rule", &[8, 19]),
    ("maddress", &[37, 38]),
    ("mroute", &[6, 10]),
    ("neigh", &[3]),
    ("netconf", &[24, 25, 29]),
    ("nexthop", &[32]),
    ("nsid", &[28]),
    ("prefix", &[18]),
    (STATS, &[36]),
];
/// The object that goes by its whole name alone.
const STATS: &str = "stats";
/// The group that tells of links, whose names the rows of other objects have.
const LINKS: u32 = 1;
/// The groups that a kernel may be too old to have: those of
/// statistics, and of the addresses of multicast groups and anycast.
const RECENT: u32 = 36;
/// The address family whose changes a group tells of: 0 for any.
fn family_of(group: u32) -> u8 {
    match group {
        5 | 6 | 7 | 8 | 24 | 37 => INET,
        9 | 10 | 11 | 18 | 19 | 25 | 38 | 39 => INET6,
        27 | 29 => MPLS,
        _ => 0,
    }
}

const HELP: &str = "Usage: ip monitor [all | OBJECT]... [label] [all-nsid] [dev NAME]
                  [file FILE]

  acaddress address link maddress mroute neigh netconf nexthop nsid prefix
  route rule stats
";

/// What is shown of the messages that arrive.
pub struct Watch {
    label: bool,
    /// Whether to listen to every namespace, and to say which each row is of.
    everywhere: bool,
    /// The number of the namespace of these messages, or None for this one.
    pub namespace: Option<u32>,
    /// Whether to show links, and not only follow their names.
    links: bool,
    device: Option<u32>,
    zone: Option<Zone>,
}
impl Watch {
    /// One that shows all there is, without the names of objects.
    pub fn plain(everywhere: bool, zone: Option<Zone>) -> Self {
        Self {
            label: false,
            everywhere,
            namespace: None,
            links: false,
            device: None,
            zone,
        }
    }
}

impl Ip<'_> {
    pub fn monitor(&mut self, mut words: Words) -> Result<()> {
        let mut groups: Vec<u32> = vec![];
        let (mut label, mut everywhere) = (false, false);
        let (mut device, mut file) = (None, None);
        while let Some(key) = words.next() {
            let is = |full: &str| !key.is_empty() && full.as_bytes().starts_with(key);
            if key == b"all" {
                label = true
            } else if key == b"dev" {
                device = Some(self.master(&mut words)?)
            } else if let Some(object) = OBJECTS
                .iter()
                .find(|o| is(o.0) && (o.0 != STATS || key == STATS.as_bytes()))
            {
                groups.extend(object.1)
            } else if is("label") {
                label = true
            } else if is("file") {
                file = Some(words.value()?)
            } else if is("help") {
                return Err(refuse(HELP, 255));
            } else if is("all-nsid") {
                everywhere = true
            } else {
                return Err(say(
                    &[
                        b"Argument \"",
                        key,
                        b"\" is unknown, try \"ip monitor help\".",
                    ],
                    255,
                ));
            }
        }
        // A watch prints rows as they come, which are no JSON document.
        self.opt.json = false;
        self.out.json = false;
        let mut watch = Watch {
            label,
            everywhere,
            namespace: None,
            links: file.is_some() || groups.is_empty() || groups.contains(&LINKS),
            device,
            zone: self.opt.time.map(|_| self.zone()),
        };
        if let Some(file) = file {
            let path = std::path::Path::new(std::ffi::OsStr::from_bytes(file));
            let data = std::fs::read(path).map_err(|e| {
                let why = strerror(e.raw_os_error().unwrap_or(0));
                say(&[b"Cannot fopen: ", why.as_bytes()], 255)
            })?;
            let (list, whole) = messages(&data);
            for m in &list {
                self.event(m, &watch)?
            }
            return if whole { Ok(()) } else { Err(cut_short(1)) };
        }
        if !self.net.netlink() {
            return Err(unsupported());
        }
        let all = groups.is_empty();
        if all {
            groups = OBJECTS.iter().flat_map(|o| o.1).copied().collect()
        }
        let chosen = self.opt.family;
        groups.retain(|&g| chosen == 0 || [0, chosen].contains(&family_of(g)));
        if !watch.links {
            groups.push(LINKS)
        }
        let mut events = match self.net.listen(Netlink::Route, &groups) {
            Err(e) if all && e.raw_os_error() == Some(22) => {
                groups.retain(|&g| g < RECENT);
                self.net.listen(Netlink::Route, &groups)?
            }
            // An older Breenix tells nobody of a change.
            Err(e) if e.raw_os_error() == Some(95) => return Err(unsupported()),
            other => other?,
        };
        if everywhere {
            events.everywhere()?
        }
        self.learn()?;
        // What came before in a batch does not wait for the first event.
        self.w.flush()?;
        loop {
            let list = match events.next() {
                Ok(Some(list)) => list,
                Ok(None) => return Ok(()),
                Err(e) if e.kind() == io::ErrorKind::OutOfMemory => {
                    bu_sys::eprintln!("ip: some messages were lost: they came too fast");
                    // The new name of a link may be among them.
                    self.links.clear();
                    self.learn()?;
                    continue;
                }
                Err(e) => return Err(e),
            };
            watch.namespace = events.namespace();
            for m in &list {
                self.event(m, &watch)?
            }
            self.w.flush()?
        }
    }

    /// The time zone of the TZ variable, or of the host.
    /// A name that stands for none means UTC, as tzset(3) has it.
    pub fn zone(&self) -> Zone {
        let name = std::env::var("TZ").ok();
        Zone::load(name.as_deref()).unwrap_or_else(|_| Zone::utc())
    }
    /// What precedes a row: the time, the namespace, and the object's name.
    pub fn lead(&self, watch: &Watch, name: &str) -> Result<Vec<u8>> {
        let mut lead = vec![];
        if let (Some(zone), Some(short)) = (&watch.zone, self.opt.time) {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            let (seconds, micros) = (now.as_secs() as i64, now.subsec_micros());
            if short {
                let text = stamp(zone, seconds, "%Y-%m-%dT%H:%M:%S")?;
                lead.extend(format!("[{text}.{micros:06}] ").into_bytes())
            } else {
                let text = stamp(zone, seconds, "%a %b %e %H:%M:%S %Y")?;
                writeln!(lead, "Timestamp: {text} {micros} usec")?
            }
        }
        match watch.namespace {
            _ if !watch.everywhere => (),
            None => lead.extend(b"[nsid current]"),
            Some(n) => write!(lead, "[nsid {n}]")?,
        }
        if watch.label {
            write!(lead, "[{name}]")?
        }
        Ok(lead)
    }

    /// Print one message, unless the command line leaves it out.
    fn event(&mut self, m: &Message, watch: &Watch) -> Result<()> {
        let b = &m.body;
        // The kernel sends a NEW, a DEL, and for a neighbour that it seeks a
        // GET, whose numbers follow one another.
        let row: (&str, fn(&mut Self, &Message) -> Result<()>) = match m.kind & !3 {
            // Netlink's own messages, such as the end of a list.
            _ if m.kind < TIME => return Ok(()),
            _ if m.kind == TIME => return self.saved_time(m),
            _ if m.kind == NEW_PREFIX => ("PREFIX", Self::prefix_row),
            link::NEW if m.kind & 3 < 2 => ("LINK", Self::link_event),
            addr::NEW | NEW_GROUP_ADDRESS | NEW_ANYCAST if m.kind & 3 < 2 => {
                ("ADDR", Self::address_event)
            }
            route::NEW if m.kind & 3 < 2 => match b.first() {
                Some(&(mroute::INET | mroute::INET6)) => ("MROUTE", Self::mroute_row),
                _ if watch.device.is_some() => ("ROUTE", Self::route_event_here),
                _ => ("ROUTE", Self::route_echo),
            },
            neigh::NEW if m.kind & 3 < 3 && watch.device.is_some() => {
                ("NEIGH", Self::neighbour_event_here)
            }
            neigh::NEW if m.kind & 3 < 3 => ("NEIGH", Self::neighbour_event),
            rule::NEW if m.kind & 3 < 2 => ("RULE", Self::rule_row),
            addrlabel::NEW if m.kind & 3 < 2 => ("ADDRLABEL", Self::label_row),
            netconf::NEW => ("NETCONF", Self::netconf_row),
            netns::NEW if m.kind & 3 < 2 => ("NSID", Self::number_row),
            nexthop::NEW if m.kind & 3 < 2 => ("NEXTHOP", Self::nexthop_row),
            stats::NEW => ("STATS", Self::stats_event),
            nexthop::NEW_BUCKET if m.kind & 3 < 2 => ("NEXTHOPBUCKET", Self::bucket_row),
            _ => {
                bu_sys::eprintln!("ip: unknown message of type {}", m.kind);
                return Ok(());
            }
        };
        let family = b.first().copied().unwrap_or(0);
        let chosen = self.opt.family;
        if chosen != 0 && chosen != family && matches!(row.0, "ROUTE" | "NEIGH" | "RULE" | "PREFIX")
        {
            return Ok(());
        }
        // Rows name a device as this namespace does, whichever they are of.
        let own = row.0 == "LINK" && family == 0 && watch.namespace.is_none();
        if own && m.kind == link::NEW {
            self.remember(m)?
        }
        let gone = (own && m.kind == link::NEW + 1).then(|| word(b, 4));
        if row.0 == "NSID" {
            // A namespace may have its name since the last one.
            self.namespaces = None
        }
        if row.0 == "LINK" && !watch.links {
            self.forget(gone);
            return Ok(());
        }
        if let Some(d) = watch.device {
            // Where each message holds its device: an attribute, or a word
            // of its header.
            let at = |header: usize, attr: u16| {
                let attrs = Attrs::parse(b.get(header..).unwrap_or_default());
                attrs.ok().and_then(|a| a.u32(attr))
            };
            let mine = match row.0 {
                "LINK" | "ADDR" | "NEIGH" => word(b, 4),
                "ROUTE" => route::concerns(m, d)?.then_some(d),
                "MROUTE" => at(route::HEADER, route::INPUT),
                "NETCONF" => at(4, netconf::INDEX),
                "STATS" => word(b, 4),
                _ => Some(d),
            };
            if mine != Some(d) {
                self.forget(gone);
                return Ok(());
            }
        }
        self.out.lead = self.lead(watch, row.0)?;
        let done = row.1(self, m);
        self.out.lead.clear();
        self.forget(gone);
        done
    }
    /// A deleted link has no more rows that need its name.
    fn forget(&mut self, gone: Option<Option<u32>>) {
        if let Some(index) = gone.flatten() {
            self.links.remove(&index);
        }
    }

    /// The time at which a program saved the messages after it.
    fn saved_time(&mut self, m: &Message) -> Result<()> {
        let (seconds, micros) = word(&m.body, 0)
            .zip(word(&m.body, 4))
            .ok_or_else(bu_netcfg::invalid)?;
        let text = stamp(&self.zone(), seconds.into(), "%a %b %e %H:%M:%S %Y")?;
        writeln!(self.w, "Timestamp: {text} {micros} us")
    }

    /// A prefix that a router advertised: struct prefixmsg.
    fn prefix_row(&mut self, m: &Message) -> Result<()> {
        const HEADER: usize = 12;
        const ADDRESS: u16 = 1;
        const LIFETIMES: u16 = 2;
        let b = &m.body;
        let attrs = Attrs::parse(b.get(HEADER..).ok_or_else(bu_netcfg::invalid)?)?;
        let mut row = self.out.row();
        row.text("prefix ");
        if let Some(a) = attrs.get(ADDRESS) {
            let text = self.address_text(a);
            row.paint(Self::paint(a), &text);
            row.text(format!("/{}", b[9]))
        }
        let name = self.link_name(word(b, 4).unwrap_or(0))?;
        row.text("dev ");
        row.paint(Some(crate::out::Paint::Name), [&name[..], b" "].concat());
        for (bit, text) in [(1, "onlink "), (2, "autoconf ")] {
            if b[10] & bit != 0 {
                row.text(text)
            }
        }
        if let Some(t) = attrs.get(LIFETIMES) {
            if let Some((preferred, valid)) = word(t, 0).zip(word(t, 4)) {
                row.text(format!("valid {valid} preferred {preferred} "))
            }
        }
        self.out.emit(self.w, row)
    }
}
/// A time in a format of strftime(3).
pub fn stamp(zone: &Zone, seconds: i64, format: &str) -> Result<String> {
    Timestamp::new(seconds, 0)
        .and_then(|t| zone.format(t, format))
        .map_err(|_| bu_netcfg::invalid())
}
/// A file of messages that ends inside one.
pub fn cut_short(status: u8) -> io::Error {
    say(&[b"The file ends inside a message."], status)
}
