//! Babel (RFC 8966), its messages for authentication (RFC 7298 and RFC 8967), and the messages that an early draft of
//! source-specific routing had (draft-boutier-babel-source-specific-00).
use super::*;

/// The names of the messages, by their number: short, and long.
const KINDS: [(&str, &str); 20] = [
    ("pad1", "Pad 1"),
    ("padN", "Pad"),
    ("ack-req", "Acknowledgment Request "),
    ("ack", "Acknowledgment "),
    ("hello", "Hello "),
    ("ihu", "IHU "),
    ("router-id", "Router Id"),
    ("nh", "Next Hop"),
    ("update", "Update"),
    ("route-request", "Route Request "),
    ("seqno-request", "Seqno Request "),
    ("tspc", "TS/PC "),
    ("hmac", "HMAC "),
    ("ss-update", "SS-Update"),
    ("ss-request", "SS-Request "),
    ("ss-mh-request", "SS-MH-Request "),
    ("mac", "MAC"),
    ("pc", "PC"),
    ("challenge_request", "Challenge Request"),
    ("challenge_reply", "Challenge Reply"),
];

/// The prefixes that the next updates may leave out the start of.
#[derive(Default)]
struct Before {
    four: [u8; 16],
    six: [u8; 16],
}

/// An address or a prefix.
struct Prefix {
    kind: u8,
    bits: u8,
    address: [u8; 16],
}

/// `None`: the message contradicts itself.
type Checked<T> = Done<Option<T>>;

impl Prefix {
    /// The prefix of `bits` bits at the start of `p`, of which `omitted` bytes are those of `before`, and the bytes
    /// that it takes.
    fn read(kind: u8, bits: u8, omitted: u8, before: Option<&Before>, p: Part<'_>) -> Checked<(Self, usize)> {
        let (offset, most) = match kind {
            0 => (0, 0),
            1 => (12, 4),
            2 => (0, 16),
            3 => (8, 8),
            _ => return Ok(None),
        };
        // A link-local prefix is written without its first 8 bytes.
        let whole = usize::from(bits).div_ceil(8);
        let (size, start) = if kind == 3 {
            (whole.saturating_sub(8), 0)
        } else {
            (whole, usize::from(omitted).min(whole))
        };
        if bits > 128 || (kind == 1 && bits > 32) || usize::from(omitted) > most || size > most {
            return Ok(None);
        }
        let mut address = [0; 16];
        match (kind, before) {
            (3, _) => address[..2].copy_from_slice(&[0xfe, 0x80]),
            (_, None) if start > 0 => return Ok(None),
            (1, Some(before)) => address[12..12 + start].copy_from_slice(&before.four[12..12 + start]),
            (_, Some(before)) => address[..start].copy_from_slice(&before.six[..start]),
            _ => {}
        }
        if p.len < size - start {
            return Ok(None);
        }
        let there = p.get(0, size - start)?;
        address[offset + start..offset + size].copy_from_slice(there);
        Ok(Some((Self { kind, bits, address }, size - start)))
    }
}

impl Show {
    pub(super) fn babel(&mut self, p: Part<'_>) -> Done {
        self.proto = "babel";
        self.o.s("babel");
        p.need(4)?;
        if p.u8(0)? != 42 {
            self.o.s(" invalid header");
            return Ok(());
        }
        let version = p.u8(1)?;
        if version != 2 {
            say!(self, " {version} unknown version");
            return Ok(());
        }
        let size = p.size(2)?;
        say!(self, " 2 ({size})");
        if size > p.len - 4 {
            return self.invalid_in(p);
        }
        let mut before = Before::default();
        if !self.babel_messages(p.slice(4, size), &mut before)? {
            return self.invalid_in(p);
        }
        // What is behind the body is not signed (RFC 8967, section 4.2).
        let behind = p.skip(4 + size);
        if behind.len > 0 {
            self.o.s(if self.opt.verbose > 0 { "\n\t----" } else { " |" });
            if !self.babel_messages(behind, &mut before)? {
                return self.invalid_in(p);
            }
        }
        Ok(())
    }

    /// `false`: a message contradicts itself.
    fn babel_messages(&mut self, mut p: Part<'_>, before: &mut Before) -> Done<bool> {
        let loud = self.opt.verbose > 0;
        while p.len > 0 {
            let kind = p.u8(0)?;
            let name = KINDS.get(usize::from(kind));
            if kind == 0 {
                self.o.s(if loud { "\n\tPad 1" } else { " pad1" });
                p = p.skip(1);
                continue;
            }
            if p.len < 2 {
                return Ok(false);
            }
            let size = usize::from(p.u8(1)?);
            if 2 + size > p.len {
                return Ok(false);
            }
            let body = p.slice(2, size);
            if loud {
                self.o.s("\n\t");
                match name {
                    Some((_, long)) => self.o.s(long),
                    None => say!(self, "Unknown message type {kind}"),
                }
                if !self.babel_message(kind, body, before)? {
                    return Ok(false);
                }
            } else {
                self.o.c(b' ');
                self.o.s(name.map_or("unknown", |(short, _)| short));
                if kind == 8 {
                    if size < 10 {
                        return Ok(false);
                    }
                    let flags = body.u8(1)?;
                    if flags & 0x80 != 0 {
                        self.o.s("/prefix");
                    }
                    if flags & 0x40 != 0 {
                        self.o.s("/id");
                    }
                }
            }
            p = p.skip(2 + size);
        }
        Ok(true)
    }

    /// `false`: the message contradicts itself.
    fn babel_message(&mut self, kind: u8, p: Part<'_>, before: &mut Before) -> Done<bool> {
        // The bytes that each kind has at least.
        let least = [0, 0, 6, 2, 6, 6, 10, 2, 10, 2, 14, 6, 18, 10, 3, 14, 0, 4, 0, 0];
        if least.get(usize::from(kind)).is_some_and(|least| p.len < *least) {
            return Ok(false);
        }
        match kind {
            1 => say!(self, " {}", p.len + 2),
            2 => {
                say!(self, "{:04x} ", p.u16(2)?);
                self.hundredths(p.u16(4)?);
            }
            3 => say!(self, "{:04x}", p.u16(0)?),
            4 => {
                let unicast = p.u16(0)? & 0x8000 != 0;
                say!(self, "{}seqno {} interval ", if unicast { "(Unicast) " } else { "" }, p.u16(2)?);
                self.hundredths(p.u16(4)?);
                return self.babel_parts(p.skip(6), kind);
            }
            5 => {
                let ae = p.u8(0)?;
                let bits = match ae {
                    0 => 0,
                    1 => 32,
                    _ => 128,
                };
                let Some((address, size)) = Prefix::read(ae, bits, 0, None, p.skip(6))? else {
                    return Ok(false);
                };
                self.babel_address(&address);
                say!(self, " rxcost {} interval ", p.u16(2)?);
                self.hundredths(p.u16(4)?);
                return self.babel_parts(p.skip(6 + size), kind);
            }
            6 => {
                let id = p.array(2)?;
                self.o.c(b' ');
                self.babel_id(id);
            }
            7 => {
                let ae = p.u8(0)?;
                if ae == 0 {
                    self.o.s(" invalid AE 0");
                    return Ok(true);
                }
                let Some((hop, _)) = Prefix::read(ae, if ae == 1 { 32 } else { 128 }, 0, None, p.skip(2))? else {
                    return Ok(false);
                };
                self.o.c(b' ');
                self.babel_address(&hop);
            }
            8 => {
                let (ae, flags, bits, omitted) = (p.u8(0)?, p.u8(1)?, p.u8(2)?, p.u8(3)?);
                let Some((prefix, size)) = Prefix::read(ae, bits, omitted, Some(before), p.skip(10))? else {
                    return Ok(false);
                };
                if flags & 0x80 != 0 {
                    self.o.s("/prefix");
                    if ae == 1 {
                        before.four = prefix.address;
                    } else {
                        before.six = prefix.address;
                    }
                }
                if flags & 0x40 != 0 {
                    self.o.s("/id");
                }
                self.o.c(b' ');
                self.babel_prefix(&prefix);
                self.babel_route(p.skip(4))?;
                return self.babel_parts(p.skip(10 + size), kind);
            }
            9 => {
                let Some((prefix, _)) = Prefix::read(p.u8(0)?, p.u8(1)?, 0, None, p.skip(2))? else {
                    return Ok(false);
                };
                self.o.s("for ");
                self.babel_prefix(&prefix);
            }
            10 => {
                let Some((prefix, _)) = Prefix::read(p.u8(0)?, p.u8(1)?, 0, None, p.skip(14))? else {
                    return Ok(false);
                };
                say!(self, "({} hops) for ", p.u8(4)?);
                self.babel_prefix(&prefix);
                say!(self, " seqno {} id ", p.u16(2)?);
                self.babel_id(p.array(6)?);
            }
            11 => say!(self, "timestamp {} packetcounter {}", p.u32(2)?, p.u16(0)?),
            12 => {
                let digest = p.get(2, p.len - 2)?;
                say!(self, "key-id {} digest-{} ", p.u16(0)?, digest.len());
                for &byte in digest {
                    self.o.hex2(byte);
                }
            }
            13 => {
                let (ae, omitted) = (p.u8(0)?, p.u8(3)?);
                let Some((prefix, size)) = Prefix::read(ae, p.u8(2)?, omitted, Some(before), p.skip(10))? else {
                    return Ok(false);
                };
                let Some((source, size2)) = Prefix::read(ae, p.u8(1)?, 0, None, p.skip(10 + size))? else {
                    return Ok(false);
                };
                self.o.c(b' ');
                self.babel_prefix(&prefix);
                self.o.s(" from ");
                self.babel_prefix(&source);
                self.babel_route(p.skip(4))?;
                return self.babel_parts(p.skip(10 + size + size2), kind);
            }
            14 | 15 => {
                let ae = p.u8(0)?;
                let (at, bits) = if kind == 14 { (3, p.u8(2)?) } else { (14, p.u8(5)?) };
                let Some((prefix, size)) = Prefix::read(ae, p.u8(1)?, 0, None, p.skip(at))? else {
                    return Ok(false);
                };
                let Some((source, _)) = Prefix::read(ae, bits, 0, None, p.skip(at + size))? else {
                    return Ok(false);
                };
                if kind == 15 {
                    say!(self, "({} hops) ", p.u8(4)?);
                }
                self.o.s("for (");
                self.babel_prefix(&prefix);
                self.o.s(", ");
                self.babel_prefix(&source);
                self.o.c(b')');
                if kind == 15 {
                    say!(self, " seqno {} id ", p.u16(2)?);
                    self.babel_id(p.array(6)?);
                }
            }
            16 | 18 | 19 => say!(self, " len {}", p.len),
            17 => say!(self, " value {} index len {}", p.u32(0)?, p.len - 4),
            _ => {}
        }
        Ok(true)
    }

    /// The end of an update, from its interval on.
    fn babel_route(&mut self, p: Part<'_>) -> Done {
        say!(self, " metric {} seqno {} interval ", p.u16(4)?, p.u16(2)?);
        self.hundredths(p.u16(0)?);
        Ok(())
    }

    /// The parts behind the fields of a message, which is a hello, an answer to one, or an update.
    fn babel_parts(&mut self, mut p: Part<'_>, message: u8) -> Done<bool> {
        while p.len > 0 {
            let kind = p.u8(0)?;
            if kind == 0 {
                self.o.s(" sub-pad1");
                p = p.skip(1);
                continue;
            }
            if p.len < 2 {
                return Ok(false);
            }
            let size = usize::from(p.u8(1)?);
            if 2 + size > p.len {
                return Ok(false);
            }
            let body = p.slice(2, size);
            body.need(size)?;
            if kind & 0x80 != 0 {
                self.o.s(" (M)");
            }
            match kind {
                1 => self.o.s(" sub-padn"),
                // Channels, the last hop first.
                2 => {
                    self.o.s(" sub-diversity");
                    if size == 0 {
                        self.o.s(" empty");
                    }
                    for (i, channel) in body.d.iter().enumerate() {
                        say!(self, "{}{channel}", if i == 0 { ' ' } else { '-' });
                    }
                    if matches!(message, 4 | 5) && size > 0 {
                        self.o.s(" (bogus)");
                    }
                }
                // Microseconds: one time in a hello, and two in the answer to it.
                3 => {
                    self.o.s(" sub-timestamp");
                    let times = match message {
                        4 => 1,
                        5 => 2,
                        _ => 0,
                    };
                    if times == 0 {
                        self.o.s(" (bogus)");
                    }
                    if size < 4 * times {
                        return Ok(false);
                    }
                    for at in (0..4 * times).step_by(4) {
                        let time = body.u32(at)?;
                        let before = if at == 0 { ' ' } else { '|' };
                        say!(self, "{before}{}.{:06}s", time / 1_000_000, time % 1_000_000);
                    }
                }
                _ => say!(self, " sub-unknown-0x{kind:02x}"),
            }
            p = p.skip(2 + size);
        }
        Ok(true)
    }

    fn hundredths(&mut self, time: u16) {
        if time == 0xffff {
            self.o.s("infinity");
        } else {
            say!(self, "{}.{:02}s", time / 100, time % 100);
        }
    }
    fn babel_id(&mut self, id: [u8; 8]) {
        for (i, &byte) in id.iter().enumerate() {
            if i > 0 {
                self.o.c(b':');
            }
            self.o.hex2(byte);
        }
    }
    fn babel_address(&mut self, prefix: &Prefix) {
        match prefix.kind {
            0 => self.o.s("any"),
            1 => {
                let mut four = [0; 4];
                four.copy_from_slice(&prefix.address[12..]);
                self.ip4(four);
            }
            _ => self.ip6(prefix.address),
        }
    }
    fn babel_prefix(&mut self, prefix: &Prefix) {
        self.babel_address(prefix);
        if prefix.kind != 0 {
            say!(self, "/{}", prefix.bits);
        }
    }
}
