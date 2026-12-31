//! DCCP (RFC 4340).
use super::{
    ip::{corrected, Hosts},
    *,
};

const KINDS: [&str; 10] = [
    "DCCP-Request",
    "DCCP-Response",
    "DCCP-Data",
    "DCCP-Ack",
    "DCCP-DataAck",
    "DCCP-CloseReq",
    "DCCP-Close",
    "DCCP-Reset",
    "DCCP-Sync",
    "DCCP-SyncAck",
];
const RESETS: [&str; 12] = [
    "unspecified",
    "closed",
    "aborted",
    "no_connection",
    "packet_error",
    "option_error",
    "mandatory_error",
    "connection_refused",
    "bad_service_code",
    "too_busy",
    "bad_init_cookie",
    "aggression_penalty",
];
const OPTIONS: &[(u32, &str)] = &[
    (0, "nop"),
    (1, "mandatory"),
    (2, "slowreceiver"),
    (32, "change_l"),
    (33, "confirm_l"),
    (34, "change_r"),
    (35, "confirm_r"),
    (36, "initcookie"),
    (37, "ndp_count"),
    (38, "ack_vector0"),
    (39, "ack_vector1"),
    (40, "data_dropped"),
    (41, "timestamp"),
    (42, "timestamp_echo"),
    (43, "elapsed_time"),
    (44, "data_checksum"),
];
const FEATURES: [&str; 10] = [
    "reserved",
    "ccid",
    "allow_short_seqno",
    "sequence_window",
    "ecn_incapable",
    "ack_ratio",
    "send_ack_vector",
    "send_ndp_count",
    "minimum checksum coverage",
    "check data checksum",
];

/// A number of 48 bits, or of 24.
fn number(p: Part<'_>, at: usize, long: bool) -> Done<u64> {
    let low = u64::from(p.u24(at + if long { 5 } else { 1 })?);
    Ok(match long {
        true => u64::from(p.u24(at + 2)?) << 24 | low,
        false => low,
    })
}

impl Show {
    pub(super) fn dccp(&mut self, p: Part<'_>, h: &Hosts, shown: bool) -> Done {
        self.proto = "dccp";
        p.need(9)?;
        let kind = p.u8(8)?;
        let long = kind & 1 == 1;
        let fixed = if long { 16 } else { 12 };
        p.need(fixed)?;
        if p.len < fixed {
            return Err(Cut);
        }
        let (from, to) = (p.u16(0)?, p.u16(2)?);
        if shown {
            say!(self, "{from} > {to}: ");
        } else {
            self.ports(h, true, from, to);
        }
        let head = p.size(4)? >> 8;
        let head = head * 4;
        self.o.s("DCCP ");
        if self.opt.quiet {
            if head > p.len {
                say!(self, "[bad hdr length {head} - too long, > {}]", p.len);
            } else {
                say!(self, "{}", p.len - head);
            }
            return Ok(());
        }
        if self.opt.verbose > 0 {
            let cover = p.u8(5)?;
            say!(self, "(CCVal {}, CsCov {}", cover >> 4, cover & 15);
            // The sum is of the header, and of so many words of the data less one.
            let summed = match cover & 15 {
                0 => p.len,
                n => p.len.min(head + usize::from(n - 1) * 4),
            };
            if !self.opt.no_sums && !h.fragment && p.d.len() >= p.len {
                let there = p.u16(6)?;
                let part = Part {
                    d: &p.d[..summed],
                    len: summed,
                };
                let left = h.sum(33, part, p.len);
                say!(self, ", cksum 0x{there:04x} ");
                if left == 0 {
                    self.o.s("(correct)");
                } else {
                    say!(self, "(incorrect -> 0x{:04x})", corrected(there, left));
                }
            }
            self.o.s(") ");
        }
        let kind = kind >> 1 & 15;
        match KINDS.get(usize::from(kind)) {
            Some(name) => self.o.s(name),
            None => say!(self, "unknown-type-{kind}"),
        }
        self.o.c(b' ');
        // The number that is answered stands behind the fixed part, except where none is.
        let mut options = fixed;
        let answered = !matches!(kind, 0 | 2);
        if answered && kind < 10 {
            options += if long { 8 } else { 4 };
        }
        match kind {
            0 | 1 => {
                say!(self, "(service={}) ", p.u32(options)?);
                options += 4;
            }
            7 => {
                let code = usize::from(p.u8(options)?);
                let name = RESETS.get(code).unwrap_or(&"invalid");
                say!(self, "(code={name}) ");
                options += 4;
            }
            _ => {}
        }
        if answered {
            say!(self, "(ack={}) ", number(p, fixed, long)?);
        }
        if self.opt.verbose < 2 {
            return Ok(());
        }
        let seq = number(p, 8, long)?;
        say!(self, "seq {seq}");
        if head <= options {
            return Ok(());
        }
        self.o.s(" <");
        let mut rest = p.limit(head).skip(options);
        // A length past the end of the packet is no length.
        rest.len = head - options;
        loop {
            let size = self.dccp_option(rest)?;
            if size == 0 || size >= rest.len {
                break;
            }
            rest = rest.skip(size);
            self.o.s(", ");
        }
        self.o.c(b'>');
        Ok(())
    }

    /// Its size, or 0 when nothing behind it makes sense.
    fn dccp_option(&mut self, p: Part<'_>) -> Done<usize> {
        let kind = p.u8(0)?;
        if kind >= 128 {
            say!(self, "CCID option {kind}");
        } else {
            self.named(OPTIONS, kind, "Option %");
        }
        if kind < 32 {
            return Ok(1);
        }
        if p.len < 2 {
            return Err(Cut);
        }
        let size = usize::from(p.u8(1)?);
        if size < if kind < 36 { 3 } else { 2 } {
            self.o.s(" optlen too short");
            return Ok(if size == 2 { 2 } else { 0 });
        }
        if size > p.len {
            self.o.s(" optlen goes past header length");
            return Ok(0);
        }
        let data = p.get(2, size - 2)?;
        let long = |at: usize| p.u32(at);
        match kind {
            32..=35 => {
                if let Some(name) = FEATURES.get(usize::from(data[0])) {
                    say!(self, " {name}");
                    for byte in &data[1..] {
                        say!(self, " {byte}");
                    }
                }
            }
            37 => {
                for byte in data {
                    say!(self, " {byte}");
                }
            }
            36 | 38 | 39 | 40 if !data.is_empty() => {
                self.o.s(" 0x");
                self.o.hexes(data);
            }
            41 if size == 6 => say!(self, " {}", long(2)?),
            41 => self.o.s(" [optlen != 6]"),
            42 => match size {
                6 => say!(self, " {}", long(2)?),
                8 => say!(self, " {} (elapsed time {})", long(2)?, p.u16(6)?),
                10 => say!(self, " {} (elapsed time {})", long(2)?, long(6)?),
                _ => self.o.s(" [optlen != 6 or 8 or 10]"),
            },
            43 => match size {
                4 => say!(self, " {}", p.u16(2)?),
                6 => say!(self, " {}", long(2)?),
                _ => self.o.s(" [optlen != 4 or 6]"),
            },
            44 if !data.is_empty() => {
                self.o.c(b' ');
                self.o.hexes(data);
            }
            128.. => match size {
                4 => say!(self, " {}", p.u16(2)?),
                6 => say!(self, " {}", long(2)?),
                _ => {}
            },
            _ => {}
        }
        Ok(size)
    }
}
