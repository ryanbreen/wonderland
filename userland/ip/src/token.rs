//! ip token: ip-token(8), the half of an IPv6 address that a host keeps when
//! routers tell it another prefix. Attribute numbers are those of messages that
//! the reference sent and read.
use crate::args::*;
use crate::link::{self, Link};
use crate::{Ip, Paint};
use bu_netcfg::kernel::{Message, Request, DUMP};
use bu_netcfg::{refuse, Result};

const HELP: &str = "Usage: ip token [list | get] [dev NAME]
       ip token set TOKEN dev NAME
       ip token del dev NAME
";
const SET: u16 = 19;
/// What a family has to say of a link, in its answers and in requests.
const OWN: u16 = 12;
const PER_FAMILY: u16 = 26;
const TOKEN: u16 = 7;
/// IFF_LOOPBACK and IFF_NOARP of netdevice(7): such a link takes no token.
const NONE: u32 = 0x8 | 0x80;

impl Ip<'_> {
    pub fn tokens(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"list");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("help") {
            return Err(refuse(HELP, 255));
        }
        // The first of these names that starts so, as in the reference.
        let change = if is("list") || is("show") || matches!(command, b"lst" | b"ls") || is("get") {
            None
        } else if is("set") || is("add") {
            Some(true)
        } else if is("delete") {
            Some(false)
        } else {
            return Err(unknown(command, "token"));
        };
        let (mut device, mut token) = (None, None);
        while let Some(key) = words.next() {
            if key == b"dev" {
                let name = words.value()?;
                let found = self.find(name)?;
                let found = found.ok_or_else(|| wrong(name, "dev is invalid\n"))?;
                once(&mut device, "dev", name, Link::parse(&found)?.index)?
            } else if change == Some(true) {
                let address = Prefix::parse(key, INET6)?;
                once(&mut token, "TOKEN", key, address.bytes)?
            } else {
                return Err(garbage("dev", key));
            }
        }
        if !self.net.netlink() {
            return Err(unsupported());
        }
        let Some(set) = change else {
            return self.token_list(device);
        };
        let needed = |what: &str| say(&[b"Not enough information: ", what.as_bytes()], 1);
        let token = match token {
            None if set => return Err(needed("token is required.")),
            token => token.unwrap_or_else(|| vec![0; 16]),
        };
        let device = device.ok_or_else(|| needed("\"dev\" argument is required."))?;
        let mut r = Request::new(SET, 0, &link::header(INET6, device, 0, 0));
        r.nest(PER_FAMILY, false, |r| {
            r.nest(INET6.into(), false, |r| {
                r.attr(TOKEN, &token);
            });
        });
        self.ask(r).map(|_| ())
    }

    fn token_list(&mut self, device: Option<u32>) -> Result<()> {
        let r = Request::new(link::GET, DUMP, &link::header(INET6, 0, 0, 0));
        for m in self.ask(r)? {
            self.token_row(&m, device)?
        }
        self.out.close(self.w)
    }
    fn token_row(&mut self, m: &Message, device: Option<u32>) -> Result<()> {
        let l = Link::parse(m)?;
        if l.flags & NONE != 0 || device.is_some_and(|d| d != l.index) {
            return Ok(());
        }
        let own = l.attrs.nest(OWN)?;
        let Some(token) = own.get(TOKEN) else {
            return Ok(());
        };
        let mut row = self.out.row();
        let token = self.address_text(token);
        row.word("token", "token", &token);
        row.text("dev ");
        row.paint(Some(Paint::Name), l.name());
        row.put("ifname", l.name());
        self.out.emit(self.w, row)
    }
}
