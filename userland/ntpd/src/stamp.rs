//! NTP timestamps (RFC 5905 section 6): seconds since 1900 with 32 bits of
//! fraction. Only first differences are used, and they wrap, so nothing here
//! minds the end of the first era in 2036.
use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds from 1900 to 1970.
const EPOCH: i128 = 2_208_988_800;
const NS: i128 = 1_000_000_000;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Stamp(pub u64);

impl Stamp {
    /// The system clock. One set before 1970 reads as 1970.
    pub fn now() -> Self {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        Self::unix(since.map_or(0, |d| d.as_nanos() as i128))
    }
    pub fn unix(ns: i128) -> Self {
        let whole = ns.div_euclid(NS) + EPOCH;
        Self((whole << 32 | ((ns.rem_euclid(NS) << 32) / NS)) as u64)
    }
    pub fn read(bytes: &[u8]) -> Self {
        Self(u64::from_be_bytes(bytes.try_into().unwrap()))
    }
    /// The seconds from `earlier` to this time, right within 68 years.
    pub fn since(self, earlier: Self) -> f64 {
        self.0.wrapping_sub(earlier.0) as i64 as f64 / FRACTION
    }
    pub fn plus(self, seconds: f64) -> Self {
        Self(self.0.wrapping_add((seconds * FRACTION) as i64 as u64))
    }
    pub fn is_zero(self) -> bool {
        self.0 == 0
    }
    /// Seconds with nine decimals, as rawstats writes them.
    pub fn decimal(self) -> String {
        let part = ((self.0 & 0xffff_ffff) * 1_000_000_000) >> 32;
        format!("{}.{part:09}", self.0 >> 32)
    }
}

/// 2 to the 32nd: the units in a second.
const FRACTION: f64 = 4_294_967_296.0;

impl std::fmt::Display for Stamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "0x{:08x}.{:08x}", self.0 >> 32, self.0 & 0xffff_ffff)
    }
}

/// The short format, with 16 bits of fraction. It holds no negative value.
pub(super) fn short(seconds: f64) -> [u8; 4] {
    ((seconds * 65536.0) as u32).to_be_bytes()
}
pub(super) fn long(bytes: &[u8]) -> f64 {
    f64::from(u32::from_be_bytes(bytes.try_into().unwrap())) / 65536.0
}
/// A power of two in seconds, as precisions and poll intervals are given.
pub(super) fn exp2(log: i8) -> f64 {
    f64::from(log).exp2()
}
