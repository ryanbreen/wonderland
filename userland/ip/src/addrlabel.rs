//! ip addrlabel: ip-addrlabel(8), the labels by which RFC 6724 chooses among
//! IPv6 addresses.
use crate::args::*;
use crate::{Ip, Paint};
use bu_netcfg::kernel::{word, Attrs, Message, Request, CREATE, EXCLUSIVE};
use bu_netcfg::{invalid, refuse, Result};

pub const NEW: u16 = 72;
const DELETE: u16 = 73;
const GET: u16 = 74;
/// struct ifaddrlblmsg.
const HEADER: usize = 12;
const ADDRESS: u16 = 1;
const LABEL: u16 = 2;
const HELP: &str = "Usage: ip addrlabel [list | flush]
       ip addrlabel {add | del} prefix PREFIX label NUMBER [dev NAME]
";

impl Ip<'_> {
    pub fn labels(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"list");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("add") {
            self.label_change(NEW, CREATE | EXCLUSIVE, words)
        } else if is("delete") {
            self.label_change(DELETE, 0, words)
        } else if is("list") || is("show") || matches!(command, b"lst" | b"ls") {
            self.label_list(words)
        } else if is("flush") {
            self.label_flush(words)
        } else if is("help") {
            Err(refuse(HELP, 255))
        } else {
            Err(unknown(command, "addrlabel"))
        }
    }
    fn label_dump(&mut self, words: Words, command: &str) -> Result<Vec<Message>> {
        if !words.0.is_empty() {
            let text = format!("\"ip addrlabel {command}\" does not take any arguments.");
            return Err(say(&[text.as_bytes()], 1));
        }
        if !self.net.netlink() {
            return Err(unsupported());
        }
        let family = match self.opt.family {
            0 => INET6,
            f => f,
        };
        let mut header = [0; HEADER];
        header[0] = family;
        self.dump(GET, &header)
    }
    fn label_list(&mut self, words: Words) -> Result<()> {
        for m in self.label_dump(words, "show")? {
            self.label_row(&m)?
        }
        self.out.close(self.w)
    }
    fn label_flush(&mut self, words: Words) -> Result<()> {
        for m in self.label_dump(words, "flush")? {
            let mut r = Request::new(DELETE, 0, m.body.get(..HEADER).ok_or_else(invalid)?);
            r.raw(&m.body[HEADER..]);
            self.ask(r)?;
        }
        Ok(())
    }

    pub fn label_row(&mut self, m: &Message) -> Result<()> {
        let b = &m.body;
        let attrs = Attrs::parse(b.get(HEADER..).ok_or_else(invalid)?)?;
        let mut row = self.out.row();
        if m.kind == DELETE {
            row.put("deleted", true);
            row.text("Deleted ")
        }
        if let Some(a) = attrs.get(ADDRESS) {
            let text = self.address_text(a);
            row.text("prefix ");
            row.paint(Self::paint(a), &text);
            row.text(format!("/{} ", b[2]));
            row.put("address", text);
            row.put("prefixlen", u32::from(b[2]))
        }
        if let Some(index) = word(b, 4).filter(|&i| i != 0) {
            let name = self.link_name(index)?;
            row.text("dev ");
            row.paint(Some(Paint::Name), [&name[..], b" "].concat());
            row.put("ifname", name)
        }
        if let Some(n) = attrs.u32(LABEL) {
            row.number("label", "label", n)
        }
        self.out.emit(self.w, row)
    }

    fn label_change(&mut self, kind: u16, flags: u16, mut words: Words) -> Result<()> {
        let family = match self.opt.family {
            f @ (INET | INET6) => f,
            _ => 0,
        };
        let (mut prefix, mut label, mut device) = (None, None, None);
        while let Some(key) = words.next() {
            match key {
                b"prefix" => prefix = Some(Prefix::parse(words.value()?, family)?),
                b"dev" => device = Some(words.value()?),
                b"label" => {
                    let n = words.number("label is invalid\n")?;
                    // The kernel keeps the greatest number for no label.
                    label = Some(n).filter(|&n| n != u32::MAX)
                }
                _ => return Err(wrong(key, "")),
            }
        }
        let needed = |what: &str| {
            let text = format!("Not enough information: \"{what}\" argument is required.");
            say(&[text.as_bytes()], 1)
        };
        let prefix = prefix.ok_or_else(|| needed("prefix"))?;
        let label = label.ok_or_else(|| needed("label"))?;
        if !self.net.netlink() {
            return Err(unsupported());
        }
        let index = match device {
            None => 0,
            Some(name) => {
                let found = self.find(name)?;
                let found = found.ok_or_else(|| wrong(name, "dev is invalid\n"))?;
                crate::link::Link::parse(&found)?.index
            }
        };
        let family = if prefix.family == 0 {
            INET6
        } else {
            prefix.family
        };
        let mut header = vec![family, 0, prefix.len, 0];
        header.extend(index.to_ne_bytes());
        header.extend([0; 4]);
        let mut r = Request::new(kind, flags, &header);
        r.u32(LABEL, label);
        r.attr(
            ADDRESS,
            if prefix.family == 0 {
                &[0; 16]
            } else {
                &prefix.bytes
            },
        );
        self.ask(r).map(drop)
    }
}
