//! What this program says to its own kind through `bu_mux::wire`.
pub use bu_mux::wire::*;

/// The first thing that either side says has this, so that no other program is taken for this one.
pub const GREETING: &str = "tmux (Wonderland) 1";
