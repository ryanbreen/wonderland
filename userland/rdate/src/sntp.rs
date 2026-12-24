//! SNTP over UDP, RFC 5905 sections 7, 8, and 14.
use crate::fetch::{connect, era, trouble, wall, NS};
use std::{
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

/// A reply to one request has this long to arrive, and all from one address
/// have this long.
const REPLY: Duration = Duration::from_millis(600);
const TOTAL: Duration = Duration::from_secs(15);
/// A round trip under this is good enough to stop at. Otherwise the best of
/// this many replies counts, and one more bad or lost packet than that ends it.
const QUICK: i128 = NS / 10;
const TRIES: usize = 25;

/// How a reply was wrong: another request may do better, or none will.
#[derive(Debug, PartialEq)]
pub(crate) enum Bad {
    Packet(&'static str),
    Server(String),
}

/// How far the server's clock is ahead of ours, and the round trip that the
/// measurement took, both in nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sample {
    pub offset: i128,
    pub delay: i128,
}

/// Seconds and a binary fraction since 1900, as nanoseconds since 1970.
fn time(packet: &[u8], at: usize) -> i128 {
    let word = |at| u32::from_be_bytes([0, 1, 2, 3].map(|i| packet[at + i]));
    i128::from(era(word(at))) * NS + ((i128::from(word(at + 4)) * NS) >> 32)
}

/// Read a reply to the request that left at `sent` with `cookie`. The time on
/// the way comes from a clock that nobody sets.
pub(crate) fn sample(
    packet: &[u8],
    cookie: &[u8; 8],
    sent: i128,
    elapsed: i128,
) -> Result<Sample, Bad> {
    let bad = |what| Err(Bad::Packet(what));
    if packet.len() < 48 {
        return bad("Invalid NTP packet size");
    }
    if packet[24..32] != *cookie {
        return bad("Invalid cookie received");
    }
    if packet[0] & 7 != 4 {
        return bad("Invalid NTP server mode");
    }
    // A server that wants no more requests says so with stratum 0 and a code.
    if packet[1] == 0 {
        let code = String::from_utf8_lossy(&packet[12..16]);
        let code = code.trim_end_matches('\0');
        let known = !code.is_empty() && code.bytes().all(|b| b.is_ascii_alphanumeric());
        let code = if known { code } else { "no reason" };
        return Err(Bad::Server(format!(
            "NTP server refused the request: {code}"
        )));
    }
    if packet[0] >> 6 == 3 {
        let text = "Ignoring NTP server with alarm flag set";
        return Err(Bad::Server(text.into()));
    }
    if packet[1] >= 15 {
        return bad("Invalid stratum received");
    }
    let unset = |at: usize| packet[at..at + 8] == [0; 8];
    let (arrived, left) = (time(packet, 32), time(packet, 40));
    let delay = elapsed - (left - arrived);
    // A millisecond allows for a server's clock that moves while it answers.
    if unset(32) || unset(40) || left < arrived || delay < -NS / 1000 {
        return bad("Server clock invalid");
    }
    let offset = ((arrived - sent) + (left - (sent + elapsed))) / 2;
    Ok(Sample { offset, delay })
}

fn ask(socket: &UdpSocket) -> Result<Option<Result<Sample, Bad>>, String> {
    let failed = |what, e| format!("Unable to {what} NTP packet: {}", trouble(&e));
    let mut cookie = [0; 8];
    match bu_sys::random_bytes(&mut cookie) {
        Ok(8) => (),
        Ok(_) => return Err("Unable to read random bytes".into()),
        Err(e) => return Err(format!("Unable to read random bytes: {}", trouble(&e))),
    }
    // Version 4, client mode. RFC 5905 section 14 asks for nothing else.
    let mut request = [0; 48];
    request[0] = 0x23;
    request[40..].copy_from_slice(&cookie);
    let (sent, start) = (wall(), Instant::now());
    socket.send(&request).map_err(|e| failed("send", e))?;
    let mut packet = [0; 1024];
    match socket.recv(&mut packet) {
        Ok(size) => {
            let elapsed = start.elapsed().as_nanos() as i128;
            Ok(Some(sample(&packet[..size], &cookie, sent, elapsed)))
        }
        Err(e) if trouble(&e) == crate::fetch::LATE => Ok(None),
        Err(e) => Err(format!(
            "Unable to receive NTP packet from server: {}",
            trouble(&e)
        )),
    }
}

/// The offset of the server's clock, from the first address that gives a good
/// reply. Each problem goes to `say` when it is met.
pub(crate) fn offset(addresses: &[SocketAddr], say: &mut dyn FnMut(&str)) -> Option<i128> {
    addresses.iter().find_map(|&address| measure(address, say))
}

fn measure(address: SocketAddr, say: &mut dyn FnMut(&str)) -> Option<i128> {
    let socket = match connect(address, REPLY) {
        Ok(socket) => socket,
        Err(e) => {
            say(&format!("Failed to connect to server: {}", trouble(&e)));
            return None;
        }
    };
    let start = Instant::now();
    let (mut best, mut good, mut lost) = (None::<Sample>, 0, 0);
    while good < TRIES {
        if start.elapsed() >= TOTAL {
            if best.is_none() {
                say("Not enough valid responses received in time");
            }
            break;
        }
        match ask(&socket) {
            Ok(Some(Ok(sample))) => {
                good += 1;
                if best.is_none_or(|b| sample.delay < b.delay) {
                    best = Some(sample);
                }
                if sample.delay < QUICK {
                    break;
                }
                continue;
            }
            Ok(Some(Err(Bad::Packet(what)))) => say(&format!("{what}, packet rejected")),
            Ok(None) => (),
            Ok(Some(Err(Bad::Server(text)))) | Err(text) => {
                say(&text);
                return None;
            }
        }
        lost += 1;
        if lost > TRIES {
            say("Too many bad or lost packets");
            return None;
        }
    }
    best.map(|sample| sample.offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    const COOKIE: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];

    /// A reply from stratum 2 whose clock read these seconds since 1900, and a half.
    fn reply(arrived: u32, left: u32) -> [u8; 48] {
        let mut packet = [0; 48];
        packet[..2].copy_from_slice(&[0x24, 2]);
        packet[24..32].copy_from_slice(&COOKIE);
        for (at, seconds) in [(32, arrived), (40, left)] {
            packet[at..at + 4].copy_from_slice(&seconds.to_be_bytes());
            packet[at + 4] = 0x80;
        }
        packet
    }

    #[test]
    fn the_offset_leaves_out_half_of_the_way() {
        let read = |p: &[u8]| sample(p, &COOKIE, 0, NS / 5);
        // It arrived and left at half past 1970, and was away for a fifth of a second.
        let packet = reply(2_208_988_800, 2_208_988_800);
        let (offset, delay) = (NS / 2 - NS / 10, NS / 5);
        assert_eq!(read(&packet), Ok(Sample { offset, delay }));
        // Seconds from before 1970 are those after the count wraps in 2036.
        let later = read(&reply(5, 5)).unwrap().offset - offset;
        assert_eq!(later, ((1 << 32) - 2_208_988_800 + 5) * NS);
    }

    #[test]
    fn a_reply_without_a_time_is_no_sample() {
        let read = |p: &[u8]| sample(p, &COOKIE, 0, NS / 5);
        let clock = Err(Bad::Packet("Server clock invalid"));
        let mut packet = reply(2_208_988_800, 2_208_988_800);
        packet[32..40].fill(0);
        assert_eq!(read(&packet), clock);
        assert_eq!(read(&reply(2_208_988_800, 2_208_988_799)), clock);
        assert_eq!(read(&reply(2_208_988_800, 2_208_988_805)), clock);
        let mut packet = reply(2_208_988_800, 2_208_988_800);
        packet[1] = 0;
        packet[12..16].copy_from_slice(b"RATE");
        let text = "NTP server refused the request: RATE".to_string();
        assert_eq!(read(&packet), Err(Bad::Server(text)));
    }

    #[test]
    fn the_next_address_is_asked_after_a_bad_one() {
        // The first server refuses, and the second is an hour after 1970.
        let servers = [0, 2].map(|stratum| {
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            socket.set_read_timeout(Some(TOTAL)).unwrap();
            let address = socket.local_addr().unwrap();
            let server = std::thread::spawn(move || {
                let mut request = [0; 48];
                let (_, client) = socket.recv_from(&mut request).unwrap();
                let mut packet = reply(2_208_992_400, 2_208_992_400);
                packet[1] = stratum;
                packet[24..32].copy_from_slice(&request[40..]);
                socket.send_to(&packet, client).unwrap();
            });
            (address, server)
        });
        let mut said = Vec::new();
        let addresses = [servers[0].0, servers[1].0];
        let offset = offset(&addresses, &mut |text| said.push(text.to_string())).unwrap();
        assert!((wall() + offset - 3600 * NS).abs() < 60 * NS);
        assert_eq!(said, ["NTP server refused the request: no reason"]);
        for (_, server) in servers {
            server.join().unwrap();
        }
    }
}
