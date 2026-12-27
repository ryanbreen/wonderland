//! User and group accounts.

#[cfg(target_os = "breenix")]
mod breenix;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

pub mod database;
mod lock;
pub use database::{group, group_by_id, groups, user, user_by_id, users, Group, Table, User};
pub use lock::{lock_whole_file, try_lock_whole_file};

pub mod session;
