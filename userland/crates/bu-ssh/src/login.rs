//! How a user logs in (RFC 4252): with a key, a password, or answers to what the
//! server asks (RFC 4256).
use super::{
    bound::METHOD,
    certificate::{self, Certificate},
    host::{kind, Kind},
    transport::{
        number::{SERVICE_ACCEPT, SERVICE_REQUEST},
        Transport,
    },
    wire::{names, Fields, Put},
    Agent, Error, Key, Link, Result, Session, Stream,
};
use std::io::{Read, Write};

pub(crate) const REQUEST: u8 = 50;
pub(crate) const FAILURE: u8 = 51;
pub(crate) const SUCCESS: u8 = 52;
pub(crate) const BANNER: u8 = 53;
/// These have one number: which one it is depends on the method.
pub(crate) const KEY_FITS: u8 = 60;
pub(crate) const ASKED: u8 = 60;
pub(crate) const CHANGE: u8 = 60;
pub(crate) const ANSWER: u8 = 61;

/// A way to log in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Key,
    Password,
    Interactive,
    /// A ticket of Kerberos, which comes now, or came with the exchange of keys.
    Ticket,
    Exchanged,
}
impl Method {
    fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"publickey" => Self::Key,
            b"password" => Self::Password,
            b"keyboard-interactive" => Self::Interactive,
            b"gssapi-with-mic" => Self::Ticket,
            b"gssapi-keyex" => Self::Exchanged,
            _ => return None,
        })
    }
}

/// A session with the right server, in which no one is logged in.
pub struct Login<S> {
    pub(crate) line: Transport<S>,
    user: Vec<u8>,
    /// What the server last said can go on, with the names as it gave them.
    names: Vec<u8>,
    inside: bool,
    /// Whether the last method was right, but is not enough.
    pub(crate) partial: bool,
    /// Whether no login names the key of the server.
    free: bool,
    /// Who gets what the server has to say to the user before the login.
    banner: Box<dyn FnMut(&[u8])>,
}
/// The key of a server, a session with it, and its signature for that. An agent wants to see it
/// before it uses a key that is not for each server.
#[derive(Clone)]
pub struct Bond {
    host: Vec<u8>,
    session: Vec<u8>,
    proof: Vec<u8>,
}
impl Bond {
    pub(crate) fn of<S>(line: &Transport<S>) -> Self {
        Self {
            host: line.host.clone(),
            session: line.session.clone(),
            proof: line.proof.clone(),
        }
    }
    /// Show it to an agent. `forwards` says that the server gets to use the connection to the
    /// agent. The answer is whether the agent took it; older ones do not know what it is.
    ///
    /// A server that a ticket vouches for signed nothing with a key of its own.
    pub fn show(&self, agent: &mut Agent<impl Read + Write>, forwards: bool) -> Result<bool> {
        if self.proof.is_empty() {
            return Ok(false);
        }
        agent.bind(&self.host, &self.session, &self.proof, forwards)
    }
}
/// What a server asks (RFC 4256 section 3.2).
pub struct Asked<'a> {
    pub name: &'a [u8],
    pub instruction: &'a [u8],
    /// Each question, and whether the answer may show while the user types it.
    pub prompts: Vec<(&'a [u8], bool)>,
}
impl<S: Stream> Login<S> {
    pub(crate) fn new(line: Transport<S>) -> Self {
        Self {
            line,
            user: Vec::new(),
            names: Vec::new(),
            inside: false,
            partial: false,
            free: false,
            banner: Box::new(|_| {}),
        }
    }
    /// Let someone have what the server says to the user (RFC 4252 section 5.4).
    pub fn on_banner(&mut self, banner: impl FnMut(&[u8]) + 'static) {
        self.banner = Box::new(banner);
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
        self.line.send(&self.request("none"))?;
        self.verdict().map(|_| ())
    }
    pub fn inside(&self) -> bool {
        self.inside
    }
    /// Whether the last method was right, but the server wants another one too.
    pub fn partial(&self) -> bool {
        self.partial
    }
    /// The ways in, as the server named them.
    pub fn names(&self) -> &[u8] {
        &self.names
    }
    pub fn offers(&self, method: Method) -> bool {
        names(&self.names).any(|name| Method::named(name) == Some(method))
    }
    pub(crate) fn request(&self, method: &str) -> Vec<u8> {
        let mut message = vec![REQUEST];
        message.string(&self.user);
        message.string(b"ssh-connection");
        message.string(method.as_bytes());
        message
    }
    /// Ask for a login with a password, or with an old one and a new one.
    fn ask(&mut self, flag: u8, secrets: &[&[u8]]) -> Result<Option<Vec<u8>>> {
        let mut message = self.request("password");
        // Without room, a secret would stay where the message was before.
        let size: usize = secrets.iter().map(|secret| secret.len() + 4).sum();
        message.reserve_exact(size + 1);
        message.push(flag);
        secrets.iter().for_each(|secret| message.string(secret));
        let sent = self.line.send(&message);
        bu_sys::wipe(&mut message);
        sent?;
        self.verdict()
    }
    /// What the server says to a request, or the message that is not about its end.
    pub(crate) fn verdict(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            let message = self.line.recv()?;
            match message[0] {
                BANNER => (self.banner)(Fields(&message[1..]).string()?),
                SUCCESS => {
                    self.inside = true;
                    self.line.enter();
                    return Ok(None);
                }
                FAILURE => {
                    let mut fields = Fields(&message[1..]);
                    self.names = fields.string()?.to_vec();
                    self.partial = fields.flag()?;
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
    /// What tells an agent that this connection leads to the server.
    pub fn bond(&self) -> Bond {
        Bond::of(&self.line)
    }
    /// Whether a login with a key names the key of the server too, if the server takes that.
    pub fn bind(&mut self, on: bool) {
        self.free = !on;
    }
    /// The request with a key, and what is signed: the session, and then the
    /// request (RFC 4252 section 7).
    fn keyed(&self, key: &[u8], algorithm: &str, signed: bool) -> (Vec<u8>, Vec<u8>) {
        let bound = self.line.bound && !self.free && !self.line.host.is_empty();
        let mut message = self.request(if bound { METHOD } else { "publickey" });
        message.push(u8::from(signed));
        message.string(algorithm.as_bytes());
        message.string(key);
        if bound {
            message.string(&self.line.host);
        }
        let mut told = Vec::new();
        told.string(&self.line.session);
        told.extend(&message);
        (message, told)
    }
    /// The name for the signature of a key, or of a certificate for one: the best that the server
    /// takes, out of those that the user accepts.
    pub fn signature(&self, shown: &[u8], accepted: &[&'static str]) -> Option<&'static str> {
        let certificate = Certificate::read(shown).ok();
        let kind = kind(certificate.as_ref().map_or(shown, |own| &own.key))?;
        let own: Vec<_> = match certificate {
            Some(_) => certificate::algorithms(kind).to_vec(),
            None => kind.signatures().to_vec(),
        };
        let mut own = own.into_iter().filter(|name| accepted.contains(name));
        let best = own.next()?;
        // Only RSA has more than one (RFC 8332 section 3.3).
        let Some(list) = &self.line.signatures else {
            return Some(own.next_back().unwrap_or(best));
        };
        let there = |name: &&str| names(list).any(|one| one == certificate::plain(name.as_bytes()));
        [best].into_iter().chain(own).find(there).or(Some(best))
    }
    /// Ask whether the server takes a key or a certificate, with a signature of this name.
    pub fn fits(&mut self, shown: &[u8], algorithm: &str) -> Result<bool> {
        let (message, _) = self.keyed(shown, algorithm, false);
        self.line.send(&message)?;
        Ok(self
            .verdict()?
            .is_some_and(|message| message[0] == KEY_FITS))
    }
    /// What the user signs to log in with this key or certificate.
    pub fn told(&self, shown: &[u8], algorithm: &str) -> Vec<u8> {
        self.keyed(shown, algorithm, true).1
    }
    /// Log in with that signature.
    pub fn prove(&mut self, shown: &[u8], algorithm: &str, signature: &[u8]) -> Result<()> {
        let (mut message, _) = self.keyed(shown, algorithm, true);
        message.string(signature);
        self.line.send(&message)?;
        self.verdict().map(|_| ())
    }
    /// Log in with a key.
    pub fn key(&mut self, key: &Key) -> Result<()> {
        let algorithm = self.algorithm(key.kind());
        let signature = key.sign(algorithm, &self.told(key.public(), algorithm))?;
        self.prove(key.public(), algorithm, &signature)
    }
    /// Log in with a key of an agent. The agent signs only for one that the server
    /// takes.
    pub fn agent(&mut self, agent: &mut Agent<impl Read + Write>, key: &[u8]) -> Result<()> {
        let Some(kind) = kind(key) else {
            return Ok(());
        };
        let algorithm = self.algorithm(kind);
        if !self.fits(key, algorithm)? {
            return Ok(());
        }
        match agent.sign(key, algorithm, &self.told(key, algorithm))? {
            Some(signature) => self.prove(key, algorithm, &signature),
            None => Ok(()),
        }
    }
    /// Log in with a password. A server that asks for a new one gets none.
    pub fn password(&mut self, password: &[u8]) -> Result<()> {
        self.password_or(password, &mut |_| None)
    }
    /// The same, with what gives the old password and the new one if the server asks for that, and
    /// says why (RFC 4252 section 8).
    pub fn password_or(
        &mut self,
        password: &[u8],
        renew: &mut dyn FnMut(&[u8]) -> Option<[Vec<u8>; 2]>,
    ) -> Result<()> {
        let mut answer = self.ask(0, &[password])?;
        while let Some(message) = answer {
            if message[0] != CHANGE {
                return Err(Error::Wrong("something that is not about the login"));
            }
            let Some(mut both) = renew(Fields(&message[1..]).string()?) else {
                break;
            };
            let next = self.ask(1, &[&both[0], &both[1]]);
            both.iter_mut().for_each(|own| bu_sys::wipe(own));
            answer = next?;
        }
        Ok(())
    }
    /// Answer what the server asks.
    pub fn interactive(&mut self, answer: &mut dyn FnMut(&[u8]) -> Vec<u8>) -> Result<()> {
        self.asked(b"", &mut |asked| {
            let prompts = asked.prompts.iter();
            prompts.map(|(prompt, _)| answer(prompt)).collect()
        })
    }
    /// The same, with all that belongs to the questions. `devices` is what the user wants to be
    /// asked by.
    pub fn asked(
        &mut self,
        devices: &[u8],
        answer: &mut dyn FnMut(&Asked) -> Vec<Vec<u8>>,
    ) -> Result<()> {
        let mut message = self.request("keyboard-interactive");
        message.string(b"");
        message.string(devices);
        self.line.send(&message)?;
        while let Some(message) = self.verdict()? {
            if message[0] != ASKED {
                return Err(Error::Wrong("something that is not about the login"));
            }
            let mut fields = Fields(&message[1..]);
            let (name, instruction) = (fields.string()?, fields.string()?);
            // The language.
            fields.string()?;
            let mut prompts = Vec::new();
            for _ in 0..fields.number()? {
                prompts.push((fields.string()?, fields.flag()?));
            }
            let mut answers = answer(&Asked {
                name,
                instruction,
                prompts,
            });
            let size: usize = answers.iter().map(|answer| answer.len() + 4).sum();
            let mut reply = Vec::with_capacity(size + 8);
            reply.push(ANSWER);
            reply.number(answers.len() as u32);
            answers.iter().for_each(|answer| reply.string(answer));
            let sent = self.line.send(&reply);
            bu_sys::wipe(&mut reply);
            answers.iter_mut().for_each(|answer| bu_sys::wipe(answer));
            sent?;
        }
        Ok(())
    }
    /// Go on as the user, who is logged in.
    pub fn enter(self) -> Option<Session<S>> {
        self.inside.then(|| Session::new(self.line))
    }
    /// The same, for a caller that keeps its own channels.
    pub fn link(self) -> Option<Link<S>> {
        self.inside.then_some(Link(self.line))
    }
    pub fn stream(&self) -> &S {
        &self.line.stream
    }
}
