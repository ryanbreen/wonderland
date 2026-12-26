//! beep(1): play tones on the PC speaker. The options, the devices, and the
//! statuses are those of Debian's beep 1.4.9, seen from outside. A system without
//! a speaker rings the terminal's bell, which has a pitch of its own.
#![forbid(unsafe_code)]
mod notes;
mod player;
#[cfg(test)]
mod tests;

use notes::{Copies, Line, Stop};
use player::{Failure, Player};
use std::{
    ffi::OsString,
    io::{self, BufRead, Write},
    process::ExitCode,
};

const HELP: &str = "Usage: beep [-e DEVICE] [--verbose] [TONE] [-n TONE]...
Play tones on the PC speaker. TONE is any of -f, -l, -r, -d, -D, -s, and -c.

  -f HZ                the pitch of the tone, up to 20000 Hertz (440)
  -l MS                its length in milliseconds (200)
  -r COUNT             how many times to play it (1)
  -d MS                the pause between two of them (100)
  -D MS                the same, with a pause after the last one too
  -s                   copy standard input to standard output, and play the tone
                       after each line
  -c                   the same, after each character
  -n, --new            start another tone, with none of the options of the last

  -e, --device=DEVICE  the speaker's event device, or a console
      --verbose        say what is done
      --debug          the same
  -h, --help           show this help
  -V, -v, --version    show the version
";

/// The variables that sudo sets.
const SUDO: [&str; 4] = ["SUDO_COMMAND", "SUDO_USER", "SUDO_UID", "SUDO_GID"];

/// Why beep does not start. A setuid beep would open any device for anyone, and
/// the original refuses root's rights through sudo too.
fn refusal() -> Option<String> {
    if !player::PLAYS {
        return None;
    }
    let (user, effective) = bu_sys::user_ids();
    let (how, instead) = if user != effective || bu_sys::real_gid() != bu_sys::effective_gid() {
        ("setuid or setgid", "")
    } else if user == 0 && SUDO.iter().any(|name| std::env::var_os(name).is_some()) {
        ("as root under sudo", " and run as non-root user")
    } else {
        return None;
    };
    Some(format!(
        "Running {how}, which is not supported for security reasons.\n\
         beep: Error: Set up permissions for the pcspkr evdev device file{instead} instead."
    ))
}

/// Whether BEEP_LOG_LEVEL asks for what --verbose does.
fn logs() -> bool {
    let level = std::env::var("BEEP_LOG_LEVEL").unwrap_or_default();
    level.parse().is_ok_and(|level| (1..1000).contains(&level))
}

/// Copy `input` as it comes, and call `play` after each line or character. A last
/// line without its end counts too.
fn copy(
    mut input: impl BufRead,
    out: &mut impl Write,
    copies: Copies,
    mut play: impl FnMut() -> Result<(), Failure>,
) -> Result<(), Failure> {
    let mut open = false;
    loop {
        let read = match input.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            read => read.map_err(|e| Failure::Input(bu_diag::file_error(&e).to_string()))?,
        };
        if read.is_empty() {
            return if open { play() } else { Ok(()) };
        }
        let ends = |b: &u8| copies == Copies::Characters || *b == b'\n';
        for part in read.split_inclusive(ends) {
            out.write_all(part)
                .and_then(|()| out.flush())
                .map_err(player::written)?;
            open = !part.last().is_some_and(ends);
            if !open {
                play()?;
            }
        }
        let size = read.len();
        input.consume(size);
    }
}

fn play(line: &Line) -> Result<(), Failure> {
    if let Some(reason) = refusal() {
        return Err(Failure::Refused(reason));
    }
    let bell_apart = line.notes.iter().any(|note| note.copies != Copies::Nothing);
    let mut player = Player::open(line.device.as_deref(), line.verbose || logs(), bell_apart)?;
    for note in &line.notes {
        match note.copies {
            Copies::Nothing => player.play(note)?,
            copies => copy(io::stdin().lock(), &mut bu_sys::stdout(), copies, || {
                player.play(note)
            })?,
        }
    }
    player.finish()
}

/// Write to standard output, where the original has its errors too.
fn say(text: &str, status: ExitCode) -> ExitCode {
    match bu_sys::stdout().write_all(text.as_bytes()) {
        Ok(()) => status,
        Err(e) => {
            bu_sys::eprintln!("beep: write error: {}", bu_diag::file_error(&e));
            ExitCode::FAILURE
        }
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<OsString> = argv.skip(1).collect();
    let line = match notes::parse(&args) {
        Ok(line) => line,
        Err(Stop::Help) => return say(HELP, ExitCode::SUCCESS),
        Err(Stop::Version) => {
            let version = bu_diag::version_line("beep", env!("CARGO_PKG_VERSION"));
            return say(&format!("{version}\n"), ExitCode::SUCCESS);
        }
        Err(Stop::Twice) => {
            let reason = "You cannot give the --device parameter more than once.";
            return say(&format!("beep: Error: {reason}\n"), ExitCode::FAILURE);
        }
        Err(Stop::Operand) => {
            let reason = "non-option arguments left on command line";
            return say(
                &format!("beep: Error: {reason}\n{HELP}"),
                ExitCode::FAILURE,
            );
        }
        Err(Stop::Usage(reason)) => {
            bu_sys::eprintln!("beep: {reason}");
            return say(HELP, ExitCode::FAILURE);
        }
    };
    match play(&line) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Signal) => ExitCode::FAILURE,
        Err(Failure::Output(reason)) => {
            bu_sys::eprintln!("beep: write error: {reason}");
            ExitCode::FAILURE
        }
        Err(Failure::Input(reason)) => {
            bu_sys::eprintln!("beep: read error: {reason}");
            ExitCode::FAILURE
        }
        Err(Failure::Refused(reason)) => {
            say(&format!("beep: Error: {reason}\n"), ExitCode::FAILURE)
        }
        Err(Failure::Device(reason)) => say(&format!("beep: Error: {reason}\n"), ExitCode::FAILURE),
    }
}
