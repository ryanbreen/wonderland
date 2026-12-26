//! The PC speaker, through its event device or through a console.
//!
//! An event device plays the tone that write(2) gives it as a struct
//! input_event, which is in the libc crate and in "Linux Input Subsystem
//! userspace API" of the kernel. The type EV_SND, the code SND_TONE, and the
//! number of the request that beep tries first come from tracing Debian's beep
//! against a device of our own. KIOCSOUND is ioctl_console(2)'s.
use super::{request, Arg};
use std::{
    fs::{File, OpenOptions},
    io::{Error, Result, Write},
    os::unix::fs::{FileTypeExt, OpenOptionsExt},
    path::Path,
};

const KIOCSOUND: u64 = 0x4b2f;
/// EVIOCGSND for no bytes, which only an event device answers.
const EVENT_DEVICE: u64 = 0x8000_451a;
const EV_SND: u16 = 0x12;
const SND_TONE: u16 = 2;

/// The clock that KIOCSOUND counts in, in Hertz.
const CLOCK: u32 = 1_193_182;

pub enum Speaker {
    Events(File),
    Console(File),
}

impl Speaker {
    /// Open a device that can play a tone. A console is silenced.
    pub fn open(path: &Path) -> Result<Self> {
        if !std::fs::metadata(path)?.file_type().is_char_device() {
            return Err(Error::other("Not a character device"));
        }
        let mut options = OpenOptions::new();
        let options = options.write(true).custom_flags(super::backend::O_NOCTTY);
        let device = options.open(path)?;
        if request(&device, EVENT_DEVICE, Arg::Value(0)).is_ok() {
            return Ok(Self::Events(device));
        }
        request(&device, KIOCSOUND, Arg::Value(0))?;
        Ok(Self::Console(device))
    }

    /// Start a tone, which plays until the next one. 0 is silence.
    pub fn tone(&mut self, hertz: u32) -> Result<()> {
        match self {
            Self::Events(device) => device.write_all(&event(hertz)),
            Self::Console(device) => {
                request(device, KIOCSOUND, Arg::Value(period(hertz).into())).map(drop)
            }
        }
    }
}

/// struct input_event: a time, which a program leaves 0, the type, the code, and
/// the value.
fn event(hertz: u32) -> [u8; EVENT] {
    let mut event = [0; EVENT];
    let fields = &mut event[EVENT - 8..];
    fields[..2].copy_from_slice(&EV_SND.to_ne_bytes());
    fields[2..4].copy_from_slice(&SND_TONE.to_ne_bytes());
    fields[4..].copy_from_slice(&hertz.to_ne_bytes());
    event
}
const EVENT: usize = 2 * size_of::<usize>() + 8;

/// The length of a tone's wave as KIOCSOUND takes it, which has 16 bits for it.
/// So the lowest tone is of 19 Hertz.
fn period(hertz: u32) -> u16 {
    match CLOCK.checked_div(hertz) {
        Some(clocks) => u16::try_from(clocks).unwrap_or(u16::MAX),
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_is_an_event_or_a_period() {
        // As Debian's beep sends them on a 64-bit machine.
        let sent = event(700);
        assert_eq!(sent[..16], [0; 16]);
        assert_eq!(sent[16..], [0x12, 0, 2, 0, 0xbc, 2, 0, 0]);
        assert_eq!([440, 20000, 19, 0].map(period), [2711, 59, 62799, 0]);
        // The original keeps the low 16 bits here, which is another tone.
        assert_eq!(period(1), u16::MAX);
    }

    #[test]
    fn what_plays_no_tone_is_refused() {
        let refusal = |path| Speaker::open(Path::new(path)).err().unwrap();
        assert_eq!(
            refusal("/dev/null").raw_os_error(),
            Some(crate::errno::ENOTTY)
        );
        assert_eq!(refusal("/dev").to_string(), "Not a character device");
    }
}
