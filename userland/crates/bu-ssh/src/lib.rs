//! SSH: the transport (RFC 4253) with the key exchanges of RFC 4419, RFC 4462, RFC
//! 5656, RFC 8268, RFC 8731, and RFC 10042 and strict key exchange. For a client there are the logins
//! (RFC 4252 and RFC 4256), one channel (RFC 4254), and on it SFTP
//! (draft-ietf-secsh-filexfer-02) and the protocol of scp. A server gets the messages above
//! the transport as they come (`serve`), and can have certificates (`certificate`).
//!
//! `Unproven::open` agrees on keys with a server. What comes out has a host key that
//! signed the exchange, and nothing else can happen until the caller has looked at
//! that key and calls `Unproven::accept`.
#![forbid(unsafe_code)]

pub mod agent;
pub mod algorithms;
pub mod ask;
pub mod bound;
pub mod card;
pub mod certificate;
mod channel;
mod cipher;
pub mod config;
#[cfg(test)]
mod damaged;
pub mod derive;
pub mod door;
pub mod file;
#[cfg(any(test, feature = "fixture"))]
pub mod fixture;
pub mod granted;
pub mod groups;
pub mod hard;
mod host;
mod kex;
pub mod key;
pub mod known;
pub mod letters;
mod line;
mod link;
pub mod log;
mod login;
pub mod modes;
pub mod own;
pub mod patterns;
mod pulse;
pub mod revoked;
pub mod scp;
pub mod sealed;
pub mod serve;
pub mod sftp;
pub mod sshfp;
pub mod system;
#[cfg(test)]
mod tests;
pub mod ticket;
#[cfg(test)]
mod ticketed;
pub mod traffic;
mod transport;
pub mod tunnel;
mod windows;
pub mod wire;

pub use agent::Agent;
pub use channel::Session;
pub use host::{is_signed, is_signed_by, kind, rsa_bits, Kind, Proof};
pub use key::{Key, Shut};
pub use known::{Known, Verdict};
pub use line::Line;
pub use link::{number, Link, Stream};
pub use login::{Asked, Bond, Login, Method};
pub use pulse::{Beat, Pulse};
pub use sealed::Sealed;
pub use transport::{Greeted, Offer, Unproven};

use std::{fmt, io};

pub type Result<T> = std::result::Result<T, Error>;

/// Why a session cannot go on.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// The connection ended in the middle.
    Cut,
    /// The other side is no SSH server.
    Foreign,
    /// It speaks this version of the protocol, and not the second one.
    Version(u32),
    /// It gave this name, which has no version as SSH writes it.
    Name(String),
    /// Both sides have nothing in common of this kind. The second text has what the other one
    /// offers.
    Apart(&'static str, String),
    /// Something came changed.
    Altered,
    /// The server did not prove that it has its key.
    Unsigned,
    /// The server broke the protocol.
    Wrong(&'static str),
    /// A message of SFTP begins with this length, which none has. Mostly it is text that the shell of
    /// the account prints.
    Noise(u32),
    /// A ticket is not good, for this reason.
    Ticket(String),
    /// The server ended the session, and said why: the number of RFC 4253 section 11.1, and a text.
    Left(u32, String),
    /// The server refused a channel, or what it was to do.
    Refused(&'static str),
}
impl Error {
    pub(crate) const SHORT: Self = Self::Wrong("a message that is too short");
}
impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::UnexpectedEof => Self::Cut,
            _ => Self::Io(error),
        }
    }
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Cut => f.write_str("the connection ended too soon"),
            Self::Foreign | Self::Version(_) | Self::Name(_) => {
                f.write_str("the server does not speak SSH 2.0")
            }
            Self::Apart(what, _) => write!(f, "the server knows none of our {what}"),
            Self::Altered => f.write_str("a packet was altered on its way"),
            Self::Unsigned => f.write_str("the server did not prove that it has its host key"),
            Self::Ticket(why) => write!(f, "the ticket was not taken: {why}"),
            Self::Wrong(what) => write!(f, "the server sent {what}"),
            Self::Noise(size) => write!(
                f,
                "Received message too long {size}\n\
                 Ensure the remote shell produces no output for non-interactive sessions."
            ),
            Self::Left(_, why) => write!(f, "the server ended the session: {why}"),
            Self::Refused(what) => write!(f, "the server refused {what}"),
        }
    }
}
impl std::error::Error for Error {}
