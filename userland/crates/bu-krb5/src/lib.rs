//! Kerberos 5 (RFC 4120) for commands that sign in at a server with a ticket that the user
//! already has, and for servers that take one: the credential cache, the keytab, and krb5.conf,
//! the question for a service ticket, and the messages of GSS-API (RFC 4121) and SPNEGO (RFC
//! 4178) that carry it. Getting the first ticket is the job of kinit, except where a server
//! checks a password with it.
#![forbid(unsafe_code)]
mod allow;
pub mod cache;
pub mod conf;
pub mod crypt;
mod der;
#[cfg(any(test, feature = "fixture"))]
pub mod fixture;
pub mod gss;
mod kept;
mod keytab;
mod message;
mod password;
mod realm;
pub use realm::{Ask, Client, Give};
mod server;
pub use server::{Denied, Guest, Host};
pub mod spnego;
#[cfg(test)]
mod tests;

use std::fmt;

/// Why there is no token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The user has no ticket that could help.
    Without,
    /// The user means something that is not supported here.
    Refused(String),
    /// A realm or a server said no, or did not answer, or the configuration is broken.
    Failed(String),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Without => {
                "No credentials were supplied, or the credentials were unavailable or \
                 inaccessible. SPNEGO cannot find mechanisms to negotiate"
            }
            Self::Refused(text) | Self::Failed(text) => text,
        })
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}
fn failed<T>(text: impl Into<String>) -> Result<T, Error> {
    Err(Error::Failed(text.into()))
}

/// The name of a user or of a server, and its realm.
#[derive(Clone, Debug, Default)]
pub struct Principal {
    /// The type of the name, which is only a hint.
    pub kind: u32,
    pub realm: Vec<u8>,
    pub names: Vec<Vec<u8>>,
}
impl PartialEq for Principal {
    fn eq(&self, other: &Self) -> bool {
        self.realm == other.realm && self.names == other.names
    }
}
impl Eq for Principal {}
impl fmt::Display for Principal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, name) in self.names.iter().enumerate() {
            f.write_str(if at > 0 { "/" } else { "" })?;
            escape(name, f)?;
        }
        f.write_str("@")?;
        escape(&self.realm, f)
    }
}
/// Write a name so that no part of it looks like the mark after one.
fn escape(name: &[u8], f: &mut fmt::Formatter<'_>) -> fmt::Result {
    for c in String::from_utf8_lossy(name).chars() {
        match c {
            '/' | '@' | '\\' => write!(f, "\\{c}")?,
            '\n' => f.write_str("\\n")?,
            '\t' => f.write_str("\\t")?,
            '\u{8}' => f.write_str("\\b")?,
            '\0' => f.write_str("\\0")?,
            c => write!(f, "{c}")?,
        }
    }
    Ok(())
}
/// The types of RFC 4120 section 6.2.
pub(crate) const SERVICE: u32 = 2;
pub(crate) const HOST: u32 = 3;
impl Principal {
    pub fn new(kind: u32, realm: &[u8], names: &[&[u8]]) -> Self {
        Self {
            kind,
            realm: realm.to_vec(),
            names: names.iter().map(|name| name.to_vec()).collect(),
        }
    }
    /// The name that a user typed, in the usual realm if it has none. A backslash takes the
    /// meaning away from the character after it.
    fn read(text: &str, usual: &str) -> Self {
        let (mut parts, mut has_realm) = (vec![String::new()], false);
        let mut rest = text.chars();
        while let Some(c) = rest.next() {
            match c {
                '@' | '/' if !has_realm => {
                    has_realm = c == '@';
                    parts.push(String::new());
                }
                c => {
                    let c = if c == '\\' { rest.next() } else { Some(c) };
                    parts.last_mut().unwrap_or(&mut String::new()).extend(c);
                }
            }
        }
        let realm = if has_realm { parts.pop() } else { None };
        let names: Vec<_> = parts.iter().map(String::as_bytes).collect();
        Self::new(1, realm.as_deref().unwrap_or(usual).as_bytes(), &names)
    }
    /// The service that gives out tickets for `to` in the realm `at`.
    fn granting(to: &[u8], at: &[u8]) -> Self {
        Self::new(SERVICE, at, &[b"krbtgt", to])
    }
    /// The realm for which this service gives out tickets, if it is such a one.
    fn grants(&self) -> Option<&[u8]> {
        match &self.names[..] {
            [name, to] if name == b"krbtgt" => Some(to),
            _ => None,
        }
    }
}

/// A ticket, and what its owner knows about it.
#[derive(Clone, Debug)]
pub struct Ticket {
    pub client: Principal,
    pub server: Principal,
    /// The kind of the session key, and the key.
    pub key: (u32, Vec<u8>),
    pub start: i64,
    pub end: i64,
    /// Until when the realm renews it.
    pub renew: Option<i64>,
    pub flags: u32,
    /// The ticket as the server reads it.
    pub bytes: Vec<u8>,
}
/// The bits of a ticket and of a request for one (RFC 4120 sections 5.3 and 5.4.1).
pub(crate) mod bits {
    pub const FORWARDABLE: u32 = 1 << 30;
    pub const FORWARDED: u32 = 1 << 29;
    pub const RENEWABLE: u32 = 1 << 23;
    /// A ticket that can be renewed will do if none lasts as long as the one asked for.
    pub const RENEWABLE_OK: u32 = 1 << 4;
    /// The realm lets the user's ticket go to this server.
    pub const TRUSTED: u32 = 1 << 18;
    /// The realm may answer with a ticket for another realm that knows the server.
    pub const CANONICALIZE: u32 = 1 << 16;
}
impl Ticket {
    fn session(&self) -> Result<crypt::Key, Error> {
        let (kind, bytes) = &self.key;
        crypt::Key::new(*kind, bytes).ok_or_else(|| {
            let server = &self.server;
            Error::Failed(format!(
                "the ticket for {server} uses encryption type {kind}, not AES"
            ))
        })
    }
}
