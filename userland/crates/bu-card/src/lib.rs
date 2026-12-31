//! Smart cards: the way to a card in a reader, and the applications for OpenPGP and for Personal
//! Identity Verification that cards have.
//!
//! A reader is a device on USB (`ccid`), one of the system's own service (`pcsc`), or a socket
//! behind which a program acts as one. All of them take the commands of ISO 7816-4 in the end
//! (`command`), and the applications (`openpgp` and `piv`) are made of those.
//!
//! What a card or a reader sends can be anything. No PIN and no key is in a fault, and what held
//! one is wiped.
#![forbid(unsafe_code)]
mod atr;
mod block;
pub mod ccid;
pub mod command;
pub mod device;
pub mod openpgp;
mod pcsc;
pub mod piv;
#[cfg(test)]
mod tests;
pub mod tlv;

pub use command::{Card, Watch};
pub use device::{named, readers, Reader};

use std::{
    fmt, io, thread,
    time::{Duration, Instant},
};

/// Why something did not come of a card.
#[derive(Debug)]
pub enum Fault {
    /// No reader is there, or none of this name.
    NoReader,
    /// The reader has no card in it.
    Empty,
    /// Another program has the reader.
    Busy,
    /// The card is not the one that it was, or lost what it knew.
    Gone,
    /// The card has no such application.
    NoApplication,
    /// What someone sent is against the rules.
    Broken(&'static str),
    /// A PIN was wrong, and so many more tries are left, if the card says it.
    Wrong(Option<u8>),
    /// The PIN was wrong too often.
    Blocked,
    /// The card wants a PIN first.
    Locked,
    /// No one touched the card in time.
    Untouched,
    /// The card has nothing of this kind.
    Missing,
    /// Neither the card nor this program can do that.
    Unsupported,
    /// The status of a command that failed in another way.
    Status(u16),
    Io(io::Error),
}
pub type Result<T> = std::result::Result<T, Fault>;

/// Do something with a reader that another program can have just now, which gets so much time to be
/// done with it.
pub fn patient<T>(wait: Duration, mut run: impl FnMut() -> Result<T>) -> Result<T> {
    let since = Instant::now();
    loop {
        match run() {
            Err(Fault::Busy) if since.elapsed() < wait => {
                thread::sleep(Duration::from_millis(100));
            }
            done => return done,
        }
    }
}

impl From<io::Error> for Fault {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl fmt::Display for Fault {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::NoReader => "no smart card reader",
            Self::Empty => "no card in the reader",
            Self::Busy => "another program uses the reader",
            Self::Gone => "the card was removed",
            Self::NoApplication => "the card has no such application",
            Self::Broken(what) => what,
            Self::Wrong(Some(left)) => {
                return match left {
                    0 => out.write_str("wrong PIN, and it is blocked now"),
                    1 => out.write_str("wrong PIN, and one more try is left"),
                    left => write!(out, "wrong PIN, and {left} more tries are left"),
                }
            }
            Self::Wrong(None) => "wrong PIN",
            Self::Blocked => "the PIN is blocked",
            Self::Locked => "the card wants its PIN first",
            Self::Untouched => "no one touched the card in time",
            Self::Missing => "nothing of this kind is on the card",
            Self::Unsupported => "the card cannot do that",
            Self::Status(status) => {
                return write!(out, "the card answers with status {status:04x}")
            }
            Self::Io(error) => return error.fmt(out),
        })
    }
}
