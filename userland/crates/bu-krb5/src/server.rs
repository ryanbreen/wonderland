//! The server's side: from the first token of a client to a context with someone whom a realm
//! vouches for (RFC 4120 section 3.2.3, and RFC 4121 section 4.1). No replay cache is kept,
//! which that section allows where another protection stands in for one: a server that uses
//! this lets no one do anything until they sign a text of its own choice with the key in the
//! ticket, and a copy of a token does not give that key.
use crate::{
    conf::Conf,
    crypt::{Key, Kind},
    der::*,
    gss::{self, wish, Context},
    keytab,
    message::{self, code, usage, Moment, Proof},
    name::{self, Name},
    realm::{self, Client},
    Error, Principal, Ticket,
};
use bu_cipher::der::Der;
use std::{net::IpAddr, time::Instant};

/// The one kind of authorization data that a server may ignore (RFC 4120 section 5.2.6.1).
const IF_RELEVANT: u32 = 1;
/// The types of addresses (RFC 4120 section 7.5.3).
const IPV4: u32 = 2;
const IPV6: u32 = 24;

/// What a client shows with a ticket (KRB_AP_REQ), and what is in the ticket.
pub(crate) struct Shown {
    pub(crate) client: Principal,
    pub(crate) owner: Principal,
    pub(crate) session: Key,
    pub(crate) own: Option<Key>,
    pub(crate) sum: (u32, Vec<u8>),
    pub(crate) time: Moment,
    pub(crate) number: u32,
    start: i64,
    end: i64,
    flags: u32,
    addresses: Vec<(u32, Vec<u8>)>,
}
/// Open both parts, the first with one of `keys`, or say which error it is.
pub(crate) fn shown(
    bytes: &[u8],
    usage: u32,
    keys: impl Fn(&Principal, Kind) -> Vec<Key>,
) -> Result<Shown, u32> {
    let mut der = open(bytes, message::SHOW).ok_or(code::TYPE)?;
    let mut read = || {
        let known = read_number(&mut der, 0)? == 5;
        let known = known && read_number(&mut der, 1)? == message::SHOW.into();
        let options = read_flags(&mut der, 2)?;
        let ticket = next(&mut der, 3)?;
        let (kind, sealed) = read_sealed(next(&mut der, 4)?)?;
        let mut der = open(ticket.0, message::TICKET)?;
        let known = known && read_number(&mut der, 0)? == 5;
        let realm = read_text(&mut der, 1)?;
        let owner = read_names(&mut der, 2, realm)?;
        let (sort, part) = read_sealed(next(&mut der, 3)?)?;
        // A ticket for a server with a ticket of its own has another key.
        let plain = options & 1 << 30 == 0;
        (known && plain).then_some((owner, sort, part, kind, sealed))
    };
    let (owner, sort, part, kind, sealed) = read().ok_or(code::OTHER)?;
    let keys = Kind::of(sort)
        .map(|sort| keys(&owner, sort))
        .unwrap_or_default();
    if keys.is_empty() {
        return Err(code::NO_KEY);
    }
    let part = keys.iter().find_map(|key| key.open(usage::TICKET, part));
    let part = part.ok_or(code::CHANGED)?;
    let read = || {
        let mut der = open(&part, message::TICKET_PART)?;
        let flags = read_flags(&mut der, 0)?;
        let (sort, session) = read_pair(next(&mut der, 1)?)?;
        let session = Key::new(sort, session)?;
        let realm = read_text(&mut der, 2)?;
        let client = read_names(&mut der, 3, realm)?;
        let mut way = next(&mut der, 4)?.seq()?;
        read_number(&mut way, 0)?;
        let way = read_octets(&mut way, 1)?;
        let since = read_time(&mut der, 5)?;
        let start = read_time(&mut der, 6).unwrap_or(since);
        let end = read_time(&mut der, 7)?;
        next(&mut der, 8);
        let addresses = match next(&mut der, 9) {
            Some(list) => pairs(list)?,
            None => Vec::new(),
        };
        let more = next(&mut der, 10).map_or(Some(Vec::new()), pairs)?;
        // Between the realms of the client and of the server, only realms that someone checked.
        let way = way.is_empty() || flags & message::CHECKED != 0;
        Some((flags, session, client, start, end, addresses, more, way))
    };
    let (flags, session, client, start, end, addresses, more, way) = read().ok_or(code::OTHER)?;
    if !way {
        return Err(code::POLICY);
    }
    if kind != session.kind().number() {
        return Err(code::KIND);
    }
    let part = session.open(usage, sealed).ok_or(code::CHANGED)?;
    let read = || {
        let mut der = open(&part, message::AUTHENTICATOR)?;
        let known = read_number(&mut der, 0)? == 5;
        let realm = read_text(&mut der, 1)?;
        let name = read_names(&mut der, 2, realm)?;
        let (sort, sum) = match next(&mut der, 3) {
            Some(sum) => read_pair(sum)?,
            None => (0, &b""[..]),
        };
        let sum = (sort, sum.to_vec());
        let part = read_number(&mut der, 4)?;
        let time = (read_time(&mut der, 5)?, part);
        let own = match next(&mut der, 6) {
            Some(own) => {
                let (kind, bytes) = read_pair(own)?;
                Some(Key::new(kind, bytes)?)
            }
            None => None,
        };
        let number = next(&mut der, 7).and_then(message::signed).unwrap_or(0);
        let own_more = next(&mut der, 8).map_or(Some(Vec::new()), pairs)?;
        known.then_some((name, sum, time, own, number, own_more))
    };
    let (name, sum, time, own, number, own_more) = read().ok_or(code::OTHER)?;
    if name != client {
        return Err(code::OTHER_CLIENT);
    }
    // What limits the ticket in a way that is not known here.
    if more
        .iter()
        .chain(&own_more)
        .any(|(kind, _)| *kind != IF_RELEVANT)
    {
        return Err(code::POLICY);
    }
    Ok(Shown {
        client,
        owner,
        session,
        own,
        sum,
        time,
        number,
        start,
        end,
        flags,
        addresses,
    })
}
/// A list of pairs of a number and bytes, such as addresses.
fn pairs(der: Der) -> Option<Vec<(u32, Vec<u8>)>> {
    let mut list = { der }.seq()?;
    let mut out = Vec::new();
    while list.end().is_none() {
        let mut pair = list.seq()?;
        out.push((
            read_number(&mut pair, 0)?,
            read_octets(&mut pair, 1)?.to_vec(),
        ));
    }
    Some(out)
}

/// A client that proved who it is.
pub struct Guest {
    pub client: Principal,
    /// The service that the ticket is for.
    pub server: Principal,
    /// A ticket with which to act for the client.
    pub gift: Option<Ticket>,
    /// What ties the token to a channel, or zeros.
    pub bound: Vec<u8>,
    /// Whether the client signs what it sends.
    pub whole: bool,
    pub context: Context,
}
/// Why a client is no guest.
pub struct Denied {
    /// The number and the text of the error.
    code: u32,
    /// The answer for the client, which says the same.
    pub token: Vec<u8>,
}
impl std::fmt::Display for Denied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&message::says(self.code, b"", &Principal::default()))
    }
}

/// Take what is in the first token of a client. The answer is empty for a client that asks for
/// no proof.
pub(crate) fn take(
    inside: &[u8],
    keys: impl Fn(&Principal, Kind) -> Vec<Key>,
) -> Result<(Shown, Guest, Vec<u8>), u32> {
    let who = shown(inside, usage::AUTHENTICATOR, keys)?;
    let read = || {
        let sum = (who.sum.0 == gss::FLAGS_SUM).then_some(&who.sum.1)?;
        let (bound, rest) = sum
            .strip_prefix(&16u32.to_le_bytes())?
            .split_at_checked(16)?;
        let (wishes, rest) = rest.split_first_chunk()?;
        let wishes = u32::from_le_bytes(*wishes);
        let mut gift = None;
        if wishes & wish::GIVE != 0 {
            let ([1, 0, low, high], rest) = rest.split_first_chunk()? else {
                return None;
            };
            let bytes = rest.get(..u16::from_le_bytes([*low, *high]).into())?;
            let given = message::given(bytes, &who.session)?;
            // Only a ticket of the client's own.
            gift = Some(given).filter(|t| t.client == who.client && t.server.grants().is_some());
        }
        Some((bound.to_vec(), wishes, gift))
    };
    let (bound, wishes, gift) = read().ok_or(code::SUM)?;
    let mutual = wishes & wish::MUTUAL != 0;
    let key = Key::random(who.session.kind()).map_err(|_| code::OTHER)?;
    let number = u32::from_be_bytes(bu_cipher::random().map_err(|_| code::OTHER)?) >> 2;
    let proof = mutual.then_some(Proof {
        time: who.time,
        own: Some(key),
        number,
    });
    let own = who.own.clone().unwrap_or_else(|| who.session.clone());
    let context = Context::serving(who.session.clone(), own, proof, who.number);
    let answer = match mutual {
        true => context.prove().map_err(|_| code::OTHER)?,
        false => Vec::new(),
    };
    let guest = Guest {
        client: who.client.clone(),
        server: who.owner.clone(),
        gift,
        bound,
        whole: wishes & wish::WHOLE != 0,
        context,
    };
    Ok((who, guest, answer))
}

/// A service of this machine, with its keys.
pub struct Host {
    keys: Vec<keytab::Entry>,
    /// How far the clock of a client may be off, in seconds.
    skew: i64,
}
impl Host {
    /// The service that is asked for as `service@host`, or any with a key for `None`. Only the keys
    /// of this machine are there to choose from, so its own name can come from DNS.
    pub fn new(conf: &Conf, named: Option<(&str, &str)>) -> Result<Self, Error> {
        let mut keys = keytab::load(conf)?;
        if let Some((service, host)) = named.filter(|_| !conf.on("ignore_acceptor_hostname", false))
        {
            let names = name::canonical(conf, &Name::given(host), realm::later());
            keys.retain(|key| match &key.owner.names[..] {
                [own, host] => {
                    own == service.as_bytes() && names.iter().any(|n| n.text() == host)
                }
                _ => false,
            });
            if keys.is_empty() {
                let host = names.first().map_or(host.as_bytes(), Name::text);
                let host = String::from_utf8_lossy(host);
                return Err(Error::Failed(format!(
                    "the keytab has no key for {service}/{host}"
                )));
            }
        } else if let Some((service, _)) = named {
            keys.retain(|key| {
                key.owner
                    .names
                    .first()
                    .is_some_and(|n| n == service.as_bytes())
            });
        }
        Ok(Self {
            keys,
            skew: conf.span("clockskew", 300),
        })
    }
    #[cfg(any(test, feature = "fixture"))]
    pub(crate) fn of(keys: Vec<keytab::Entry>) -> Self {
        Self { keys, skew: 300 }
    }
    /// Whether the realm that a client got a ticket from knows a key of this host. A keytab can have
    /// old names of the host, whose keys the realm no longer knows. So each name is tried, that with the
    /// newest key first. The keys of other services do not count: others than root may know them.
    pub(crate) fn vouches(&self, client: &mut Client, until: Instant) -> Result<(), Error> {
        let mut keys: Vec<_> = self.keys.iter().collect();
        keys.sort_by_key(|key| std::cmp::Reverse(key.age));
        let mut seen: Vec<&Principal> = Vec::new();
        let mut trouble = None;
        for own in keys.into_iter().map(|key| &key.owner) {
            let [service, host] = &own.names[..] else {
                continue;
            };
            if service != b"host" || seen.contains(&own) {
                continue;
            }
            seen.push(own);
            let mut vouched = || {
                let ticket = client.ticket(0, service, host, Some(&own.realm), until)?;
                let (_, token) = Context::new(&ticket, None, b"", client.time(0), false)?;
                let keys = self.keys.iter().filter(|key| key.owner == *own);
                let only = Self {
                    keys: keys.cloned().collect(),
                    skew: self.skew,
                };
                let shown = only.accept(&token, None);
                shown.map_err(|denied| Error::Failed(denied.to_string()))
            };
            match vouched() {
                Ok(_) => return Ok(()),
                Err(error) => trouble = trouble.or(Some(error)),
            }
        }
        let none = || Error::Failed("the keytab has no key for host/NAME".into());
        Err(trouble.unwrap_or_else(none))
    }
    /// Take the first token of a client at this address.
    pub fn accept(&self, token: &[u8], from: Option<IpAddr>) -> Result<(Guest, Vec<u8>), Denied> {
        self.check(token, from, realm::now().0).map_err(|code| {
            let own = self.keys.first().map(|key| &key.owner);
            let fault = message::fault(code, own.unwrap_or(&Principal::default()), realm::now());
            Denied {
                code,
                token: gss::frame(gss::FAULT, &fault),
            }
        })
    }
    pub(crate) fn check(
        &self,
        token: &[u8],
        from: Option<IpAddr>,
        now: i64,
    ) -> Result<(Guest, Vec<u8>), u32> {
        let keys = |owner: &Principal, kind| {
            let own = self.keys.iter().filter(|own| own.owner == *owner);
            own.filter(|own| own.key.kind() == kind)
                .map(|own| own.key.clone())
                .collect()
        };
        let inside = gss::opened(token).ok_or(code::TYPE)?;
        let (who, guest, answer) = take(inside, keys).map_err(|code| match code {
            code::NO_KEY => code::NOT_US,
            code => code,
        })?;
        let off = |time: i64| (time - now).abs() > self.skew;
        if who.flags & message::INVALID != 0 || who.start > now && off(who.start) {
            return Err(code::EARLY);
        }
        if who.end < now && off(who.end) {
            return Err(code::LATE);
        }
        if off(who.time.0) {
            return Err(code::SKEW);
        }
        let there = |(kind, own): &(u32, Vec<u8>)| match from {
            None => true,
            Some(IpAddr::V4(ip)) => *kind == IPV4 && own[..] == ip.octets(),
            Some(IpAddr::V6(ip)) => *kind == IPV6 && own[..] == ip.octets(),
        };
        if !who.addresses.is_empty() && !who.addresses.iter().any(there) {
            return Err(code::ADDRESS);
        }
        Ok((guest, answer))
    }
}
