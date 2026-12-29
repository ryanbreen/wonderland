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

/// Call sendmsg(2) or recvmsg(2) with this data and control data.
fn message(data: (*mut u8, usize), control: &mut Control, call: impl FnOnce(*mut Header) -> isize) -> io::Result<usize> {
    let mut vector = Vector { base: data.0, len: data.1 };
    let mut header = Header {
        name: null_mut(),
        name_len: 0,
        vectors: &mut vector,
        vectors_len: 1,
        control: control.as_mut_ptr(),
        // With room for no more than one, no other file comes in.
        control_len: LENGTH as _,
        flags: 0,
    };
    usize::try_from(call(&mut header)).map_err(|_| io::Error::last_os_error())
}

/// Send one byte, and an open file with it.
pub fn send_file(socket: &UnixStream, byte: u8, file: BorrowedFd<'_>) -> io::Result<()> {
    let mut data = [byte];
    // SAFETY: the header and all that it points at live through the call, which only reads them. The file is open.
    let sent = message((data.as_mut_ptr(), 1), &mut control(file.as_raw_fd()), |header| unsafe { sendmsg(socket.as_raw_fd(), header, 0) })?;
    if sent == 1 { Ok(()) } else { Err(io::ErrorKind::WriteZero.into()) }
}

/// Read once, and take the open file that comes with the bytes, if there is one. No program that is run later gets it.
/// This takes no lock and no memory.
pub fn receive_file(socket: &UnixStream, buffer: &mut [u8]) -> io::Result<(usize, Option<File>)> {
    let mut held: Control = [0; 3];
    // SAFETY: the header and all that it points at live through the call. The kernel writes at most the lengths that it gives.
    let count = message((buffer.as_mut_ptr(), buffer.len()), &mut held, |header| unsafe { recvmsg(socket.as_raw_fd(), header, 0) })?;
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
}
