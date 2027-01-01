//! IPQoS: the kind of traffic that the packets of a connection are marked with, for the network.
use crate::log;
use bu_sys::socket::{self, Setting};
use std::{net::IpAddr, os::fd::BorrowedFd};

/// What the kinds of RFC 1349 were called, which the original takes as none.
const TYPES: [&str; 3] = ["lowdelay", "throughput", "reliability"];
/// The names of the kinds of traffic, with their bits in the header of IP (RFC 2474, RFC 2597,
/// RFC 3246, and RFC 8622).
const TRAFFIC: [(&str, u8); 23] = [
    ("af11", 0x28),
    ("af12", 0x30),
    ("af13", 0x38),
    ("af21", 0x48),
    ("af22", 0x50),
    ("af23", 0x58),
    ("af31", 0x68),
    ("af32", 0x70),
    ("af33", 0x78),
    ("af41", 0x88),
    ("af42", 0x90),
    ("af43", 0x98),
    ("cs0", 0x00),
    ("cs1", 0x20),
    ("cs2", 0x40),
    ("cs3", 0x60),
    ("cs4", 0x80),
    ("cs5", 0xa0),
    ("cs6", 0xc0),
    ("cs7", 0xe0),
    ("ef", 0xb8),
    ("le", 0x04),
    ("none", 0xff),
];
/// The name of a kind, as the settings show it. None for a word that is none.
pub fn named(word: &str) -> Option<String> {
    let lower = word.to_ascii_lowercase();
    if TYPES.contains(&&*lower) {
        return Some("none".into());
    }
    if let Some((name, _)) = TRAFFIC.iter().find(|(name, _)| *name == lower) {
        return Some((*name).into());
    }
    let number = lower.parse::<u8>().ok()?;
    let named = TRAFFIC.iter().find(|(_, own)| *own == number);
    Some(match named {
        Some((name, _)) if number != 0xff => (*name).into(),
        _ => format!("0x{number:02x}"),
    })
}
/// Mark what goes out to an address from here on. The name is one that `named` gave, and "none"
/// leaves the choice to the system.
pub fn mark(socket: BorrowedFd, to: IpAddr, kind: &str) {
    if kind == "none" {
        return;
    }
    let number = TRAFFIC.iter().find(|(name, _)| *name == kind);
    let number = number.map(|(_, number)| *number);
    let hex = || u8::from_str_radix(kind.strip_prefix("0x")?, 16).ok();
    let Some(number) = number.or_else(hex) else {
        return;
    };
    let setting = match to.to_canonical() {
        IpAddr::V4(_) => Setting::TypeOfService,
        IpAddr::V6(_) => Setting::TrafficClass,
    };
    if let Err(error) = socket::set(socket, setting, number.into()) {
        log::debug(&format!("IPQoS {kind}: {}", bu_diag::file_error(&error)));
    }
}
