//! ip netconf: ip-netconf(8). Attribute numbers are those of the kernel's
//! uapi header linux/netconf.h, checked against the reference's rows.
use crate::args::*;
use crate::{Ip, Json, Paint};
use bu_netcfg::kernel::{Attrs, Message};
use bu_netcfg::{invalid, refuse, Result};

/// AF_MPLS.
pub const MPLS: u8 = 28;
pub const NEW: u16 = 80;
const DELETE: u16 = 81;
const GET: u16 = 82;
/// struct netconfmsg, and the padding after it.
const HEADER: usize = 4;
pub const INDEX: u16 = 1;
const FILTER: u16 = 3;
const SETTINGS: [(u16, &str); 6] = [
    (2, "forwarding"),
    (FILTER, "rp_filter"),
    (4, "mc_forwarding"),
    (5, "proxy_neigh"),
    (6, "ignore_routes_with_linkdown"),
    (7, "input"),
];
const HELP: &str = "Usage: ip netconf [show [dev NAME]]\n";

impl Ip<'_> {
    pub fn netconf(&mut self, mut words: Words) -> Result<()> {
        let command = words.next().unwrap_or(b"show");
        let is = |full: &str| !command.is_empty() && full.as_bytes().starts_with(command);
        if is("help") {
            return Err(refuse(HELP, 255));
        }
        if !(is("show") || is("list") || matches!(command, b"lst" | b"ls")) {
            return Err(unknown(command, "netconf"));
        }
        let mut device = None;
        while let Some(key) = words.next() {
            if key != b"dev" {
                return Err(wrong(key, ""));
            }
            let name = words.value()?;
            let found = self.find(name)?;
            let found = found.ok_or_else(|| absent(name))?;
            device = Some(crate::link::Link::parse(&found)?.index)
        }
        if !self.net.netlink() {
            return Err(unsupported());
        }
        self.learn()?;
        for m in self.dump(GET, &[self.opt.family, 0, 0, 0])? {
            let attrs = Attrs::parse(m.body.get(HEADER..).ok_or_else(invalid)?)?;
            if device.is_none() || attrs.u32(INDEX) == device {
                self.netconf_row(&m)?
            }
        }
        self.out.close(self.w)
    }

    pub fn netconf_row(&mut self, m: &Message) -> Result<()> {
        let attrs = Attrs::parse(m.body.get(HEADER..).ok_or_else(invalid)?)?;
        let mut row = self.out.row();
        if m.kind == DELETE {
            row.put("deleted", true);
            row.text("Deleted ")
        }
        let family = match m.body[0] {
            INET => "inet".into(),
            INET6 => "inet6".into(),
            BRIDGE => "bridge".into(),
            MPLS => "mpls".into(),
            n => format!("family {n}"),
        };
        row.text(format!("{family} "));
        row.put("family", family);
        if let Some(index) = attrs.u32(INDEX) {
            // Two numbers below zero stand for the settings of every device,
            // and for those that a new one starts with.
            let name = match index as i32 {
                -1 => b"all".into(),
                -2 => b"default".into(),
                _ => self.link_name(index)?,
            };
            row.paint(Some(Paint::Name), [&name[..], b" "].concat());
            row.put("interface", name)
        }
        for (attr, name) in SETTINGS {
            let Some(n) = attrs.u32(attr) else { continue };
            // RFC 3704 names the two ways to check a source.
            let (text, json) = match (attr, n) {
                (FILTER, 0) => ("off".into(), "off".into()),
                (FILTER, 1) => ("strict".into(), "strict".into()),
                (FILTER, 2) => ("loose".into(), "loose".into()),
                (FILTER, n) => (n.to_string(), n.into()),
                (_, 0) => ("off".into(), Json::Bool(false)),
                _ => ("on".into(), Json::Bool(true)),
            };
            row.text(format!("{name} {text} "));
            row.put(name, json)
        }
        self.out.emit(self.w, row)
    }
}
