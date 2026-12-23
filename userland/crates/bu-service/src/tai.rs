//! TAI64N times, as tai64n(8) describes them: a 64-bit count of seconds and a
//! 32-bit count of nanoseconds, both big-endian. The daemontools count starts
//! ten seconds ahead of the Unix clock and has no later leap seconds.
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const START: u64 = (1 << 62) + 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Time {
    pub seconds: u64,
    pub nanos: u32,
}

impl Time {
    pub fn now() -> Self {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self::from_unix(now.as_secs(), now.subsec_nanos())
    }
    pub fn from_unix(seconds: u64, nanos: u32) -> Self {
        Self {
            seconds: START.wrapping_add(seconds),
            nanos,
        }
    }
    /// Seconds since 1970, as the Unix clock counts them.
    pub fn unix(self) -> u64 {
        self.seconds.saturating_sub(START)
    }
    pub fn pack(self) -> [u8; 12] {
        let mut bytes = [0; 12];
        bytes[..8].copy_from_slice(&self.seconds.to_be_bytes());
        bytes[8..].copy_from_slice(&self.nanos.to_be_bytes());
        bytes
    }
    pub fn unpack(bytes: &[u8; 12]) -> Self {
        let (seconds, nanos) = bytes.split_at(8);
        Self {
            seconds: u64::from_be_bytes(seconds.try_into().unwrap()),
            nanos: u32::from_be_bytes(nanos.try_into().unwrap()),
        }
    }
    /// The external form, `@` and 24 hexadecimal digits.
    pub fn label(self) -> String {
        format!("@{:016x}{:08x}", self.seconds, self.nanos)
    }
    /// How long ago this was, or zero for a time that is still to come.
    pub fn age(self, now: Self) -> Duration {
        let nanos = |t: Self| u128::from(t.seconds) * 1_000_000_000 + u128::from(t.nanos);
        let past = nanos(now).saturating_sub(nanos(self));
        Duration::new(
            u64::try_from(past / 1_000_000_000).unwrap_or(u64::MAX),
            (past % 1_000_000_000) as u32,
        )
    }
}
