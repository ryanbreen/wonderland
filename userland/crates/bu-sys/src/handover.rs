//! Give a program the terminal of its new session.
use std::{fs::File, io, process::Command};

/// Make this terminal the standard input, output, or error of the next child of the command.
/// The caller keeps no copy of its own. It is for one child only, and
/// `controlling_stdout` comes after it.
///
/// FreeBSD and macOS throw away what nobody has read yet when the leader of a session ends
/// while another process still has its terminal open. std closes the parent's copies only after the
/// child has started another program, and a short one such as echo(1) can have ended by then.
/// So the terminal waits in a socket, which only the child reads.
pub fn give_terminal(command: &mut Command, terminal: File, streams: [bool; 3]) -> io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    return socket::give(command, terminal, streams);
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    {
        let [input, output, errors] = streams;
        if input {
            command.stdin(terminal.try_clone()?);
        }
        if output {
            command.stdout(terminal.try_clone()?);
        }
        if errors {
            command.stderr(terminal);
        }
        Ok(())
    }
}

/// unix(4) and recv(2): a message can hold open files, SCM_RIGHTS.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
mod socket {
    use crate::icmp6::{recvmsg, Header, Vector};
    use std::{
        fs::File,
        io,
        os::{fd::AsRawFd, unix::net::UnixStream, unix::process::CommandExt},
        process::{Command, Stdio},
        ptr::null_mut,
    };

    // SAFETY: the signatures follow send(2) and dup(2).
    unsafe extern "C" {
        fn sendmsg(fd: i32, message: *const Header, flags: i32) -> isize;
        fn dup2(from: i32, to: i32) -> i32;
    }

    /// A cmsghdr of SOL_SOCKET and SCM_RIGHTS with one descriptor, in the words that keep
    /// it aligned: 12 bytes, 4 of padding on FreeBSD, and the number.
    type Control = [u64; 3];
    const NUMBER: usize = if cfg!(target_os = "macos") { 12 } else { 16 };
    const LENGTH: usize = NUMBER + 4;

    fn control(fd: i32) -> Control {
        let mut bytes = [0; 24];
        for (at, word) in [(0, LENGTH as u32), (4, 0xffff), (8, 1), (NUMBER, fd as u32)] {
            bytes[at..at + 4].copy_from_slice(&word.to_ne_bytes());
        }
        let word = |i: usize| u64::from_ne_bytes(std::array::from_fn(|b| bytes[i * 8 + b]));
        [word(0), word(1), word(2)]
    }

    /// Call sendmsg(2) or recvmsg(2) with one byte of data and this control data.
    fn message(control: &mut Control, call: impl FnOnce(*mut Header) -> isize) -> io::Result<()> {
        let mut byte = [0u8; 1];
        let mut vector = Vector { base: byte.as_mut_ptr(), len: 1 };
        let mut header = Header {
            name: null_mut(),
            name_len: 0,
            vectors: &mut vector,
            vectors_len: 1,
            control: control.as_mut_ptr(),
            control_len: LENGTH.next_multiple_of(NUMBER - 8) as u32,
            flags: 0,
        };
        match call(&mut header) {
            1 => Ok(()),
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            _ => Err(io::Error::last_os_error()),
        }
    }

    pub fn give(command: &mut Command, terminal: File, streams: [bool; 3]) -> io::Result<()> {
        let (sender, receiver) = UnixStream::pair()?;
        // SAFETY: the header and all that it points at live through the call.
        message(&mut control(terminal.as_raw_fd()), |header| unsafe {
            sendmsg(sender.as_raw_fd(), header, 0)
        })?;
        // Each stream has a file until the terminal takes its place.
        for (used, set) in streams.into_iter().zip([Command::stdin, Command::stdout, Command::stderr]) {
            if used {
                set(command, Stdio::null());
            }
        }
        let take = move || {
            let mut held: Control = [0; 3];
            // SAFETY: as above. The kernel writes at most the length that the header gives.
            message(&mut held, |header| unsafe { recvmsg(receiver.as_raw_fd(), header, 0) })?;
            // Both systems keep the low byte first, and 12 is the upper half of a word.
            let fd = (held[NUMBER / 8] >> (NUMBER % 8 * 8)) as u32 as i32;
            if held[..2] != control(fd)[..2] {
                return Err(io::ErrorKind::InvalidData.into());
            }
            for (to, used) in (0..).zip(streams) {
                // SAFETY: std has opened each standard stream of the child, and nothing in it
                // owns their numbers.
                if used && unsafe { dup2(fd, to) } < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            crate::launch::inherit(fd, true)
        };
        // SAFETY: the callback owns a socket and plain values, and makes only the system calls
        // recvmsg, dup2, and fcntl, which are async-signal-safe. It takes no lock and no memory.
        unsafe { command.pre_exec(take) };
        Ok(())
    }
}
