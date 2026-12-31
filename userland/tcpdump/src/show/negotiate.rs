//! What the two ends of PPP settle (RFC 1661): the options of the link, of IP (RFC 1332, RFC 2509,
//! and RFC 1877), of IPv6 (RFC 5072), of compression (RFC 1962), and of bandwidth (RFC 2125).
use super::{link::OUIS, tunnel::PPP, *};

const CODES: &[(u32, &str)] = &[
    (0, "Vendor-Extension"),
    (1, "Conf-Request"),
    (2, "Conf-Ack"),
    (3, "Conf-Nack"),
    (4, "Conf-Reject"),
    (5, "Term-Request"),
    (6, "Term-Ack"),
    (7, "Code-Reject"),
    (8, "Prot-Reject"),
    (9, "Echo-Request"),
    (10, "Echo-Reply"),
    (11, "Disc-Req"),
    (12, "Ident"),
    (13, "Time-Rem"),
    (14, "Reset-Req"),
    (15, "Reset-Ack"),
];
const LINK: [&str; 31] = [
    "Vend-Ext",
    "MRU",
    "ACCM",
    "Auth-Prot",
    "Qual-Prot",
    "Magic-Num",
    "deprecated(6)",
    "PFC",
    "ACFC",
    "FCS-Alt",
    "SDP",
    "Num-Mode",
    "deprecated(12)",
    "Call-Back",
    "deprecated(14)",
    "deprecated(15)",
    "deprecated(16)",
    "MRRU",
    "12-Bit seq #",
    "End-Disc",
    "Proprietary",
    "DCE-Id",
    "MP+",
    "Link-Disc",
    "LCP-Auth-Opt",
    "COBS",
    "Prefix-elision",
    "Multilink-header-Form",
    "I18N",
    "SDL-over-SONET/SDH",
    "PPP-Muxing",
];
const IP: &[(u32, &str)] = &[
    (1, "IP-Addrs"),
    (2, "IP-Comp"),
    (3, "IP-Addr"),
    (4, "Home-Addr"),
    (129, "Pri-DNS"),
    (130, "Pri-NBNS"),
    (131, "Sec-DNS"),
    (132, "Sec-NBNS"),
];
const COMPRESSION: &[(u32, &str)] = &[
    (0, "OUI"),
    (1, "Pred-1"),
    (2, "Pred-2"),
    (3, "Puddle"),
    (16, "HP-PPC"),
    (17, "Stac-LZS"),
    (18, "MPPC"),
    (19, "Gand-FZA"),
    (20, "V.42bis"),
    (21, "BSD-Comp"),
    (23, "LZS-DCP"),
    (24, "MVRCA"),
    (25, "DEC"),
    (26, "Deflate"),
];
const PROOFS: &[(u32, &str)] = &[
    (0xc023, "PAP"),
    (0xc025, "LQM"),
    (0xc02d, "BAP"),
    (0xc123, "Old-SPAP"),
    (0xc223, "CHAP"),
    (0xc227, "EAP"),
];
const DIGESTS: &[(u32, &str)] = &[(5, "MD5"), (0x80, "MS-CHAPv1"), (0x81, "MS-CHAPv2")];
const CALLS: &[(u32, &str)] = &[
    (0, "UserAuth"),
    (1, "DialString"),
    (2, "LocalID"),
    (3, "E.164"),
    (4, "X.500"),
    (6, "CBCP"),
];

impl Show {
    pub(super) fn ppp_control(&mut self, protocol: u16, p: Part<'_>) -> Done {
        let name = name_of(PPP, protocol.into()).unwrap_or_default();
        say!(self, "{name}, ");
        if p.len < 2 {
            say!(self, "[|{name}]");
            return Ok(());
        }
        let (code, id) = (p.u8(0)?, p.u8(1)?);
        self.named(CODES, code, "Unknown Opcode");
        say!(self, " (0x{code:02x}), id {id}, length {}", p.len + 2);
        if self.opt.verbose == 0 {
            return Ok(());
        }
        let size = p.size(2)?;
        say!(self, "\n\tencoded length {size}");
        if size < 4 {
            self.o.s(" (< 4))");
            return Ok(());
        }
        if size > p.len {
            say!(self, " (> packet length {}))", p.len);
            return Ok(());
        }
        let data = p.slice(4, size - 4);
        say!(self, " (=Option(s) length {})", data.len);
        // The protocol's own number stands with the head.
        let head = [&protocol.to_be_bytes()[..], p.get(0, 4)?].concat();
        if self.opt.verbose > 1 && data.len > 0 {
            self.hex_lines("\n\t", &head, 0);
        }
        let magic = |show: &mut Self| {
            say!(show, "\n\t  Magic-Num 0x{:08x}", data.u32(0)?);
            Ok(())
        };
        match code {
            0 if data.len >= 7 => {
                magic(self)?;
                self.vendor_name(data.u24(4)?);
            }
            1..=4 => {
                let mut rest = data;
                while rest.len > 1 {
                    let size = usize::from(rest.u8(1)?);
                    if size > rest.len {
                        return Ok(());
                    }
                    match protocol {
                        0xc021 => self.link_option(rest)?,
                        0x8021 => self.ip_option(rest)?,
                        0x8057 => self.ip6_option(rest)?,
                        0x80fd => self.compression_option(rest)?,
                        0xc02b => self.bandwidth_option(rest)?,
                        _ => return Ok(()),
                    }
                    if size < 2 {
                        return Ok(());
                    }
                    rest = rest.skip(size);
                }
            }
            8 if data.len >= 2 => {
                let refused = data.u16(0)?;
                self.o.s("\n\t  Rejected ");
                self.named(PPP, refused, "unknown");
                say!(self, " Protocol (0x{refused:04x})");
                if data.len > 2 {
                    self.o.s("\n\t  Rejected Packet");
                    self.dump_under("\n\t    ", data.skip(2), 32);
                }
            }
            9..=11 if data.len >= 4 => {
                magic(self)?;
                if data.len > 4 {
                    self.o.s("\n\t  -----trailing data-----");
                    self.dump_under("\n\t  ", data.skip(4), data.len);
                }
            }
            12 if data.len >= 4 => {
                magic(self)?;
                if data.len > 4 {
                    self.o.s("\n\t  Message\n\t    ");
                    let text = data.skip(4);
                    self.word(text.d);
                    text.need(text.len)?;
                }
            }
            13 if data.len >= 8 => {
                magic(self)?;
                say!(self, ", Seconds-Remaining {}s", data.u32(4)?);
            }
            // The original shows the packet for each code that the table has no layout for.
            14.. if self.opt.verbose == 1 => {
                let bytes = [&protocol.to_be_bytes()[..], p.limit(size).d].concat();
                self.hex_lines("\n\t  ", &bytes, 0);
            }
            _ => {}
        }
        Ok(())
    }
    fn vendor_name(&mut self, oui: u32) {
        self.o.s(" Vendor: ");
        self.named(OUIS, oui, "Unknown");
        say!(self, " ({oui})");
    }

    /// The name and the length of an option. `None`: it is too short, or not as long as its
    /// layout is, and that is said.
    fn option_head<'a>(
        &mut self,
        p: Part<'a>,
        name: &str,
        exact: Option<usize>,
        least: usize,
    ) -> Done<Option<Part<'a>>> {
        let (kind, size) = (p.u8(0)?, usize::from(p.u8(1)?));
        say!(self, "\n\t  {name} Option (0x{kind:02x}), length {size}");
        if size < 2 {
            self.o.s(" (length bogus, should be >= 2)");
        } else if exact.is_some_and(|n| n != size) {
            say!(
                self,
                " (length bogus, should be = {})",
                exact.unwrap_or_default()
            );
        } else if size < least {
            say!(self, " (length bogus, should be >= {least})");
        } else {
            return Ok(Some(p.within(2, size - 2)));
        }
        Ok(None)
    }
    /// The bytes of an option: always for one without a layout, otherwise with `-vv`.
    fn option_bytes(&mut self, data: Part<'_>, known: bool) -> Done {
        if !known || self.opt.verbose > 1 {
            self.dump_under("\n\t    ", data, data.len);
        }
        data.need(data.len)
    }

    fn link_option(&mut self, p: Part<'_>) -> Done {
        let (kind, size) = (p.u8(0)?, usize::from(p.u8(1)?));
        let Some(name) = LINK.get(usize::from(kind)) else {
            say!(self, "\n\tunknown LCP option 0x{kind:02x}");
            return Ok(());
        };
        let (exact, least) = match kind {
            0 => (None, 6),
            1 | 17 | 23 => (Some(4), 0),
            2 | 5 => (Some(6), 0),
            3 | 4 => (None, 4),
            13 | 19 => (None, 3),
            _ => (None, 2),
        };
        let Some(data) = self.option_head(p, name, exact, least)? else {
            return Ok(());
        };
        let mut known = true;
        match kind {
            0 => {
                self.o.c(b':');
                self.vendor_name(data.u24(0)?);
            }
            1 | 17 => say!(self, ": {}", data.u16(0)?),
            2 | 5 => say!(self, ": 0x{:08x}", data.u32(0)?),
            3 => {
                let proof = data.u16(0)?;
                self.o.s(": ");
                match name_of(PROOFS, proof.into()) {
                    Some(name) => self.o.s(name),
                    None => say!(self, "Unknown Auth Proto (0x{proof:04x})"),
                }
                if proof == 0xc223 && size > 4 {
                    self.o.s(", ");
                    self.named(DIGESTS, data.u8(2)?, "Unknown Auth Alg %");
                }
            }
            4 => self.o.s(match data.u16(0)? {
                0xc025 => ": LQR",
                _ => ": unknown",
            }),
            7 | 8 | 18 => {}
            13 => {
                let way = data.u8(0)?;
                self.o.s(": Callback Operation ");
                self.named(CALLS, way, "Unknown");
                say!(self, " ({way})");
            }
            19 => {
                let class = data.u8(0)?;
                let exact = match class {
                    2 => 7,
                    3 => 9,
                    _ => size,
                };
                if size != exact {
                    say!(self, " (length bogus, should be = {exact})");
                    return Ok(());
                }
                self.o.s(": ");
                match class {
                    0 => self.o.s("Null"),
                    1 => self.o.s("Local"),
                    2 => {
                        self.o.s("IPv4 ");
                        self.ip4(data.array(1)?);
                    }
                    3 => {
                        self.o.s("MAC ");
                        self.o.colons(data.get(1, 6)?);
                    }
                    4 => self.o.s("Magic-Num-Block"),
                    5 => self.o.s("PSNDN"),
                    _ => say!(self, "Unknown class {class}"),
                }
            }
            23 => say!(self, ": 0x{:04x}", data.u16(0)?),
            _ => known = false,
        }
        self.option_bytes(data, known)
    }

    fn ip_option(&mut self, p: Part<'_>) -> Done {
        let kind = p.u8(0)?;
        let (exact, least) = match kind {
            1 => (Some(10), 0),
            2 => (None, 4),
            3 | 4 | 129..=132 => (Some(6), 0),
            _ => (None, 2),
        };
        let name = name_of(IP, kind.into()).unwrap_or("unknown");
        let Some(data) = self.option_head(p, name, exact, least)? else {
            return Ok(());
        };
        let mut known = true;
        match kind {
            1 => {
                self.o.s(": src ");
                self.ip4(data.array(0)?);
                self.o.s(", dst ");
                self.ip4(data.array(4)?);
            }
            2 => {
                let way = data.u16(0)?;
                self.o.s(": ");
                let ways = [(0x2d, "VJ-Comp"), (0x61, "IP Header Compression")];
                self.named(&ways, way, "Unknown");
                say!(self, " (0x{way:02x}):");
                match way {

                    0x61 if data.len >= 12 => {
                        say!(
                            self,
                            "\n\t    TCP Space {}, non-TCP Space {}, maxPeriod {}, maxTime {}, maxHdr {}",
                            data.u16(2)?,
                            data.u16(4)?,
                            data.u16(6)?,
                            data.u16(8)?,
                            data.u16(10)?
                        );
                        self.compressed_kinds(data.skip(12))?;
                    }
                    _ => {}
                }
            }
            3 | 4 | 129..=132 => {
                self.o.s(": ");
                self.ip4(data.array(0)?);
            }
            _ => known = false,
        }
        self.option_bytes(data, known)
    }
    fn compressed_kinds(&mut self, mut rest: Part<'_>) -> Done {
        if rest.len == 0 {
            return Ok(());
        }
        say!(self, "\n\t      Suboptions, length {}", rest.len);
        while rest.len >= 2 {
            let (kind, size) = (rest.u8(0)?, usize::from(rest.u8(1)?));
            if size < 2 || size > rest.len {
                break;
            }
            self.o.s("\n\t\t");
            let names = [(1, "RTP-Compression"), (2, "Enhanced RTP-Compression")];
            self.named(&names, kind, "Unknown");
            say!(self, " Suboption #{kind}, length {size}");
            rest = rest.skip(size);
        }
        Ok(())
    }

    fn ip6_option(&mut self, p: Part<'_>) -> Done {
        let known = p.u8(0)? == 1;
        let (name, exact) = match known {
            true => ("Interface-ID", Some(10)),
            false => ("unknown", None),
        };
        let Some(data) = self.option_head(p, name, exact, 2)? else {
            return Ok(());
        };
        if known {
            say!(
                self,
                ": {:04x}:{:04x}:{:04x}:{:04x}",
                data.u16(0)?,
                data.u16(2)?,
                data.u16(4)?,
                data.u16(6)?
            );
        }
        self.option_bytes(data, known)
    }

    fn compression_option(&mut self, p: Part<'_>) -> Done {
        let kind = p.u8(0)?;
        let least = match kind {
            21 => 3,
            24 | 26 => 4,
            _ => 2,
        };
        let name = name_of(COMPRESSION, kind.into()).unwrap_or("Unknown");
        let Some(data) = self.option_head(p, name, None, least)? else {
            return Ok(());
        };
        match kind {
            // RFC 1977.
            21 => {
                let byte = data.u8(0)?;
                say!(
                    self,
                    ": Version: {}, Dictionary Bits: {}",
                    byte >> 5,
                    byte & 31
                );
            }
            // RFC 1975.
            24 => {
                let byte = data.u8(0)?;
                say!(
                    self,
                    ": Features: {}, PxP: {}, History: {}, #CTX-ID: {}",
                    byte >> 6,
                    if byte & 0x20 != 0 {
                        "Enabled"
                    } else {
                        "Disabled"
                    },
                    byte & 31,
                    data.u8(1)?
                );
            }
            // RFC 1979: the logarithm of the window less eight.
            26 => {
                let (first, second) = (data.u8(0)?, data.u8(1)?);
                let window = 1u32 << (first >> 4);
                say!(self, ": Window: ");
                match window {
                    4.. => say!(self, "{}K", window / 4),
                    _ => say!(self, "{}", window * 256),
                }
                self.o.s(", Method: ");
                self.named(&[(8, "zlib")], first & 15, "unknown");
                say!(
                    self,
                    " (0x{:x}), MBZ: {}, CHK: {}",
                    first & 15,
                    second >> 2,
                    second & 3
                );
            }
            _ => return self.option_bytes(data, false),
        }
        self.option_bytes(data, true)
    }

    fn bandwidth_option(&mut self, p: Part<'_>) -> Done {
        let known = p.u8(0)? == 1;
        let (name, exact) = match known {
            true => ("Favored-Peer", Some(6)),
            false => ("Unknown", None),
        };
        let Some(data) = self.option_head(p, name, exact, 2)? else {
            return Ok(());
        };
        if known {
            say!(self, ": Magic-Num 0x{:08x}", data.u32(0)?);
        }
        self.option_bytes(data, known)
    }
}
