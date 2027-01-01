//! Pluggable authentication: the rules of pam.d(5) say who gets in and with what limits.
//! A program opens a `Handle` for its service, and asks it whether somebody is who they
//! say, whether the account may be used, and to open and close a session.
//!
//! Our programs are static and load no code. A name in a rule, such as pam_unix.so, means
//! the module of that name in this crate, and one that is not here is unknown, which the
//! control of the rule then judges as it does in the original. The interface is that of
//! the manual pages of Linux-PAM 1.7.0. What they leave open was seen in Debian 13's
//! libpam, with a module that answers as it is told.
#![forbid(unsafe_code)]
mod code;
pub mod codes;
mod engine;
pub mod limits;
pub mod modules;
pub mod openpam;
mod rules;
#[cfg(test)]
mod tests;
pub mod turn;

pub use bu_sys::accounts::session::Secret;
pub use code::Code;
pub use engine::{Call, Ended, Flags, Handle, Item, Phase, Talk};
pub use modules::{find, Module};
pub use rules::{governs, Find, Kind, FILE, FOLDERS};
