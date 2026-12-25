//! A realm and its servers for tests. Every key comes from the name of its owner, and the
//! tickets last until the end of the century, so a cache can stand in a test as a file.
use crate::{
    bits, cache,
    crypt::{Key, Kind},
    der::*,
    gss::{self, bound, wish, Context},
    message::{self, usage, Proof},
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
        flags,
        bytes,
    })
}
/// The client, the session key, and the flags in a ticket for `owner`.
fn untie(ticket: Der) -> Option<(Principal, Key, Principal)> {
    let mut der = open(ticket.0, message::TICKET)?;
    read_number(&mut der, 0)?;
    let realm = read_text(&mut der, 1)?;
    let owner = read_names(&mut der, 2, realm)?;
    let (kind, part) = read_sealed(next(&mut der, 3)?)?;
    let part = key(Kind::of(kind)?, &owner.to_string()).open(usage::TICKET, part)?;
    let mut der = open(&part, message::TICKET_PART)?;
    next(&mut der, 0)?;
    let (kind, session) = read_pair(next(&mut der, 1)?)?;
    let realm = read_text(&mut der, 2)?;
    let client = read_names(&mut der, 3, realm)?;
    Some((client, Key::new(kind, session)?, owner))
}
/// What a client shows with a ticket.
struct Shown {
    client: Principal,
    owner: Principal,
    session: Key,
    own: Option<Key>,
    sum: Vec<u8>,
    time: message::Moment,
    number: u32,
}
fn shown(bytes: &[u8], usage: u32) -> Option<Shown> {
    let mut der = open(bytes, message::SHOW)?;
    skip(&mut der, 0..=2);
    let (client, session, owner) = untie(next(&mut der, 3)?)?;
    let (_, part) = read_sealed(next(&mut der, 4)?)?;
    let part = session.open(usage, part)?;
    let mut der = open(&part, message::AUTHENTICATOR)?;
    read_number(&mut der, 0)?;
    let realm = read_text(&mut der, 1)?;
    let same = read_names(&mut der, 2, realm)? == client;
    let (_, sum) = read_pair(next(&mut der, 3)?)?;
    let sum = sum.to_vec();
    let part = read_number(&mut der, 4)?;
    let time = (read_time(&mut der, 5)?, part);
    let own = next(&mut der, 6).and_then(read_pair);
    let own = own.and_then(|(kind, bytes)| Key::new(kind, bytes));
    let number = read_number(&mut der, 7).unwrap_or(0);
    same.then_some(Shown {
        client,
        owner,
        session,
        own,
        sum,
        time,
        number,
    })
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
        self.serve(question).unwrap_or_else(|code| {
            message(
                message::FAULT,
                &[
                    &field(0, &number(5)),
                    &field(1, &number(message::FAULT.into())),
                    &field(4, &time(now())),
                    &field(5, &number(0)),
                    &field(6, &number(code)),
                    &field(9, &text(self.name.as_bytes())),
                    &field(10, &names(&self.granting(&self.name))),
                ],
            )
        })
    }
    fn serve(&self, question: &[u8]) -> Result<Vec<u8>, u32> {
        /// KRB_ERR_GENERIC, and KRB_AP_ERR_MODIFIED.
        const OTHER: u32 = 60;
        const CHANGED: u32 = 41;
        let read = || {
            let mut der = open(question, message::ASK)?;
            skip(&mut der, 1..=2);
            let mut proofs = next(&mut der, 3)?.seq()?;
            let mut proof = proofs.seq()?;
            read_number(&mut proof, 1).filter(|kind| *kind == 1)?;
            let who = shown(read_octets(&mut proof, 2)?, usage::ASK_AUTHENTICATOR)?;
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
        let (who, body, options, mut server, nonce) = read().ok_or(OTHER)?;
        let sum = who.session.sum(usage::ASK_SUM, &[body]);
        if sum != who.sum || server.realm != self.name.as_bytes() {
            return Err(CHANGED);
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
                let (other, _) = other.ok_or(message::fault::UNKNOWN_SERVER)?;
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
        answer().map_err(|_| OTHER)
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
    let who = shown(gss::opened(offered.unwrap_or(token))?, usage::AUTHENTICATOR)?;
    let (bound_to, rest) = who.sum.get(4..)?.split_at_checked(16)?;
    let (wishes, rest) = rest.split_first_chunk()?;
    let wishes = u32::from_le_bytes(*wishes);
    let mutual = wishes & wish::MUTUAL != 0;
    if !mutual && offered.is_some() {
        return None;
    }
    let gave = wishes & wish::GIVE != 0 && {
        let gift = message::given(rest.get(4..)?, &who.session)?;
        gift.client == who.client && gift.server.grants().is_some()
    };
    let key = Key::random(who.session.kind()).ok()?;
    let proof = mutual.then_some(Proof {
        time: who.time,
        own: Some(key),
        number: 7,
    });
    let context = Context::serving(who.session, who.own?, proof, who.number);
    let answer = match offered {
        Some(_) => spnego::answer(&context, false),
        None if mutual => context.prove(),
        None => Ok(Vec::new()),
    };
    let guest = Guest {
        client: who.client.to_string(),
        server: who.owner.to_string(),
        gave,
        bound: *bound_to == bound(binding)[..],
        context,
    };
    Some((guest, answer.ok()?))
}
