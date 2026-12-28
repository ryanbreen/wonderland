//! The options of an IPv4 header (RFC 791), sent and received, and the bytes
//! of a reply that differ from those of its request.
use crate::options::Stamps;
use std::{io::Write, net::Ipv4Addr};

/// Bytes on each line that shows a payload.
const ROW: usize = 32;

/// The options that a request has: empty, or the 40 bytes that a header has
/// room for.
pub fn request(route: bool, stamps: Option<Stamps>) -> Vec<u8> {
    let mut options = match (route, stamps) {
        // A byte that does nothing, and a list of nine places.
        (true, _) => vec![1, 7, 39, 4],
        (_, Some(Stamps::Time)) => vec![68, 40, 5, 0],
        (_, Some(Stamps::TimeAndAddress)) => vec![68, 36, 5, 1],
        (false, None) => return Vec::new(),
    };
    options.resize(40, 0);
    options
}

/// Say which byte is wrong, and show the payload after the time in it.
pub fn difference(body: &[u8], at: usize, wanted: u8) -> Vec<u8> {
    let mut text = format!(
        "\nwrong data byte #{at} should be 0x{wanted:x} but was 0x{:x}",
        body[at]
    );
    for start in (16..body.len()).step_by(ROW) {
        text += &format!("\n#{start}\t");
        for byte in body[start..].iter().take(ROW) {
            text += &format!("{byte:x} ");
        }
    }
    text.into()
}

/// Add the options of a reply, each on lines of its own. ROUTE is the last one
/// that was shown, and NAME shows an address.
pub fn options(
    text: &mut Vec<u8>,
    mut rest: &[u8],
    route: &mut Vec<u8>,
    mut name: impl FnMut(Ipv4Addr) -> Vec<u8>,
) {
    while let [kind, tail @ ..] = rest {
        if *kind == 0 {
            break;
        }
        if *kind == 1 {
            // The byte in front of our own list is one of these.
            if tail.first() != Some(&7) {
                text.extend(b"\nNOP");
            }
            rest = tail;
            continue;
        }
        let length = usize::from(tail.first().copied().unwrap_or(0));
        let Some(option) = rest.get(..length).filter(|option| option.len() >= 2) else {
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
                if !route.is_empty() && *route == hosts {
                    text.extend(b"\t(same route)");
                    continue;
                }
                *route = hosts.to_vec();
                for (index, host) in hosts.chunks_exact(4).enumerate() {
                    text.extend(if index == 0 {
                        &b"\nRR: \t"[..]
                    } else {
                        b"\n\t"
                    });
                    text.extend(name(address(host)));
                }
                text.push(b'\n');
            }
            68 => {
                let state = option.get(3).copied().unwrap_or(0);
                stamps(
                    text,
                    option.get(4..filled).unwrap_or_default(),
                    state,
                    &mut name,
                );
            }
            _ => text.extend(format!("\nunknown option {kind:x}").bytes()),
        }
    }
}

/// The filled places of a timestamp option. STATE has the number of hosts that
/// found no place, and whether each one gave its address.
fn stamps(
    text: &mut Vec<u8>,
    places: &[u8],
    state: u8,
    name: &mut impl FnMut(Ipv4Addr) -> Vec<u8>,
) {
    let size = if state & 15 == 0 { 4 } else { 8 };
    // The last time of the clocks that count from midnight UT, and of the
    // others, which the high bit marks.
    let mut last = [None; 2];
    for (index, place) in places.chunks_exact(size).enumerate() {
        text.extend(if index == 0 {
            &b"\nTS: \t"[..]
        } else {
            b"\n\t"
        });
        if size == 8 {
            text.extend(name(address(place)));
            text.push(b'\t');
        }
        let word = address(&place[size - 4..]).to_bits();
        let (odd, time) = (word >> 31 == 1, i64::from(word & 0x7fff_ffff));
        let _ = match last[usize::from(odd)].replace(time) {
            Some(before) => write!(text, "{}", time - before),
            None => write!(text, "{time} absolute"),
        };
        if odd {
            text.extend(b" not-standard");
        }
    }
    text.push(b'\n');
    if state >> 4 > 0 {
        text.extend(format!("Unrecorded hops: {}\n", state >> 4).bytes());
    }
}

fn address(bytes: &[u8]) -> Ipv4Addr {
    Ipv4Addr::new(bytes[0], bytes[1], bytes[2], bytes[3])
}
