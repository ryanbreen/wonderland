//! The client in control mode: it carries lines between the server and the program that started it.
use crate::wire::{self, Kind, Taken};
use bu_mux::{
    front::{write_out, Front, Lent},
    wire::Frames,
};
use bu_sys::{
    events::Poller,
    handlers,
    signal::{self, Sigaction, Signal, SignalSet},
    terminal::{iflag, oflag, TCSANOW},
    Termios,
};
use std::{
    io::{self, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    process::ExitCode,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
        Arc,
    },
    thread,
    time::Duration,
};

const ENDS: [Signal; 2] = [Signal::TERM, Signal::HUP];

/// The terminal of `-CC`, where the lines stand within a device control string.
struct Quiet(Option<Termios>);

impl Quiet {
    fn new(is_wanted: bool) -> io::Result<Self> {
        if !is_wanted { return Ok(Self(None)); }
        let stdin = io::stdin();
        let before = bu_sys::terminal_attributes(stdin.as_fd())?;
        let mut modes = before;
        let _ = bu_sys::terminal::cfmakeraw(&mut modes);
        modes.c_iflag |= iflag::ICRNL;
        modes.c_oflag |= oflag::OPOST | oflag::ONLCR;
        bu_sys::set_terminal_attributes(stdin.as_fd(), TCSANOW, &modes)?;
        let _ = write_out(b"\x1bP1000p");
        Ok(Self(Some(before)))
    }

    /// The last words, and the terminal as it was.
    fn leave(&mut self) {
        let Some(before) = self.0.take() else { return };
        let _ = write_out(b"\x1b\\");
        restore(&before);
    }
}

impl Drop for Quiet {
    fn drop(&mut self) { self.leave(); }
}

fn restore(before: &Termios) { let _ = bu_sys::set_terminal_attributes(io::stdin().as_fd(), TCSANOW, before); }

/// Whether a line without anything ends in these bytes. `at_start` says whether they begin a line.
fn has_empty_line(bytes: &[u8], at_start: &mut bool) -> bool {
    let mut found = false;
    for &byte in bytes {
        found |= *at_start && byte == b'\n';
        *at_start = byte == b'\n';
    }
    found
}

/// Give the server what comes from the standard input. It has a thread of its own, so that it goes on while nobody
/// reads what the server says.
fn read_input(stream: &UnixStream, leaves: &AtomicBool, tell: &Sender<()>) {
    let (mut buffer, mut at_start) = (vec![0; 1 << 16], true);
    loop {
        let count = match bu_sys::shell::read(0, &mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            count => count.unwrap_or(0),
        };
        if count == 0 { break; }
        if has_empty_line(&buffer[..count], &mut at_start) && leaves.load(Ordering::SeqCst) { let _ = tell.send(()); }
        let _ = wire::send(stream, Kind::Input, &buffer[..count]);
    }
    let _ = wire::send(stream, Kind::DataEnd, b"");
}

/// End when a signal says so: at once if nobody reads what is written, and with the last line otherwise.
fn watch_signals(stream: &UnixStream, before: Option<Termios>, welcome: SignalSet, known: [u32; 2], ended: &AtomicBool) {
    let Ok(mut poller) = Poller::new() else { return };
    let mut events = Vec::new();
    while ENDS.map(|signal| handlers::caught(signal.number())) == known { if poller.wait(&mut events, None, welcome).is_err() { return; } }
    ended.store(true, Ordering::SeqCst);
    let _ = stream.shutdown(std::net::Shutdown::Both);
    thread::sleep(Duration::from_secs(1));
    if let Some(before) = before { restore(&before); }
    std::process::exit(0);
}

/// Start the threads once the client has a session.
fn attached(stream: &UnixStream, before: Option<Termios>, leaves: &Arc<AtomicBool>, ended: &Arc<AtomicBool>) -> io::Result<Receiver<()>> {
    let mut welcome = SignalSet::default();
    for signal in ENDS {
        welcome.insert(signal);
        signal::sigaction(signal.number(), Some(&Sigaction::counted()), None)?;
    }
    welcome.block()?;
    let known = ENDS.map(|signal| handlers::caught(signal.number()));
    let (own, ended) = (stream.try_clone()?, ended.clone());
    thread::spawn(move || watch_signals(&own, before, welcome, known, &ended));
    let (own, leaves, (tell, told)) = (stream.try_clone()?, leaves.clone(), mpsc::channel());
    thread::spawn(move || read_input(&own, &leaves, &tell));
    Ok(told)
}

/// Do what the server says until the end. `-CC` is `quiet`.
pub fn carry<F: Front>(own: &mut F, stream: &UnixStream, mut frames: Frames, quiet: bool) -> io::Result<ExitCode> {
    let mut quiet = match Quiet::new(quiet) {
        Ok(quiet) => quiet,
        Err(error) => {
            let _ = writeln!(io::stderr(), "tcgetattr failed: {}", bu_diag::file_error(&error));
            return Ok(ExitCode::FAILURE);
        }
    };
    let (leaves, ended) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let mut lent = Lent::new(F::make_raw);
    let mut told = None;
    loop {
        while let Some((kind, body)) = frames.next()? {
            match kind {
                // Without a reader there is no more to do.
                Kind::Print => if write_out(&body).is_err() { return Ok(ExitCode::FAILURE); },
                Kind::Attach => if !std::mem::replace(&mut lent.attached, true) { told = Some(attached(stream, quiet.0, &leaves, &ended)?); },

                Kind::Exit => {
                    let mut fields = Taken(&body);
                    let (status, reason, waits) = (fields.number().unwrap_or(1), fields.text().unwrap_or_default(), fields.number().unwrap_or(0) != 0);
                    leaves.store(true, Ordering::SeqCst);
                    say_exit(&reason);
                    if let Some(told) = told.filter(|_| waits) { let _ = told.recv(); }
                    return Ok(ExitCode::from(status as u8));
                }
                Kind::Exec => {
                    say_exit("");
                    quiet.leave();
                    if let Some(status) = own.heed(stream, &mut lent, kind, &body)? { return Ok(status); }
                }
                _ => {}
            }
        }
        match frames.read(stream) {
            Ok(count) if count > 0 => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            _ if ended.load(Ordering::SeqCst) => {
                say_exit("");
                return Ok(ExitCode::SUCCESS);
            }
            _ => {
                say_exit("server exited unexpectedly");
                return Ok(ExitCode::FAILURE);
            }
        }
    }
}

fn say_exit(reason: &str) {
    let space = if reason.is_empty() { "" } else { " " };
    let _ = write_out(format!("%exit{space}{reason}\n").as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_line_can_come_in_two_parts() {
        let mut at_start = true;
        assert!(!has_empty_line(b"x\ny", &mut at_start));
        assert!(!has_empty_line(b"\n", &mut at_start));
        assert!(has_empty_line(b"\n", &mut at_start));
    }
}
