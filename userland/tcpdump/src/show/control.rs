//! Protocols that control others over TCP: PPTP (RFC 2637), MSDP (RFC 3618), and RPKI-RTR (RFC 6810 and RFC 8210).
use super::*;

const PPTP: [&str; 15] = [
    "SCCRQ", "SCCRP", "StopCCRQ", "StopCCRP", "ECHORQ", "ECHORP", "OCRQ", "OCRP", "ICRQ", "ICRP", "ICCN", "CCRQ", "CDN", "WEN",
    "SLI",
];
const MSDP: &[(u32, &str)] = &[(1, "SA"), (2, "SA-Request"), (3, "SA-Response"), (4, "Keepalive"), (5, "Notification")];
const UNITS: &[(u32, &str)] = &[
    (0, "Serial Notify"),
    (1, "Serial Query"),
    (2, "Reset Query"),
    (3, "Cache Response"),
    (4, "IPV4 Prefix"),
    (6, "IPV6 Prefix"),
    (7, "End of Data"),
    (8, "Cache Reset"),
    (9, "Router Key"),
    (10, "Error Report"),
];
const ERRORS: &[(u32, &str)] = &[
    (0, "Corrupt Data"),
    (1, "Internal Error"),
    (2, "No Data Available"),
    (3, "Invalid Request"),
    (4, "Unsupported Protocol Version"),
    (5, "Unsupported PDU Type"),
    (6, "Withdrawal of Unknown Record"),
    (7, "Duplicate Announcement Received"),
];
/// What the numbers of a result mean, by the kind of the message, and the kinds of errors for all.
const RESULTS: [(u16, &[&str]); 7] = [
    (
        2,
        &[
            "Successful channel establishment",
            "General error",
            "Command channel already exists",
            "Requester is not authorized to establish a command channel",
            "The protocol version of the requester is not supported",
        ],
    ),
    (3, &["None", "Stop-Protocol", "Stop-Local-Shutdown"]),
    (4, &["OK", "General Error"]),
    (6, &["OK", "General Error"]),
    (
        8,
        &["Connected", "General Error", "No Carrier", "Busy", "No Dial Tone", "Time-out", "Do Not Accept"],
    ),
    (10, &["Connect", "General Error", "Do Not Accept"]),
    (13, &["Lost Carrier", "General Error", "Admin Shutdown", "Request"]),
];
const PPTP_ERRORS: &[(u32, &str)] = &[
    (0, "None"),
    (1, "Not-Connected"),
    (2, "Bad-Format"),
    (3, "Bad-Value"),
    (4, "No-Resource"),
    (5, "Bad-Call-ID"),
    (6, "PAC-Error"),
];

/// The fields of a message of PPTP, one after another.
struct Fields<'a> {
    p: Part<'a>,
    at: usize,
}
impl<'a> Fields<'a> {
    fn take(&mut self, n: usize) -> Done<&'a [u8]> {
        let bytes = self.p.get(self.at, n)?;
        self.at += n;
        Ok(bytes)
    }
    fn number(&mut self, n: usize) -> Done<u32> {
        Ok(self.take(n)?.iter().fold(0, |all, byte| all << 8 | u32::from(*byte)))
    }
}

impl Show {
    pub(super) fn pptp(&mut self, p: Part<'_>) -> Done {
        self.proto = "pptp";
        self.o.s(": pptp");
        let loud = self.opt.verbose > 0;
        if loud {
            say!(self, " Length={} ", p.u16(0)?);
            self.named(&[(1, "CTRL-MSG"), (2, "MGMT-MSG")], p.u16(2)?, "UNKNOWN-MSG-TYPE");
        }
        let cookie = p.u32(4)?;
        let wrong = cookie != 0x1a2b_3c4d;
        if wrong {
            say!(self, " UNEXPECTED Magic-Cookie!!({cookie:08x})");
        }
        if wrong || loud {
            say!(self, " Magic-Cookie={cookie:08x}");
        }
        let kind = p.u16(8)?;
        let Some(name) = usize::from(kind).checked_sub(1).and_then(|i| PPTP.get(i)) else {
            say!(self, " UNKNOWN_CTRL_MSGTYPE({kind})");
            return Ok(());
        };
        say!(self, " CTRL_MSGTYPE={name}");
        let f = &mut Fields { p, at: 12 };
        let call = ("CALL_ID", 2);
        let peer = ("PEER_CALL_ID", 2);
        match kind {
            1 | 2 => {
                let version = f.number(2)?;
                say!(self, " PROTO_VER({}.{})", version >> 8, version & 255);
                if kind == 1 {
                    f.take(2)?;
                } else {
                    self.pptp_results(f, kind)?;
                }
                self.pptp_kinds(f, "FRAME_CAP", b"AS")?;
                self.pptp_kinds(f, "BEARER_CAP", b"AD")?;
                self.pptp_fields(f, &[("MAX_CHAN", 2), ("FIRM_REV", 2)])?;
                self.pptp_text(f, "HOSTNAME", 64)?;
                self.pptp_text(f, "VENDOR", 64)
            }
            3 => self.pptp_result(f, "REASON", kind),
            4 => self.pptp_results(f, kind),
            5 => self.pptp_fields(f, &[("ID", 4)]),
            6 => {
                self.pptp_fields(f, &[("ID", 4)])?;
                self.pptp_results(f, kind)?;
                f.take(2).map(|_| ())
            }
            7 => {
                let speeds = [("CALL_SER_NUM", 2), ("MIN_BPS", 4), ("MAX_BPS", 4)];
                self.pptp_fields(f, &[call])?;
                self.pptp_fields(f, &speeds)?;
                self.pptp_kind(f, "BEARER_TYPE", b"AD")?;
                self.pptp_kind(f, "FRAME_TYPE", b"AS")?;
                self.pptp_fields(f, &[("RECV_WIN", 2), ("PROC_DELAY", 2)])?;
                let size = self.pptp_field(f, "PHONE_NO_LEN", 2)?;
                f.take(2)?;
                self.pptp_number(f, "PHONE_NO", size)?;
                self.pptp_text(f, "SUB_ADDR", 64)
            }
            8 => {
                self.pptp_fields(f, &[call, peer])?;
                self.pptp_results(f, kind)?;
                self.pptp_fields(f, &[("CAUSE_CODE", 2), ("CONN_SPEED", 4), ("RECV_WIN", 2)])?;
                self.pptp_fields(f, &[("PROC_DELAY", 2), ("PHY_CHAN_ID", 4)])
            }
            9 => {
                self.pptp_fields(f, &[call, ("CALL_SER_NUM", 2)])?;
                self.pptp_kind(f, "BEARER_TYPE", b"AD")?;
                self.pptp_fields(f, &[("PHY_CHAN_ID", 4)])?;
                let to = self.pptp_field(f, "DIALED_NO_LEN", 2)?;
                let from = self.pptp_field(f, "DIALING_NO_LEN", 2)?;
                self.pptp_number(f, "DIALED_NO", to)?;
                self.pptp_number(f, "DIALING_NO", from)?;
                self.pptp_text(f, "SUB_ADDR", 64)
            }
            10 => {
                self.pptp_fields(f, &[call, peer])?;
                self.pptp_results(f, kind)?;
                self.pptp_fields(f, &[("RECV_WIN", 2), ("PROC_DELAY", 2)])?;
                self.pptp_zero(f)
            }
            11 => {
                self.pptp_fields(f, &[peer])?;
                self.pptp_zero(f)?;
                self.pptp_fields(f, &[("CONN_SPEED", 4), ("RECV_WIN", 2), ("PROC_DELAY", 2)])?;
                self.pptp_kind(f, "FRAME_TYPE", b"AS")
            }
            12 => {
                self.pptp_fields(f, &[call])?;
                self.pptp_zero(f)
            }
            13 => {
                self.pptp_fields(f, &[call])?;
                self.pptp_results(f, kind)?;
                self.pptp_fields(f, &[("CAUSE_CODE", 2)])?;
                self.pptp_zero(f)?;
                self.pptp_text(f, "CALL_STATS", 128)
            }
            14 => {
                self.pptp_fields(f, &[peer])?;
                self.pptp_zero(f)?;
                self.pptp_fields(f, &[("CRC_ERR", 4), ("FRAMING_ERR", 4), ("HARDWARE_OVERRUN", 4)])?;
                self.pptp_fields(f, &[("BUFFER_OVERRUN", 4), ("TIMEOUT_ERR", 4), ("ALIGN_ERR", 4)])
            }
            _ => {
                self.pptp_fields(f, &[peer])?;
                self.pptp_zero(f)?;
                let [send, receive] = [f.number(4)?, f.number(4)?];
                say!(self, " SEND_ACCM(0x{send:08x}) RECV_ACCM(0x{receive:08x})");
                Ok(())
            }
        }
    }
    fn pptp_field(&mut self, f: &mut Fields<'_>, name: &str, size: usize) -> Done<usize> {
        let n = f.number(size)?;
        say!(self, " {name}({n})");
        Ok(n as usize)
    }
    fn pptp_result(&mut self, f: &mut Fields<'_>, name: &str, kind: u16) -> Done {
        let n = f.number(1)?;
        say!(self, " {name}({n}");
        if self.opt.verbose > 0 {
            let of_kind = RESULTS.iter().find(|(of, _)| *of == kind);
            let meaning = of_kind.and_then(|(_, all)| all.get((n as usize).checked_sub(1)?));
            say!(self, ":{}", meaning.unwrap_or(&"?"));
        }
        self.o.c(b')');
        Ok(())
    }
    fn pptp_results(&mut self, f: &mut Fields<'_>, kind: u16) -> Done {
        self.pptp_result(f, "RESULT_CODE", kind)?;
        let n = f.number(1)?;
        say!(self, " ERR_CODE({n}");
        if self.opt.verbose > 0 {
            say!(self, ":{}", name_of(PPTP_ERRORS, n).unwrap_or("?"));
        }
        self.o.c(b')');
        Ok(())
    }
    fn pptp_fields(&mut self, f: &mut Fields<'_>, fields: &[(&str, usize)]) -> Done {
        for (name, size) in fields {
            self.pptp_field(f, name, *size)?;
        }
        Ok(())
    }
    /// What the sender can do: a letter for each of two bits.
    fn pptp_kinds(&mut self, f: &mut Fields<'_>, name: &str, letters: &[u8; 2]) -> Done {
        let bits = f.number(4)?;
        say!(self, " {name}(");
        for (i, letter) in letters.iter().enumerate() {
            if bits & 1 << i != 0 {
                self.o.c(*letter);
            }
        }
        self.o.c(b')');
        Ok(())
    }
    /// What a call is of: one of the two, or either.
    fn pptp_kind(&mut self, f: &mut Fields<'_>, name: &str, letters: &[u8; 2]) -> Done {
        let n = f.number(4)?;
        say!(self, " {name}(");
        match n {
            1 | 2 => self.o.c(letters[n as usize - 1]),
            3 if letters == b"AD" => self.o.s("Any"),
            3 => self.o.c(b'E'),
            _ => self.o.s("Unknown"),
        }
        self.o.c(b')');
        Ok(())
    }
    fn pptp_text(&mut self, f: &mut Fields<'_>, name: &str, size: usize) -> Done {
        say!(self, " {name}(");
        let text = f.take(size)?;
        self.word(text);
        self.o.c(b')');
        Ok(())
    }
    /// A number to call, of which so many digits count.
    fn pptp_number(&mut self, f: &mut Fields<'_>, name: &str, size: usize) -> Done {
        say!(self, " {name}(");
        let text = f.take(64)?;
        self.word(&text[..size.min(64)]);
        self.o.c(b')');
        Ok(())
    }
    fn pptp_zero(&mut self, f: &mut Fields<'_>) -> Done {
        let n = f.number(2)?;
        if n != 0 {
            say!(self, " [ERROR: reserved={n} must be zero]");
        }
        Ok(())
    }

    pub(super) fn msdp(&mut self, mut p: Part<'_>) -> Done {
        self.proto = "msdp";
        self.o.s(": msdp");
        while p.len > 0 {
            p.need(3)?;
            let (kind, size) = (p.u8(0)?, p.size(1)?);
            // The kinds 6 and 7 are of an older version.
            if size < 3 || !(1..=7).contains(&kind) {
                return Err(Cut);
            }
            if self.opt.verbose > 0 {
                say!(self, " [len {size}]");
            }
            if size > p.len {
                return Err(Cut);
            }
            self.o.c(b' ');
            match name_of(MSDP, kind.into()) {
                Some(name) => self.o.s(name),
                None => say!(self, "[type={kind} len={size}]"),
            }
            let b = p.slice(3, size - 3);
            match kind {
                1 | 3 => {
                    let count = b.u8(0)?;
                    say!(self, " {count} entries");
                    if 8 + 12 * usize::from(count) < size {
                        self.o.s(" [w/data]");
                        if self.opt.verbose > 1 {
                            self.o.c(b' ');
                            self.ipv4(b.skip(5 + 12 * usize::from(count)))?;
                        }
                    }
                }
                2 => {
                    self.o.s(" for ");
                    self.ip4(b.array(1)?);
                }
                _ => {}
            }
            p = p.skip(size);
        }
        Ok(())
    }

    pub(super) fn rpki(&mut self, mut p: Part<'_>) -> Done {
        self.proto = "rpki_rtr";
        if self.opt.verbose == 0 {
            self.o.s(", RPKI-RTR");
            return Ok(());
        }
        while p.len > 0 {
            let n = self.rpki_unit(p, "\n\t", true)?;
            p = p.skip(n);
        }
        Ok(())
    }
    /// One unit, and how long it says to be.
    fn rpki_unit(&mut self, p: Part<'_>, line: &str, outer: bool) -> Done<usize> {
        p.need(8)?;
        if p.len < 8 {
            return Err(Cut);
        }
        let (version, kind, number, size) = (p.u8(0)?, p.u8(1)?, p.u16(2)?, p.u32(4)? as usize);
        say!(self, "{line}RPKI-RTRv{version}");
        if version > 1 {
            self.o.s(" (unknown)");
            return Ok(p.len);
        }
        self.o.s(", ");
        // Keys came with the second version of the protocol.
        let known = name_of(UNITS, kind.into()).filter(|_| (kind, version) != (9, 0));
        self.o.s(known.unwrap_or("Unknown"));
        say!(self, " PDU ({kind}), length: {size}");
        let right = match kind {
            0 | 1 => size == 12,
            2 | 3 | 8 => size == 8,
            4 => size == 20,
            6 => size == 32,
            7 => size == if version == 0 { 12 } else { 24 },
            9 => version == 0 || size >= 32,
            _ => size >= if kind == 10 { 16 } else { 8 },
        };
        if !right || size > p.len {
            self.invalid()?;
            return Ok(p.len);
        }
        let b = p.slice(8, size - 8);
        match kind {
            0 | 1 | 7 => {
                say!(self, "{line}  Session ID: 0x{number:04x}, Serial: {}", b.u32(0)?);
                if kind == 7 && version == 1 {
                    say!(self, ", Refresh: {}s, Retry: {}s, Expire: {}s", b.u32(4)?, b.u32(8)?, b.u32(12)?);
                }
            }
            3 => say!(self, "{line}  Session ID: 0x{number:04x}"),
            2 | 8 => {}
            4 | 6 => {
                let (flags, length, most) = (b.u8(0)?, b.u8(1)?, b.u8(2)?);
                say!(self, "{line}  IPv{kind} Prefix ");
                let owner = if kind == 4 {
                    self.ip4(b.array(4)?);
                    b.u32(8)?
                } else {
                    self.ip6(b.array(4)?);
                    b.u32(20)?
                };
                say!(self, "/{length}-{most}, origin-as {owner}, flags 0x{flags:02x}");
            }
            9 if version == 1 => {
                self.o.s(line);
                self.o.s("  Key: ");
                self.o.hexes(b.get(0, 20)?);
                say!(self, ", origin-as {}, flags 0x{:02x}", b.u32(20)?, number >> 8);
            }
            10 => {
                let inner = b.u32(0)? as usize;
                say!(self, "{line}  Error code: ");
                self.named(ERRORS, number, "Unknown");
                say!(self, " ({number}), Encapsulated PDU length: {inner}");
                if inner > b.len.saturating_sub(8) {
                    self.invalid()?;
                    return Ok(size);
                }
                // One in another says nothing more of what that one has inside.
                if inner > 0 && outer {
                    say!(self, "{line}    -----encapsulated PDU-----");
                    self.rpki_unit(b.slice(4, inner), line, false)?;
                }
                let text = b.skip(4 + inner);
                let n = text.u32(0)? as usize;
                if n > 0 && n <= text.len - 4 {
                    say!(self, "{line}  Error text: ");
                    self.o.text(text.get(4, n)?);
                }
            }
            _ => {}
        }
        if self.opt.verbose > 1 || known.is_none() {
            self.dump_under("\n\t  ", p, size);
        }
        Ok(size)
    }
}
