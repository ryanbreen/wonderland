//! Who sent a message to a local socket, as the kernel says it: unix(7), SO_PASSCRED and SCM_CREDENTIALS. A sender can name
//! another process or user only with the privilege for it. Linux and Breenix have this.
use std::{io, os::unix::net::UnixDatagram};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sender {
    pub pid: u32,
    pub uid: u32,
}

/// Have the kernel say who sends the messages that come from now on.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn ask(socket: &UnixDatagram) -> io::Result<()> {
    use std::os::fd::AsFd;
    const SOL_SOCKET: i32 = 1;
    const SO_PASSCRED: i32 = 16;
    crate::socket::set_bytes(socket.as_fd(), SOL_SOCKET, SO_PASSCRED, &1i32.to_ne_bytes())
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn ask(_: &UnixDatagram) -> io::Result<()> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Take a message, and who sent it if that was asked for. Open files that come with it are closed.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn receive(socket: &UnixDatagram, buffer: &mut [u8]) -> io::Result<(usize, Option<Sender>)> {
    use crate::passing::message;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    /// Room for a cmsghdr of 16 bytes and a ucred, which is a process, a user, and a group.
    const ROOM: usize = 32;
    let mut held = [0_u64; ROOM / 8];
    // SAFETY: the header and all that it points at live through the call. The kernel writes at most the lengths that it gives.
    let (count, filled) = message((buffer.as_mut_ptr(), buffer.len()), &mut held, ROOM, |header| unsafe {
        crate::icmp6::recvmsg(socket.as_raw_fd(), header, 0)
    })?;
    let mut bytes = [0; ROOM];
    for (to, word) in bytes.chunks_mut(8).zip(held) {
        to.copy_from_slice(&word.to_ne_bytes());
    }
    let mut sender = None;
    let mut rest = &bytes[..filled.min(ROOM)];
    while let Some((head, _)) = rest.split_first_chunk::<16>() {
        let word = |at: usize| rest.get(at..at + 4).map_or(0, |b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]));
        let length = u64::from_ne_bytes(std::array::from_fn(|i| head[i])) as usize;
        if length < 16 || length > rest.len() {
            break;
        }
        match (word(8), word(12)) {
            (1, 2) if length >= 28 => sender = Some(Sender { pid: word(16), uid: word(20) }),
            (1, 1) => {
                for at in (16..length).step_by(4) {
                    // SAFETY: the kernel has just made this number for this process, and nothing else owns it.
                    drop(unsafe { OwnedFd::from_raw_fd(word(at) as i32) });
                }
            }
            _ => {}
        }
        rest = rest.get(length.next_multiple_of(8)..).unwrap_or_default();
    }
    // A kernel that cannot say it gives the process 0.
    Ok((count, sender.filter(|sender| sender.pid != 0)))
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn receive(socket: &UnixDatagram, buffer: &mut [u8]) -> io::Result<(usize, Option<Sender>)> {
    Ok((socket.recv(buffer)?, None))
}

#[cfg(all(test, any(target_os = "linux", target_os = "breenix")))]
mod tests {
    use super::*;

    #[test]
    fn the_kernel_says_who_sent_a_message() {
        let (ours, theirs) = UnixDatagram::pair().unwrap();
        let mut buffer = [0; 8];
        ours.send(b"a").unwrap();
        assert_eq!(receive(&theirs, &mut buffer).unwrap(), (1, None));
        ask(&theirs).unwrap();
        ours.send(b"bc").unwrap();
        let (count, sender) = receive(&theirs, &mut buffer).unwrap();
        assert_eq!((count, sender.unwrap().pid), (2, std::process::id()));
    }
}
