//! An unprivileged time server. It is ahead by more than the panic threshold,
//! so the command needs -g to reach the protected clock call.
use std::{
    io,
    net::{SocketAddr, UdpSocket},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Answer a client's first request, and those of its burst, two seconds apart.
pub fn respond(socket: &UdpSocket, request: &[u8], client: SocketAddr) -> io::Result<()> {
    if bu_sys::user_ids().1 == 0 {
        return Err(io::Error::other(
            "clock denial fixture requires an unprivileged account",
        ));
    }
    socket.set_read_timeout(Some(Duration::from_millis(2500)))?;
    answer(socket, request, client)?;
    let mut packet = [0; 512];
    while let Ok((length, client)) = socket.recv_from(&mut packet) {
        answer(socket, &packet[..length], client)?;
    }
    Ok(())
}

fn answer(socket: &UdpSocket, request: &[u8], client: SocketAddr) -> io::Result<()> {
    if !client.ip().is_loopback()
        || request.len() != 48
        || request[0] != 0x23
        || request[40..] == [0; 8]
    {
        return Err(io::Error::other("expected an NTPv4 client request"));
    }
    // Seconds since 1900, and their fraction.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let now = (u64::from(now.as_secs() as u32) + 2_208_988_800 + 2000) << 32
        | (u64::from(now.subsec_nanos()) << 32) / 1_000_000_000;
    let now = now.to_be_bytes();
    let mut reply = [0; 48];
    reply[..4].copy_from_slice(&[0x24, 1, 6, (-20i8) as u8]);
    reply[12..16].copy_from_slice(b"GPS\0");
    reply[16..24].copy_from_slice(&now);
    reply[24..32].copy_from_slice(&request[40..]);
    reply[32..40].copy_from_slice(&now);
    reply[40..].copy_from_slice(&now);
    socket.send_to(&reply, client)?;
    Ok(())
}
