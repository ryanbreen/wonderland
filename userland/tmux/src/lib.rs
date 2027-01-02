#![forbid(unsafe_code)]
//! tmux: terminals that stay when whoever looks at them leaves.
//!
//! The first command starts a server, which has the sessions and the programs in them. Each client
//! gives it a terminal through a socket: `front` is the client's side of that, and `client` the
//! server's.
#[macro_use]
mod log;
mod cell;
mod choose;
mod client;
mod clock;
mod command;
mod config;
mod control;
mod copy;
mod draw;
mod format;
mod front;
mod front_control;
mod input;
mod jobs;
mod keys;
mod layout;
mod menu;
mod mode;
mod model;
mod mouse;
mod options;
mod panes;
mod prompt;
mod queue;
mod run;
mod server;
mod sessions;
mod status;
mod target;
mod terminal;
mod text;
mod wire;

use bu_mux::history;
use std::{ffi::OsString, process::ExitCode};

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    front::main(argv)
}
