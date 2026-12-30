//! Jobs for a later time: at(1), atq(1), atrm(1), and batch(1), and what they share with atd(8).
#![forbid(unsafe_code)]
pub mod client;
pub mod job;
pub mod spool;
pub mod time;
