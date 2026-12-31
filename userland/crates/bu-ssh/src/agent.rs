//! The agent that keeps the keys of a user (RFC 9987).
use super::{
    bound::{Route, BIND, LIMIT},
    wire::{Fields, Put},
    Error, Key, Result,
};
use std::io::{self, Read, Write};

/// The numbers of the messages (section 6.1).
pub mod message {
    pub const FAILURE: u8 = 5;
    pub const SUCCESS: u8 = 6;
    pub const REQUEST_IDENTITIES: u8 = 11;
    pub const IDENTITIES_ANSWER: u8 = 12;
    pub const SIGN_REQUEST: u8 = 13;
    pub const SIGN_RESPONSE: u8 = 14;
    pub const ADD_IDENTITY: u8 = 17;
    pub const REMOVE_IDENTITY: u8 = 18;
    pub const REMOVE_ALL_IDENTITIES: u8 = 19;
    pub const ADD_CARD: u8 = 20;
    pub const REMOVE_CARD: u8 = 21;
    pub const LOCK: u8 = 22;
    pub const UNLOCK: u8 = 23;
    pub const ADD_ID_CONSTRAINED: u8 = 25;
    pub const ADD_CARD_CONSTRAINED: u8 = 26;
    pub const EXTENSION: u8 = 27;
}
use message::*;
/// The flags that choose the hash of RSA (section 3.6.1).
pub const SHA_256: u32 = 2;
pub const SHA_512: u32 = 4;
const WRONG: Error = Error::Wrong("something that no agent sends");

/// What limits the use of a key in an agent (section 3.2.7).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// The seconds until the agent forgets it.
    pub life: Option<u32>,
    /// The user has to allow each signature.
    pub confirm: bool,
    /// The hosts that it is for. Without one, it is for all.
    pub routes: Vec<Route>,
    /// How to reach the security key that has it.
    pub provider: Option<Vec<u8>>,
    /// Certificates for the keys of a card, and whether the agent takes them alone.
    pub certificates: Vec<Vec<u8>>,
    pub certified: bool,
}
/// The names of the limits that say that.
const PROVIDER: &[u8] = b"sk-provider@openssh.com";
const CERTIFICATES: &[u8] = b"associated-certs-v00@openssh.com";
impl Limits {
    const LIFETIME: u8 = 1;
    const CONFIRM: u8 = 2;
    const EXTENSION: u8 = 255;

    /// The limits at the end of a request. One that is unknown here is an error, because the key
    /// would be of more use than its owner wants.
    pub fn read(fields: &mut Fields) -> Result<Self> {
        let mut limits = Self::default();
        while !fields.0.is_empty() {
            match fields.byte()? {
                Self::LIFETIME => limits.life = Some(fields.number()?),
                Self::CONFIRM => limits.confirm = true,
                Self::EXTENSION => match fields.string()? {
                    LIMIT if limits.routes.is_empty() => {
                        limits.routes = Route::read(fields.string()?)?;
                    }
                    PROVIDER if limits.provider.is_none() => {
                        limits.provider = Some(fields.string()?.to_vec());
                    }
                    CERTIFICATES if limits.certificates.is_empty() => {
                        limits.certified = fields.byte()? != 0;
                        let mut all = Fields(fields.string()?);
                        while !all.0.is_empty() {
                            limits.certificates.push(all.string()?.to_vec());
                        }
                    }
                    _ => return Err(Error::Wrong("a limit that is not known here")),
                },
                _ => return Err(Error::Wrong("a limit that is not known here")),
            }
        }
        Ok(limits)
    }
    fn put(&self, out: &mut Vec<u8>) {
        if let Some(life) = self.life {
            out.push(Self::LIFETIME);
            out.number(life);
        }
        out.extend(self.confirm.then_some(Self::CONFIRM));
        if let Some(provider) = &self.provider {
            out.push(Self::EXTENSION);
            out.string(PROVIDER);
            out.string(provider);
        }
        if !self.routes.is_empty() {
            out.push(Self::EXTENSION);
            out.string(LIMIT);
            out.string(&Route::write(&self.routes));
        }
        if !self.certificates.is_empty() {
            let mut all = Vec::new();
            self.certificates.iter().for_each(|own| all.string(own));
            out.push(Self::EXTENSION);
            out.string(CERTIFICATES);
            out.push(u8::from(self.certified));
            out.string(&all);
        }
    }
}

/// A connection to an agent.
pub struct Agent<S>(pub S);
impl<S: Read + Write> Agent<S> {
    fn ask(&mut self, message: &[u8]) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(message.len() + 4);
        out.string(message);
        let sent = self.0.write_all(&out);
        // It can have a key in it.
        bu_sys::wipe(&mut out);
        sent?;
        self.0.flush()?;
        let mut size = [0; 4];
        self.0.read_exact(&mut size)?;
        let size = u32::from_be_bytes(size) as usize;
        if !(1..=1 << 20).contains(&size) {
            return Err(WRONG);
        }
        let mut answer = vec![0; size];
        self.0.read_exact(&mut answer)?;
        Ok(answer)
    }
    /// The public keys, each with its comment.
    pub fn keys(&mut self) -> Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let answer = self.ask(&[REQUEST_IDENTITIES])?;
        if answer[0] != IDENTITIES_ANSWER {
            return Ok(Vec::new());
        }
        let mut fields = Fields(&answer[1..]);
        let mut keys = Vec::new();
        for _ in 0..fields.number()? {
            keys.push((fields.string()?.to_vec(), fields.string()?.to_vec()));
        }
        Ok(keys)
    }
    /// The signature of a message, or None if the agent makes none.
    pub fn sign(&mut self, key: &[u8], algorithm: &str, message: &[u8]) -> Result<Option<Vec<u8>>> {
        let mut request = vec![SIGN_REQUEST];
        request.string(key);
        request.string(message);
        request.number(match algorithm {
            "rsa-sha2-256" => SHA_256,
            "rsa-sha2-512" => SHA_512,
            _ => 0,
        });
        let answer = self.ask(&request)?;
        Ok(match answer[0] {
            SIGN_RESPONSE => Some(Fields(&answer[1..]).string()?.to_vec()),
            _ => None,
        })
    }
    /// Whether the agent did what a message says, which is wiped then.
    fn tell(&mut self, mut message: Vec<u8>) -> Result<bool> {
        let answer = self.ask(&message);
        bu_sys::wipe(&mut message);
        Ok(answer?[0] == SUCCESS)
    }
    /// Give the agent a key, for its certificate if there is one. This and what follows say
    /// whether the agent did it.
    pub fn add(
        &mut self,
        key: &Key,
        certificate: Option<&[u8]>,
        comment: &[u8],
        limits: &Limits,
    ) -> Result<bool> {
        let none = || io::Error::other("the key has no primes");
        let mut fields = key.fields(certificate).ok_or_else(none)?;
        let mut own = Vec::new();
        limits.put(&mut own);
        let mut message = Vec::with_capacity(fields.len() + comment.len() + own.len() + 8);
        message.push(match own.is_empty() {
            true => ADD_IDENTITY,
            false => ADD_ID_CONSTRAINED,
        });
        message.extend(&fields);
        bu_sys::wipe(&mut fields);
        message.string(comment);
        message.extend(own);
        self.tell(message)
    }
    /// Give the agent the keys of a smart card, with its PIN.
    pub fn add_card(&mut self, provider: &[u8], pin: &[u8], limits: &Limits) -> Result<bool> {
        let mut own = Vec::new();
        limits.put(&mut own);
        let mut message = Vec::with_capacity(provider.len() + pin.len() + own.len() + 9);
        message.push(match own.is_empty() {
            true => ADD_CARD,
            false => ADD_CARD_CONSTRAINED,
        });
        message.string(provider);
        message.string(pin);
        message.extend(own);
        self.tell(message)
    }
    /// Let the agent forget them.
    pub fn remove_card(&mut self, provider: &[u8]) -> Result<bool> {
        let mut message = vec![REMOVE_CARD];
        message.string(provider);
        message.string(b"");
        self.tell(message)
    }
    /// Tell the agent which server this connection leads to, so that it can use keys that are for
    /// some hosts alone. `signature` is the one of the server for the session.
    pub fn bind(
        &mut self,
        host: &[u8],
        session: &[u8],
        signature: &[u8],
        forwards: bool,
    ) -> Result<bool> {
        let mut message = vec![EXTENSION];
        message.string(BIND);
        message.string(host);
        message.string(session);
        message.string(signature);
        message.push(u8::from(forwards));
        self.tell(message)
    }
    /// Let the agent forget a key.
    pub fn remove(&mut self, key: &[u8]) -> Result<bool> {
        let mut message = vec![REMOVE_IDENTITY];
        message.string(key);
        self.tell(message)
    }
    /// Let the agent forget all keys.
    pub fn clear(&mut self) -> Result<bool> {
        self.tell(vec![REMOVE_ALL_IDENTITIES])
    }
    /// Lock the agent with a password, or unlock it.
    pub fn lock(&mut self, on: bool, password: &[u8]) -> Result<bool> {
        let mut message = Vec::with_capacity(password.len() + 5);
        message.push(if on { LOCK } else { UNLOCK });
        message.string(password);
        self.tell(message)
    }
}
