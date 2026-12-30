//! IPv4 configuration through the kernel's requests and /proc tables. A fixture
//! root replaces all kernel I/O. No failed replay ever falls through to a
//! socket operation.
#![forbid(unsafe_code)]
mod control;
#[cfg(target_os = "freebsd")]
mod freebsd;
pub mod groups;
mod interfaces;
pub mod kernel;
mod local;
pub mod netns;
mod routes;
pub use interfaces::Listing;
pub use local::*;
pub use routes::*;
mod wire;
pub use bu_inet::Cidr;
pub use control::*;
use std::{
    io::{self, Read, Write},
    net::Ipv4Addr as Ip,
    path::Path,
    str::FromStr,
};
pub use wire::{ack, route_entry};

pub type Result<T> = io::Result<T>;
pub type Args<'a> = &'a [&'a [u8]];
pub fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid network record or argument",
    )
}
/// A diagnostic in the reference's own words, which entry prints as these
/// bytes with no `cmd: ` prefix, then exits with this status.
#[derive(Debug)]
pub struct Refusal {
    pub text: Vec<u8>,
    pub status: u8,
}
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        // Only entry prints a refusal; this form escapes any byte that is
        // not printable ASCII instead of replacing it.
        write!(f, "{}", self.text.trim_ascii_end().escape_ascii())
    }
}
impl std::error::Error for Refusal {}
/// Refuse with `text`, a complete line or lines, and exit `status`.
pub fn refuse(text: impl Into<Vec<u8>>, status: u8) -> io::Error {
    io::Error::other(Refusal {
        text: text.into(),
        status,
    })
}
/// The address families that route(8) and netstat(8) take after -A, in the
/// order that they show them.
const FAMILIES: [&str; 9] = [
    "unix", "inet", "inet6", "ax25", "netrom", "rose", "ipx", "ddp", "x25",
];
/// Read a list of families with commas between them.
pub fn families(list: &[u8]) -> Result<Vec<&'static str>> {
    list.split(|&b| b == b',')
        .map(|word| {
            let name = if matches!(word, b"ip" | b"tcpip") {
                b"inet"
            } else {
                word
            };
            FAMILIES
                .into_iter()
                .find(|f| f.as_bytes() == name)
                .ok_or_else(|| refuse([b"Unknown address family `", word, b"'.\n"].concat(), 1))
        })
        .collect()
}
pub fn read(p: impl AsRef<Path>) -> Result<Vec<u8>> {
    std::fs::read(p)
}
pub fn optional(p: impl AsRef<Path>) -> Result<Vec<u8>> {
    match read(p) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        v => v,
    }
}
pub fn lines(v: &[u8]) -> impl Iterator<Item = &[u8]> {
    v.split(|&x| x == 10)
        .map(<[u8]>::trim_ascii)
        .filter(|l| !l.is_empty())
}
pub fn fields(v: &[u8]) -> impl Iterator<Item = &[u8]> {
    v.split(u8::is_ascii_whitespace).filter(|l| !l.is_empty())
}
pub fn num<T: FromStr>(s: &[u8]) -> Result<T> {
    std::str::from_utf8(s)
        .ok()
        .and_then(|n| n.parse().ok())
        .ok_or_else(invalid)
}
pub fn hex(s: &[u8]) -> Result<u32> {
    u32::from_str_radix(
        std::str::from_utf8(s)
            .map_err(|_| invalid())?
            .trim_start_matches("0x"),
        16,
    )
    .map_err(|_| invalid())
}
pub fn ipv4(s: &[u8]) -> Result<Ip> {
    match bu_inet::parse_ip(s) {
        Some(std::net::IpAddr::V4(a)) => Ok(a),
        _ => Err(invalid()),
    }
}
pub fn prefix(s: &[u8]) -> Result<Cidr> {
    let c = if s == b"default" {
        Cidr::new(Ip::UNSPECIFIED.into(), 0)
    } else if s.contains(&b'/') {
        Cidr::parse(s)
    } else {
        Cidr::new(ipv4(s)?.into(), 32)
    };
    c.filter(|c| c.address().is_ipv4()).ok_or_else(invalid)
}
pub fn name(s: &[u8]) -> Result<&[u8]> {
    if s.is_empty()
        || s.len() >= 16
        || s.iter()
            .any(|&x| x == 0 || x == b'/' || x.is_ascii_whitespace())
    {
        return Err(invalid());
    }
    Ok(s)
}
pub fn padded(w: &mut dyn Write, s: &[u8], width: usize) -> Result<()> {
    w.write_all(s)?;
    write!(w, "{:width$}", "", width = width.saturating_sub(s.len()))
}
/// Run a network command. `version` is the command's own; ip, netstat and
/// route also take -V for it, as their manuals do, and ip takes -Version.
pub fn entry(
    cmd: &str,
    version: &str,
    help: &str,
    args: impl Iterator<Item = std::ffi::OsString>,
    run: impl FnOnce(&mut Net, Args, &mut dyn Write) -> Result<()>,
) -> std::process::ExitCode {
    // A reader that has gone, as in `ip link | head -1`, ends the command
    // without a message.
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = args.skip(1).collect();
    let argv: Vec<_> = args.iter().map(|a| a.as_encoded_bytes()).collect();
    // Standard output writes each line on its own. That is right for a terminal, but a list
    // of a thousand routes in a file or a pipe is written in a few pieces.
    let room = if io::IsTerminal::is_terminal(&io::stdout()) {
        0
    } else {
        1 << 16
    };
    let mut out = io::BufWriter::with_capacity(room, bu_sys::stdout());
    let short: &[&[u8]] = match cmd {
        "netstat" | "route" => &[b"-V"],
        _ => &[],
    };
    let result = if argv == [b"--help"] {
        writeln!(out, "{help}")
    } else if argv == [b"--version"] || argv.len() == 1 && short.contains(&argv[0]) {
        writeln!(out, "{}", bu_diag::version_line(cmd, version))
    } else {
        Net::open().and_then(|mut n| {
            run(&mut n, &argv, &mut out)?;
            n.finish()
        })
    }
    .and_then(|_| out.flush());
    if let Err(e) = result {
        // What came before the error is shown before it.
        let _ = out.flush();
        if let Some(r) = e.get_ref().and_then(|x| x.downcast_ref::<Refusal>()) {
            let _ = io::stderr().lock().write_all(&r.text);
            return std::process::ExitCode::from(r.status);
        }
        bu_sys::eprintln!("{cmd}: {}", bu_diag::file_error(&e));
        return std::process::ExitCode::from(if cmd == "ip" && e.raw_os_error().is_some() {
            2
        } else {
            1
        });
    }
    std::process::ExitCode::SUCCESS
}

pub struct Device<'a> {
    pub dev: &'a [u8],
    pub counters: [u64; 16],
}
pub fn sorted_devices(data: &[u8]) -> Result<Vec<Device<'_>>> {
    let mut devices = lines(data)
        .skip(2)
        .map(Device::parse)
        .collect::<Result<Vec<_>>>()?;
    devices.sort_by_key(|d| d.dev);
    Ok(devices)
}
impl<'a> Device<'a> {
    pub fn parse(row: &'a [u8]) -> Result<Self> {
        let i = row.iter().rposition(|&b| b == b':').ok_or_else(invalid)?;
        let dev = name(row[..i].trim_ascii())?;
        let mut f = fields(&row[i + 1..]);
        let mut counters = [0; 16];
        for c in &mut counters {
            *c = num(f.next().ok_or_else(invalid)?)?;
        }
        Ok(Self { dev, counters })
    }
}
pub struct Route<'a> {
    pub dev: &'a [u8],
    pub dest: Cidr,
    pub gateway: Ip,
    pub flags: u32,
    pub refs: u64,
    pub uses: u64,
    pub metric: u32,
    pub mtu: u32,
    pub window: u32,
    pub irtt: u32,
}
impl<'a> Route<'a> {
    pub fn parse(row: &'a [u8]) -> Result<Self> {
        let mut f = fields(row);
        let mut next = || f.next().ok_or_else(invalid);
        let ip = |v| hex(v).map(|i| Ip::from(i.to_ne_bytes()));
        let dev = name(next()?)?;
        let dst = ip(next()?)?;
        let gateway = ip(next()?)?;
        let flags = hex(next()?)?;
        let refs = num(next()?)?;
        let uses = num(next()?)?;
        let metric = num(next()?)?;
        let dest = Cidr::from_netmask(dst, ip(next()?)?).ok_or_else(invalid)?;
        Ok(Self {
            dev,
            dest,
            gateway,
            flags,
            refs,
            uses,
            metric,
            mtu: num(next()?)?,
            window: num(next()?)?,
            irtt: num(next()?)?,
        })
    }
}
pub struct Neighbor<'a> {
    pub dev: &'a [u8],
    /// The hardware type.
    pub kind: u32,
    pub ip: Ip,
    pub flags: u32,
    pub mac: &'a [u8],
}
impl<'a> Neighbor<'a> {
    pub fn parse(row: &'a [u8]) -> Result<Self> {
        let mut f = fields(row);
        let mut next = || f.next().ok_or_else(invalid);
        let ip = ipv4(next()?)?;
        let kind = hex(next()?)?;
        let flags = hex(next()?)?;
        let mac = next()?;
        next()?;
        Ok(Self {
            ip,
            kind,
            flags,
            mac,
            dev: name(next()?)?,
        })
    }
}
/// Text that another user chose, with a question mark for each control
/// character and for each byte that is no UTF-8: a terminal obeys them.
pub fn printable(text: &[u8]) -> Vec<u8> {
    let mut out = String::with_capacity(text.len());
    for chunk in text.utf8_chunks() {
        let shown = |c: char| if c.is_control() { '?' } else { c };
        out.extend(chunk.valid().chars().map(shown));
        out.extend(chunk.invalid().iter().map(|_| '?'));
    }
    out.into()
}
/// Match a shell pattern: `*`, `?`, and `[...]`. ip-address(8) and ss(8).
pub fn glob(pattern: &[u8], text: &[u8]) -> bool {
    match pattern.split_first() {
        None => text.is_empty(),
        Some((b'*', rest)) => (0..=text.len()).any(|i| glob(rest, &text[i..])),
        Some((b'?', rest)) => !text.is_empty() && glob(rest, &text[1..]),
        Some((b'[', rest)) => match rest.iter().skip(1).position(|&b| b == b']') {
            Some(end) if !text.is_empty() => {
                let (mut set, after) = (&rest[..end + 1], &rest[end + 2..]);
                let negated = matches!(set.first(), Some(b'!' | b'^'));
                if negated {
                    set = &set[1..]
                }
                let mut found = false;
                while let [first, more @ ..] = set {
                    if let [b'-', last, more @ ..] = more {
                        found |= (*first..=*last).contains(&text[0]);
                        set = more
                    } else {
                        found |= *first == text[0];
                        set = more
                    }
                }
                found != negated && glob(after, &text[1..])
            }
            _ => false,
        },
        Some((&b, rest)) => text.first() == Some(&b) && glob(rest, &text[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::glob;

    #[test]
    fn label_patterns() {
        for (pattern, text, matches) in [
            ("test0:*", "test0:a", true),
            ("test0:*", "test0", false),
            ("t[!a-d]st?", "test0", true),
            ("t[a-d]st?", "test0", false),
            ("*0", "test0", true),
            ("t[e", "te", false),
            ("[]]", "]", true),
        ] {
            assert_eq!(
                glob(pattern.as_bytes(), text.as_bytes()),
                matches,
                "{pattern} {text}"
            );
        }
    }
}
