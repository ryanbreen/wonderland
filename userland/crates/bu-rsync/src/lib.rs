//! What two rsync programs say to each other: its numbers, its list of files, and its data.
//!
//! All of it was worked out from published descriptions and from recorded conversations, and
//! docs/rsync-protocol.md tells which one shows what. `explain` reads such a recording.
#![forbid(unsafe_code)]
pub mod attrs;
pub mod data;
pub mod explain;
pub mod frame;
pub mod list;
pub mod place;
pub mod plan;
pub mod record;
pub mod sums;
pub mod wire;
pub mod xxh;
