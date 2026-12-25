//! How a user logs in (RFC 4252): with a key, a password, or answers to what the
//! server asks (RFC 4256).
use super::{
    host::{kind, Kind},
    transport::{
        number::{SERVICE_ACCEPT, SERVICE_REQUEST},
        Transport,
    },
    wire::{names, Fields, Put},
    Agent, Error, Key, Result, Session,
};
use std::io::{Read, Write};

pub(crate) const REQUEST: u8 = 50;
pub(crate) const FAILURE: u8 = 51;
pub(crate) const SUCCESS: u8 = 52;
pub(crate) const BANNER: u8 = 53;
/// These have one number: which one it is depends on the method.
pub(crate) const KEY_FITS: u8 = 60;
pub(crate) const ASKED: u8 = 60;
pub(crate) const ANSWER: u8 = 61;

/// A way to log in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Key,
    Password,
    Interactive,
}
impl Method {
    fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"publickey" => Self::Key,
            b"password" => Self::Password,
            b"keyboard-interactive" => Self::Interactive,
            _ => return None,
        })
    }
}

/// A session with the right server, in which no one is logged in.
pub struct Login<S> {
    line: Transport<S>,
    user: Vec<u8>,
    /// What the server last said can go on, with the names as it gave them.
    names: Vec<u8>,
    inside: bool,
}
impl<S: Read + Write> Login<S> {
    pub(crate) fn new(line: Transport<S>) -> Self {
        Self {
            line,
            user: Vec::new(),
            names: Vec::new(),
            inside: false,
        }
    }
    /// Name the user, and learn the ways in. None is needed when `inside` is true
    /// after this.
    pub fn begin(&mut self, user: &[u8]) -> Result<()> {
        self.user = user.to_vec();
        let mut message = vec![SERVICE_REQUEST];
        message.string(b"ssh-userauth");
        self.line.send(&message)?;
        if self.line.recv()?[0] != SERVICE_ACCEPT {
            return Err(Error::Refused("a login"));
        }
        self.ask("none", |_| {})
    }
    pub fn inside(&self) -> bool {
        self.inside
    }
    /// The ways in, as the server named them.
    pub fn names(&self) -> &[u8] {
        &self.names
    }
    pub fn offers(&self, method: Method) -> bool {
        names(&self.names).any(|name| Method::named(name) == Some(method))
    }
    fn request(&self, method: &str) -> Vec<u8> {
        let mut message = vec![REQUEST];
        message.string(&self.user);
        message.string(b"ssh-connection");
        message.string(method.as_bytes());
        message
    }
    /// Ask for a method that takes one message.
    fn ask(&mut self, method: &str, rest: impl Fn(&mut Vec<u8>)) -> Result<()> {
        let mut message = self.request(method);
        rest(&mut message);
        self.line.send(&message)?;
        self.verdict().map(|_| ())
    }
    /// What the server says to a request, or the message that is not about its end.
    fn verdict(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            let message = self.line.recv()?;
            match message[0] {
                BANNER => {}
                SUCCESS => {
                    self.inside = true;
                    self.line.enter();
                    return Ok(None);
                }
                FAILURE => {
                    self.names = Fields(&message[1..]).string()?.to_vec();
                    return Ok(None);
                }
                _ => return Ok(Some(message)),
            }
        }
    }

    /// The best signature of a key that the server takes (RFC 8332 section 3.3).
    fn algorithm(&self, kind: Kind) -> &'static str {
        if kind != Kind::Rsa {
            return kind.algorithms();
        }
        let Some(list) = &self.line.signatures else {
            return "rsa-sha2-256";
        };
        let mut all = kind.algorithms().split(',');
        let there = |name: &&str| names(list).any(|one| one == name.as_bytes());
        all.find(there).unwrap_or("rsa-sha2-256")
    }
    /// The request with a key, and what is signed: the session, and then the
    /// request (RFC 4252 section 7).
    fn keyed(&self, key: &[u8], algorithm: &str, signed: bool) -> (Vec<u8>, Vec<u8>) {
        let mut message = self.request("publickey");
        message.push(u8::from(signed));
        message.string(algorithm.as_bytes());
        message.string(key);
        let mut told = Vec::new();
        told.string(&self.line.session);
        told.extend(&message);
        (message, told)
    }
    /// Log in with a key.
    pub fn key(&mut self, key: &Key) -> Result<()> {
        let algorithm = self.algorithm(key.kind());
        let (mut message, told) = self.keyed(key.public(), algorithm, true);
        message.string(&key.sign(algorithm, &told)?);
        self.line.send(&message)?;
        self.verdict().map(|_| ())
    }
    /// Log in with a key of an agent. The agent signs only for one that the server
    /// takes.
    pub fn agent(&mut self, agent: &mut Agent<impl Read + Write>, key: &[u8]) -> Result<()> {
        let Some(kind) = kind(key) else {
            return Ok(());
        };
        let algorithm = self.algorithm(kind);
        let (message, _) = self.keyed(key, algorithm, false);
        self.line.send(&message)?;
        if self.verdict()?.is_none_or(|message| message[0] != KEY_FITS) {
            return Ok(());
        }
        let (mut message, told) = self.keyed(key, algorithm, true);
        let Some(signature) = agent.sign(key, algorithm, &told)? else {
            return Ok(());
        };
        message.string(&signature);
        self.line.send(&message)?;
        self.verdict().map(|_| ())
    }
    /// Log in with a password. A server that asks for a new one gets none.
    pub fn password(&mut self, password: &[u8]) -> Result<()> {
        self.ask("password", |message| {
            message.push(0);
            message.string(password);
        })
    }
    /// Answer what the server asks.
    pub fn interactive(&mut self, answer: &mut dyn FnMut(&[u8]) -> Vec<u8>) -> Result<()> {
        let mut message = self.request("keyboard-interactive");
        message.string(b"");
        message.string(b"");
        self.line.send(&message)?;
        while let Some(message) = self.verdict()? {
            if message[0] != ASKED {
                return Err(Error::Wrong("something that is not about the login"));
            }
            let mut fields = Fields(&message[1..]);
            for _ in 0..3 {
                fields.string()?;
            }
            let count = fields.number()?;
            let mut reply = vec![ANSWER];
            reply.number(count);
            for _ in 0..count {
                let prompt = fields.string()?;
                fields.flag()?;
                reply.string(&answer(prompt));
            }
            self.line.send(&reply)?;
        }
        Ok(())
    }
    /// Go on as the user, who is logged in.
    pub fn enter(self) -> Option<Session<S>> {
        self.inside.then(|| Session::new(self.line))
    }
}
#[cfg(test)]
impl<S> Login<S> {
    pub(crate) fn stream(&self) -> &S {
        &self.line.stream
    }
}
