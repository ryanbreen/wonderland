//! A smart card in a reader that is a program (`bu_testcard`), for tests of gpg-agent(1), ssh(1),
//! and programs of others. It has no secrets.
//!
//!     card-stand-in [OPTION...] [SOCKET] [vpcd=HOST:PORT]
//!
//! At a socket, each host has the reader for itself until it goes. With vpcd, the same card is also
//! in the reader of that name. It says "ready", and runs until something kills it.
//!
//! What the reader takes: "long" (which is usual), "short", or "block", and "message=BYTES". What
//! the card is: "plain" for T=0, "brief" for one with short lengths alone, "nopgp", "xonly" for one
//! that gives the first coordinate of a shared point alone, "simple" for one without AES and
//! derived PINs, "number=HEX", and "piv" with "SLOT=KIND" or "SLOT=FILE" for each key. "slow",
//! "noisy", "untouched", "empty", and "loud" say how it goes.
use bu_testcard::{remote, Card, Level, Piv, Reader};
use std::{
    io::{self, Write},
    net::TcpStream,
    os::unix::net::UnixListener,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

fn main() -> io::Result<()> {
    let mut card = Card::new();
    let (mut place, mut other) = (None, None);
    let (mut level, mut message) = (Level::Long, 3072);
    let (mut slow, mut noisy, mut full) = (false, false, true);
    let wrong = || io::Error::from(io::ErrorKind::InvalidInput);
    for word in std::env::args().skip(1) {
        let (name, own) = word.split_once('=').unwrap_or((&word, ""));
        let pgp = card.openpgp.as_mut();
        match (name, own) {
            ("long", _) => level = Level::Long,
            ("short", _) => (level, message) = (Level::Short, 271),
            ("block", _) => (level, message) = (Level::Block, 271),
            ("message", own) => message = own.parse().map_err(|_| wrong())?,
            ("plain", _) => card.plain = true,
            ("brief", _) => card.long = false,
            ("nopgp", _) => card.openpgp = None,
            ("xonly", _) => pgp.ok_or_else(wrong)?.whole = false,
            ("simple", _) => pgp.ok_or_else(wrong)?.more = false,
            ("number", own) => {
                let number = u32::from_str_radix(own, 16).map_err(|_| wrong())?;
                pgp.ok_or_else(wrong)?.number[2..].copy_from_slice(&number.to_be_bytes());
            }
            ("piv", _) => card.piv = Some(Piv::new()),
            ("slow", _) => slow = true,
            ("noisy", _) => noisy = true,
            ("untouched", _) => card.touched = false,
            ("empty", _) => full = false,
            ("loud", _) => card.loud = true,
            ("vpcd", own) => other = Some(own.to_string()),
            (slot, own) if slot.len() == 2 && !own.is_empty() => {
                let slot = u8::from_str_radix(slot, 16).map_err(|_| wrong())?;
                let title = format!("Key {slot:02x} of a test");
                card.piv
                    .as_mut()
                    .ok_or_else(wrong)?
                    .add(slot, own, &title)?;
            }
            _ => place = Some(word),
        }
    }
    let card = Arc::new(Mutex::new(card));
    let door = place.map(UnixListener::bind).transpose()?;
    if let Some(own) = other {
        let card = card.clone();
        let stream = TcpStream::connect(own)?;
        thread::spawn(move || remote(stream, &card));
    }
    let mut out = io::stdout();
    out.write_all(b"ready\n")?;
    out.flush()?;
    let Some(door) = door else {
        loop {
            thread::sleep(Duration::from_secs(3600));
        }
    };
    loop {
        let mut reader = Reader::new(level, message).slow(slow, noisy);
        reader.full = full;
        // A host that goes in the middle of something is no fault.
        let _ = reader.serve(door.accept()?.0, &card);
    }
}
