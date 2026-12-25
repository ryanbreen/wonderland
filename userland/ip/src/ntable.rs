//! ip ntable: ip-ntable(8), the settings of the kernel's neighbour tables.
//! Attribute numbers and layouts are those of messages that the reference sent
//! and read.
use crate::args::*;
use crate::monitor::stamp;
use crate::out::Row;
use crate::Ip;
use bu_netcfg::kernel::{word, Attrs, Message, Request, REPLACE};
use bu_netcfg::{invalid, refuse, Result};

const HELP: &str = "Usage: ip ntable [show [dev NAME] [name TABLE]]
       ip ntable change name TABLE [dev NAME] [SETTING NUMBER]...

  SETTING   thresh1 | thresh2 | thresh3 | gc_int | base_reachable | retrans |
            gc_stale | delay_probe | queue | app_probes | ucast_probes |
            mcast_probes | anycast_delay | proxy_delay | proxy_queue | locktime
";
const GET: u16 = 66;
const SET: u16 = 67;
/// struct ndtmsg.
const HEADER: usize = 4;
const NAME: u16 = 1;
const CONFIG: u16 = 5;
const PARAMETERS: u16 = 6;
const STATS: u16 = 7;
/// Among the parameters: the device that they are for.
const DEVICE: u16 = 1;

/// A setting's attribute, and whether it is a time in milliseconds, which has
/// 64 bits.
type Setting = (&'static str, u16, bool);
/// The settings of a whole table.
const WHOLE: [Setting; 4] = [
    ("thresh1", 2, false),
    ("thresh2", 3, false),
    ("thresh3", 4, false),
    ("gc_int", 8, true),
];
/// The settings that each device has, in the lines that show them.
const LINES: [&[Setting]; 4] = [
    &[
        ("refcnt", 2, false),
        ("reachable", 3, true),
        ("base_reachable", 4, true),
        ("retrans", 5, true),
    ],
    &[
        ("gc_stale", 6, true),
        ("delay_probe", 7, true),
        ("queue", 8, false),
    ],
    &[
        ("app_probes", 9, false),
        ("ucast_probes", 10, false),
        ("mcast_probes", 11, false),
    ],
    &[
        ("anycast_delay", 12, true),
        ("proxy_delay", 13, true),
        ("proxy_queue", 14, false),
        ("locktime", 15, true),
    ],
];
/// What the kernel counts, in the lines that show it.
const COUNTS: [&[&str]; 5] = [
    &["allocs", "destroys", "hash_grows"],
    &["res_failed", "lookups", "hits"],
    &["rcv_probes_mcast", "rcv_probes_ucast"],
    &["periodic_gc_runs", "forced_gc_runs"],
    &["table_fulls"],
];

fn value(attrs: &Attrs, (_, attr, time): Setting) -> Option<u64> {
    match time {
        true => Some(u64::from_ne_bytes(attrs.get(attr)?.try_into().ok()?)),
        false => attrs.u32(attr).map(Into::into),
    }
}

impl Ip<'_> {
    pub fn tables(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"show");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("change") || is("chg") {
            self.table_change(words)
        } else if is("show") || is("list") || matches!(command, b"lst" | b"ls") {
            self.table_show(words)
        } else if is("help") {
            Err(refuse(HELP, 255))
        } else {
            Err(unknown(command, "ntable"))
        }
    }

    fn table_show(&mut self, mut words: Words) -> Result<()> {
        let (mut device, mut table) = (None, None);
        while let Some(key) = words.next() {
            match key {
                b"dev" => {
                    let name = words.value()?;
                    let found = self.find(name)?;
                    let found = found.ok_or_else(|| wrong(name, "\"DEV\" is invalid"))?;
                    let index = crate::link::Link::parse(&found)?.index;
                    once(&mut device, "dev", name, index)?
                }
                b"name" => {
                    let name = words.value()?;
                    once(&mut table, "NAME", name, name)?
                }
                _ => return Err(wrong(key, "unknown")),
            }
        }
        if !self.net.netlink() {
            return Err(unsupported());
        }
        self.learn()?;
        // The kernel gives the row of a table again when the table goes on in
        // another part of the answer.
        let mut before = None;
        // Asked for all tables at once, the kernel leaves out devices of the
        // second one when that begins in another part of the answer.
        let families = match self.opt.family {
            0 => vec![INET, INET6],
            f => vec![f],
        };
        let mut list = vec![];
        for family in families {
            list.extend(self.dump(GET, &[family, 0, 0, 0])?)
        }
        for m in list {
            let attrs = Attrs::parse(m.body.get(HEADER..).ok_or_else(invalid)?)?;
            let own = attrs.nest(PARAMETERS)?.u32(DEVICE);
            let whole = own
                .is_none()
                .then(|| (m.body[0], attrs.get(NAME).map(<[u8]>::to_vec)));
            if whole.is_some() {
                if before == whole {
                    continue;
                }
                before = whole
            }
            if table.is_none_or(|t| attrs.text(NAME) == Some(t))
                && (device.is_none() || device == own)
            {
                self.table_row(&m, &attrs)?
            }
        }
        self.out.close(self.w)
    }
    fn table_row(&mut self, m: &Message, attrs: &Attrs) -> Result<()> {
        let mut row = self.out.row();
        let family = match m.body[0] {
            INET => "inet",
            INET6 => "inet6",
            _ => "unknown",
        };
        row.put("family", family);
        row.text(family);
        row.text(" ");
        let name = attrs.text(NAME).unwrap_or_default();
        row.put("name", name);
        row.text([name, b" "].concat());
        let line = |row: &mut Row, settings: &[Setting], attrs: &Attrs| {
            row.text("\n    ");
            for &setting in settings {
                if let Some(n) = value(attrs, setting) {
                    let key = match setting.0 {
                        "gc_int" => "gc_interval",
                        name => name,
                    };
                    row.put(key, n);
                    row.text(format!("{} {n} ", setting.0))
                }
            }
        };
        let own = attrs.nest(PARAMETERS)?;
        let whole = own.u32(DEVICE).is_none();
        if whole {
            line(&mut row, &WHOLE, attrs)
        }
        let shown = whole && self.opt.stats > 0;
        if let Some(config) = attrs.get(CONFIG).filter(|_| shown) {
            self.table_config(&mut row, config)?
        }
        if let Some(index) = own.u32(DEVICE) {
            let name = self.link_name(index)?;
            row.text("\n    ");
            row.word("dev", "dev", &name)
        }
        for settings in LINES {
            line(&mut row, settings, &own)
        }
        if let Some(stats) = attrs.get(STATS).filter(|_| shown) {
            let mut at = 0;
            for (i, names) in COUNTS.iter().enumerate() {
                row.text(if i == 0 { "\n    stats " } else { "\n    " });
                for name in *names {
                    let n = crate::link::counter(stats, at);
                    at += 1;
                    row.put(name, n);
                    row.text(format!("{name} {n} "))
                }
            }
        }
        // An empty line ends each table.
        row.text("\n");
        self.out.emit(self.w, row)
    }
    /// struct ndt_config: what the kernel chose by itself.
    fn table_config(&self, row: &mut Row, data: &[u8]) -> Result<()> {
        let short = |at: usize| {
            let bytes = data.get(at..at + 2).and_then(|b| b.try_into().ok());
            bytes.map(u16::from_ne_bytes).ok_or_else(invalid)
        };
        let n = |at| word(data, at).ok_or_else(invalid);
        // Some milliseconds before now, as a local time.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let now = now.unwrap_or_default().as_millis() as i64;
        let zone = self.zone();
        let since = |at| stamp(&zone, (now - i64::from(n(at)?)) / 1000, "%Y-%m-%d %H:%M:%S");
        let (key, entry): (u32, u32) = (short(0)?.into(), short(2)?.into());
        row.text("\n    config ");
        row.number("key_length", "key_len", key);
        row.number("entry_size", "entry_size", entry);
        row.number("entries", "entries", n(4)?);
        row.text("\n        ");
        row.word("last_flush", "last_flush", since(8)?.as_bytes());
        row.word("last_rand", "last_rand", since(12)?.as_bytes());
        row.text("\n        ");
        row.number("hash_rnd", "hash_rnd", n(16)?);
        row.text(format!("hash_mask {:08x} ", n(20)?));
        row.put("hash_mask", format!("{:#x}", n(20)?));
        row.number("hash_chain_gc", "hash_chain_gc", n(24)?);
        row.number("proxy_qlen", "proxy_qlen", n(28)?);
        Ok(())
    }

    fn table_change(&mut self, mut words: Words) -> Result<()> {
        let (mut table, mut device) = (None, None);
        let (mut whole, mut own) = (vec![], vec![]);
        while let Some(key) = words.next() {
            match key {
                b"name" => {
                    let name = words.value()?;
                    once(&mut table, "NAME", name, name)?;
                    continue;
                }
                b"dev" => {
                    let name = words.value()?;
                    let index = self.index(name)?;
                    once(&mut device, "dev", name, index)?;
                    continue;
                }
                _ => (),
            }
            let is = |s: &&Setting| s.0.as_bytes() == key;
            // The first two parameters are what the kernel makes of them.
            let parameter = LINES.iter().flat_map(|l| l.iter());
            let (list, &(name, attr, time)) = match WHOLE.iter().find(is) {
                Some(s) => (&mut whole, s),
                None => {
                    let found = parameter.filter(|s| s.1 > 3).find(is);
                    (&mut own, found.ok_or_else(|| wrong(key, "unknown"))?)
                }
            };
            let n = words.number(&format!("\"{name}\" value is invalid"))?;
            list.push((attr, n, time))
        }
        let Some(table) = table else {
            return Err(refuse("Error: argument \"NAME\" is required\n", 255));
        };
        if whole.is_empty() && own.is_empty() {
            let text: &[u8] = b"Not enough information: changeable attributes required.";
            return Err(say(&[text], 255));
        }
        if !self.net.netlink() {
            return Err(unsupported());
        }
        let put = |r: &mut Request, list: &[(u16, u32, bool)]| {
            for &(attr, n, time) in list {
                match time {
                    true => r.attr(attr, &u64::from(n).to_ne_bytes()),
                    false => r.u32(attr, n),
                };
            }
        };
        let mut r = Request::new(SET, REPLACE, &[self.opt.family, 0, 0, 0]);
        r.name(NAME, table);
        put(&mut r, &whole);
        r.nest(PARAMETERS, false, |r| {
            if let Some(index) = device {
                r.u32(DEVICE, index);
            }
            put(r, &own)
        });
        self.ask(r).map(|_| ())
    }
}
