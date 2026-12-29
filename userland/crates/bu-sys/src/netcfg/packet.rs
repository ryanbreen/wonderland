//! Packet sockets (packet(7)): an AF_PACKET datagram socket that sends and
//! receives one link-layer protocol's payloads, as arping(8) does with ARP.
//!
//! Linux and Breenix take the same numbers and `struct sockaddr_ll`, from
//! packet(7) and the rust-lang libc crate. Other hosts have no packet
//! sockets, so opening one there is unsupported.
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

/// A link-layer address as `struct sockaddr_ll` gives it: the interface's
/// index, the protocol (host order), the hardware type, the packet type a
/// received frame had (`PACKET_HOST` is 0, `PACKET_BROADCAST` 1), and the
/// hardware address.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LinkAddress {
    pub ifindex: i32,
    pub protocol: u16,
    pub hatype: u16,
    pub pkttype: u8,
    pub address: Vec<u8>,
}

/// packet(7): sll_family, sll_protocol (network order), sll_ifindex,
/// sll_hatype, sll_pkttype, sll_halen, and eight bytes of sll_addr.
const SOCKADDR_LL: usize = 20;
/// AF_PACKET and SOCK_DGRAM (the libc crate's Linux values).
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const AF_PACKET: i32 = 17;
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const SOCK_DGRAM: i32 = 2;
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const SOCK_RAW: i32 = 3;
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const SOCK_CLOEXEC: i32 = 0x80000;
/// recv(2)'s MSG_DONTWAIT.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const MSG_DONTWAIT: i32 = 0x40;
/// It makes recv(2) answer with a packet's own length, also when the buffer is shorter.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const MSG_TRUNC: i32 = 0x20;

#[cfg_attr(not(any(target_os = "linux", target_os = "breenix")), allow(dead_code))]
impl LinkAddress {
    fn encode(&self) -> io::Result<[u8; SOCKADDR_LL]> {
        if self.address.len() > 8 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut raw = [0u8; SOCKADDR_LL];
        raw[0..2].copy_from_slice(&17u16.to_ne_bytes());
        raw[2..4].copy_from_slice(&self.protocol.to_be_bytes());
        raw[4..8].copy_from_slice(&self.ifindex.to_ne_bytes());
        raw[8..10].copy_from_slice(&self.hatype.to_ne_bytes());
        raw[10] = self.pkttype;
        raw[11] = self.address.len() as u8;
        raw[12..12 + self.address.len()].copy_from_slice(&self.address);
        Ok(raw)
    }

    fn decode(raw: &[u8; SOCKADDR_LL]) -> Self {
        let length = usize::from(raw[11]).min(8);
        Self {
            protocol: u16::from_be_bytes([raw[2], raw[3]]),
            ifindex: i32::from_ne_bytes([raw[4], raw[5], raw[6], raw[7]]),
            hatype: u16::from_ne_bytes([raw[8], raw[9]]),
            pkttype: raw[10],
            address: raw[12..12 + length].to_vec(),
        }
    }
}

/// A packet's length, who sent it, and when it came, since 1970.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
type Received = (usize, LinkAddress, Option<std::time::Duration>);

/// An AF_PACKET datagram socket.
pub struct PacketSocket {
    fd: OwnedFd,
}

impl AsFd for PacketSocket {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod c {
    // SAFETY: the signatures follow bind(2) and sendto(2), with the address passed as bytes.
    unsafe extern "C" {
        pub fn bind(fd: i32, addr: *const u8, len: u32) -> i32;
        pub fn sendto(fd: i32, buf: *const u8, len: usize, flags: i32, to: *const u32, tolen: u32)
            -> isize;
    }
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
impl PacketSocket {
    /// socket(AF_PACKET, SOCK_DGRAM, protocol), which packet(7) gives only
    /// to a privileged process (CAP_NET_RAW).
    pub fn open(protocol: u16) -> io::Result<Self> {
        let wire = i32::from(protocol.to_be());
        let fd = crate::numbers::open_socket(AF_PACKET, SOCK_DGRAM | SOCK_CLOEXEC, wire)?;
        Ok(Self { fd })
    }

    /// A socket for all that passes: with SOCK_RAW a packet has its link's header.
    pub(crate) fn capture(whole: bool, protocol: u16) -> io::Result<Self> {
        let kind = if whole { SOCK_RAW } else { SOCK_DGRAM };
        let wire = i32::from(protocol.to_be());
        let fd = crate::numbers::open_socket(AF_PACKET, kind | SOCK_CLOEXEC, wire)?;
        Ok(Self { fd })
    }

    /// Take only `to`'s protocol on its interface (bind(2)).
    pub fn bind(&self, to: &LinkAddress) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let raw = to.encode()?;
        // SAFETY: the 20-byte sockaddr_ll is readable for this call.
        if unsafe { c::bind(self.fd.as_raw_fd(), raw.as_ptr(), SOCKADDR_LL as u32) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Send one payload to `to`, behind the header the kernel builds.
    pub fn send_to(&self, payload: &[u8], to: &LinkAddress) -> io::Result<usize> {
        use std::os::fd::AsRawFd;
        let raw = to.encode()?;
        // SAFETY: the payload and the 20-byte sockaddr_ll are readable for
        // this call; sendto(2) writes neither.
        let n = unsafe {
            c::sendto(
                self.fd.as_raw_fd(),
                payload.as_ptr(),
                payload.len(),
                0,
                raw.as_ptr().cast(),
                SOCKADDR_LL as u32,
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(n as usize)
    }

    /// Receive one waiting payload and who sent it, without blocking; the
    /// error is WouldBlock when none waits.
    pub fn receive(&self, buffer: &mut [u8]) -> io::Result<(usize, LinkAddress)> {
        let (length, from, _) = self.receive_with(buffer, 0)?;
        Ok((length.min(buffer.len()), from))
    }
    /// The same with the packet's own length, which can be more than there was room for, and when
    /// it came, if SO_TIMESTAMPNS asked for that.
    pub(crate) fn receive_whole(&self, buffer: &mut [u8]) -> io::Result<Received> {
        self.receive_with(buffer, MSG_TRUNC)
    }
    fn receive_with(&self, buffer: &mut [u8], more: i32) -> io::Result<Received> {
        use crate::icmp6::{control_header, recvmsg, Header, Vector};
        use std::os::fd::AsRawFd;
        /// The control message of SO_TIMESTAMPNS: a struct timespec.
        const STAMP: (usize, i32, i32) = (32, 1, 35);
        // Words, as the kernel's records want them.
        let mut raw = [0u32; SOCKADDR_LL / 4];
        let mut control = [0u64; 8];
        let mut vector = Vector {
            base: buffer.as_mut_ptr(),
            len: buffer.len(),
        };
        let mut header = Header {
            name: raw.as_mut_ptr().cast(),
            name_len: SOCKADDR_LL as u32,
            vectors: &mut vector,
            vectors_len: 1,
            control: control.as_mut_ptr(),
            control_len: size_of_val(&control),
            flags: 0,
        };
        // SAFETY: the address, the vector, the buffer, and the control buffer are distinct live
        // buffers of the lengths given.
        let n = unsafe { recvmsg(self.fd.as_raw_fd(), &mut header, MSG_DONTWAIT | more) };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        if header.name_len < 12 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let stamped = header.control_len >= STAMP.0
            && control_header(control.map(u64::to_ne_bytes).as_flattened()) == Some(STAMP);
        let time = stamped.then(|| std::time::Duration::new(control[2], control[3] as u32));
        let mut address = [0; SOCKADDR_LL];
        address.copy_from_slice(raw.map(u32::to_ne_bytes).as_flattened());
        Ok((n as usize, LinkAddress::decode(&address), time))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
impl PacketSocket {
    pub fn open(_: u16) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn bind(&self, _: &LinkAddress) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn send_to(&self, _: &[u8], _: &LinkAddress) -> io::Result<usize> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn receive(&self, _: &mut [u8]) -> io::Result<(usize, LinkAddress)> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_address_round_trips_through_sockaddr_ll() {
        let address = LinkAddress {
            ifindex: 2,
            protocol: 0x0806,
            hatype: 1,
            pkttype: 1,
            address: vec![0xff; 6],
        };
        let raw = address.encode().unwrap();
        assert_eq!(&raw[2..4], &[0x08, 0x06]);
        assert_eq!(raw[11], 6);
        assert_eq!(LinkAddress::decode(&raw), address);
        let long = LinkAddress { address: vec![0; 9], ..address };
        assert!(long.encode().is_err());
    }
}
