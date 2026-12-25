//! ip maddress: ip-maddress(8), the multicast addresses of a device. Those of
//! the link layer may be set by hand, with the requests of netdevice(7).
use crate::args::*;
use crate::out::Row;
use crate::{Ip, Json, Paint};
use bu_netcfg::groups::{Groups, TABLES};
use bu_netcfg::kernel::strerror;
use bu_netcfg::{refuse, Result};
use std::io;
use std::net::IpAddr;

const HELP: &str = "Usage: ip maddress [show [[dev] NAME]]
       ip maddress {add | del} LLADDR dev NAME
";
/// Bytes of an Ethernet address.
const LENGTH: usize = 6;

impl Ip<'_> {
    pub fn maddress(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"show");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("add") {
            self.maddress_change(true, words)
        } else if is("delete") {
            self.maddress_change(false, words)
        } else if is("show") || is("list") || matches!(command, b"lst" | b"ls") {
            self.maddress_show(words)
        } else if is("help") {
            Err(refuse(HELP, 255))
        } else {
            Err(unknown(command, "maddr"))
        }
    }

    fn maddress_show(&mut self, mut words: Words) -> Result<()> {
        let mut device = None;
        while let Some(key) = words.next() {
            let name = if key == b"dev" { words.value()? } else { key };
            if device.is_some() {
                return Err(garbage("dev", name));
            }
            device = Some(name)
        }
        let chosen = match self.opt.family {
            0 => None,
            INET => Some("inet"),
            INET6 => Some("inet6"),
            LINK => Some("link"),
            _ => Some(""),
        };
        let mut groups = Groups::new();
        for (family, file, read) in TABLES {
            if chosen.is_none_or(|c| c == family) {
                // A kernel without IPv6 or multicast lacks a table.
                match self.net.table(file) {
                    Ok(text) => read(&text, &mut groups),
                    Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e),
                }
            }
        }
        for ((index, name), list) in groups {
            if device.is_some_and(|d| d != name) {
                continue;
            }
            let title = |row: &mut Row| {
                row.text(format!("{index}:"));
                row.paint(Some(Paint::Name), [b"\t", &name[..]].concat())
            };
            let mut row = self.out.row();
            title(&mut row);
            row.put("ifindex", index);
            row.put("ifname", &name[..]);
            let mut json = vec![];
            for (i, g) in list.into_iter().enumerate() {
                let paint = match g.family {
                    "link" => Paint::Mac,
                    "inet" => Paint::Inet,
                    _ => Paint::Inet6,
                };
                // With -oneline, the line of each address names the device.
                if self.out.oneline && !self.out.json && i > 0 {
                    let done = std::mem::replace(&mut row, self.out.row());
                    self.out.emit(self.w, done)?;
                    title(&mut row)
                }
                row.text(format!("\n\t{:<6}", g.family));
                let address = match g.address.parse() {
                    Ok(IpAddr::V4(a)) => self.address_text(&a.octets()),
                    Ok(IpAddr::V6(a)) => self.address_text(&a.octets()),
                    Err(_) => g.address.into_bytes(),
                };
                row.paint(Some(paint), &address);
                let mut own = if g.family == "link" {
                    vec![("link", address.into())]
                } else {
                    vec![("family", g.family.into()), ("address", address.into())]
                };
                if g.users > 1 {
                    row.text(format!(" users {}", g.users));
                    own.push(("users", g.users.into()))
                }
                if g.fixed {
                    row.text(" static");
                    own.push(("features", "static".into()))
                }
                json.push(Json::Object(own))
            }
            row.put("maddr", Json::Array(json));
            self.out.emit(self.w, row)?
        }
        self.out.close(self.w)
    }

    fn maddress_change(&mut self, add: bool, mut words: Words) -> Result<()> {
        let (mut device, mut address) = (None, None);
        while let Some(key) = words.next() {
            if key == b"dev" {
                let name = words.value()?;
                once(&mut device, "dev", name, name)?
            } else {
                let word = if key == b"address" {
                    words.value()?
                } else {
                    key
                };
                once(&mut address, "address", word, word)?
            }
        }
        let needed = |what: &str| {
            let text = format!("Not enough information: \"{what}\" is required.");
            say(&[text.as_bytes()], 255)
        };
        let device = device.ok_or_else(|| needed("dev"))?;
        let bytes = hardware(address.ok_or_else(|| needed("address"))?)?;
        let bytes: [u8; LENGTH] = bytes[..].try_into().map_err(|_| {
            let n = bytes.len();
            let text = format!("Error: Invalid address length {n} - must be {LENGTH} bytes");
            say(&[text.as_bytes()], 1)
        })?;
        let name = interface(device, "\"dev\"", LONGEST)?;
        self.net.set_group(name, add, &bytes).map_err(|e| {
            let Some(errno) = e.raw_os_error() else {
                return e;
            };
            say(&[b"ioctl: ", strerror(errno).as_bytes()], 1)
        })
    }
}
