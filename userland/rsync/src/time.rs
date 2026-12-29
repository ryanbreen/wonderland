//! Times as they are shown.
use bu_time::{Timestamp, Zone};
use std::{
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |passed| passed.as_secs() as i64)
}
/// A time of this computer's zone, as `2026/12/31`, a mark, and `23:59:59`.
pub fn local(time: i64, between: char) -> String {
    static ZONE: OnceLock<Zone> = OnceLock::new();
    let zone = ZONE.get_or_init(|| Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc()));
    let format = format!("%Y/%m/%d{between}%H:%M:%S");
    Timestamp::new(time, 0).ok().and_then(|t| zone.format(t, &format).ok()).unwrap_or_else(|| time.to_string())
}
/// What stands ahead of each line of the log file.
pub fn log_stamp() -> String {
    format!("{} [{}] ", local(now(), ' '), std::process::id())
}
