#![forbid(unsafe_code)]
//! What terminal multiplexers share: a client that lends its terminal to a server, the socket between them, the
//! lines that left a screen, and the shortest way from what a terminal shows to what it should show.
pub mod cell;
pub mod direct;
pub mod files;
pub mod front;
pub mod history;
pub mod peer;
pub mod program;
pub mod terminal;
pub mod text;
pub mod wire;

/// Seconds since 1970.
pub fn now() -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0, |now| now.as_secs() as i64)
}
