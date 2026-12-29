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

#[cfg(any(target_os = "macos", target_os = "freebsd"))]
mod socket {
    use crate::passing::{receive_file, send_file};
    use std::{
        fs::File,
        io,
        os::{
            fd::{AsFd, IntoRawFd},
            unix::{net::UnixStream, process::CommandExt},
        },
        process::{Command, Stdio},
    };

    // SAFETY: the signature follows dup(2).
    unsafe extern "C" {
        fn dup2(from: i32, to: i32) -> i32;
    }

    pub fn give(command: &mut Command, terminal: File, streams: [bool; 3]) -> io::Result<()> {
        let (sender, receiver) = UnixStream::pair()?;
        send_file(&sender, 0, terminal.as_fd())?;
        // Each stream has a file until the terminal takes its place.
        for (used, set) in streams.into_iter().zip([Command::stdin, Command::stdout, Command::stderr]) {
            if used {
                set(command, Stdio::null());
            }
        }
        let take = move || {
            let (_, Some(terminal)) = receive_file(&receiver, &mut [0])? else {
                return Err(io::ErrorKind::InvalidData.into());
            };
            // It stays open until the child runs its program.
            let fd = terminal.into_raw_fd();
            for (to, used) in (0..).zip(streams) {
                // SAFETY: std has opened each standard stream of the child, and nothing in it
                // owns their numbers.
                if used && unsafe { dup2(fd, to) } < 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        };
        // SAFETY: the callback owns a socket and plain values, and makes only the system calls
        // recvmsg, dup2, and fcntl, which are async-signal-safe. It takes no lock and no memory.
        unsafe { command.pre_exec(take) };
        Ok(())
    }
}
