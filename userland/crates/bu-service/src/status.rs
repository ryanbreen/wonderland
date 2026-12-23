//! supervise/status: 20 bytes that runsv writes and sv reads, laid out as
//! daemontools' supervise does, with runsv's got-TERM and state bytes after.
use crate::tai::Time;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Down,
    Run,
    Finish,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    /// When the state last changed.
    pub since: Time,
    /// The process, or 0.
    pub pid: u32,
    pub paused: bool,
    /// `u` for up, `d` for down, and 0 for once.
    pub want: u8,
    /// A TERM is on its way to a process that still runs.
    pub term: bool,
    pub state: State,
}

impl Status {
    pub const LENGTH: usize = 20;

    pub fn pack(&self) -> [u8; Self::LENGTH] {
        let mut bytes = [0; Self::LENGTH];
        bytes[..12].copy_from_slice(&self.since.pack());
        bytes[12..16].copy_from_slice(&self.pid.to_le_bytes());
        bytes[16] = self.paused.into();
        bytes[17] = self.want;
        bytes[18] = self.term.into();
        bytes[19] = match self.state {
            State::Down => 0,
            State::Run => 1,
            State::Finish => 2,
        };
        bytes
    }

    pub fn unpack(bytes: &[u8]) -> Option<Self> {
        let bytes: &[u8; Self::LENGTH] = bytes.try_into().ok()?;
        Some(Self {
            since: Time::unpack(bytes[..12].try_into().unwrap()),
            pid: u32::from_le_bytes(bytes[12..16].try_into().unwrap()),
            paused: bytes[16] != 0,
            want: bytes[17],
            term: bytes[18] != 0,
            state: match bytes[19] {
                0 => State::Down,
                1 => State::Run,
                2 => State::Finish,
                _ => return None,
            },
        })
    }
}
