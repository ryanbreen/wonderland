//! su --pty: relay between the caller's terminal and the pseudoterminal the
//! command runs on. The caller keeps its terminal to itself, so the command
//! cannot push input into the caller's session.
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    handlers::caught,
    shell,
    signal::{sigaction, Sigaction, SIGINT, SIGPIPE, SIGQUIT, SIGTERM, SIGWINCH},
    terminal::{lflag, set_window_size, window_size, Termios, TCSANOW},
};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::AsFd,
    process::ExitStatus,
    time::Duration,
};

/// EIO: the other side of the pseudoterminal has closed.
const EIO: i32 = 5;

pub enum End {
    Exited(ExitStatus),
    /// A signal ends su, and the command still runs.
    Signal(i32),
    /// The command has ended, and nobody read the last of its output.
    Unread,
}

const ENDING: [i32; 3] = [SIGINT, SIGQUIT, SIGTERM];

pub struct Outer {
    saved: Option<Termios>,
}
impl Outer {
    /// Copy the caller's modes and size to the new terminal. Without a
    /// terminal on standard input, do not echo what is piped in.
    pub fn open(master: &File, slave: &File) -> io::Result<Self> {
        let stdin = io::stdin();
        let saved = bu_sys::terminal_attributes(stdin.as_fd()).ok();
        let mut modes = match saved {
            Some(modes) => modes,
            None => bu_sys::terminal_attributes(slave.as_fd())?,
        };
        if saved.is_none() {
            modes.c_lflag &= !lflag::ECHO;
        }
        bu_sys::set_terminal_attributes(slave.as_fd(), TCSANOW, &modes)?;
        if let Ok(size) = window_size(stdin.as_fd()) {
            set_window_size(master.as_fd(), &size)?;
        }
        for sig in ENDING.into_iter().chain([SIGWINCH]) {
            sigaction(sig, Some(&Sigaction::counted()), None)?;
        }
        Ok(Self { saved })
    }

    /// Relay until the command ends, or until nobody reads its output any more. The
    /// caller's terminal has its modes back then.
    pub fn relay(self, master: File, child: i32) -> io::Result<End> {
        bu_sys::ignore_sigpipe()?;
        match self.copy(master, child) {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(End::Signal(SIGPIPE)),
            end => end,
        }
    }
    fn copy(&self, mut master: File, child: i32) -> io::Result<End> {
        if let Some(mut raw) = self.saved {
            // The BSD backends report a failed conversion; the others cannot fail.
            #[cfg(any(target_os = "macos", target_os = "freebsd"))]
            bu_sys::terminal::cfmakeraw(&mut raw)?;
            #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
            bu_sys::terminal::cfmakeraw(&mut raw);
            bu_sys::set_terminal_attributes(io::stdin().as_fd(), TCSANOW, &raw)?;
        }
        bu_sys::nonblocking(master.as_fd())?;
        let mut stdin = File::from(io::stdin().as_fd().try_clone_to_owned()?);
        let mut pending: Vec<u8> = Vec::new();
        let mut open = true;
        let mut resized = 0;
        let mut buffer = [0; 8192];
        loop {
            if let Some(sig) = ENDING.into_iter().find(|&sig| caught(sig) != 0) {
                return Ok(End::Signal(sig));
            }
            if std::mem::replace(&mut resized, caught(SIGWINCH)) != resized {
                if let Ok(size) = window_size(stdin.as_fd()) {
                    set_window_size(master.as_fd(), &size)?;
                }
            }
            // Drain the command's output before looking at its status.
            match master.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => {
                    show(&buffer[..n])?;
                    continue;
                }
                Err(e) if e.raw_os_error() == Some(EIO) => break,
                Err(e) if transient(&e) => {}
                Err(e) => return Err(e),
            }
            if let Some((_, status)) = shell::wait(child, false, false)? {
                // Output written between the read and the exit.
                while let Ok(n @ 1..) = master.read(&mut buffer) {
                    match show(&buffer[..n]) {
                        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(End::Unread),
                        shown => shown?,
                    }
                }
                return Ok(End::Exited(status));
            }
            let mut fds = [
                Ready::new(master.as_fd(), true, !pending.is_empty()),
                Ready::new(stdin.as_fd(), true, false),
            ];
            let count = if open && pending.is_empty() { 2 } else { 1 };
            // The bound covers a signal or an exit that beats the wait.
            if wait_ready(&mut fds[..count], Some(Duration::from_millis(100))).is_err() {
                continue;
            }
            if count == 2 && fds[1].ready {
                match stdin.read(&mut buffer) {
                    Ok(0) => {
                        open = false;
                        pending.push(4); // VEOF
                    }
                    Ok(n) => pending.extend(&buffer[..n]),
                    Err(e) if transient(&e) => {}
                    Err(e) => return Err(e),
                }
            }
            if !pending.is_empty() {
                match master.write(&pending) {
                    Ok(n) => drop(pending.drain(..n)),
                    Err(e) if transient(&e) => {}
                    Err(e) if e.raw_os_error() == Some(EIO) => break,
                    Err(e) => return Err(e),
                }
            }
        }
        let ended = shell::wait(child, true, false)?;
        ended
            .map(|(_, status)| End::Exited(status))
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}
impl Drop for Outer {
    fn drop(&mut self) {
        if let Some(saved) = &self.saved {
            let _ = bu_sys::set_terminal_attributes(io::stdin().as_fd(), TCSANOW, saved);
        }
    }
}
/// `bu_sys::stdout` would pass over a reader that has gone when the caller ignores
/// SIGPIPE, and the relay would go on for as long as the command does.
fn show(bytes: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(bytes)?;
    out.flush()
}
fn transient(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    const RELAY: &str = "PROXY_TEST_RELAY";
    const STOPPED: i32 = 70;
    const TEST: &str = "proxy::tests::a_reader_that_leaves_ends_the_relay";

    /// `su --pty -c yes | head -1` from a caller that ignores SIGPIPE. This process
    /// is that caller, and the same test in a second process is su.
    #[test]
    fn a_reader_that_leaves_ends_the_relay() {
        if std::env::var_os(RELAY).is_some() {
            bu_sys::quiet_sigpipe();
            let (master, slave) = bu_sys::process::terminal_pair().unwrap();
            let outer = Outer::open(&master, &slave).unwrap();
            // It ends some time, so that a relay that goes on fails here.
            let mut child = Command::new("sh")
                .args(["-c", "yes | head -c 3000000"])
                .stdin(slave.try_clone().unwrap())
                .stdout(slave)
                .stderr(Stdio::null())
                .spawn()
                .unwrap();
            let end = outer.relay(master, child.id() as i32).unwrap();
            let _ = child.kill();
            std::process::exit(match end {
                End::Signal(SIGPIPE) => STOPPED,
                _ => 1,
            });
        }
        let mut su = Command::new(std::env::current_exe().unwrap());
        su.args(["--exact", TEST])
            .env(RELAY, "1")
            // Where a test has a process to itself, as with --release, the harness would start a
            // third one, and keep its output and its status. With this name it runs the test here.
            .env("__RUST_TEST_INVOKE", TEST)
            .stdin(Stdio::null())
            .stdout(Stdio::piped());
        // Rust ignores the signal, and the child inherits that.
        let mut su = bu_sys::preserve_sigpipe(&mut su).spawn().unwrap();
        let mut reader = su.stdout.take().unwrap();
        let mut seen = Vec::new();
        while !seen.ends_with(b"\ny\r\n") {
            let mut byte = [0];
            reader.read_exact(&mut byte).unwrap();
            seen.push(byte[0]);
        }
        drop(reader);
        assert_eq!(su.wait().unwrap().code(), Some(STOPPED));
    }
}
