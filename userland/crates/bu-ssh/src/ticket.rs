//! Kerberos in the place of keys and passwords (RFC 4462, and RFC 8732 for its newer exchanges):
//! key exchanges in which a ticket proves who both sides are, and logins with one. The client's
//! way to a ticket, and the keys of the server, are in `bu_krb5`.
use super::{
    kex::{self, Secret},
    log::{self, debug},
    login::{Login, REQUEST},
    transport::{Agreed, Made, Transport},
    wire::{Fields, Put},
    Error, Link, Result, Stream,
};
pub use bu_krb5::{gss::Context, Guest, Host};
use bu_krb5::{gss::MECHANISM, Denied};
use std::{net::IpAddr, sync::Arc};

/// The names of the exchanges: how the settings call each, the name that both sides send, and the
/// exchange that it is without a ticket. The end of the second one is the MD5 digest of the
/// mechanism in base64.
const NAMES: [[&str; 3]; 7] = [
    [
        "gss-gex-sha1-",
        "gss-gex-sha1-toWM5Slw5Ew8Mqkay+al2g==",
        "diffie-hellman-group-exchange-sha1",
    ],
    [
        "gss-group1-sha1-",
        "gss-group1-sha1-toWM5Slw5Ew8Mqkay+al2g==",
        "diffie-hellman-group1-sha1",
    ],
    [
        "gss-group14-sha1-",
        "gss-group14-sha1-toWM5Slw5Ew8Mqkay+al2g==",
        "diffie-hellman-group14-sha1",
    ],
    [
        "gss-group14-sha256-",
        "gss-group14-sha256-toWM5Slw5Ew8Mqkay+al2g==",
        "diffie-hellman-group14-sha256",
    ],
    [
        "gss-group16-sha512-",
        "gss-group16-sha512-toWM5Slw5Ew8Mqkay+al2g==",
        "diffie-hellman-group16-sha512",
    ],
    [
        "gss-nistp256-sha256-",
        "gss-nistp256-sha256-toWM5Slw5Ew8Mqkay+al2g==",
        "ecdh-sha2-nistp256",
    ],
    [
        "gss-curve25519-sha256-",
        "gss-curve25519-sha256-toWM5Slw5Ew8Mqkay+al2g==",
        "curve25519-sha256",
    ],
];
/// What the settings call them, as `ssh -Q kex-gss` lists it.
pub fn known() -> impl Iterator<Item = &'static str> {
    NAMES.into_iter().map(|[short, ..]| short)
}
/// Those of a list in the settings, each once. The whole name does as well. Err has the first that
/// is not known.
pub fn exchanges(list: &[u8]) -> std::result::Result<Vec<&'static str>, &[u8]> {
    let mut out = Vec::new();
    for name in list.split(|b| *b == b',') {
        let own = NAMES
            .iter()
            .find(|[short, whole, _]| [short, whole].iter().any(|own| own.as_bytes() == name));
        let [_, whole, _] = own.ok_or(name)?;
        if !out.contains(whole) {
            out.push(*whole);
        }
    }
    Ok(out)
}
/// The exchange that one with a ticket is without it.
pub(crate) fn plain(name: &str) -> Option<&'static str> {
    let own = NAMES.iter().find(|[_, whole, _]| *whole == name);
    own.map(|[.., plain]| *plain)
}
/// The kind of a host key that is none.
pub(crate) const NO_KEY: &str = "null";

/// A context with the server, and the first token of it. None comes when there is no ticket, and
/// then whoever makes it has said why.
pub type Begun = Option<(Context, Vec<u8>)>;
/// Makes one for each exchange.
pub type Begin = Box<dyn FnMut() -> Begun + Send>;
/// Who judges the tokens of clients, and where the client is.
pub(crate) type Judge = (Arc<Host>, Option<IpAddr>);

/// The messages of an exchange.
const BEGIN: u8 = 30;
const NEXT: u8 = 31;
const DONE: u8 = 32;
const HOST_KEY: u8 = 33;
const FAULT: u8 = 34;
pub(crate) const GROUP_ASK: u8 = 40;
pub(crate) const GROUP: u8 = 41;
/// Those of a login.
const TAKES: u8 = 60;
const TOKEN: u8 = 61;
const UNSIGNED: u8 = 63;
const TROUBLE: u8 = 64;
const BAD_TOKEN: u8 = 65;
const SIGNED: u8 = 66;
/// GSS_S_FAILURE (RFC 2743 section 1.2.1.1).
const FAILURE: u32 = 13 << 16;

const LOOSE: Error = Error::Wrong("something that is not about the ticket");

/// Say what the other side has to say about a ticket: two numbers, a text, and its language.
fn trouble(mut fields: Fields) -> Result<()> {
    (fields.number()?, fields.number()?);
    let text = String::from_utf8_lossy(fields.string()?).into_owned();
    // It has at most a few lines, and is for a terminal.
    for line in text.lines().filter(|line| !line.trim().is_empty()).take(8) {
        let line = line.chars().filter(|c| !c.is_control()).take(300);
        log::info(&line.collect::<String>());
    }
    Ok(())
}
fn fault(number: u8, why: &str) -> Vec<u8> {
    let mut out = vec![number];
    out.number(FAILURE);
    out.number(0);
    out.string(why.as_bytes());
    out.string(b"");
    out
}

/// The side of the client in an exchange (RFC 4462 section 2.1).
pub(crate) fn ask<S: Stream>(
    line: &mut Transport<S>,
    agreed: &Agreed,
    begun: [&[u8]; 2],
    (mut context, token): (Context, Vec<u8>),
) -> Result<Made> {
    let (secret, group) = match kex::theirs(agreed.plain) {
        true => line.group(agreed, [GROUP_ASK, GROUP])?,
        false => (Secret::new(agreed.plain)?, Vec::new()),
    };
    let half = secret.public();
    let mut message = vec![BEGIN];
    message.string(&token);
    message.string(&half);
    line.say(&message)?;
    let (mut key, mut told) = (None, false);
    let reply = loop {
        let reply = line.next(agreed.bare)?;
        let mut fields = Fields(&reply[1..]);
        match reply[0] {
            HOST_KEY if key.is_none() && agreed.host != NO_KEY => {
                key = Some(fields.string()?.to_vec());
            }
            FAULT if !told => {
                told = true;
                trouble(fields)?;
            }
            // The only token that comes alone tells of an error.
            NEXT => {
                let why = context.finish(fields.string()?).err().ok_or(LOOSE)?;
                return Err(Error::Ticket(why.to_string()));
            }
            DONE => break reply,
            _ => return Err(LOOSE),
        }
    };
    let mut fields = Fields(&reply[1..]);
    let (theirs, signature) = (fields.string()?, fields.string()?);
    if !fields.flag()? {
        return Err(LOOSE);
    }
    let proven = context.finish(fields.string()?);
    proven.map_err(|why| Error::Ticket(why.to_string()))?;
    let shared = secret.shared(theirs)?;
    let key = key.unwrap_or_default();
    let hash = line.told(agreed, begun, &key, &group, [&half, theirs], &shared);
    if !context.vouched(&hash, signature) {
        return Err(Error::Unsigned);
    }
    debug("the server has the key of its ticket");
    if line.session.is_empty() {
        line.host = key;
        line.context = Some(context);
    } else if ![&key, &line.host].iter().any(|key| key.is_empty()) && line.host != key {
        return Err(Error::Wrong(
            "another host key in the middle of the session",
        ));
    }
    Ok(Made { shared, hash })
}

/// The side of the server.
pub(crate) fn answer<S: Stream>(
    line: &mut Transport<S>,
    agreed: &Agreed,
    begun: [&[u8]; 2],
) -> Result<Made> {
    let mut message = line.next(agreed.bare)?;
    let (mut secret, mut group) = (None, Vec::new());
    if kex::theirs(agreed.plain) {
        let (own, said) = crate::serve::grouped(line, &message, [GROUP_ASK, GROUP])?;
        (secret, group) = (Some(own), said);
        message = line.next(agreed.bare)?;
    }
    if message[0] != BEGIN {
        return Err(LOOSE);
    }
    let mut fields = Fields(&message[1..]);
    let (token, half) = (fields.string()?, fields.string()?);
    let (host, from) = line.offer.judge.clone().ok_or(LOOSE)?;
    let guest = judged(&host, token, from);
    let (mut guest, proof) = match guest {
        Ok(guest) => guest,
        Err((why, token)) => {
            line.say(&fault(FAULT, &why))?;
            if !token.is_empty() {
                line.say(&[&[NEXT], &string(&token)[..]].concat())?;
            }
            line.flush()?;
            return Err(Error::Ticket(why));
        }
    };
    let (ours, shared) = match secret {
        Some(own) => (own.public(), own.shared(half)?),
        None => kex::answer(agreed.plain, half)?,
    };
    // The message with the host key is optional, and the name of the server is in its ticket. Clients
    // are used to servers that leave it out, and then the text to sign has an empty one.
    let hash = line.told(agreed, begun, b"", &group, [half, &ours], &shared);
    let mut reply = vec![DONE];
    reply.string(&ours);
    reply.string(&guest.context.vouch(&hash));
    reply.push(1);
    reply.string(&proof);
    line.say(&reply)?;
    if line.session.is_empty() {
        line.first = Some(Box::new(guest));
    } else {
        line.guest = Some(Box::new(guest));
    }
    Ok(Made { shared, hash })
}
fn string(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.string(bytes);
    out
}
/// Take the token of a client, who has to want a proof of this side, and to sign. An error has its
/// text, and a token that says the same.
fn judged(
    host: &Host,
    token: &[u8],
    from: Option<IpAddr>,
) -> std::result::Result<(Guest, Vec<u8>), (String, Vec<u8>)> {
    let said = |denied: Denied| (denied.to_string(), denied.token);
    let (guest, proof) = host.accept(token, from).map_err(said)?;
    match guest.whole && !proof.is_empty() {
        true => Ok((guest, proof)),
        false => Err((
            "A client has to ask for a proof, and to sign".into(),
            Vec::new(),
        )),
    }
}

/// What a client signs for a login: the session, and then what the request says (section 3.5).
fn signed(session: &[u8], request: &[u8]) -> Vec<u8> {
    [&string(session), request].concat()
}
impl<S: Stream> Login<S> {
    /// Log in with the ticket of the key exchange (section 4).
    pub fn exchanged(&mut self) -> Result<()> {
        self.partial = false;
        let mut request = self.request("gssapi-keyex");
        let told = signed(&self.line.session, &request);
        let Some(context) = &mut self.line.context else {
            debug("No valid Key exchange context");
            return Ok(());
        };
        request.string(&context.vouch(&told));
        self.line.send(&request)?;
        self.verdict().map(|_| ())
    }
    /// Log in with a ticket (section 3).
    pub fn ticket(&mut self, begin: &mut dyn FnMut() -> Begun) -> Result<()> {
        /// What the server may say besides.
        const MOST: usize = 8;
        self.partial = false;
        let Some((mut context, token)) = begin() else {
            return Ok(());
        };
        let mut request = self.request("gssapi-with-mic");
        let told = signed(&self.line.session, &request);
        request.number(1);
        request.string(&MECHANISM);
        self.line.send(&request)?;
        let Some(reply) = self.verdict()? else {
            return Ok(());
        };
        if reply[0] != TAKES || Fields(&reply[1..]).string()? != MECHANISM {
            return Err(LOOSE);
        }
        self.line.send(&[&[TOKEN], &string(&token)[..]].concat())?;
        let mut proven = false;
        for _ in 0..MOST {
            let Some(reply) = self.verdict()? else {
                return Ok(());
            };
            let mut fields = Fields(&reply[1..]);
            match reply[0] {
                TOKEN if !proven => {
                    if let Err(why) = context.finish(fields.string()?) {
                        log::info(&why.to_string());
                        // The next request is the end of this one.
                        return Ok(());
                    }
                    proven = true;
                    let signature = context.vouch(&told);
                    self.line
                        .send(&[&[SIGNED], &string(&signature)[..]].concat())?;
                }
                TROUBLE => trouble(fields)?,
                // The error in it is that of the message before.
                BAD_TOKEN => {}
                _ => return Err(LOOSE),
            }
        }
        Err(LOOSE)
    }
}

/// What became of a login with a ticket.
pub enum Shown {
    /// The ticket is good, and this is whose it is.
    Guest(Box<Guest>),
    /// The client has no mechanism that is here, or came with no ticket.
    Other,
    Bad(String),
    /// Another request came in the place of an answer.
    Left(Vec<u8>),
}
impl<S: Stream> Link<S> {
    /// Whether the client who signed this request is the one of the first exchange. The name of
    /// it comes back only from a signature that is good, and only once.
    pub fn exchanged(&mut self, request: &[u8]) -> Result<Shown> {
        let mut fields = Fields(request);
        fields.byte()?;
        (0..3).try_for_each(|_| fields.string().map(drop))?;
        let told = signed(&self.0.session, &request[..request.len() - fields.0.len()]);
        let Some(mut guest) = self.0.first.take() else {
            return Ok(Shown::Other);
        };
        Ok(match guest.context.vouched(&told, fields.string()?) {
            true => Shown::Guest(guest),
            false => Shown::Bad("a wrong signature".into()),
        })
    }
    /// Let the client show a ticket, as its request asks.
    pub fn ticket(&mut self, request: &[u8], host: &Host, from: Option<IpAddr>) -> Result<Shown> {
        let mut fields = Fields(request);
        fields.byte()?;
        (0..3).try_for_each(|_| fields.string().map(drop))?;
        let told = signed(&self.0.session, &request[..request.len() - fields.0.len()]);
        let mut ours = false;
        for _ in 0..fields.number()? {
            ours |= fields.string()? == MECHANISM;
        }
        if !ours {
            return Ok(Shown::Other);
        }
        self.say(&[&[TAKES], &string(&MECHANISM)[..]].concat())?;
        let reply = self.recv()?;
        let token = match reply[0] {
            TOKEN => Fields(&reply[1..]).string()?,
            // A client with an error of its own sends the next request after it.
            BAD_TOKEN => return self.recv().map(Shown::Left),
            REQUEST => return Ok(Shown::Left(reply)),
            _ => return Err(LOOSE),
        };
        let (mut guest, proof) = match judged(host, token, from) {
            Ok(guest) => guest,
            Err((why, token)) => {
                // The token says why as well.
                self.say(&match token.is_empty() {
                    true => fault(TROUBLE, &why),
                    false => [&[BAD_TOKEN], &string(&token)[..]].concat(),
                })?;
                return Ok(Shown::Bad(why));
            }
        };
        self.say(&[&[TOKEN], &string(&proof)[..]].concat())?;
        let reply = self.recv()?;
        Ok(match reply[0] {
            SIGNED => match guest.context.vouched(&told, Fields(&reply[1..]).string()?) {
                true => Shown::Guest(Box::new(guest)),
                false => Shown::Bad("a wrong signature".into()),
            },
            UNSIGNED => Shown::Bad("the client did not sign".into()),
            BAD_TOKEN => return self.recv().map(Shown::Left),
            REQUEST => Shown::Left(reply),
            _ => return Err(LOOSE),
        })
    }
    /// Who came with the last exchange of keys, if it had a ticket and nobody asked since.
    pub fn renewed(&mut self) -> Option<Box<Guest>> {
        self.0.guest.take()
    }
}
