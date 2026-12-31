//! A window manager for terminals, as GNU Screen is one: programs in windows that stay while nobody looks at them.
#![forbid(unsafe_code)]
mod backtick;
mod buffers;
mod copy;
mod displays;
mod draw;
mod encoding;
mod exec;
mod format;
mod front;
mod keys;
mod layouts;
mod line;
mod lists;
mod lock;
mod log;
mod model;
mod mouse;
mod overlay;
mod parse;
mod prompt;
mod regions;
mod run;
mod server;
mod settings;
mod table;
mod users;
mod windows;

pub use front::main;
