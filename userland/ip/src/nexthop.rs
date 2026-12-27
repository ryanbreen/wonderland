//! ip nexthop: ip-nexthop(8). Attribute numbers are those of the kernel's
//! uapi header linux/nexthop.h, checked against the reference's requests.
use crate::args::*;
use crate::names::Set;
use crate::out::Row;
use crate::{route, Ip, Json, Paint};
use bu_netcfg::kernel::{word, Attrs, Message, Netlink, Request, CREATE, DUMP, EXCLUSIVE, REPLACE};
use bu_netcfg::{invalid, refuse, Refusal, Result};

pub const NEW: u16 = 104;
const DELETE: u16 = 105;
const GET: u16 = 106;
pub const NEW_BUCKET: u16 = 116;
const DELETE_BUCKET: u16 = 117;
const GET_BUCKET: u16 = 118;
/// struct nhmsg.
const HEADER: usize = 8;
const ID: u16 = 1;
const GROUP: u16 = 2;
const GROUP_KIND: u16 = 3;
const BLACKHOLE: u16 = 4;
const DEVICE: u16 = 5;
const GATEWAY: u16 = 6;
const GROUPS: u16 = 9;
const MASTER: u16 = 10;
const FDB: u16 = 11;
const RESILIENT: u16 = 12;
const BUCKET: u16 = 13;
const STATS_WANTED: u16 = 14;
const STATS: u16 = 15;
const HARDWARE_STATS: u16 = 16;
const HARDWARE_USED: u16 = 17;
/// The most next hops of equal weight in one group.
const MOST_WEIGHT: u32 = 1 << 16;

const HELP: &str = "Usage: ip nexthop [list | flush] [SELECTOR]...
       ip nexthop {add | replace} [id NUMBER] NEXTHOP [protocol NUMBER]
       ip nexthop {get | del} id NUMBER
       ip nexthop bucket [list] [SELECTOR]... [nhid NUMBER]
       ip nexthop bucket get id NUMBER index NUMBER

  SELECTOR  id NUMBER | dev NAME | vrf NAME | master NAME | groups | fdb |
            protocol NUMBER
  NEXTHOP   blackhole | [via ADDRESS] [dev NAME] [onlink] [fdb] |
            group ID[,WEIGHT][/ID[,WEIGHT]]... [fdb] [hw_stats {on | off}]
            [type {mpath | resilient [buckets NUMBER] [idle_timer SECONDS]
            [unbalanced_timer SECONDS]}]
";

#[derive(Default)]
struct Wanted {
    id: Option<u32>,
    device: Option<u32>,
    master: Option<u32>,
    groups: bool,
    fdb: bool,
    protocol: Option<u32>,
    /// The next hop that a bucket leads to.
    hop: Option<u32>,
}
/// A row of a next hop, or of a bucket.
type Shown<'a> = fn(&mut Ip<'a>, &Message) -> Result<()>;

/// Hundredths of a second, as few digits as say it.
fn seconds(n: u64) -> String {
    let text = format!("{}.{:02}", n / 100, n % 100);
    text.trim_end_matches('0').trim_end_matches('.').into()
}
fn long(data: Option<&[u8]>) -> Option<u64> {
    Some(u64::from_ne_bytes(data?.get(..8)?.try_into().ok()?))
}
fn missing() -> std::io::Error {
    refuse(HELP, 255)
}

impl Wanted {
    /// The number, when nothing else is asked for.
    fn id_alone(&self) -> Option<u32> {
        let rest = self.device.or(self.master).or(self.protocol);
        self.id
            .filter(|_| rest.is_none() && !self.groups && !self.fdb)
    }
    /// What the kernel does not compare: the protocol, and a next hop's own
    /// number.
    fn passes(&self, m: &Message) -> Result<bool> {
        let attrs = Attrs::parse(m.body.get(HEADER..).ok_or_else(invalid)?)?;
        Ok(self.protocol.is_none_or(|p| p == m.body[2].into())
            && self.id.is_none_or(|n| attrs.u32(ID) == Some(n)))
    }
}

impl<'n> Ip<'n> {
    pub fn nexthop(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"show");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("help") {
            return Err(missing());
        }
        if !self.net.netlink() {
            return Err(unsupported());
        }
        if is("add") {
            self.nexthop_add(CREATE | EXCLUSIVE, words)
        } else if is("replace") {
            self.nexthop_add(CREATE | REPLACE, words)
        } else if is("delete") {
            let id = self.nexthop_id(words)?;
            let mut r = Request::new(DELETE, 0, &[0; HEADER]);
            if let Some(n) = id {
                r.u32(ID, n);
            }
            self.change(r, Self::nexthop_row)
        } else if is("get") {
            let id = self.nexthop_id(words)?.ok_or_else(missing)?;
            self.nexthop_get(id)
        } else if is("list") || is("show") || matches!(command, b"lst" | b"ls") {
            let wanted = self.nexthop_filter(words, false)?;
            match wanted.id_alone() {
                Some(id) => self.nexthop_get(id),
                None => self.nexthop_list(GET, &wanted, Self::nexthop_row),
            }
        } else if is("flush") {
            self.nexthop_flush(words)
        } else if is("bucket") {
            self.bucket(words)
        } else {
            Err(unknown(command, "nexthop"))
        }
    }

    fn nexthop_id(&mut self, mut words: Words) -> Result<Option<u32>> {
        let mut id = None;
        while let Some(key) = words.next() {
            if key != b"id" {
                return Err(wrong(key, ""));
            }
            id = Some(words.number("invalid id value")?)
        }
        Ok(id)
    }
    fn nexthop_filter(&mut self, mut words: Words, bucket: bool) -> Result<Wanted> {
        let mut wanted = Wanted::default();
        while let Some(key) = words.next() {
            match whole(key, &["protocol"]) {
                b"id" => wanted.id = Some(words.number("invalid id value")?),
                b"dev" => wanted.device = Some(self.master(&mut words)?),
                b"nhid" if bucket => wanted.hop = Some(words.number("invalid id value")?),
                _ if bucket => return Err(wrong(key, "")),
                b"master" => wanted.master = Some(self.master(&mut words)?),
                b"vrf" => wanted.master = Some(self.vrf(&mut words, "Invalid VRF\n")?),
                b"group" | b"groups" => wanted.groups = true,
                b"fdb" => wanted.fdb = true,
                b"protocol" => {
                    let word = words.value()?;
                    let why = "invalid protocol value";
                    wanted.protocol = Some(self.numbered(Set::Protocol, word, why)?)
                }
                _ => return Err(wrong(key, "")),
            }
        }
        Ok(wanted)
    }
    /// What a request says of the counters that -statistics needs.
    fn stats_wanted(&self) -> u32 {
        match self.opt.stats {
            0 => 0,
            1 => 1,
            _ => 3,
        }
    }
    fn nexthops(&mut self, kind: u16, wanted: &Wanted) -> Result<Vec<Message>> {
        let mut header = [0; HEADER];
        header[0] = self.opt.family;
        let mut r = Request::new(kind, DUMP, &header);
        for (attr, n) in [(DEVICE, wanted.device), (MASTER, wanted.master)] {
            if let Some(n) = n {
                r.u32(attr, n);
            }
        }
        for (attr, on) in [(GROUPS, wanted.groups), (FDB, wanted.fdb)] {
            if on {
                r.attr(attr, &[]);
            }
        }
        if kind == GET_BUCKET {
            if let Some(n) = wanted.id {
                r.u32(ID, n);
            }
            if let Some(n) = wanted.hop {
                r.nest(BUCKET, true, |r| {
                    r.u32(3, n);
                });
            }
        } else if self.stats_wanted() != 0 {
            r.u32(STATS_WANTED, self.stats_wanted());
        }
        let mut kept = vec![];
        for m in self.ask(r)? {
            if wanted.passes(&m)? {
                kept.push(m)
            }
        }
        Ok(kept)
    }
    fn nexthop_list(&mut self, kind: u16, wanted: &Wanted, show: Shown<'n>) -> Result<()> {
        for m in self.nexthops(kind, wanted)? {
            show(self, &m)?
        }
        self.out.close(self.w)
    }
    fn nexthop_get(&mut self, id: u32) -> Result<()> {
        let mut r = Request::new(GET, 0, &[0; HEADER]);
        r.u32(ID, id).u32(STATS_WANTED, self.stats_wanted());
        for m in self.ask(r)? {
            self.nexthop_row(&m)?
        }
        self.out.close(self.w)
    }
    fn nexthop_flush(&mut self, words: Words) -> Result<()> {
        let all = words.0.is_empty();
        let wanted = self.nexthop_filter(words, false)?;
        let delete = |id: u32| {
            let mut r = Request::new(DELETE, 0, &[0; HEADER]);
            r.u32(ID, id);
            r
        };
        if let Some(id) = wanted.id_alone() {
            let gone = self.ask(delete(id)).map(drop);
            return gone.map_err(|e| match e.downcast::<Refusal>() {
                Ok(r) => refuse(r.text, 1),
                Err(e) => e,
            });
        }
        // A group goes when its last next hop does: take the groups first,
        // so that each one is counted.
        let mut rounds = vec![wanted];
        if all {
            rounds.insert(
                0,
                Wanted {
                    groups: true,
                    ..Wanted::default()
                },
            )
        }
        let mut count = 0;
        for wanted in rounds {
            for m in self.nexthops(GET, &wanted)? {
                let attrs = Attrs::parse(m.body.get(HEADER..).ok_or_else(invalid)?)?;
                let Some(id) = attrs.u32(ID) else { continue };
                let answer = self.net.ask(Netlink::Route, delete(id))?;
                // Another one may have taken it along.
                if answer.error.as_ref().is_some_and(|e| e.errno == 2) {
                    continue;
                }
                answer.check()?;
                count += 1
            }
        }
        if count == 0 {
            writeln!(self.w, "Nothing to flush")
        } else {
            writeln!(self.w, "Flushed {count} nexthops")
        }
    }

    fn nexthop_add(&mut self, flags: u16, mut words: Words) -> Result<()> {
        let mut family = match self.opt.family {
            f @ (INET | INET6) => f,
            _ => 0,
        };
        let (mut bits, mut protocol) = (0, 0);
        let mut r = Request::new(NEW, flags, &[0; HEADER]);
        while let Some(key) = words.next() {
            match whole(key, &["protocol"]) {
                b"id" => {
                    r.u32(ID, words.number("invalid id value")?);
                }
                b"dev" => {
                    r.u32(DEVICE, self.master(&mut words)?);
                    if family == 0 {
                        family = INET
                    }
                }
                b"via" => {
                    let mut word = words.value()?;
                    let named = match word {
                        b"inet" => INET,
                        b"inet6" => INET6,
                        _ => 0,
                    };
                    if named != 0 {
                        word = words.value()?
                    }
                    let to = Prefix::address(word, if named != 0 { named } else { family })?;
                    family = to.family;
                    r.attr(GATEWAY, &to.bytes);
                }
                b"blackhole" => {
                    r.attr(BLACKHOLE, &[]);
                    if family == 0 {
                        family = INET
                    }
                }
                b"fdb" => {
                    r.attr(FDB, &[]);
                }
                b"onlink" => bits |= route::ONLINK,
                b"group" => {
                    r.attr(GROUP, &members(words.value()?)?);
                }
                b"type" => group_kind(&mut r, &mut words)?,
                b"hw_stats" => {
                    let on = words.off_on("hw_stats")?;
                    r.u32(HARDWARE_STATS, on.into());
                }
                b"protocol" => {
                    let (word, why) = (words.value()?, "\"protocol\" value is invalid\n");
                    protocol = self.byte(Set::Protocol, word, why)?
                }
                b"encap" => {
                    let (kind, data) = crate::encap::read(self, &mut words)?;
                    r.attr(7, &kind.to_ne_bytes()).nest(8, true, |r| {
                        r.raw(&data);
                    });
                }
                b"help" => return Err(missing()),
                _ => return Err(wrong(key, "")),
            }
        }
        let header = r.header();
        header[0] = family;
        header[2] = protocol;
        header[4..8].copy_from_slice(&u32::from(bits).to_ne_bytes());
        self.change(r, Self::nexthop_row)
    }

    pub fn nexthop_row(&mut self, m: &Message) -> Result<()> {
        let mut row = self.out.row();
        if m.kind == DELETE {
            row.put("deleted", true);
            row.text("Deleted ")
        }
        self.nexthop_fields(&mut row, m)?;
        self.out.emit(self.w, row)
    }
    fn nexthop_fields(&mut self, row: &mut Row, m: &Message) -> Result<()> {
        let b = &m.body;
        let attrs = Attrs::parse(b.get(HEADER..).ok_or_else(invalid)?)?;
        let (scope, protocol) = (b[1], b[2]);
        if let Some(id) = attrs.u32(ID) {
            row.number("id", "id", id)
        }
        if let Some(group) = attrs.get(GROUP) {
            let mut json = vec![];
            let mut text = vec![];
            for member in group.chunks_exact(8) {
                let id = word(member, 0).unwrap_or(0);
                let weight = u32::from(member[4]) + (u32::from(member[5]) << 8) + 1;
                let mut one = vec![("id", id.into())];
                if weight > 1 {
                    text.push(format!("{id},{weight}"));
                    one.push(("weight", weight.into()))
                } else {
                    text.push(id.to_string())
                }
                json.push(Json::Object(one))
            }
            row.text(format!("group {} ", text.join("/")));
            row.put("group", Json::Array(json))
        }
        match attrs.u16(GROUP_KIND) {
            None | Some(0) => (),
            Some(1) => row.word("type", "type", b"resilient"),
            Some(_) => row.word("type", "type", b"<unknown type>"),
        }
        if let Some(own) = attrs.get(RESILIENT) {
            let own = Attrs::parse(own)?;
            let time = |attr| seconds(own.u32(attr).unwrap_or(0).into());
            let rest = [
                ("idle_timer", time(2)),
                ("unbalanced_timer", time(3)),
                ("unbalanced_time", seconds(long(own.get(4)).unwrap_or(0))),
            ];
            let buckets = own.u16(1).unwrap_or(0);
            row.text(format!("buckets {buckets} "));
            let mut json = vec![("buckets", Json::Num(buckets.into()))];
            for (name, value) in rest {
                row.text(format!("{name} {value} "));
                json.push((name, Json::Raw(value)))
            }
            row.put("resilient_args", Json::Object(json))
        }
        self.route_encap(row, &attrs, 7, 8)?;
        if let Some(a) = attrs.get(GATEWAY) {
            let text = self.address_text(a);
            row.text("via ");
            row.paint(Self::paint(a), [&text[..], b" "].concat());
            row.put("gateway", text)
        }
        if let Some(d) = attrs.u32(DEVICE) {
            let name = self.link_name(d)?;
            row.text("dev ");
            row.paint(Some(Paint::Name), [&name[..], b" "].concat());
            row.put("dev", name)
        }
        if scope != 0 || self.opt.details {
            let name = self.name(Set::Scope, scope.into())?;
            row.word("scope", "scope", &name)
        }
        if attrs.get(BLACKHOLE).is_some() {
            row.text("blackhole ");
            row.put("blackhole", Json::Null)
        }
        if protocol != 0 || self.opt.details {
            let name = self.name(Set::Protocol, protocol.into())?;
            row.word("protocol", "proto", &name)
        }
        let flags = route::flag_list(row, word(b, 4).unwrap_or(0));
        row.put("flags", flags);
        let on = attrs.u32(HARDWARE_STATS);
        let shown = self.opt.stats > 0 && (on.is_some() || attrs.get(STATS).is_some());
        if attrs.get(FDB).is_some() {
            row.text(if shown { "fdb " } else { "fdb" });
            row.put("fdb", Json::Null)
        }
        if shown {
            self.group_stats(row, &attrs)?
        }
        Ok(())
    }
    /// How many packets each next hop of a group was given.
    fn group_stats(&mut self, row: &mut Row, attrs: &Attrs) -> Result<()> {
        if let Some(on) = attrs.u32(HARDWARE_STATS) {
            let used = attrs.u32(HARDWARE_USED).unwrap_or(0) != 0;
            let say = |on: bool| if on { "on" } else { "off" };
            row.text(format!("hw_stats {} used {} ", say(on != 0), say(used)));
            row.put(
                "hw_stats",
                Json::Object(vec![("enabled", (on != 0).into()), ("used", used.into())]),
            )
        }
        let mut list = vec![];
        for (_, entry) in attrs.nest(STATS)?.0 {
            let own = Attrs::parse(entry)?;
            let id = own.u32(1).unwrap_or(0);
            // A count is of 32 bits when that holds it.
            let count = |attr| long(own.get(attr)).or(own.u32(attr).map(u64::from));
            let packets = count(2).unwrap_or(0);
            if list.is_empty() {
                row.text("\n  stats:")
            }
            row.text(format!("\n    id {id} packets {packets}"));
            let mut json = vec![("id", id.into()), ("packets", packets.into())];
            if let Some(n) = count(3) {
                row.text(format!(" packets_hw {n}"));
                json.push(("packets_hw", n.into()))
            }
            list.push(Json::Object(json))
        }
        if !list.is_empty() {
            row.put("group_stats", Json::Array(list))
        }
        Ok(())
    }
    /// The next hop that a route names, on a line of its own under the route.
    pub fn nexthop_under(&mut self, row: &mut Row, id: u32) -> Result<()> {
        let mut r = Request::new(GET, 0, &[0; HEADER]);
        r.u32(ID, id).u32(STATS_WANTED, self.stats_wanted());
        // It may have gone since the kernel described the route.
        let Some(m) = self.net.ask(Netlink::Route, r)?.messages.pop() else {
            return Ok(());
        };
        let mut own = self.out.row();
        self.nexthop_fields(&mut own, &m)?;
        row.text("\n\tnh_info ");
        row.text(own.text);
        row.put("nh_info", Json::Object(own.json));
        Ok(())
    }

    fn bucket(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"show");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("list") || is("show") || matches!(command, b"lst" | b"ls") {
            let wanted = self.nexthop_filter(words, true)?;
            return self.nexthop_list(GET_BUCKET, &wanted, Self::bucket_row);
        }
        if is("help") {
            return Err(missing());
        }
        if !is("get") {
            return Err(unknown(command, "nexthop"));
        }
        let (mut id, mut index) = (None, None);
        while let Some(key) = words.next() {
            match key {
                b"id" => id = Some(words.number("invalid id value")?),
                b"index" => {
                    let (word, why) = (words.value()?, "invalid bucket index value");
                    let n = number(word).and_then(|n| u16::try_from(n).ok());
                    index = Some(n.ok_or_else(|| wrong(word, why))?)
                }
                _ => return Err(missing()),
            }
        }
        let (id, index) = id.zip(index).ok_or_else(missing)?;
        let mut r = Request::new(GET_BUCKET, 0, &[0; HEADER]);
        r.u32(ID, id).nest(BUCKET, true, |r| {
            r.attr(1, &index.to_ne_bytes());
        });
        for m in self.ask(r)? {
            self.bucket_row(&m)?
        }
        self.out.close(self.w)
    }
    pub fn bucket_row(&mut self, m: &Message) -> Result<()> {
        let attrs = Attrs::parse(m.body.get(HEADER..).ok_or_else(invalid)?)?;
        let own = attrs.nest(BUCKET)?;
        let mut row = self.out.row();
        if m.kind == DELETE_BUCKET {
            row.put("deleted", true);
            row.text("Deleted ")
        }
        if let Some(id) = attrs.u32(ID) {
            row.number("id", "id", id)
        }
        let index = own.u16(1).unwrap_or(0);
        let idle = seconds(long(own.get(2)).unwrap_or(0));
        let hop = own.u32(3).unwrap_or(0);
        row.text(format!("index {index} idle_time {idle} nhid {hop} "));
        row.put(
            "bucket",
            Json::Object(vec![
                ("index", Json::Num(index.into())),
                ("idle_time", Json::Raw(idle)),
                ("nhid", hop.into()),
            ]),
        );
        let flags = route::flag_list(&mut row, word(&m.body, 4).unwrap_or(0));
        row.put("flags", flags);
        self.out.emit(self.w, row)
    }
}

/// ID[,WEIGHT] with a slash between two: the kernel's struct nexthop_grp for
/// each, which holds one less than the weight.
fn members(word: &[u8]) -> Result<Vec<u8>> {
    let mut data = vec![];
    for one in word.split(|&b| b == b'/') {
        let (id, weight) = match one.iter().position(|&b| b == b',') {
            Some(i) => (&one[..i], Some(&one[i + 1..])),
            None => (one, None),
        };
        let id = number(id).ok_or_else(|| wrong(word, "\"group\" value is invalid\n"))?;
        let weight = match weight {
            None => 1,
            Some(w) => number(w)
                .filter(|n| (1..=MOST_WEIGHT).contains(n))
                .ok_or_else(|| wrong(w, "\"weight\" is invalid\n"))?,
        };
        data.extend(id.to_ne_bytes());
        let [low, high] = ((weight - 1) as u16).to_le_bytes();
        data.extend([low, high, 0, 0])
    }
    Ok(data)
}
/// A group's type, after the settings that belong to it.
fn group_kind(r: &mut Request, words: &mut Words) -> Result<()> {
    let kind = match words.value()? {
        b"mpath" => 0u16,
        b"resilient" => 1,
        word => return Err(wrong(word, "\"type\" value is invalid\n")),
    };
    if kind == 1 {
        let mut settings = vec![];
        while let Some(key) = words.peek() {
            let (attr, why) = match key {
                b"buckets" => (1, "invalid buckets value"),
                b"idle_timer" => (2, "invalid idle timer value"),
                b"unbalanced_timer" => (3, "invalid unbalanced timer value"),
                _ => break,
            };
            words.next();
            let word = words.value()?;
            let n = number(word).ok_or_else(|| wrong(word, why))?;
            let data = if attr == 1 {
                let n = u16::try_from(n).map_err(|_| wrong(word, why))?;
                n.to_ne_bytes().to_vec()
            } else {
                // The kernel counts hundredths of a second.
                let n = n.checked_mul(100).ok_or_else(|| wrong(word, why))?;
                n.to_ne_bytes().to_vec()
            };
            settings.push((attr, data))
        }
        if !settings.is_empty() {
            r.nest(RESILIENT, true, |r| {
                for (attr, data) in &settings {
                    r.attr(*attr, data);
                }
            });
        }
    }
    r.attr(GROUP_KIND, &kind.to_ne_bytes());
    Ok(())
}
