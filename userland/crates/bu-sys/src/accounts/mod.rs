//! User and group accounts.

#[cfg(target_os = "breenix")]
mod breenix;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

pub mod database;
mod lock;
#[cfg(all(target_os = "linux", target_env = "musl"))]
pub(crate) mod sources;
pub use database::{
    find_group, find_group_by_id, find_user, find_user_by_id, find_users, group, group_by_id, groups, services, user,
    user_by_id, users, Group, Table, User,
};
pub use lock::{lock_whole_file, try_lock_whole_file};

pub mod session;
