//! QUIC version 1 (RFC 8999, 9000, 9001, and 9002) for the clients of HTTP/3.
//!
//! `Connection` is the protocol without a socket and without a clock, and
//! `Endpoint` drives one over a socket together with the handshake of bu-tls.
//! With the feature `fixture`, a connection can be the server's side too.
mod connection;
mod endpoint;
mod packet;
mod ranges;
mod recovery;
#[cfg(any(test, feature = "fixture"))]
pub mod server;
mod stream;
mod wire;

pub use connection::{Connection, Read};
pub use endpoint::{Endpoint, Wire};
use ranges::Ranges;
pub use wire::{put, size, Input, MOST};

/// Why a connection ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The other side broke the protocol, with the code that this side answers
    /// (RFC 9000 section 20.1).
    Broken(u64, &'static str),
    /// The other side ended the connection.
    Closed { code: u64, application: bool },
    /// The other side does not know the connection anymore (RFC 9000 section
    /// 10.3).
    Reset,
    /// Nothing arrived for too long.
    Idle,
    /// The server speaks no version that this side does.
    Versions,
}
impl Fault {
    /// The fault behind an error, if one of these caused it.
    pub fn of(error: &std::io::Error) -> Option<Self> {
        error.get_ref()?.downcast_ref().copied()
    }
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Broken(_, reason) => f.write_str(reason),
            Self::Closed { code, application } => {
                let side = if *application {
                    "application"
                } else {
                    "transport"
                };
                write!(f, "the peer closed the connection ({side} error {code:#x})")
            }
            Self::Reset => f.write_str("the peer reset the connection"),
            Self::Idle => f.write_str("the connection timed out"),
            Self::Versions => f.write_str("no QUIC version in common"),
        }
    }
}
impl std::error::Error for Fault {}
impl From<Fault> for std::io::Error {
    fn from(fault: Fault) -> Self {
        let kind = match fault {
            Fault::Broken(..) | Fault::Versions => std::io::ErrorKind::InvalidData,
            Fault::Idle => std::io::ErrorKind::TimedOut,
            Fault::Closed { .. } | Fault::Reset => std::io::ErrorKind::ConnectionReset,
        };
        Self::new(kind, fault)
    }
}
