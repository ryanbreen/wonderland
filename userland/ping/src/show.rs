//! What ping shows of the options of a reply (RFC 791) and of the request
//! that an error quotes.
use std::{
    collections::HashMap,
    io::{self, Write},
    net::Ipv4Addr,
    time::Duration,
};

/// How long to wait for the name of a host.
const NAME_WAIT: Duration = Duration::from_secs(2);

/// The names of the hosts that a run shows, each looked up once.
pub struct Names {
    numeric: bool,
    known: HashMap<Ipv4Addr, Option<Vec<u8>>>,
}
impl Names {
    pub fn new(numeric: bool) -> Self {
        Self {
            numeric,
            known: HashMap::new(),
        }
    }
    /// An address after its name, if it has one.
    pub fn show(&mut self, out: &mut impl Write, ip: Ipv4Addr) -> io::Result<()> {
        let numeric = self.numeric;
        let name = self.known.entry(ip).or_insert_with(|| {
            let name = (!numeric).then(|| bu_dns::name_of(ip.into(), NAME_WAIT));
            name.flatten()
        });
        match name {
            Some(name) => {
                out.write_all(name)?;
                write!(out, " ({ip})")
            }
            None => write!(out, "{ip}"),
        }
    }
}

fn address(b: &[u8]) -> Ipv4Addr {
    Ipv4Addr::new(b[0], b[1], b[2], b[3])
}
fn number(b: &[u8]) -> u32 {
    address(b).to_bits()
}

/// The options of a reply, each on its own lines.
pub fn options(
    out: &mut impl Write,
    names: &mut Names,
    mut rest: &[u8],
    verbose: bool,
) -> io::Result<()> {
    while let [kind, tail @ ..] = rest {
        if *kind == 0 {
            break;
        }
        if *kind == 1 {
            writeln!(out, "NOP")?;
            rest = tail;
            continue;
        }
        let length = usize::from(tail.first().copied().unwrap_or(0));
        let Some(option) = rest.get(..length).filter(|o| o.len() >= 2) else {
            break;
        };
        rest = &rest[length..];
        // The third byte counts from one, up to the next free place.
        let filled = option
            .get(2)
            .map_or(0, |next| usize::from(*next).saturating_sub(1).min(length));
        match kind {
            7 => {
                let hosts = option.get(3..filled).unwrap_or_default();
                for (index, host) in hosts.chunks_exact(4).enumerate() {
                    write!(out, "{}\t", if index == 0 { "RR: " } else { "" })?;
                    names.show(out, address(host))?;
                    writeln!(out)?;
                }
            }
            68 => {
                let state = option.get(3).copied().unwrap_or(0);
                stamps(
                    out,
                    names,
                    option.get(4..filled).unwrap_or_default(),
                    state,
                    verbose,
                )?;
            }
            _ => writeln!(out, "unknown option {kind:x}")?,
        }
    }
    Ok(())
}

/// The filled places of a timestamp option. STATE has the number of hosts
/// that found no place, and whether each one gave its address.
fn stamps(
    out: &mut impl Write,
    names: &mut Names,
    places: &[u8],
    state: u8,
    verbose: bool,
) -> io::Result<()> {
    let size = if state & 15 == 0 { 4 } else { 8 };
    if places.len() < size {
        return match state >> 4 {
            0 => Ok(()),
            n => writeln!(out, "TS:\t({n} overflowing hosts)"),
        };
    }
    for (index, place) in places.chunks_exact(size).enumerate() {
        write!(out, "{}\t", if index == 0 { "TS:" } else { "" })?;
        if size == 8 {
            names.show(out, address(place))?;
            write!(out, "\t")?;
        }
        let time = number(&place[size - 4..]);
        // The high bit marks a time that does not count from midnight UT.
        match time >> 31 {
            0 => write!(out, "{time} ms")?,
            _ => write!(out, "<{}> ms", time & 0x7fff_ffff)?,
        }
        if verbose {
            write!(out, " = {time:#010x}")?;
        }
        writeln!(out)?;
    }
    match state >> 4 {
        0 => writeln!(out),
        n => writeln!(out, "\t({n} overflowing hosts)"),
    }
}

/// The header of a request and the start of its message.
pub fn request(out: &mut impl Write, quote: &[u8], verbose: bool) -> io::Result<()> {
    let header = usize::from(quote.first().copied().unwrap_or(0) & 15) * 4;
    if header < 20 || quote.len() < header + 8 {
        return Ok(());
    }
    let word = |at: usize| u16::from_be_bytes([quote[at], quote[at + 1]]);
    if verbose {
        write!(out, "IP Hdr Dump:\n ")?;
        for at in (0..header).step_by(2) {
            write!(out, "{:04x} ", word(at))?;
        }
        writeln!(out)?;
    }
    writeln!(
        out,
        "Vr HL TOS  Len   ID Flg  off TTL Pro  cks      Src\tDst\tData"
    )?;
    write!(
        out,
        " {:1x}  {:1x}  {:02x} {:04x} {:04x}   {:1x} {:04x}  {:02x}  {:02x} {:04x} {}  {} ",
        quote[0] >> 4,
        quote[0] & 15,
        quote[1],
        word(2),
        word(4),
        word(6) >> 13,
        word(6) & 0x1fff,
        quote[8],
        quote[9],
        word(10),
        address(&quote[12..]),
        address(&quote[16..]),
    )?;
    for byte in &quote[20..header] {
        write!(out, "{byte:02x}")?;
    }
    writeln!(out)?;
    writeln!(
        out,
        "ICMP: type {}, code {}, size {}, id {:#06x}, seq {:#06x}",
        quote[header],
        quote[header + 1],
        usize::from(word(2)).saturating_sub(header),
        word(header + 4),
        word(header + 6)
    )
}
