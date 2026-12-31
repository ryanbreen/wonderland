//! SCTP (RFC 9260), with what RFC 3758 and 6525 add, and the messages of M3UA (RFC 4666) in it.
use super::{ip::Hosts, *};

const CHUNKS: &[(u32, &str)] = &[
    (0, "DATA"),
    (1, "INIT"),
    (2, "INIT ACK"),
    (3, "SACK"),
    (4, "HB REQ"),
    (5, "HB ACK"),
    (6, "ABORT"),
    (7, "SHUTDOWN"),
    (8, "SHUTDOWN ACK"),
    (9, "OP ERR"),
    (10, "COOKIE ECHO"),
    (11, "COOKIE ACK"),
    (12, "ECN ECHO"),
    (13, "ECN CWR"),
    (14, "SHUTDOWN COMPLETE"),
    (0xc0, "FOR CUM TSN"),
    (0xc1, "REL CTRL"),
    (0xc2, "REL CTRL ACK"),
];
/// Who the data is for, from the registry of payload protocol identifiers.
const PAYLOADS: [&str; 28] = [
    "", "ISDN Q.921", "M2UA", "M3UA", "SUA", "M2PA", "V5.2", "H.248", "BICC", "TALI", "DUA",
    "ASAP", "ENRP", "H.323", "Q.IPC", "SIMCO", "DDPSC", "DDPSSC", "S1AP", "RUA", "HNBAP",
    "ForCES HP", "ForCES MP", "ForCES LP", "SBc-AP", "NBAP", "", "X2AP",
];

const TRANSPORT: &[(u32, &str)] = &[
    (0, "Management Error"),
    (1, "Management Notify"),
    (0x101, "Transfer Data"),
    (0x201, "SS7 Destination Unavailable"),
    (0x202, "SS7 Destination Available"),
    (0x203, "SS7 Destination State Audit"),
    (0x204, "SS7 Signalling Congestion"),
    (0x205, "SS7 Destination User Part Unavailable"),
    (0x206, "SS7 Destination Restricted"),
    (0x301, "ASP Up"),
    (0x302, "ASP Down"),
    (0x303, "ASP Heartbeat"),
    (0x304, "ASP Up Acknowledgement"),
    (0x305, "ASP Down Acknowledgement"),
    (0x306, "ASP Heartbeat Acknowledgement"),
    (0x401, "ASP Active"),
    (0x402, "ASP Inactive"),
    (0x403, "ASP Active Acknowledgement"),
    (0x404, "ASP Inactive Acknowledgement"),
    (0x901, "Routing Key Management Registration Request"),
    (0x902, "Routing Key Management Registration Response"),
    (0x903, "Routing Key Management Deregistration Request"),
    (0x904, "Routing Key Management Deregistration Response"),
];
const PARAMETERS: &[(u32, &str)] = &[
    (0x004, "INFO String"),
    (0x006, "Routing Context"),
    (0x007, "Diagnostic Info"),
    (0x009, "Heartbeat Data"),
    (0x00b, "Traffic Mode Type"),
    (0x00c, "Error Code"),
    (0x00d, "Status"),
    (0x011, "ASP Identifier"),
    (0x012, "Affected Point Code"),
    (0x013, "Correlation ID"),
    (0x200, "Network Appearance"),
    (0x204, "User/Cause"),
    (0x205, "Congestion Indications"),
    (0x206, "Concerned Destination"),
    (0x207, "Routing Key"),
    (0x208, "Registration Result"),
    (0x209, "Deregistration Result"),
    (0x20a, "Local Routing Key Identifier"),
    (0x20b, "Destination Point Code"),
    (0x20c, "Service Indicators"),
    (0x20e, "Originating Point Code List"),
    (0x210, "Protocol Data"),
    (0x212, "Registration Status"),
    (0x213, "Deregistration Status"),
];

impl Show {
    pub(super) fn sctp(&mut self, p: Part<'_>, h: &Hosts, shown: bool) -> Done {
        self.proto = "sctp";
        if p.len < 12 {
            say!(self, "truncated-sctp - {} bytes missing!", 12 - p.len);
            return Ok(());
        }
        let (from, to) = (p.u16(0)?, p.u16(2)?);
        if shown {
            say!(self, "{from} > {to}: sctp");
        } else {
            self.ports(h, true, from, to);
            self.o.s("sctp");
        }
        p.need(12)?;
        let mut rest = p.skip(12);
        let mut number = 0;
        while rest.len > 0 {
            number += 1;
            if rest.len >= 4 {
                rest.need(4)?;
            }
            if self.opt.verbose > 1 {
                say!(self, "\n\t{number}) ");
            } else if number > 1 {
                say!(self, ", ({number}) ");
            } else {
                say!(self, " ({number}) ");
            }
            if rest.len < 4 {
                self.o.s("[chunk descriptor cut off at end of packet]");
                return Ok(());
            }
            let (kind, size) = (rest.u8(0)?, rest.size(2)?);
            if size < 4 {
                say!(
                    self,
                    "[Bad chunk length {size}, < size of chunk descriptor]"
                );
                return Ok(());
            }
            if size > rest.len {
                say!(
                    self,
                    "[Bad chunk length {size}, > remaining data in packet]"
                );
                return Ok(());
            }
            self.o.c(b'[');
            self.named(CHUNKS, kind, "Unknown chunk type: 0x%x");
            self.o.s("] ");
            let flags = rest.u8(1)?;
            if self.sctp_chunk(kind, flags, rest.slice(4, size - 4))? {
                return Ok(());
            }
            // The zeros that fill up the last word do not count in the length.
            let size = size.next_multiple_of(4).min(rest.len);
            rest.need(size)?;
            rest = rest.skip(size);
        }
        Ok(())
    }

    /// `true`: it makes no sense, nor does what follows.
    fn sctp_chunk(&mut self, kind: u8, flags: u8, p: Part<'_>) -> Done<bool> {
        match kind {
            0 => {
                let mut any = false;
                for (bit, name) in [(4, "(U)"), (2, "(B)"), (1, "(E)")] {
                    if flags & bit != 0 {
                        self.o.s(name);
                        any = true;
                    }
                }
                if any {
                    self.o.c(b' ');
                }
                if p.len < 12 {
                    say!(self, "bogus chunk length {}]", p.len + 4);
                    return Ok(true);
                }
                let kind = p.u32(8)?;
                say!(
                    self,
                    "[TSN: {}] [SID: {}] [SSEQ {}] [PPID ",
                    p.u32(0)?,
                    p.u16(4)?,
                    p.u16(6)?
                );
                match PAYLOADS.get(kind as usize) {
                    Some(name) if !name.is_empty() => self.o.s(name),
                    _ => say!(self, "0x{kind:x}"),
                }
                self.o.s("] ");
                let data = p.skip(12);
                if data.len == 0 {
                    say!(self, "bogus chunk length {}]", p.len + 4);
                    return Ok(true);
                }
                if self.opt.verbose > 1 {
                    if kind == 3 {
                        self.m3ua(data)?;
                        self.proto = "sctp";
                    } else {
                        self.o.s("[Payload:");
                        self.hex_ascii("\n\t", data.d, 0);
                        self.o.c(b']');
                    }
                }
            }
            1 | 2 => {
                if p.len < 16 {
                    say!(self, "bogus chunk length {}]", p.len + 4);
                    return Ok(true);
                }
                say!(
                    self,
                    "[init tag: {}] [rwnd: {}] [OS: {}] [MIS: {}] [init TSN: {}] ",
                    p.u32(0)?,
                    p.u32(4)?,
                    p.u16(8)?,
                    p.u16(10)?,
                    p.u32(12)?
                );
            }
            3 => {
                if p.len < 12 {
                    say!(self, "bogus chunk length {}]", p.len + 4);
                    return Ok(true);
                }
                let first = p.u32(0)?;
                let (gaps, twice) = (p.size(8)?, p.size(10)?);
                say!(
                    self,
                    "[cum ack {first}] [a_rwnd {}] [#gap acks {gaps}] [#dup tsns {twice}] ",
                    p.u32(4)?
                );
                let mut at = 12;
                for i in 1..=gaps {
                    if at + 4 > p.len {
                        return Ok(true);
                    }
                    let (start, end) = (p.u16(at)?, p.u16(at + 2)?);
                    say!(
                        self,
                        "\n\t\t[gap ack block #{i}: start = {}, end = {}] ",
                        first.wrapping_add(u32::from(start)),
                        first.wrapping_add(u32::from(end))
                    );
                    at += 4;
                }
                for i in 1..=twice {
                    if at + 4 > p.len {
                        return Ok(true);
                    }
                    say!(self, "\n\t\t[dup TSN #{i}: {}] ", p.u32(at)?);
                    at += 4;
                }
            }
            _ => {}
        }
        Ok(false)
    }

    fn m3ua(&mut self, p: Part<'_>) -> Done {
        self.proto = "m3ua";
        if p.len < 8 {
            return self.invalid();
        }
        p.need(8)?;
        if p.u8(0)? != 1 {
            return self.invalid();
        }
        let (class, kind) = (u32::from(p.u8(2)?), p.u8(3)?);
        self.o.s("\n\t\t");
        match name_of(TRANSPORT, class << 8 | u32::from(kind)) {
            Some(name) => self.o.s(name),
            None => {
                self.o.s(match class {
                    0 => "Management",
                    1 => "Transfer",
                    2 => "SS7",
                    3 | 4 => "ASP",
                    9 => "Routing Key Management",
                    _ => {
                        say!(self, "Unknown message class {class}");
                        return Ok(());
                    }
                });
                say!(self, " Unknown (0x{kind:02x})");
            }
        }
        self.o.s(" Message");
        let size = p.u32(4)? as usize;
        if size != p.len.next_multiple_of(4) && size != p.len {
            say!(
                self,
                "\n\t\t\t@@@@@@ Corrupted length {size} of message @@@@@@"
            );
            return Ok(());
        }
        let mut rest = p.skip(8);
        while rest.len > 0 {
            if rest.len < 4 {
                return self.invalid();
            }
            let (kind, size) = (rest.u16(0)?, rest.size(2)?);
            self.o.s("\n\t\t\t");
            self.named(PARAMETERS, kind, "Unknown Parameter");
            if name_of(PARAMETERS, u32::from(kind)).is_none() {
                say!(self, " (0x{kind:04x})");
            }
            self.o.s(": ");
            if size < 4 || size > rest.len {
                return self.invalid();
            }
            if matches!(kind, 0x006 | 0x200) {
                if size < 8 {
                    return self.invalid();
                }
                say!(self, "0x{:08x}", rest.u32(4)?);
            } else {
                say!(self, "(length {size})");
            }
            rest = rest.skip(size.next_multiple_of(4));
        }
        Ok(())
    }
}
