//! A security key that is a program (`bu_fido::fixture`), for tests of ssh(1) and its kin, and of
//! programs of others. It has no secrets.
//!
//!     stand-in [pin=PIN] [certificate=TEXT] [old] [untouched] [fixed] [loud] SOCKET | /dev/uhid
//!
//! At a socket, each connection sends and gets reports of 64 bytes. Through /dev/uhid (the kernel's
//! Documentation/hid/uhid.rst, and the numbers of linux/uhid.h), Linux sees a device on USB. It says
//! "ready", and runs until something kills it.
use bu_fido::{
    fixture::{StandIn, DESCRIPTOR},
    hid::{Report, REPORT},
};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::unix::net::UnixListener,
};

fn main() -> io::Result<()> {
    let mut key = StandIn::new([7; 32]);
    let mut place = String::new();
    for word in std::env::args().skip(1) {
        match word.split_once('=').unwrap_or((&word, "")) {
            ("pin", own) => key.pin = Some(own.into()),
            ("certificate", own) => key.certificate = own.into(),
            ("old", _) => key.old = true,
            ("untouched", _) => key.touched = false,
            ("loud", _) => key.loud = true,
            ("fixed", _) => key.fixed = true,
            _ => place = word,
        }
    }
    if place == "/dev/uhid" {
        return device(&mut key);
    }
    let door = UnixListener::bind(&place)?;
    say("ready\n")?;
    loop {
        let (mut socket, _) = door.accept()?;
        let mut report = [0; REPORT];
        while socket.read_exact(&mut report).is_ok() {
            for own in key.take(&report) {
                if socket.write_all(&own).is_err() {
                    break;
                }
            }
        }
    }
}
fn say(text: &str) -> io::Result<()> {
    let mut out = io::stdout();
    out.write_all(text.as_bytes())?;
    out.flush()
}

fn device(key: &mut StandIn) -> io::Result<()> {
    const OUTPUT: u8 = 6;
    const CREATE: u8 = 11;
    const INPUT: u8 = 12;
    /// Data of a report have this room at most.
    const DATA: usize = 4096;
    const USB: u8 = 3;
    let mut hid = File::options().read(true).write(true).open("/dev/uhid")?;
    let event = |kind: u8, parts: &[&[u8]]| {
        let mut all = vec![kind, 0, 0, 0];
        parts.iter().for_each(|part| all.extend(*part));
        all.resize(4 + 276 + DATA, 0);
        all
    };
    let mut name = [0; 256];
    name[..8].copy_from_slice(b"stand-in");
    let size = (DESCRIPTOR.len() as u16).to_ne_bytes();
    // The maker, the product, the version, and the country.
    let numbers = [1u32, 1, 1, 0].map(u32::to_ne_bytes).concat();
    hid.write_all(&event(CREATE, &[&name, &size, &[USB, 0], &numbers, DESCRIPTOR]))?;
    say("ready\n")?;
    let mut buffer = vec![0; 4 + 276 + DATA];
    loop {
        let read = hid.read(&mut buffer)?;
        if read < 4 + DATA + 2 || buffer[0] != OUTPUT {
            continue;
        }
        let size = u16::from_ne_bytes([buffer[4 + DATA], buffer[5 + DATA]]);
        // The number of the report comes first.
        let data = &buffer[4..4 + usize::from(size).min(DATA)];
        let Some(report) = data.last_chunk::<REPORT>() else {
            continue;
        };
        let report: Report = *report;
        for own in key.take(&report) {
            hid.write_all(&event(INPUT, &[&(REPORT as u16).to_ne_bytes(), &own]))?;
        }
    }
}
