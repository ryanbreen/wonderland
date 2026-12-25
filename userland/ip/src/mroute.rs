//! ip mroute: ip-mroute(8). A multicast route is a route of a family of its
//! own, from a source and an input device to a group on a list of devices.
use crate::args::{self, *};
use crate::names::Set;
use crate::route::{self, Route};
use crate::{Ip, Json, Paint};
use bu_netcfg::kernel::{word, Message, Request, DUMP};
use bu_netcfg::{refuse, Refusal, Result};

/// RTNL_FAMILY_IPMR and RTNL_FAMILY_IP6MR of rtnetlink(7).
pub const INET: u8 = 128;
pub const INET6: u8 = 129;
const COUNTERS: u16 = 17;
const AGE: u16 = 23;
const DEFAULT: u32 = 253;
const UNRESOLVED: u32 = 32;
const OFFLOAD: u32 = 8;
const HELP: &str = "Usage: ip mroute [show [[to] PREFIX] [from PREFIX] [iif NAME] [table TABLE]]\n";

#[derive(Default)]
struct Wanted {
    to: Option<Prefix>,
    from: Option<Prefix>,
    input: Option<u32>,
    table: Option<u32>,
}

impl Ip<'_> {
    pub fn mroute(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"show");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("help") {
            return Err(refuse(HELP, 255));
        }
        if !(is("show") || is("list") || matches!(command, b"lst" | b"ls")) {
            return Err(unknown(command, "mroute"));
        }
        let family = match self.opt.family {
            f @ (args::INET | args::INET6) => f,
            _ => 0,
        };
        let mut wanted = Wanted::default();
        while let Some(key) = words.next() {
            match key {
                b"table" => {
                    let word = words.value()?;
                    wanted.table = match word {
                        b"all" => Some(0),
                        _ => Some(self.table(word)?),
                    }
                }
                b"iif" => wanted.input = Some(self.index(words.value()?)?),
                b"from" => wanted.from = Some(Prefix::parse(words.value()?, family)?),
                _ => {
                    let word = if key == b"to" { words.value()? } else { key };
                    wanted.to = Some(Prefix::parse(word, family)?)
                }
            }
        }
        if !self.net.netlink() {
            return Err(unsupported());
        }
        self.learn()?;
        let mut header = [0; route::HEADER];
        header[0] = if family == args::INET6 { INET6 } else { INET };
        let mut r = Request::new(route::GET, DUMP, &header);
        let table = wanted.table.unwrap_or(DEFAULT);
        if table != 0 {
            r.u32(route::TABLE, table);
        }
        // A table that the kernel cannot list is a mistake of the caller.
        let list = match self.ask(r) {
            Ok(list) => list,
            Err(e) => {
                self.out.close(self.w)?;
                return Err(match e.downcast::<Refusal>() {
                    Ok(r) => refuse(r.text, 1),
                    Err(e) => e,
                });
            }
        };
        for m in list {
            let r = Route::parse(&m)?;
            let holds = |p: &Option<Prefix>, attr| {
                p.as_ref()
                    .is_none_or(|p| r.attrs.get(attr).is_some_and(|b| p.contains(b)))
            };
            if holds(&wanted.to, route::TO)
                && holds(&wanted.from, route::FROM)
                && (wanted.input.is_none() || r.attrs.u32(route::INPUT) == wanted.input)
            {
                self.mroute_shown(&m, wanted.table.is_some_and(|t| t != 0))?
            }
        }
        self.out.close(self.w)
    }

    pub fn mroute_row(&mut self, m: &Message) -> Result<()> {
        self.mroute_shown(m, false)
    }
    /// `one` says that every row is from one table, which needs no name.
    fn mroute_shown(&mut self, m: &Message, one: bool) -> Result<()> {
        let r = Route::parse(m)?;
        let mut row = self.out.row();
        if m.kind == route::NEW + 1 {
            row.put("deleted", true);
            row.text("Deleted ")
        }
        let ends = [route::FROM, route::TO].map(|attr| match r.attrs.get(attr) {
            Some(b) => self.address_text(b),
            None => b"unknown".into(),
        });
        let pair = [b"(", &ends[0][..], b",", &ends[1], b")"].concat();
        let [from, to] = ends;
        row.text(crate::link::pad(&pair, 32));
        row.put("src", from);
        row.put("dst", to);
        row.text(" Iif: ");
        if let Some(i) = r.attrs.u32(route::INPUT) {
            let input = self.link_name(i)?;
            row.paint(Some(Paint::Name), crate::link::pad(&input, 10));
            row.text(" ");
            row.put("iif", input)
        } else {
            row.text("unresolved ");
            row.put("iif", "unresolved")
        }
        let hops = r.hops()?;
        if !hops.is_empty() {
            row.text("Oifs: ");
            let mut list = vec![];
            for h in hops {
                let name = self.link_name(h.device)?;
                row.paint(Some(Paint::Name), &name);
                let mut json = vec![("oif", name.into())];
                // The lowest time to live that this device sends on.
                let least = h.weight - 1;
                if least > 1 {
                    row.text(format!("(ttl {least}) "));
                    json.push(("ttl", least.into()))
                } else {
                    row.text(" ")
                }
                list.push(Json::Object(json))
            }
            row.put("multipath", Json::Array(list))
        }
        let state = if r.flags & UNRESOLVED != 0 {
            "unresolved"
        } else {
            "resolved"
        };
        row.text(format!(" State: {state}"));
        row.put("state", state);
        if r.flags & OFFLOAD != 0 {
            row.text(" offload");
            row.put("offload", Json::Null)
        }
        if self.opt.stats > 0 {
            if let Some(c) = r.attrs.get(COUNTERS).filter(|c| c.len() >= 24) {
                let n = |i: usize| {
                    let b: [u8; 8] = c[i * 8..i * 8 + 8].try_into().unwrap_or_default();
                    u64::from_ne_bytes(b)
                };
                row.text(format!("\n  {} packets, {} bytes", n(0), n(1)));
                row.put("packets", n(0));
                row.put("bytes", n(1));
                if n(2) != 0 {
                    row.text(format!(", {} arrived on wrong iif.", n(2)));
                    row.put("wrong_if", n(2))
                }
            }
            if let Some(age) = r.attrs.get(AGE).and_then(|a| word(a, 0).zip(word(a, 4))) {
                let age = u64::from(age.0) | u64::from(age.1) << 32;
                let text = format!("{}.{:02}", age / 100, age % 100);
                row.text(format!(", Age {text}"));
                row.put("expires", Json::Raw(text))
            }
        }
        let main = r.table == route::MAIN && !self.opt.details;
        if r.table != 0 && !main && !one {
            let name = self.name(Set::Table, r.table)?;
            row.text(" Table: ");
            row.text(&name);
            row.put("table", name)
        }
        self.out.emit(self.w, row)
    }
}
