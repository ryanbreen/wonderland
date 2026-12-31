//! User and group accounts.

#[cfg(target_os = "breenix")]
mod breenix;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

pub mod class;
pub mod database;
mod lock;
#[cfg(target_os = "linux")]
pub mod sources;
pub mod switch;
pub use database::{
    doubt, find_group, find_group_by_id, find_user, find_user_by_id, find_users, group, group_by_id, groups, is_untold,
    named_user, services, user, user_by_id, users, Group, Table, User,
};
#[cfg(target_os = "linux")]
pub(crate) use database::group_list;
pub use lock::{is_record_locked, lock_whole_file, try_lock_byte, try_lock_whole_file};

pub mod session;
