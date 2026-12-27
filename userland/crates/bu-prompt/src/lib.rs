//! An editor of one command with its history, as readline(3) and history(3)
//! describe them, with the terminal and the file that they use.

pub mod around;
pub mod commands;
pub mod complete;
pub mod editor;
pub mod expansion;
pub mod file;
pub mod functions;
pub mod history;
pub mod init;
pub mod keymap;
pub mod keys;
mod paint;
pub mod programmed;
pub mod quote;
pub mod reader;
pub mod rules;
pub mod screen;
mod search;
pub mod settings;
pub mod terminal;
mod text;
mod vi;
pub mod words;
