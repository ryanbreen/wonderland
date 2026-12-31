//! Sockets of any family, by the numbers of socket(2) and an address whose bytes the caller
//! gives, for socat. The standard library knows only the families of IP and of paths.
use crate::{
    icmp6::{control_header, recvmsg, Header, Vector},
    numbers,
};
use std::{
    fmt, io,
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
};

// SAFETY: the signatures follow bind(2), connect(2), sendto(2), accept(2), and getsockname(2),
// with an address passed as bytes.
unsafe extern "C" {
    fn bind(fd: i32, address: *const u8, len: u32) -> i32;
    fn connect(fd: i32, address: *const u8, len: u32) -> i32;
    fn sendto(fd: i32, data: *const u8, len: usize, flags: i32, to: *const u32, to_len: u32)
        -> isize;
    fn accept(fd: i32, address: *mut u8, len: *mut u32) -> i32;
    fn getsockname(fd: i32, address: *mut u8, len: *mut u32) -> i32;
}

/// The size of struct sockaddr_storage, which holds the address of any family.
const ROOM: usize = 128;
/// Whether the first byte of an address is its length, and the second its family.
const BSD: bool = cfg!(any(target_os = "macos", target_os = "freebsd"));

/// The address of a socket.
#[derive(Clone, Copy)]
#[repr(align(8))]
pub struct Place {
    bytes: [u8; ROOM],
    len: u8,
}
impl Place {
    /// An address of this family, with what comes after the family. None if that is too long.
    pub fn new(family: u16, rest: &[u8]) -> Option<Self> {
        let mut bytes = [0; ROOM];
        let len = u8::try_from(2 + rest.len()).ok()?;
        bytes.get_mut(2..2 + rest.len())?.copy_from_slice(rest);
        let head = match BSD {
            true => [len, u8::try_from(family).ok()?],
            false => family.to_ne_bytes(),
        };
        bytes[..2].copy_from_slice(&head);
        Some(Self { bytes, len })
    }
    /// What the kernel wrote, which can say that the address is longer than its room.
    fn taken(bytes: [u8; ROOM], len: u32) -> Self {
        let len = len.min(ROOM as u32) as u8;
        Self { bytes, len }
    }
    /// The number of the family, or 0 for a peer without an address.
    pub fn family(&self) -> u16 {
        match (self.len, BSD) {
            (0 | 1, _) => 0,
            (_, true) => self.bytes[1].into(),
            (_, false) => u16::from_ne_bytes([self.bytes[0], self.bytes[1]]),
        }
    }
    /// What comes after the family.
    pub fn rest(&self) -> &[u8] {
        &self.bytes[2.min(self.len.into())..self.len.into()]
    }
    /// The length with the family.
    pub fn length(&self) -> usize {
        self.len.into()
    }
}
impl PartialEq for Place {
    fn eq(&self, other: &Self) -> bool {
        self.family() == other.family() && self.rest() == other.rest()
    }
}
impl fmt::Debug for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {:?}", self.family(), self.rest())
    }
}

fn checked(result: i32) -> io::Result<i32> {
    match result {
        ..0 => Err(io::Error::last_os_error()),
        _ => Ok(result),
    }
}

/// A new socket, which a program run later does not get.
pub fn open(family: i32, kind: i32, protocol: i32) -> io::Result<OwnedFd> {
    let fd = numbers::open_socket(family, kind, protocol)?;
    crate::launch::inherit(fd.as_raw_fd(), true)?;
    Ok(fd)
}
pub fn set_local(fd: BorrowedFd<'_>, to: &Place) -> io::Result<()> {
    // SAFETY: the address is aligned, initialized, and live for the call, which reads no more of
    // it than its length.
    checked(unsafe { bind(fd.as_raw_fd(), to.bytes.as_ptr(), to.len.into()) }).map(drop)
}
pub fn set_remote(fd: BorrowedFd<'_>, to: &Place) -> io::Result<()> {
    // SAFETY: as in `set_local`.
    checked(unsafe { connect(fd.as_raw_fd(), to.bytes.as_ptr(), to.len.into()) }).map(drop)
}
/// The next connection of a socket that listens, and who made it.
pub fn take(fd: BorrowedFd<'_>) -> io::Result<(OwnedFd, Place)> {
    let mut place = Place::taken([0; ROOM], ROOM as u32);
    let mut len = ROOM as u32;
    // SAFETY: the kernel writes at most `len` bytes to the live, aligned address, and the length
    // to the live integer.
    let new = checked(unsafe { accept(fd.as_raw_fd(), place.bytes.as_mut_ptr(), &mut len) })?;
    // SAFETY: the descriptor is new, so nothing else owns it.
    let new = unsafe { OwnedFd::from_raw_fd(new) };
    crate::launch::inherit(new.as_raw_fd(), true)?;
    Ok((new, Place::taken(place.bytes, len)))
}
/// The address of the socket itself.
pub fn local(fd: BorrowedFd<'_>) -> io::Result<Place> {
    let mut place = Place::taken([0; ROOM], ROOM as u32);
    let mut len = ROOM as u32;
    // SAFETY: as in `take`.
    checked(unsafe { getsockname(fd.as_raw_fd(), place.bytes.as_mut_ptr(), &mut len) })?;
    Ok(Place::taken(place.bytes, len))
}
/// Send one packet, to the address given or to the one that the socket is connected to.
pub fn send(fd: BorrowedFd<'_>, data: &[u8], to: Option<&Place>) -> io::Result<usize> {
    let (at, len) = to.map_or((std::ptr::null(), 0), |to| (to.bytes.as_ptr(), to.len.into()));
    // SAFETY: the data and the aligned address are live for the call, which only reads them,
    // within the lengths given. A null address has the length 0.
    let sent = unsafe { sendto(fd.as_raw_fd(), data.as_ptr(), data.len(), 0, at.cast(), len) };
    usize::try_from(sent).map_err(|_| io::Error::last_os_error())
}

/// The control message with what packet(7) says about a packet, PACKET_AUXDATA: its length with
/// the header, SOL_PACKET, and its type.
const EXTRA: (usize, i32, i32) = (36, 263, 8);
/// Ask for the VLAN tags that `receive` puts back.
pub fn want_tags(fd: BorrowedFd<'_>) -> io::Result<()> {
    if BSD {
        return Err(io::ErrorKind::Unsupported.into());
    }
    crate::socket::set_bytes(fd, EXTRA.1, EXTRA.2, &1i32.to_ne_bytes())
}
/// Receive one packet and who sent it, with the type and the number of the VLAN whose tag the
/// kernel took out of the packet, if `want_tags` asked for that.
pub fn receive(
    fd: BorrowedFd<'_>,
    buffer: &mut [u8],
) -> io::Result<(usize, Place, Option<[u8; 4]>)> {
    let mut place = Place::taken([0; ROOM], ROOM as u32);
    let mut control = [0u64; 8];
    let mut vector = Vector {
        base: buffer.as_mut_ptr(),
        len: buffer.len(),
    };
    let mut header = Header {
        name: place.bytes.as_mut_ptr().cast(),
        name_len: ROOM as u32,
        vectors: &mut vector,
        vectors_len: 1,
        control: control.as_mut_ptr(),
        control_len: size_of_val(&control) as _,
        flags: 0,
    };
    // SAFETY: the address, the vector, the buffer, and the control buffer are distinct live
    // buffers of the lengths given.
    let got = unsafe { recvmsg(fd.as_raw_fd(), &mut header, 0) };
    let got = usize::try_from(got).map_err(|_| io::Error::last_os_error())?;
    let (len, control_len) = (header.name_len, header.control_len as usize);
    let control = control.map(u64::to_ne_bytes);
    let extra = control.as_flattened();
    let tag = if !BSD && control_len >= EXTRA.0 && control_header(extra) == Some(EXTRA) {
        tag(&extra[16..36])
    } else {
        None
    };
    Ok((got, Place::taken(place.bytes, len), tag))
}
/// The tag of struct tpacket_auxdata: the status, two lengths, two offsets, the number of the
/// VLAN, and its type.
fn tag(extra: &[u8]) -> Option<[u8; 4]> {
    const HAS_TAG: u32 = 1 << 4;
    const HAS_TYPE: u32 = 1 << 6;
    let status = u32::from_ne_bytes(extra[..4].try_into().ok()?);
    let half = |at: usize| u16::from_ne_bytes([extra[at], extra[at + 1]]).to_be_bytes();
    let kind = match status & HAS_TYPE {
        0 => [0x81, 0],
        _ => half(18),
    };
    let number = half(16);
    (status & HAS_TAG != 0).then_some([kind[0], kind[1], number[0], number[1]])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::UdpSocket, os::fd::AsFd};

    #[test]
    fn packets_and_addresses_go_both_ways() {
        let one = open(2, 2, 17).unwrap();
        let any = Place::new(2, &[0, 0, 127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        set_local(one.as_fd(), &any).unwrap();
        let own = local(one.as_fd()).unwrap();
        assert_eq!((own.family(), own.length(), &own.rest()[2..6]), (2, 16, &[127, 0, 0, 1][..]));
        let other = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = other.local_addr().unwrap().port();
        let mut there = own.rest().to_vec();
        there[..2].copy_from_slice(&port.to_be_bytes());
        let there = Place::new(2, &there).unwrap();
        assert_eq!(send(one.as_fd(), b"hello", Some(&there)).unwrap(), 5);
        let mut buffer = [0; 9];
        let (count, from) = other.recv_from(&mut buffer).unwrap();
        assert_eq!(&buffer[..count], b"hello");
        assert_eq!(from.port().to_be_bytes(), own.rest()[..2]);
        other.send_to(b"answer that is cut", from).unwrap();
        let (count, from, tag) = receive(one.as_fd(), &mut buffer).unwrap();
        assert_eq!((&buffer[..count], from, tag), (&b"answer th"[..], there, None));
        assert!(Place::new(2, &[0; ROOM - 2]).is_some());
        assert!(Place::new(2, &[0; ROOM - 1]).is_none());
    }

    #[test]
    fn a_tag_comes_with_or_without_its_type() {
        let mut extra = [0; 20];
        assert_eq!(tag(&extra), None);
        extra[..4].copy_from_slice(&0x10u32.to_ne_bytes());
        extra[16..18].copy_from_slice(&0x2005u16.to_ne_bytes());
        assert_eq!(tag(&extra), Some([0x81, 0, 0x20, 5]));
        extra[..4].copy_from_slice(&0x50u32.to_ne_bytes());
        extra[18..].copy_from_slice(&0x88a8u16.to_ne_bytes());
        assert_eq!(tag(&extra), Some([0x88, 0xa8, 0x20, 5]));
    }
}
