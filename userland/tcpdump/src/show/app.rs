//! Protocols that carry text, and small ones that need no file of their own: SSH's first line,
//! NTP, syslog, TFTP, and the header of NFS.
use super::*;

/// A protocol of lines, of which the first says what it is about.
pub(super) struct Text {
    name: &'static str,
    proto: &'static str,
    /// The first words of requests. If there are none, every line is shown.
    methods: &'static [&'static str],
}
impl Text {
    pub const HTTP: Text = Text {
        name: "HTTP",
        proto: "http",
        methods: &[
            "GET",
            "PUT",
            "COPY",
            "HEAD",
            "LOCK",
            "MOVE",
            "POLL",
            "POST",
            "BCOPY",
            "BMOVE",
            "MKCOL",
            "TRACE",
            "LABEL",
            "MERGE",
            "DELETE",
            "SEARCH",
            "UNLOCK",
            "REPORT",
            "UPDATE",
            "NOTIFY",
            "BDELETE",
            "CONNECT",
            "OPTIONS",
            "CHECKIN",
            "PROPFIND",
            "CHECKOUT",
            "CCM_POST",
            "SUBSCRIBE",
            "PROPPATCH",
            "BPROPFIND",
            "BPROPPATCH",
            "UNCHECKOUT",
            "MKACTIVITY",
            "MKWORKSPACE",
            "UNSUBSCRIBE",
            "RPC_CONNECT",
            "VERSION-CONTROL",
            "BASELINE-CONTROL",
        ],
    };
    pub const RTSP: Text = Text {
        name: "RTSP",
        proto: "rtsp",
        methods: &[
            "OPTIONS",
            "DESCRIBE",
            "ANNOUNCE",
            "SETUP",
            "PLAY",
            "PAUSE",
            "TEARDOWN",
            "GET_PARAMETER",
            "SET_PARAMETER",
            "REDIRECT",
            "RECORD",
        ],
    };
    pub const SIP: Text = Text {
        name: "SIP",
        proto: "sip",
        methods: &[
            "ACK",
            "BYE",
            "CANCEL",
            "DO",
            "INFO",
            "INVITE",
            "MESSAGE",
            "NOTIFY",
            "OPTIONS",
            "PRACK",
            "QAUTH",
            "REFER",
            "REGISTER",
            "SPRACK",
            "SUBSCRIBE",
            "UPDATE",
            "PUBLISH",
        ],
    };
    pub const SMTP: Text = Text {
        name: "SMTP",
        proto: "smtp",
        methods: &[],
    };
    pub const FTP: Text = Text {
        name: "FTP",
        proto: "ftp",
        methods: &[],
    };
    pub const WHOIS: Text = Text {
        name: "WHOIS",
        proto: "whois",
        methods: &[],
    };

    /// Whether this is the start of a request or of an answer, and not data from the middle.
    fn starts(&self, text: &[u8], cut: bool) -> bool {
        if self.methods.is_empty() {
            return true;
        }
        let mut words = text.split(|b| b.is_ascii_whitespace());
        let first = words.next().unwrap_or_default();
        !(cut && first.len() == text.len())
            && self
                .methods
                .iter()
                .any(|m| m.as_bytes().eq_ignore_ascii_case(first))
            || words
                .find(|word| !word.is_empty())
                .is_some_and(|status| status.len() == 3 && status.iter().all(u8::is_ascii_digit))
    }
}

/// How a line of text ends.
enum Line<'a> {
    Good(&'a [u8], usize),
    Cut,
    /// Bytes that are no text.
    Data,
}
fn line(p: Part<'_>, at: usize) -> Line<'_> {
    let rest = &p.d[at..];
    for (i, &byte) in rest.iter().enumerate() {
        match byte {
            b'\n' => return Line::Good(&rest[..i], at + i + 1),
            b'\r' => {
                return match rest.get(i + 1) {
                    Some(b'\n') => Line::Good(&rest[..i], at + i + 2),
                    None if p.len > p.d.len() => Line::Cut,
                    _ => Line::Data,
                };
            }
            b'\t' | b' '..=b'~' => {}
            _ => return Line::Data,
        }
    }
    if p.len > p.d.len() {
        Line::Cut
    } else {
        Line::Good(rest, p.d.len())
    }
}

impl Show {
    pub(super) fn lines(&mut self, kind: &Text, p: Part<'_>) -> Done {
        self.proto = kind.proto;
        self.o.s(kind.name);
        if !kind.starts(p.d, p.d.len() < p.len) {
            return Ok(());
        }
        let all = self.opt.verbose > 0;
        if all {
            say!(self, ", length: {}", p.len);
        }
        let mut at = 0;
        while at < p.d.len() || p.d.len() < p.len {
            match line(p, at) {
                Line::Good(text, next) => {
                    self.o.s(if all { "\n\t" } else { ": " });
                    self.o.b(text);
                    at = next;
                }
                Line::Cut => return Err(Cut),
                Line::Data => return Ok(()),
            }
            if !all {
                break;
            }
        }
        Ok(())
    }

    /// The line with which both sides of SSH say what they are.
    pub(super) fn ssh(&mut self, p: Part<'_>) -> Done {
        self.proto = "ssh";
        for (i, &byte) in p.d.iter().enumerate() {
            match byte {
                _ if i < 4 && byte != b"SSH-"[i] => return Ok(()),
                b'\r' if p.d.get(i + 1) == Some(&b'\n') => {
                    self.o.s(": SSH: ");
                    self.o.b(&p.d[..i]);
                    return Ok(());
                }
                b'\r' if i + 1 == p.d.len() => break,
                b'\n' => {
                    self.o.s(": SSH: ");
                    self.o.b(&p.d[..i]);
                    return Ok(());
                }
                b' '..=b'~' | b'\t' => {}
                _ => return Ok(()),
            }
        }
        if p.d.len() < p.len {
            Err(Cut)
        } else {
            Ok(())
        }
    }

    /// Kerberos (RFC 4120 section 5.10) as far as its first byte, the tag of a request for a
    /// first or a further ticket or of its answer. Version 4 starts with its number.
    pub(super) fn kerberos(&mut self, p: Part<'_>) -> Done {
        self.proto = "kerberos";
        self.o.s("kerberos");
        match p.u8(0)? {
            0x6a..=0x6d => self.o.s(" v5"),
            version @ 1..=4 => say!(self, " v{version}"),
            _ => {}
        }
        Ok(())
    }

    /// The facility and the severity of a message (RFC 5424 section 6.2.1).
    pub(super) fn syslog(&mut self, p: Part<'_>) -> Done {
        self.proto = "syslog";
        if p.u8(0)? != b'<' {
            return self.invalid();
        }
        let (mut at, mut priority) = (1, 0u32);
        loop {
            match p.u8(at)? {
                b'>' => break,
                digit @ b'0'..=b'9' if at < 4 => priority = priority * 10 + u32::from(digit - b'0'),
                _ => return self.invalid(),
            }
            at += 1;
        }
        let (facility, severity) = (priority >> 3, priority & 7);
        const FACILITY: [&str; 24] = [
            "kernel", "user", "mail", "daemon", "auth", "syslog", "lpr", "news", "uucp", "cron",
            "authpriv", "ftp", "ntp", "security", "console", "cron", "local0", "local1", "local2",
            "local3", "local4", "local5", "local6", "local7",
        ];
        const SEVERITY: [&str; 8] = [
            "emergency",
            "alert",
            "critical",
            "error",
            "warning",
            "notice",
            "info",
            "debug",
        ];
        let facility_name = FACILITY.get(facility as usize);
        let severity_name = SEVERITY[severity as usize];
        self.o.s("SYSLOG");
        if self.opt.verbose == 0 {
            match facility_name {
                Some(name) => say!(self, " {name}"),
                None => say!(self, " unknown ({facility})"),
            }
            say!(self, ".{severity_name}, length: {}", p.len);
            return Ok(());
        }
        say!(self, ", length: {}\n\tFacility ", p.len);
        match facility_name {
            Some(name) => self.o.s(name),
            None => say!(self, "unknown ({facility})"),
        }
        say!(
            self,
            " ({facility}), Severity {severity_name} ({severity})\n\tMsg: "
        );
        let text = p.skip(at + 1);
        self.o.text(text.d);
        if self.opt.verbose > 1 {
            self.dump_under("\n\t", p, p.d.len());
        }
        if p.d.len() < p.len {
            Err(Cut)
        } else {
            Ok(())
        }
    }

    pub(super) fn tftp(&mut self, p: Part<'_>) -> Done {
        self.proto = "tftp";
        say!(self, "TFTP, length {}", p.len);
        if p.len < 2 {
            return Err(Cut);
        }
        let code = p.u16(0)?;
        let rest = p.skip(2);
        self.o.s(", ");
        self.named(
            &[
                (1, "RRQ"),
                (2, "WRQ"),
                (3, "DATA"),
                (4, "ACK"),
                (5, "ERROR"),
                (6, "OACK"),
            ],
            code,
            "tftp-#%",
        );
        match code {
            1 | 2 => {
                if rest.len == 0 {
                    return Err(Cut);
                }
                self.o.s(" \"");
                let (name, mut at) = zero_ended(rest, 0);
                self.o.text(name);
                self.o.c(b'"');
                loop {
                    let Some(next) = at else { return Err(Cut) };
                    if next >= rest.len {
                        return Ok(());
                    }
                    rest.u8(next)?;
                    let (word, after) = zero_ended(rest, next);
                    if !word.is_empty() {
                        self.o.c(b' ');
                        self.o.text(word);
                    }
                    at = after;
                }
            }
            6 => {
                let mut at = 0;
                while at < rest.len {
                    rest.u8(at)?;
                    let (word, after) = zero_ended(rest, at);
                    if !word.is_empty() {
                        self.o.c(b' ');
                        self.o.text(word);
                    }
                    at = after.ok_or(Cut)?;
                }
                Ok(())
            }
            3 | 4 => {
                if rest.len < 2 {
                    return Err(Cut);
                }
                say!(self, " block {}", rest.u16(0)?);
                Ok(())
            }
            5 => {
                if rest.len < 2 {
                    return Err(Cut);
                }
                let names = [
                    (0, "EUNDEF"),
                    (1, "ENOTFOUND"),
                    (2, "EACCESS"),
                    (3, "ENOSPACE"),
                    (4, "EBADOP"),
                    (5, "EBADID"),
                    (6, "EEXISTS"),
                    (7, "ENOUSER"),
                ];
                self.o.c(b' ');
                self.named(&names, rest.u16(0)?, "tftp-err-#% \"");
                self.o.s(" \"");
                let (word, after) = zero_ended(rest, 2);
                self.o.text(word);
                self.o.c(b'"');
                after.map(|_| ()).ok_or(Cut)
            }
            _ => Ok(()),
        }
    }

    pub(super) fn ntp(&mut self, p: Part<'_>) -> Done {
        self.proto = "ntp";
        let first = p.u8(0)?;
        let mode = first & 7;
        say!(self, "NTPv{}, ", first >> 3 & 7);
        self.o.s([
            "unspecified",
            "symmetric active",
            "symmetric passive",
            "Client",
            "Server",
            "Broadcast",
            "Control Message",
            "Reserved",
        ][usize::from(mode)]);
        say!(self, ", length {}", p.len);
        if self.opt.verbose == 0 {
            return Ok(());
        }
        let leap = ["", "+1s", "-1s", "clock unsynchronized"][usize::from(first >> 6)];
        say!(self, "\n\tLeap indicator: {leap} ({})", first & 0xc0);
        match mode {
            6 => self.ntp_control(p),
            7 => Ok(()),
            _ => self.ntp_time(p),
        }
    }
    fn ntp_control(&mut self, p: Part<'_>) -> Done {
        if p.len < 12 {
            return self.invalid();
        }
        let bits = p.u8(1)?;
        self.o.s(if bits & 0x80 != 0 {
            ", Response"
        } else {
            ", Request"
        });
        self.o.s(if bits & 0x40 != 0 { ", Error" } else { ", OK" });
        self.o.s(if bits & 0x20 != 0 { ", More" } else { ", Last" });
        say!(self, ", OpCode={}", bits & 31);
        let status = p.u16(4)?;
        say!(self, "\n\tSequence={}, Status=", p.u16(2)?);
        if status == 0 {
            self.o.c(b'0');
        } else {
            say!(self, "0x{status:x}");
        }
        let count = p.size(10)?;
        say!(
            self,
            ", Assoc.={}, Offset={}, Count={count}",
            p.u16(6)?,
            p.u16(8)?
        );
        if 12 + count > p.len {
            return self.invalid();
        }
        if count != 0 {
            p.need(12 + count)?;
            self.o.s("\n\tTO-BE-DONE: data not interpreted");
        }
        Ok(())
    }
    fn ntp_time(&mut self, p: Part<'_>) -> Done {
        if p.len < 48 {
            return self.invalid();
        }
        let stratum = p.u8(1)?;
        let kind = match stratum {
            0 => "unspecified",
            1 => "primary reference",
            2..=15 => "secondary reference",
            _ => "reserved",
        };
        say!(self, ", Stratum {stratum} ({kind})");
        let poll = p.u8(2)? as i8;
        say!(self, ", poll {poll} (");
        let power = |n: u8| 1u64.checked_shl(n.into()).unwrap_or(0);
        if poll < 0 {
            self.o.s("1/");
        }
        // The power has 32 bits in the reference.
        say!(
            self,
            "{}s), precision {}",
            power(poll.unsigned_abs()) & 0xffff_ffff,
            p.u8(3)? as i8
        );
        let short = |at| -> Done<(u16, u32)> {
            let fraction = f64::from(p.u16(at + 2)?) / 65536.0 * 1_000_000.0;
            Ok((p.u16(at)?, fraction as u32))
        };
        let (delay, dispersion) = (short(4)?, short(8)?);
        say!(self, "\n\tRoot Delay: {}.{:06}, ", delay.0, delay.1);
        say!(
            self,
            "Root dispersion: {}.{:06}, Reference-ID: ",
            dispersion.0,
            dispersion.1
        );
        match stratum {
            0 => self.o.s("(unspec)"),
            1 => self.o.text(p.get(12, 4)?),
            _ => say!(self, "0x{:08x}", p.u32(12)?),
        }
        let stamps = [
            ("Reference Timestamp:  ", 16),
            ("Originator Timestamp: ", 24),
            ("Receive Timestamp:    ", 32),
            ("Transmit Timestamp:   ", 40),
        ];
        for (name, at) in stamps {
            self.o.s("\n\t  ");
            self.o.s(name);
            self.ntp_stamp(p.u64(at)?);
        }
        for (name, at) in [("Receive Timestamp:  ", 32), ("Transmit Timestamp: ", 40)] {
            self.o.s("\n\t    Originator - ");
            self.o.s(name);
            let (from, to) = (p.u64(24)?, p.u64(at)?);
            if from == 0 {
                self.ntp_stamp(to);
            } else {
                self.o.s(match to.cmp(&from) {
                    std::cmp::Ordering::Less => "-",
                    std::cmp::Ordering::Equal => "",
                    std::cmp::Ordering::Greater => "+",
                });
                let between = to.abs_diff(from);
                say!(self, "{}.{:09}", between >> 32, nanos(between));
            }
        }
        match p.len - 48 {
            0 => {}
            4 => say!(self, "\n\tKey id: {}", p.u32(48)?),
            n @ (20 | 24) => {
                say!(self, "\n\tKey id: {}\n\tAuthentication: ", p.u32(48)?);
                for i in 0..(n - 4) / 4 {
                    say!(self, "{:08x}", p.u32(52 + 4 * i)?);
                }
            }
            n => say!(self, "\n\t({n} more bytes after the header)"),
        }
        Ok(())
    }
    pub(super) fn ntp_stamp(&mut self, stamp: u64) {
        say!(self, "{}.{:09}", stamp >> 32, nanos(stamp));
        if stamp != 0 {
            let seconds = (stamp >> 32) as i64 - 2_208_988_800;
            self.o.s(" (");
            self.utc(seconds, b"%Y-%m-%dT%H:%M:%SZ");
            self.o.c(b')');
        }
    }
    pub(super) fn utc(&mut self, seconds: i64, format: &[u8]) {
        use bu_time::{Timestamp, Zone};
        let text = Zone::load(Some("UTC0")).ok().and_then(|zone| {
            zone.strftime(Timestamp::new(seconds, 0).ok()?, format, &bu_nls::times::C)
                .ok()
        });
        self.o.b(&text.unwrap_or_default());
    }
}

fn nanos(stamp: u64) -> u64 {
    ((stamp & 0xffff_ffff) as f64 / 4_294_967_296.0 * 1e9) as u64
}
/// The text up to a zero byte, and where the next one starts if there is that zero.
fn zero_ended(p: Part<'_>, at: usize) -> (&[u8], Option<usize>) {
    let rest = p.d.get(at..).unwrap_or_default();
    match rest.iter().position(|b| *b == 0) {
        Some(n) => (&rest[..n], Some(at + n + 1)),
        None => (rest, None),
    }
}

/// The remote procedure calls that wait for their answers, which do not say what they answer.
pub(super) struct Calls<K, V> {
    pub known: HashMap<K, V>,
    order: std::collections::VecDeque<K>,
}
impl<K, V> Default for Calls<K, V> {
    fn default() -> Self {
        Calls {
            known: HashMap::new(),
            order: Default::default(),
        }
    }
}
impl<K: Copy + Eq + std::hash::Hash, V> Calls<K, V> {
    /// A program that captures for days must not remember every call.
    const MOST: usize = 4096;
    pub fn put(&mut self, key: K, name: V) {
        if self.known.insert(key, name).is_none() {
            self.order.push_back(key);
            if self.order.len() > Self::MOST {
                if let Some(old) = self.order.pop_front() {
                    self.known.remove(&old);
                }
            }
        }
    }
}

const NFS_CALLS: [&str; 22] = [
    "null",
    "getattr",
    "setattr",
    "lookup",
    "access",
    "readlink",
    "read",
    "write",
    "create",
    "mkdir",
    "symlink",
    "mknod",
    "remove",
    "rmdir",
    "rename",
    "link",
    "readdir",
    "readdirplus",
    "fsstat",
    "fsinfo",
    "pathconf",
    "commit",
];
/// The calls of version 2 (RFC 1094), by their names in version 3 (RFC 1813).
const NFS_2: [&str; 18] = [
    "null", "getattr", "setattr", "nop", "lookup", "readlink", "read", "nop", "write", "create",
    "remove", "rename", "link", "symlink", "mkdir", "rmdir", "readdir", "fsstat",
];

impl Show {
    /// A call or an answer of the Network File System, by its header (RFC 5531). `false`: the
    /// bytes are none.
    pub(super) fn nfs(&mut self, p: Part<'_>, client: u16) -> Done<bool> {
        if p.len < 12 || p.d.len() < 8 {
            return Ok(false);
        }
        let (id, kind) = (p.u32(0)?, p.u32(4)?);
        if kind > 1 {
            return Ok(false);
        }
        self.proto = "nfs";
        if kind == 0 {
            say!(self, "NFS request xid {id} {} ", p.len);
            let (version, call) = (p.u32(16)?, p.u32(20)?);
            let table = if version == 2 {
                &NFS_2[..]
            } else {
                &NFS_CALLS[..]
            };
            match usize::try_from(call).ok().and_then(|call| table.get(call)) {
                Some(name) => {
                    self.o.s(name);
                    self.calls.put((id, client), name);
                }
                None => say!(self, "proc-{call}"),
            }
            return Ok(true);
        }
        say!(self, "NFS reply xid {id} reply ");
        let status = p.u32(8)?;
        if status == 0 {
            say!(self, "ok {}", p.len);
            if let Some(name) = self.calls.known.get(&(id, client)) {
                self.o.c(b' ');
                self.o.s(name);
            }
            return Ok(true);
        }
        say!(self, "ERR {}:", p.len);
        match p.u32(12)? {
            0 => say!(
                self,
                " RPC Version mismatch ({}-{})",
                p.u32(16)?,
                p.u32(20)?
            ),
            1 => {
                self.o.s(" Auth ");
                let why = [
                    (0, "OK"),
                    (1, "Bogus Credentials (seal broken)"),
                    (2, "Rejected Credentials (client should begin new session)"),
                    (3, "Bogus Verifier (seal broken)"),
                    (4, "Verifier expired or was replayed"),
                    (5, "Credentials are too weak"),
                    (6, "Bogus response verifier"),
                    (7, "Unknown failure"),
                ];
                self.named(&why, p.u32(16)?, "Invalid failure code %");
            }
            reason => say!(self, " Unknown reason for rejecting rpc message {reason}"),
        }
        Ok(true)
    }
    /// Over TCP a message has its length in front.
    pub(super) fn nfs_over_tcp(&mut self, p: Part<'_>, client: u16) -> Done {
        if p.len < 16 || p.d.len() < 12 || p.u32(8)? > 1 {
            return Ok(());
        }
        let size = (p.u32(0)? & 0x7fff_ffff) as usize;
        let message = p.skip(4);
        self.o.s(": ");
        self.nfs(message.limit(size), client).map(|_| ())
    }
}
