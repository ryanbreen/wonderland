//! Names for the numbers of tables, protocols, scopes, and groups: the ones
//! ip-route(8), ip-address(8), and ip-link(8) predefine, and the ones an
//! administrator adds in the iproute2 configuration directories.
use crate::args::{digits, number, wrong};
use bu_netcfg::{fields, lines, optional, Net, Result};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Set {
    Table,
    Protocol,
    Scope,
    Group,
    AddressProtocol,
    Realm,
    Field,
    Protodown,
}
const SETS: [(&str, &[(u32, &str)]); 8] = [
    (
        "rt_tables",
        &[
            (0, "unspec"),
            (253, "default"),
            (254, "main"),
            (255, "local"),
        ],
    ),
    (
        "rt_protos",
        &[
            (0, "unspec"),
            (1, "redirect"),
            (2, "kernel"),
            (3, "boot"),
            (4, "static"),
            // In a file elsewhere, which Breenix has not.
            (9, "ra"),
            (16, "dhcp"),
        ],
    ),
    (
        "rt_scopes",
        &[
            (0, "global"),
            (200, "site"),
            (253, "link"),
            (254, "host"),
            (255, "nowhere"),
        ],
    ),
    ("group", &[(0, "default")]),
    (
        "rt_addrprotos",
        &[
            (0, "unspec"),
            (1, "kernel_lo"),
            (2, "kernel_ra"),
            (3, "kernel_ll"),
        ],
    ),
    ("rt_realms", &[]),
    ("rt_dsfield", &[]),
    ("protodown_reasons", &[]),
];

type List = Vec<(u32, Vec<u8>)>;

#[derive(Default)]
pub struct Names {
    pub numeric: bool,
    pub sets: [Option<List>; 8],
}
impl Names {
    /// One set, read when it is first needed. A later file's names win.
    fn load(&mut self, net: &Net, set: Set) -> Result<&[(u32, Vec<u8>)]> {
        let slot = &mut self.sets[set as usize];
        if slot.is_none() {
            let (file, known) = SETS[set as usize];
            let mut list: Vec<_> = known
                .iter()
                .map(|&(n, s)| (n, s.as_bytes().to_vec()))
                .collect();
            // The administrator's file replaces the distribution's.
            let mut files = vec![];
            for dir in ["etc/iproute2", "usr/share/iproute2"] {
                let path = net.root.join(dir).join(file);
                if path.is_file() {
                    files.push(path);
                    break;
                }
            }
            for dir in ["usr/share/iproute2", "etc/iproute2"] {
                let more = net.root.join(dir).join(format!("{file}.d"));
                let mut extra: Vec<_> = std::fs::read_dir(more)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().is_some_and(|x| x == "conf"))
                    .collect();
                extra.sort();
                files.extend(extra)
            }
            for path in files {
                for line in lines(&optional(path)?) {
                    let mut f = fields(line);
                    if let (Some(n), Some(name)) = (f.next().and_then(number), f.next()) {
                        list.push((n, name.into()))
                    }
                }
            }
            *slot = Some(list)
        }
        Ok(slot.as_deref().unwrap_or_default())
    }
    /// A number's name, or none when it has none or names are off.
    pub fn name(&mut self, net: &Net, set: Set, n: u32) -> Result<Option<Vec<u8>>> {
        if self.numeric {
            return Ok(None);
        }
        let list = self.load(net, set)?;
        Ok(list.iter().rfind(|(i, _)| *i == n).map(|(_, s)| s.clone()))
    }
    /// A number's name, or the number in decimal.
    pub fn text(&mut self, net: &Net, set: Set, n: u32) -> Result<Vec<u8>> {
        Ok(self
            .name(net, set, n)?
            .unwrap_or_else(|| n.to_string().into()))
    }
    /// The number that a word names or spells, refused with `why`.
    pub fn number(&mut self, net: &Net, set: Set, word: &[u8], why: &str) -> Result<u32> {
        let list = self.load(net, set)?;
        list.iter()
            .rfind(|(_, s)| s == word)
            .map(|(n, _)| *n)
            .or_else(|| match set {
                // A tos is hexadecimal with or without 0x before it.
                Set::Field => {
                    let bare = word.strip_prefix(b"0x").or(word.strip_prefix(b"0X"));
                    digits(bare.unwrap_or(word), 16)
                }
                _ => number(word),
            })
            .ok_or_else(|| wrong(word, why))
    }
}

/// The names of a hardware type, by its number (the rust-lang libc crate's
/// ARPHRD constants).
pub fn hardware(kind: u16) -> Option<&'static str> {
    Some(match kind {
        0 => "netrom",
        1 => "ether",
        2 => "eether",
        3 => "ax25",
        4 => "pronet",
        5 => "chaos",
        6 => "ieee802",
        7 => "arcnet",
        8 => "atalk",
        15 => "dlci",
        19 => "atm",
        23 => "metricom",
        24 => "ieee1394",
        32 => "infiniband",
        256 => "slip",
        257 => "cslip",
        258 => "slip6",
        259 => "cslip6",
        260 => "rsrvd",
        264 => "adapt",
        270 => "rose",
        271 => "x25",
        272 => "hwx25",
        280 => "can",
        512 => "ppp",
        513 => "hdlc",
        516 => "lapb",
        517 => "ddcmp",
        518 => "rawhdlc",
        768 => "ipip",
        769 => "tunnel6",
        770 => "frad",
        771 => "skip",
        772 => "loopback",
        773 => "ltalk",
        774 => "fddi",
        775 => "bif",
        776 => "sit",
        777 => "ip/ddp",
        778 => "gre",
        779 => "pimreg",
        780 => "hippi",
        781 => "ash",
        782 => "econet",
        783 => "irda",
        784 => "fcpp",
        785 => "fcal",
        786 => "fcpl",
        787 => "fcfb0",
        788 => "fcfb1",
        789 => "fcfb2",
        790 => "fcfb3",
        791 => "fcfb4",
        792 => "fcfb5",
        793 => "fcfb6",
        794 => "fcfb7",
        795 => "fcfb8",
        796 => "fcfb9",
        797 => "fcfb10",
        798 => "fcfb11",
        799 => "fcfb12",
        800 => "tr",
        801 => "ieee802.11",
        802 => "ieee802.11/prism",
        803 => "ieee802.11/radiotap",
        804 => "ieee802.15.4",
        805 => "ieee802.15.4/monitor",
        820 => "phonet",
        821 => "phonet_pipe",
        822 => "caif",
        823 => "gre6",
        824 => "netlink",
        825 => "6lowpan",
        0xfffe => "none",
        0xffff => "void",
        _ => return None,
    })
}
