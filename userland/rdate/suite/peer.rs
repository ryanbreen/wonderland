//! A time server whose clock stands still, so that its answers are always the
//! same. The case's name says which answers it gives.
use std::{
    io,
    net::{SocketAddr, UdpSocket},
};

/// The seconds from 1900 to 1970.
const EPOCH: u32 = 2_208_988_800;

pub fn respond(socket: &UdpSocket, request: &[u8], client: SocketAddr, id: &str) -> io::Result<()> {
    // The count of RFC 868 wraps in 2036, so its first second is in that year.
    if id.starts_with("datagram") {
        super::check(request.is_empty())?;
        let seconds: u32 = if id == "datagram-2036" { 0 } else { EPOCH };
        return socket.send_to(&seconds.to_be_bytes(), client).map(drop);
    }
    // Half a second past the hour, on a stratum 2 server.
    let mut reply = [0; 48];
    reply[..4].copy_from_slice(&[0x24, 2, 6, 0xec]);
    for at in [16, 32, 40] {
        reply[at..at + 4].copy_from_slice(&(EPOCH + 3600).to_be_bytes());
        reply[at + 4] = 0x80;
    }
    // An answer that is no good brings another request.
    let mut requests = 1;
    match id {
        "sntp-alarm" => reply[0] |= 0xc0,
        "sntp-mode" => (reply[0], requests) = (0x23, 26),
        "sntp-stratum" => (reply[1], requests) = (16, 26),
        "sntp-unset" => requests = 26,
        "sntp-cookie" => requests = 26,
        _ => (),
    }
    if id == "sntp-unset" {
        reply[40..].fill(0);
    }
    let mut packet = [0; 64];
    packet[..request.len()].copy_from_slice(request);
    for left in (0..requests).rev() {
        // Version 4, client mode, and nothing but a time to send back.
        super::check(packet[0] == 0x23 && packet[1..40] == [0; 39] && packet[48..] == [0; 16])?;
        reply[24..32].copy_from_slice(&packet[40..48]);
        if id == "sntp-cookie" {
            reply[24] ^= 1;
        }
        socket.send_to(&reply, client)?;
        if left > 0 {
            super::check(socket.recv_from(&mut packet)? == (48, client))?;
        }
    }
    Ok(())
}
