//! What plays the notes: the speaker, or the bell of the terminal.
use crate::notes::Note;
use bu_sys::{
    console::speaker::Speaker,
    launch::wait_signal,
    signal::{
        kill, sigaction, sigmask, Sigaction, SIGALRM, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP,
        SIGTTIN, SIGTTOU, SIGUSR1, SIGUSR2, SIG_IGN,
    },
    Signal, SignalSet,
};
use std::{
    ffi::OsStr,
    io::{self, Write},
    path::Path,
    time::{Duration, Instant},
};

/// Where Debian's beep looks, in its order. Breenix has a sound device of its own,
/// which takes a console's requests.
const DEVICES: &[&str] = if cfg!(target_os = "breenix") {
    &["/dev/sound", "/dev/tty0"]
} else if cfg!(target_os = "linux") {
    &[
        "/dev/input/by-path/platform-pcspkr-event-spkr",
        "/dev/tty0",
        "/dev/vc/0",
    ]
} else {
    &[]
};
/// Linux without a device has nothing to play on, as in the original. The others
/// ring the bell.
const HAS_BELL: bool = !cfg!(target_os = "linux");

/// Whether some program may open a device here for whoever runs it.
pub const PLAYS: bool = cfg!(any(target_os = "breenix", target_os = "linux"));
/// The signals after which beep ends with status 1.
const ENDS: [i32; 3] = [SIGINT, SIGTERM, SIGHUP];
/// The others that would leave a tone playing. They do what they do elsewhere,
/// once the speaker is silent. SIGTTIN and SIGTTOU stop a whole job in the
/// background when any program of it uses the terminal.
const OTHERS: [i32; 7] = [
    SIGQUIT, SIGTSTP, SIGTTIN, SIGTTOU, SIGALRM, SIGUSR1, SIGUSR2,
];

pub enum Failure {
    /// The speaker is silent, and beep ends.
    Signal,
    Refused(String),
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
    /// Find the device, or the bell.
    pub fn open(device: Option<&OsStr>, verbose: bool, apart: bool) -> Result<Self, Failure> {
        Self::first(device, DEVICES, HAS_BELL, verbose, apart)
    }

    pub(crate) fn first(
        device: Option<&OsStr>,
        devices: &[&str],
        has_bell: bool,
        verbose: bool,
        apart: bool,
    ) -> Result<Self, Failure> {
        let mut player = Self {
            sound: Sound::Bell { apart },
            verbose,
        };
        let tried: Vec<&OsStr> = match device {
            Some(device) => vec![device],
            None => devices.iter().map(OsStr::new).collect(),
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
        if device.is_none() && has_bell {
            player.note("ringing the bell of the terminal")?;
            return Ok(player);
        }
        Err(Failure::Device(failed))
    }

    #[cfg(test)]
    pub(crate) fn rings(&self) -> bool {
        matches!(self.sound, Sound::Bell { .. })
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

/// The signals that wait while a tone plays.
struct Held {
    set: SignalSet,
    /// The same, for `wait_signal`.
    mask: u64,
    /// What was blocked before.
    before: SignalSet,
}

impl Held {
    /// Hold [`ENDS`] and [`OTHERS`], but for those that would do nothing: the
    /// caller ignores them, as nohup does, or keeps them blocked.
    fn new() -> io::Result<Self> {
        let before = SignalSet::current()?;
        let (mut set, mut mask) = (SignalSet::default(), 0);
        let signals = ENDS.into_iter().chain(OTHERS);
        for signal in signals.filter_map(Signal::from_number) {
            let mut action = Sigaction::default();
            sigaction(signal.number(), None, Some(&mut action))?;
            if action.handler != SIG_IGN && !before.contains(signal) {
                set.insert(signal);
                mask |= sigmask(signal.number());
            }
        }
        set.block()?;
        Ok(Self { set, mask, before })
    }

    /// Let a signal that came do what it does, now that the speaker is silent.
    fn deliver(&self, signal: i32) -> io::Result<()> {
        kill(std::process::id() as i32, signal)?;
        self.before.restore()?;
        self.set.block().map(drop)
    }

    /// Wait, and give the signal that came before the end.
    fn sleep(&self, time: Duration) -> io::Result<Option<i32>> {
        let end = Instant::now() + time;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match wait_signal(self.mask, Some(left)) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                result => return result,
            }
        }
    }
}

/// Play one tone and rest. Signals wait, so that no tone plays on, and are taken
/// from the sleep. Between the notes they act at once.
fn sound(speaker: &mut Speaker, note: &Note, rest: u32) -> Result<(), Failure> {
    let held = Held::new().map_err(broken)?;
    let played =
        pass(speaker, note.hertz, note.length, &held).and_then(|()| pass(speaker, 0, rest, &held));
    held.before.restore().map_err(broken)?;
    played
}

/// Let the time pass with a tone, or in silence if `hertz` is 0. After a signal
/// that only stops beep for a while, the rest of it follows.
fn pass(speaker: &mut Speaker, hertz: u32, milliseconds: u32, held: &Held) -> Result<(), Failure> {
    let mut left = Duration::from_millis(milliseconds.into());
    loop {
        let start = Instant::now();
        if hertz != 0 {
            speaker.tone(hertz).map_err(broken)?;
        }
        let signal = held.sleep(left);
        if hertz != 0 {
            speaker.tone(0).map_err(broken)?;
        }
        match signal.map_err(broken)? {
            None => return Ok(()),
            Some(signal) if ENDS.contains(&signal) => return Err(Failure::Signal),
            Some(signal) => {
                left = left.saturating_sub(start.elapsed());
                held.deliver(signal).map_err(broken)?;
            }
        }
    }
}
