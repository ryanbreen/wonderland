//! Give an open file to another process through a local socket: unix(7), SCM_RIGHTS.
use crate::icmp6::{recvmsg, Header, Vector};
use std::{
    fs::File,
    io,
    os::{
        fd::{AsRawFd, BorrowedFd, FromRawFd},
        unix::net::UnixStream,
    },
    ptr::null_mut,
};

// SAFETY: the signature follows sendmsg(2).
unsafe extern "C" {
    fn sendmsg(fd: i32, message: *const Header, flags: i32) -> isize;
}

/// A cmsghdr: a length, the level SOL_SOCKET, the type SCM_RIGHTS, and then the number. The length is a size_t on Linux and
/// Breenix, and has 32 bits on the BSDs. FreeBSD puts 4 bytes of padding before the number.
type Control = [u64; 3];
const LINUX: bool = cfg!(any(target_os = "linux", target_os = "breenix"));
const HEAD: usize = if LINUX { 8 } else { 4 };
const NUMBER: usize = if cfg!(target_os = "macos") { 12 } else { 16 };
const LENGTH: usize = NUMBER + 4;
/// FreeBSD drops the file when the room is shorter than its padded record, which leaves room for a second number.
const ROOM: usize = if cfg!(target_os = "freebsd") { size_of::<Control>() } else { LENGTH };

fn control(fd: i32) -> Control {
    let mut bytes = [0; 24];
    for (at, word) in [(0, LENGTH as u32), (HEAD, if LINUX { 1 } else { 0xffff }), (HEAD + 4, 1), (NUMBER, fd as u32)] {
        bytes[at..at + 4].copy_from_slice(&word.to_ne_bytes());
    }
    std::array::from_fn(|i| u64::from_ne_bytes(std::array::from_fn(|b| bytes[i * 8 + b])))
}

/// The number in the control data, if that is one open file and nothing else.
fn number(held: &Control) -> Option<i32> {
    let mut bytes = [0; 4];
    let word = held[NUMBER / 8].to_ne_bytes();
    bytes.copy_from_slice(&word[NUMBER % 8..NUMBER % 8 + 4]);
    let fd = i32::from_ne_bytes(bytes);
    (*held == control(fd)).then_some(fd)
}

/// The two numbers in the control data, if somebody sent a second file in the room that is for one.
#[cfg(target_os = "freebsd")]
fn two(held: &Control) -> Option<[i32; 2]> {
    let mut one = control(0);
    one[0] += (ROOM - LENGTH) as u64;
    let numbers = held[2].to_ne_bytes();
    let number = |at: usize| i32::from_ne_bytes(std::array::from_fn(|b| numbers[at + b]));
    (held[..2] == one[..2]).then(|| [number(0), number(4)])
}

/// Call sendmsg(2) or recvmsg(2) with this data and this much control data. The result is how much there was of both.
pub(crate) fn message(
    data: (*mut u8, usize),
    control: &mut [u64],
    room: usize,
    call: impl FnOnce(*mut Header) -> isize,
) -> io::Result<(usize, usize)> {
    assert!(room <= size_of_val(control));
    let mut vector = Vector { base: data.0, len: data.1 };
    let mut header = Header {
        name: null_mut(),
        name_len: 0,
        vectors: &mut vector,
        vectors_len: 1,
        control: control.as_mut_ptr(),
        control_len: room as _,
        flags: 0,
    };
    let count = usize::try_from(call(&mut header)).map_err(|_| io::Error::last_os_error())?;
    Ok((count, header.control_len as usize))
}

/// Send one byte, and an open file with it.
pub fn send_file(socket: &UnixStream, byte: u8, file: BorrowedFd<'_>) -> io::Result<()> {
    let mut data = [byte];
    // SAFETY: the header and all that it points at live through the call, which only reads them. The file is open.
    let (sent, _) = message((data.as_mut_ptr(), 1), &mut control(file.as_raw_fd()), LENGTH, |header| unsafe { sendmsg(socket.as_raw_fd(), header, 0) })?;
    if sent == 1 { Ok(()) } else { Err(io::ErrorKind::WriteZero.into()) }
}

/// Read once, and take the open file that comes with the bytes, if there is one. No program that is run later gets it.
/// This takes no lock and no memory.
pub fn receive_file(socket: &UnixStream, buffer: &mut [u8]) -> io::Result<(usize, Option<File>)> {
    let mut held: Control = [0; 3];
    // With room for no more than one, no other file comes in, except on FreeBSD.
    // SAFETY: the header and all that it points at live through the call. The kernel writes at most the lengths that it gives.
    let (count, _) = message((buffer.as_mut_ptr(), buffer.len()), &mut held, ROOM, |header| unsafe { recvmsg(socket.as_raw_fd(), header, 0) })?;
    // No document gives the padding a value.
    #[cfg(target_os = "freebsd")]
    {
        held[1] &= 0xffff_ffff;
    }
    #[cfg(target_os = "freebsd")]
    if let Some(numbers) = two(&held) {
        for fd in numbers {
            // SAFETY: the kernel has just made both numbers for this process, and nothing else owns them.
            drop(unsafe { File::from_raw_fd(fd) });
        }
        return Ok((count, None));
    }
    let Some(fd) = number(&held) else { return Ok((count, None)) };
    // SAFETY: the kernel has just made this number for this process, and nothing else owns it.
    let file = unsafe { File::from_raw_fd(fd) };
    crate::launch::inherit(fd, true)?;
    Ok((count, Some(file)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::{Read, Write}, os::fd::AsFd};

    #[test]
    fn a_file_comes_with_its_byte_and_no_other_does() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (mut far, near) = UnixStream::pair().unwrap();
        send_file(&ours, b'a', near.as_fd()).unwrap();
        drop(near);
        (&ours).write_all(b"bc").unwrap();
        let mut buffer = [0; 8];
        let (count, file) = receive_file(&theirs, &mut buffer).unwrap();
        let mut got = buffer[..count].to_vec();
        file.unwrap().write_all(b"through").unwrap();
        while got.len() < 3 {
            let (count, file) = receive_file(&theirs, &mut buffer).unwrap();
            assert!(file.is_none());
            got.extend_from_slice(&buffer[..count]);
        }
        assert_eq!(got, b"abc");
        let mut said = String::new();
        // The copy that came is closed, so there is an end.
        far.read_to_string(&mut said).unwrap();
        assert_eq!(said, "through");
        drop(ours);
        assert_eq!(receive_file(&theirs, &mut buffer).unwrap().0, 0);
    }

    #[cfg(target_os = "freebsd")]
    #[test]
    fn two_files_at_once_are_both_closed() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (mut far, near) = UnixStream::pair().unwrap();
        let fd = near.as_raw_fd();
        let mut both = control(fd);
        both[0] += 4;
        both[2] |= (fd as u64) << 32;
        // SAFETY: the header and all that it points at live through the call, and the file is open.
        let sent = message((&mut b'x', 1), &mut both, ROOM, |header| unsafe { sendmsg(ours.as_raw_fd(), header, 0) });
        assert_eq!(sent.unwrap().0, 1);
        drop(near);
        let (count, file) = receive_file(&theirs, &mut [0; 8]).unwrap();
        assert!(count == 1 && file.is_none());
        assert_eq!(far.read(&mut [0; 8]).unwrap(), 0);
    }
}
