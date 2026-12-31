//! A realm and its servers for tests. Every key comes from the name of its owner, and the
//! tickets last until the end of the century, so a cache can stand in a test as a file.
use crate::{
    bits, cache,
    crypt::{Key, Kind},
    der::*,
    gss::{self, bound, Context},
    message::{self, code, usage},
    server::{self, shown},
    spnego, Error, Principal, Ticket,
};
use bu_cipher::der::Der;

/// When every ticket ends: in the year 2096.
const END: i64 = 4_000_000_000;

/// Another client refuses a new ticket that does not start now.
fn now() -> i64 {
    let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
    now.as_secs().cast_signed()
}

/// The key of a service.
fn key(kind: Kind, owner: &str) -> Key {
    let bytes = bu_mac::digest("sha256", &[owner.as_bytes()]);
    Key::new(kind.number(), &bytes[..kind.size()]).expect("the size fits the kind")
}
/// The ticket of a client for a server.
fn ticket(
    client: &Principal,
    server: &Principal,
    session: &Key,
    kind: Kind,
    flags: u32,
) -> Result<Ticket, Error> {
    let part = message(
        message::TICKET_PART,
        &[
            &field(0, &crate::der::flags(flags)),
            &field(1, &pair(session.kind().number(), session.bytes())),
            &field(2, &text(&client.realm)),
            &field(3, &names(client)),
            // No other realm took part.
            &field(
                4,
                &sequence(&[&field(0, &number(1)), &field(1, &octets(b""))]),
            ),
            &field(5, &time(0)),
            &field(7, &time(END)),
        ],
    );
    let part = key(kind, &server.to_string()).seal(usage::TICKET, &part)?;
    let bytes = message(
        message::TICKET,
        &[
            &field(0, &number(5)),
            &field(1, &text(&server.realm)),
            &field(2, &names(server)),
            &field(3, &sealed(kind.number(), &part)),
        ],
    );
    Ok(Ticket {
        client: client.clone(),
        server: server.clone(),
        key: (session.kind().number(), session.bytes().to_vec()),
        start: 0,
        end: END,
        renew: None,
        flags,
        bytes,
    })
}
/// The keys that a service has.
fn keys(owner: &Principal, kind: Kind) -> Vec<Key> {
    vec![key(kind, &owner.to_string())]
}

/// A server with the keys of these services in this realm.
pub fn host(realm: &str, services: &[(&str, Kind)]) -> server::Host {
    let entries = services.iter().map(|(name, kind)| {
        let names: Vec<&[u8]> = name.split('/').map(str::as_bytes).collect();
        let owner = Principal::new(3, realm.as_bytes(), &names);
        let key = key(*kind, &owner.to_string());
        crate::keytab::Entry { owner, key, age: (0, 1) }
    });
    server::Host::of(entries.collect())
}

/// What a user of this realm shows a service there first, with a ticket to act for the user or
/// without one.
pub fn begin(realm: &str, user: &str, service: &str, gives: bool) -> Result<(Context, Vec<u8>), Error> {
    let kind = Kind::Aes256Sha1;
    let client = Principal::new(1, realm.as_bytes(), &[user.as_bytes()]);
    let names: Vec<&[u8]> = service.split('/').map(str::as_bytes).collect();
    let server = Principal::new(3, realm.as_bytes(), &names);
    let session = Key::random(kind)?;
    let own = ticket(&client, &server, &session, kind, bits::TRUSTED)?;
    let granting = Principal::granting(realm.as_bytes(), realm.as_bytes());
    let gift = ticket(&client, &granting, &session, kind, bits::FORWARDED)?;
    Context::new(&own, gives.then_some(&gift), b"", (now(), 0), true)
}

/// A realm.
#[derive(Clone, Debug)]
pub struct Realm {
    pub name: String,
    /// The services that it knows, such as `HTTP/www.example.org`, and the kind of
    /// their keys.
    pub services: Vec<(String, Kind)>,
    /// The realms that it refers to: each with the end of the names of its hosts.
    pub others: Vec<(String, String)>,
}
impl Realm {
    fn granting(&self, to: &str) -> Principal {
        Principal::granting(to.as_bytes(), self.name.as_bytes())
    }
    /// The cache of a user who just signed in at this realm.
    pub fn cache(&self, user: &str) -> Vec<u8> {
        let client = Principal::new(1, self.name.as_bytes(), &[user.as_bytes()]);
        let kind = Kind::Aes256Sha1;
        let session = key(kind, &format!("the session of {client}"));
        let flags = bits::FORWARDABLE;
        let first = ticket(&client, &self.granting(&self.name), &session, kind, flags);
        cache::write(&client, &[first.expect("the text is short")])
    }
    /// The answer to a question for a ticket.
    pub fn answer(&self, question: &[u8]) -> Vec<u8> {
        self.serve(question)
            .unwrap_or_else(|code| message::fault(code, &self.granting(&self.name), (now(), 0)))
    }
    fn serve(&self, question: &[u8]) -> Result<Vec<u8>, u32> {
        let read = || {
            let mut der = open(question, message::ASK)?;
            skip(&mut der, 1..=2);
            let mut proofs = next(&mut der, 3)?.seq()?;
            let mut proof = proofs.seq()?;
            read_number(&mut proof, 1).filter(|kind| *kind == 1)?;
            let who = shown(read_octets(&mut proof, 2)?, usage::ASK_AUTHENTICATOR, keys).ok()?;
            let body = next(&mut der, 4)?;
            let mut der = Der(body.0).seq()?;
            let options = read_flags(&mut der, 0)?;
            next(&mut der, 1);
            let realm = read_text(&mut der, 2)?;
            let server = read_names(&mut der, 3, realm)?;
            skip(&mut der, 4..=6);
            let nonce = read_number(&mut der, 7)?;
            Some((who, body.0, options, server, nonce))
        };
        let (who, body, options, mut server, nonce) = read().ok_or(code::OTHER)?;
        let sum = who.session.sum(usage::ASK_SUM, &[body]);
        if sum != who.sum.1 || server.realm != self.name.as_bytes() {
            return Err(code::CHANGED);
        }
        let mut flags = options & (bits::FORWARDABLE | bits::FORWARDED);
        let name = server.to_string();
        let name = name.rsplit_once('@').map_or("", |(name, _)| name);
        let own = self.services.iter().find(|(own, _)| own == name);
        let kind = match (own, server.grants()) {
            (Some((_, kind)), _) => {
                flags |= bits::TRUSTED;
                *kind
            }
            (None, Some(to)) if to == self.name.as_bytes() => Kind::Aes256Sha1,
            (None, to) => {
                let to = to.map(String::from_utf8_lossy);
                let other = self.others.iter().find(|(realm, end)| match &to {
                    Some(to) => to == realm,
                    None => name.ends_with(&end[..]),
                });
                let (other, _) = other.ok_or(code::UNKNOWN_SERVER)?;
                server = self.granting(other);
                Kind::Aes256Sha1
            }
        };
        let answer = || {
            let session = Key::random(kind)?;
            let ticket = ticket(&who.client, &server, &session, kind, flags)?;
            let part = message(
                message::PARTS[0],
                &[
                    &field(0, &pair(kind.number(), session.bytes())),
                    &field(1, &sequence(&[])),
                    &field(2, &number(nonce)),
                    &field(4, &crate::der::flags(flags)),
                    &field(5, &time(0)),
                    &field(6, &time(now())),
                    &field(7, &time(END)),
                    &field(9, &text(&server.realm)),
                    &field(10, &names(&server)),
                ],
            );
            let (key, usage) = match &who.own {
                Some(own) => (own, usage::ANSWER_OWN),
                None => (&who.session, usage::ANSWER_SESSION),
            };
            Ok::<_, Error>(message(
                message::ANSWER,
                &[
                    &field(0, &number(5)),
                    &field(1, &number(message::ANSWER.into())),
                    &field(3, &text(&who.client.realm)),
                    &field(4, &names(&who.client)),
                    &field(5, &ticket.bytes),
                    &field(6, &sealed(key.kind().number(), &key.seal(usage, &part)?)),
                ],
            ))
        };
        answer().map_err(|_| code::OTHER)
    }
}

/// A client that a server let in.
pub struct Guest {
    /// Such as `alice@EXAMPLE.ORG`.
    pub client: String,
    pub server: String,
    /// Whether the client handed a ticket on.
    pub gave: bool,
    /// Whether the token is bound to the channel that the server knows.
    pub bound: bool,
    pub context: Context,
}
/// Take a token of a client, with its negotiation or without, and give the answer, which is
/// empty for a client that asks for none.
pub fn accept(token: &[u8], binding: &[u8]) -> Option<(Guest, Vec<u8>)> {
    let offered = spnego::offered(token);
    let inside = gss::opened(offered.unwrap_or(token))?;
    let (_, guest, answer) = server::take(inside, keys).ok()?;
    if answer.is_empty() && offered.is_some() {
        return None;
    }
    let answer = match offered {
        Some(_) => spnego::answer(&guest.context, false).ok()?,
        None => answer,
    };
    let guest = Guest {
        client: guest.client.to_string(),
        server: guest.server.to_string(),
        gave: guest.gift.is_some(),
        bound: guest.bound == bound(binding),
        context: guest.context,
    };
    Some((guest, answer))
}
