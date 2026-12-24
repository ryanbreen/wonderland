//! The case runner that breplay (on a host) and btest (on Breenix, in that
//! system's own repository) share:
//! golden comparison, the daemon client, scratch directories,
//! screen rendering, and the PTY driver.
pub mod compare;
pub mod daemon;
pub mod process_fixture;
pub mod scratch;
pub mod screen;
pub mod terminal;
