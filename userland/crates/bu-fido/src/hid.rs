//! Messages in reports of 64 bytes, as a security key on USB takes them (section 11.2 of CTAP).
use std::{
    io,
    time::{Duration, Instant},
};

pub const REPORT: usize = 64;
pub type Report = [u8; REPORT];

/// The way to a key: each call moves one report.
pub trait Pipe {
    fn send(&mut self, report: &Report) -> io::Result<()>;
    /// The next report, or None when none came in this time.
    fn receive(&mut self, wait: Duration) -> io::Result<Option<Report>>;
}

/// The commands of section 11.2.9, with the bit that marks the first report of a message.
pub mod command {
    pub const PING: u8 = 0x81;
    pub const INIT: u8 = 0x86;
    pub const CBOR: u8 = 0x90;
    pub const CANCEL: u8 = 0x91;
    pub const KEEPALIVE: u8 = 0xbb;
    pub const ERROR: u8 = 0xbf;
}
use command::*;
pub const EVERYONE: [u8; 4] = [0xff; 4];
/// What a message can have at most: the rest of one report, and 128 more of them.
pub const MOST: usize = REPORT - 7 + 128 * (REPORT - 5);

/// The reports of a message, which has no more than `MOST` bytes.
pub fn reports(channel: [u8; 4], command: u8, message: &[u8]) -> Vec<Report> {
    let size = message.len();
    debug_assert!(size <= MOST);
    let mut first = [0; REPORT];
    first[..4].copy_from_slice(&channel);
    first[4..7].copy_from_slice(&[command, (size >> 8) as u8, size as u8]);
    let (own, rest) = message.split_at(size.min(REPORT - 7));
    first[7..7 + own.len()].copy_from_slice(own);
    let mut all = vec![first];
    for (number, own) in rest.chunks(REPORT - 5).enumerate() {
        let mut next = [0; REPORT];
        next[..4].copy_from_slice(&channel);
        next[4] = number as u8;
        next[5..5 + own.len()].copy_from_slice(own);
        all.push(next);
    }
    all
}

/// A message that is not whole yet.
pub struct Part {
    pub command: u8,
    size: usize,
    next: u8,
    pub message: Vec<u8>,
}
impl Part {
    /// The start of one, or None for a report from the middle of a message.
    pub fn first(report: &Report) -> Option<Self> {
        let size = usize::from(report[5]) << 8 | usize::from(report[6]);
        (report[4] & 0x80 != 0).then(|| Self {
            command: report[4],
            size,
            next: 0,
            message: report[7..].iter().take(size).copied().collect(),
        })
    }
    pub fn is_whole(&self) -> bool {
        self.message.len() == self.size
    }
    /// Whether this report is the next one.
    pub fn add(&mut self, report: &Report) -> bool {
        let fits = report[4] == self.next && self.next < 128;
        if fits && !self.is_whole() {
            let left = self.size - self.message.len();
            self.message.extend(report[5..].iter().take(left));
            self.next += 1;
        }
        fits
    }
}

/// Why no answer came.
#[derive(Debug)]
pub enum Broken {
    Io(io::Error),
    /// Nothing came for too long.
    Silent,
    /// The key refused the message with this number of section 11.2.9.1.6.
    Refused(u8),
    /// What came is no answer of a security key.
    Wrong,
}
impl From<io::Error> for Broken {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// How long a key may say nothing. While it works, it says that ten times in a second.
pub(crate) const SILENCE: Duration = Duration::from_secs(3);
/// How long others may use the key before this gives up.
const BUSY: Duration = Duration::from_secs(5);

/// A channel to a key, which others can use at the same time.
pub struct Channel<P> {
    pipe: P,
    number: [u8; 4],
    /// Bits of what the key can do.
    pub abilities: u8,
}
impl<P: Pipe> Channel<P> {
    pub fn open(pipe: P) -> Result<Self, Broken> {
        let mut channel = Self {
            pipe,
            number: EVERYONE,
            abilities: 0,
        };
        let nonce: [u8; 8] = bu_cipher::random()?;
        let end = Instant::now() + SILENCE;
        for report in reports(EVERYONE, INIT, &nonce) {
            channel.pipe.send(&report)?;
        }
        // Answers to others come here too.
        loop {
            let (command, answer) = channel.next(end)?;
            if command == INIT && answer.len() >= 17 && answer[..8] == nonce {
                channel.number.copy_from_slice(&answer[8..12]);
                channel.abilities = answer[16];
                return Ok(channel);
            }
        }
    }
    /// The next message on this channel.
    fn next(&mut self, end: Instant) -> Result<(u8, Vec<u8>), Broken> {
        let mut part: Option<Part> = None;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(Broken::Silent);
            }
            let Some(report) = self.pipe.receive(left)? else {
                continue;
            };
            if report[..4] != self.number {
                continue;
            }
            match (Part::first(&report), &mut part) {
                (Some(first), _) => part = Some(first),
                // The rest of something that began before this.
                (None, None) => continue,
                (None, Some(part)) => {
                    if !part.add(&report) {
                        return Err(Broken::Wrong);
                    }
                }
            }
            if let Some(whole) = part.take_if(|part| part.is_whole()) {
                return Ok((whole.command, whole.message));
            }
        }
    }
    /// The answer to a message. `waits` runs when the key waits for a touch, once.
    pub fn ask(
        &mut self,
        command: u8,
        message: &[u8],
        mut waits: impl FnMut(),
    ) -> Result<Vec<u8>, Broken> {
        const UP_NEEDED: u8 = 2;
        const CHANNEL_BUSY: u8 = 6;
        if message.len() > MOST {
            return Err(Broken::Wrong);
        }
        let since = Instant::now();
        let mut told = false;
        'again: loop {
            for report in reports(self.number, command, message) {
                self.pipe.send(&report)?;
            }
            loop {
                match self.next(Instant::now() + SILENCE)? {
                    (KEEPALIVE, own) => {
                        if own.first() == Some(&UP_NEEDED) && !told {
                            told = true;
                            waits();
                        }
                    }
                    (ERROR, own) => {
                        let why = own.first().copied().unwrap_or_default();
                        if why == CHANNEL_BUSY && since.elapsed() < BUSY {
                            std::thread::sleep(Duration::from_millis(100));
                            continue 'again;
                        }
                        return Err(Broken::Refused(why));
                    }
                    (own, answer) if own == command => return Ok(answer),
                    _ => return Err(Broken::Wrong),
                }
            }
        }
    }
}

#[test]
fn a_message_comes_out_of_its_reports_as_it_went_in() {
    for size in [0, 1, 57, 58, 116, 117, 1000, MOST] {
        let message: Vec<u8> = (0..size).map(|n| n as u8).collect();
        let all = reports([1, 2, 3, 4], CBOR, &message);
        // The numbers of section 11.2.4.
        assert_eq!(all.len(), 1 + size.saturating_sub(57).div_ceil(59));
        let mut part = Part::first(&all[0]).unwrap();
        for report in &all[1..] {
            assert!(!part.is_whole());
            assert!(part.add(report));
        }
        assert!(part.is_whole());
        assert_eq!((part.command, part.message), (CBOR, message));
    }
    assert_eq!(MOST, 7609);
}
