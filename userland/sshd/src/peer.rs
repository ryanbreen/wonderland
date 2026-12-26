//! `--allow-peer`: a server for one address alone, which Breenix's tests of itself use.
use std::{
    net::{IpAddr, Shutdown, TcpStream},
    os::fd::OwnedFd,
};

/// Give a connection back if it comes from the address that may have one. Another one is closed
/// before the server has said anything, and counted in `refused`.
pub fn admit(
    client: OwnedFd,
    peer: IpAddr,
    allowed: IpAddr,
    refused: &mut u64,
) -> Option<OwnedFd> {
    if peer == allowed {
        return Some(client);
    }
    *refused += 1;
    // A client that has already sent its version would get a reset from the close alone
    // (RFC 9293, section 3.6.1), and not the end of the stream.
    let _ = TcpStream::from(client).shutdown(Shutdown::Write);
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpListener},
        time::Duration,
    };

    /// Both ends of a connection over loopback, and the address that the client has.
    fn connection() -> (TcpStream, TcpStream, IpAddr) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(30)))
            .unwrap();
        let (server, peer) = listener.accept().unwrap();
        (client, server, peer.ip())
    }

    #[test]
    fn another_peer_reads_the_end_and_is_counted() {
        let (mut client, server, peer) = connection();
        let allowed = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
        let mut refused = 4;
        assert!(admit(server.into(), peer, allowed, &mut refused).is_none());
        assert_eq!(refused, 5);
        let mut said = Vec::new();
        assert_eq!(client.read_to_end(&mut said).unwrap(), 0);
    }

    #[test]
    fn the_allowed_peer_keeps_its_connection() {
        let (mut client, server, peer) = connection();
        let mut refused = 0;
        let server = admit(server.into(), peer, peer, &mut refused).unwrap();
        assert_eq!(refused, 0);
        TcpStream::from(server).write_all(b"SSH").unwrap();
        let mut said = Vec::new();
        client.read_to_end(&mut said).unwrap();
        assert_eq!(said, b"SSH");
    }
}
