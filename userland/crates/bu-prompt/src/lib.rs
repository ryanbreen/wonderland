//! An editor of one command with its history, as readline(3) and history(3)
//! describe them. The caller has the terminal.

pub mod complete;
pub mod editor;
pub mod expansion;
pub mod functions;
pub mod history;
pub mod init;
pub mod keymap;
pub mod keys;
mod paint;
pub mod screen;
mod search;
pub mod settings;
mod text;
mod vi;
