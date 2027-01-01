//! What talks of services: SOME/IP of cars (AUTOSAR, "SOME/IP Protocol Specification"), and the Network Service Header
//! (RFC 8300) with the Generic Protocol Extension of VXLAN around it (draft-ietf-nvo3-vxlan-gpe).
use super::*;

const MESSAGES: &[(u32, &str)] = &[
    (0x00, "REQUEST"),
    (0x01, "REQUEST_NO_RETURN"),
    (0x02, "NOTIFICATION"),
    (0x80, "RESPONSE"),
    (0x81, "ERROR"),
    (0x20, "TP_REQUEST"),
    (0x21, "TP_REQUEST_NO_RETURN"),
    (0x22, "TP_NOTIFICATION"),
    (0xa0, "TP_RESPONSE"),
    (0xa1, "TP_ERROR"),
];
const RESULTS: &[(u32, &str)] = &[
    (0, "E_OK"),
    (1, "E_NOT_OK"),
    (2, "E_UNKNOWN_SERVICE"),
    (3, "E_UNKNOWN_METHOD"),
    (4, "E_NOT_READY"),
    (5, "E_NOT_REACHABLE"),
    (6, "E_TIMEOUT"),
    (7, "E_WRONG_PROTOCOL_VERSION"),
    (8, "E_WRONG_INTERFACE_VERSION"),
    (9, "E_MALFORMED_MESSAGE"),
    (10, "E_WRONG_MESSAGE_TYPE"),
    (11, "E_E2E_REPEATED"),
];
const NEXT: &[(u32, &str)] = &[
    (1, "IPv4"),
    (2, "IPv6"),
    (3, "Ethernet"),
    (4, "NSH"),
    (5, "MPLS"),
];

impl Show {
    pub(super) fn someip(&mut self, p: Part<'_>) -> Done {
        self.proto = "someip";
        self.o.s("SOMEIP");
        if p.len < 16 {
            return self.invalid();
        }
        p.need(16)?;
        let called = p.u16(2)?;
        say!(self, ", service {}, ", p.u16(0)?);
        self.o.s(if called & 0x8000 == 0 { "method" } else { "event" });
        say!(self, " {}, len {}", called & 0x7fff, p.u32(4)?);
        say!(self, ", client {}, session {}", p.u16(8)?, p.u16(10)?);
        say!(self, ", pver {}, iver {}", p.u8(12)?, p.u8(13)?);
        self.o.s(", msgtype ");
        self.named(MESSAGES, p.u8(14)?, "Unknown");
        self.o.s(", retcode ");
        self.named(RESULTS, p.u8(15)?, "Unknown");
        // What it carries is a matter of the two sides.
        self.o.c(b'\n');
        Ok(())
    }

    pub(super) fn vxlan_gpe(&mut self, p: Part<'_>) -> Done {
        self.proto = "vxlan_gpe";
        self.o.s("VXLAN-GPE, ");
        if p.len < 8 {
            say!(self, " (len {} < 8)", p.len);
            return self.invalid();
        }
        p.need(8)?;
        self.o.s("flags [");
        self.letters_or_none(p.u8(0)?, &[(8, b'I'), (4, b'P'), (2, b'B'), (1, b'O')]);
        say!(self, "], vni {}", p.u24(4)?);
        self.next_line();
        self.carried(p.u8(3)?, p.skip(8), true)
    }
    fn nsh(&mut self, p: Part<'_>) -> Done {
        self.proto = "nsh";
        self.o.s("NSH, ");
        if p.len < 8 {
            say!(self, " (len {} < 8)", p.len);
            return self.invalid();
        }
        p.need(8)?;
        let (first, second) = (p.u16(0)?, p.u8(1)?);
        let (version, next) = (first >> 14, p.u8(3)?);
        let verbose = self.opt.verbose;
        if verbose > 1 {
            say!(self, "ver {version}, ");
        }
        if version != 0 {
            return Ok(());
        }
        self.o.s("flags [");
        self.letters_or_none((first >> 13) as u8 & 1, &[(1, b'O')]);
        self.o.s("], ");
        // The words of the whole header, two of which are there always.
        let words = usize::from(second & 63);
        if verbose > 2 {
            say!(self, "TTL {}, length {words}, md type 0x{:02x}, ", first >> 6 & 63, p.u8(2)?);
        }
        if verbose > 1 {
            self.o.s("next-protocol ");
            self.named(NEXT, next, "unknown");
            self.o.s(", ");
        }
        if words < 2 || 4 * words > p.len {
            say!(self, " (too many headers for packet length {})", p.len);
            return self.invalid();
        }
        say!(self, "service-path-id 0x{:06x}, service-index 0x{:x}", p.u24(4)?, p.u8(7)?);
        self.next_line();
        self.carried(next, p.skip(4 * words), false)
    }
    /// What comes next stands in the same line, unless there is more to say about it.
    fn next_line(&mut self) {
        self.o.s(if self.opt.verbose > 0 { "\n    " } else { ": " });
    }
    fn letters_or_none(&mut self, flags: u8, names: &[(u8, u8)]) {
        let before = self.o.0.len();
        self.letters(flags, names);
        if self.o.0.len() == before {
            self.o.s("none");
        }
    }
    fn carried(&mut self, next: u8, p: Part<'_>, outer: bool) -> Done {
        match next {
            1 => self.ipv4(p),
            2 => self.ipv6(p),
            3 => self.ethernet(p).map(|_| ()),
            4 if outer => self.nsh(p),
            _ => {
                self.o.s("ERROR: unknown-next-protocol");
                if outer { self.invalid() } else { Ok(()) }
            }
        }
    }
}
