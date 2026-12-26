//! What plays the notes: the speaker, or the bell of the terminal.
use crate::notes::Note;
use bu_sys::{
    console::speaker::Speaker,
    launch::wait_signal,
    signal::{sigmask, SIGHUP, SIGINT, SIGTERM},
    Signal, SignalSet,
};
use std::{
    ffi::OsStr,
    io::{self, Write},
    path::Path,
    time::Duration,
};

/// Where Debian's beep looks, in its order.
const DEVICES: [&str; 3] = [
    "/dev/input/by-path/platform-pcspkr-event-spkr",
    "/dev/tty0",
    "/dev/vc/0",
];
/// The signals that would leave a tone playing.
const ENDS: [i32; 3] = [SIGINT, SIGTERM, SIGHUP];

pub enum Failure {
    /// The speaker is silent, and beep ends.
    Signal,
    Refused(&'static str),
    Device(String),
    Input(String),
    Output(String),
}

pub fn written(e: io::Error) -> Failure {
    Failure::Output(bu_diag::file_error(&e).to_string())
}

enum Sound {
    Speaker(Speaker),
    /// The bell rings through standard error when standard output has data.
    Bell {
        apart: bool,
    },
}

pub struct Player {
    sound: Sound,
    verbose: bool,
}

impl Player {
    /// Find the device. Linux without one has nothing to play on, as in the
    /// original. The others have no such device, and ring the bell.
    pub fn open(device: Option<&OsStr>, verbose: bool, apart: bool) -> Result<Self, Failure> {
        let mut player = Self {
            sound: Sound::Bell { apart },
            verbose,
        };
        let tried: Vec<&OsStr> = match device {
            Some(device) => vec![device],
            None if cfg!(target_os = "linux") => DEVICES.iter().map(OsStr::new).collect(),
            None => {
                player.note("ringing the bell of the terminal")?;
                return Ok(player);
            }
        };
        let mut failed = String::from("Could not open any device");
        for path in tried {
            let shown = path.to_string_lossy();
            match Speaker::open(Path::new(path)) {
                Ok(speaker) => {
                    let kind = match speaker {
                        Speaker::Events(_) => "an event device",
                        Speaker::Console(_) => "a console",
                    };
                    player.note(&format!("using {shown}, which is {kind}"))?;
                    player.sound = Sound::Speaker(speaker);
                    return Ok(player);
                }
                Err(e) => {
                    let reason = bu_diag::file_error(&e);
                    player.note(&format!("could not use {shown}: {reason}"))?;
                    if device.is_some() {
                        failed = format!("Could not open {shown} for writing: {reason}");
                    }
                }
            }
        }
        Err(Failure::Device(failed))
    }

    /// Say something on standard output with --verbose, as the original does.
    fn note(&self, text: &str) -> Result<(), Failure> {
        if !self.verbose {
            return Ok(());
        }
        let line = format!("beep: Verbose: {text}\n");
        bu_sys::stdout().write_all(line.as_bytes()).map_err(written)
    }

    pub fn play(&mut self, note: &Note) -> Result<(), Failure> {
        let Note {
            hertz,
            length,
            count,
            pause,
            last_pause,
            ..
        } = *note;
        let after = if last_pause { pause } else { 0 };
        self.note(&format!(
            "{count} times {length} ms beeps ({pause} ms delay between, {after} ms delay after) @ {hertz} Hz"
        ))?;
        for i in 1..=count {
            let rest = if i < count { pause } else { after };
            match &mut self.sound {
                Sound::Speaker(speaker) => sound(speaker, note, rest)?,
                Sound::Bell { apart } => {
                    ring(*apart).map_err(written)?;
                    let time = (u64::from(length) + u64::from(rest)) * 1_000_000;
                    bu_sys::wait_interval(time).map_err(written)?;
                }
            }
        }
        Ok(())
    }

    /// Make sure that nothing plays on.
    pub fn finish(mut self) -> Result<(), Failure> {
        match &mut self.sound {
            Sound::Speaker(speaker) => speaker.tone(0).map_err(broken),
            Sound::Bell { .. } => Ok(()),
        }
    }
}

fn broken(e: io::Error) -> Failure {
    Failure::Device(format!("Could not play: {}", bu_diag::file_error(&e)))
}

fn ring(apart: bool) -> io::Result<()> {
    const BELL: &[u8] = b"\x07";
    if apart {
        return bu_sys::messages().write_all(BELL);
    }
    let mut out = bu_sys::stdout();
    out.write_all(BELL)?;
    out.flush()
}

/// Play one tone and rest. A signal that would end beep waits, so that no tone
/// plays on, and is taken from the sleep. Between the notes it ends beep at once.
fn sound(speaker: &mut Speaker, note: &Note, rest: u32) -> Result<(), Failure> {
    let mut ends = SignalSet::default();
    for signal in ENDS.into_iter().filter_map(Signal::from_number) {
        ends.insert(signal);
    }
    let before = ends.block().map_err(broken)?;
    let mut play = || {
        speaker.tone(note.hertz)?;
        let ended = sleep(note.length);
        speaker.tone(0)?;
        Ok(ended? || sleep(rest)?)
    };
    let played = play();
    before.restore().map_err(broken)?;
    match played.map_err(broken)? {
        true => Err(Failure::Signal),
        false => Ok(()),
    }
}

/// Wait, and say whether a signal of `ENDS` came.
fn sleep(milliseconds: u32) -> io::Result<bool> {
    let mask = ENDS.iter().fold(0, |mask, n| mask | sigmask(*n));
    let end = std::time::Instant::now() + Duration::from_millis(milliseconds.into());
    loop {
        let left = end.saturating_duration_since(std::time::Instant::now());
        match wait_signal(mask, Some(left)) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            result => return result.map(|signal| signal.is_some()),
        }
    }
}
