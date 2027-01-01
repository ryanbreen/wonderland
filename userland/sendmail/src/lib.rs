//! Submission of a message to a relay (RFC 5321) or a mailbox of this host, the queue of
//! those that wait, and the report to the sender (RFC 3464). The options and what they
//! print follow Sendmail's sendmail(8).
#![forbid(unsafe_code)]
mod address;
mod daemon;
mod exchange;
mod filter;
mod link;
mod local;
mod logins;
mod message;
mod options;
mod policy;
mod queue;
mod relay;
mod report;
mod rights;
mod rules;
mod sasl;
mod saved;
mod session;
mod settings;
mod tables;
#[cfg(test)]
mod tests;
use address::{Found, Place, Recipient, Rights, Site, Stop};
use message::{addresses, invalid};
use options::{Mode, Options, Run};
use queue::{Envelope, Had, Queue, Unnamed};
use relay::{Extras, Relay, Reply, Route, To};
use report::{Fate, Line, Report};
use rules::Rules;
use saved::Saved;
use settings::Settings;
use tables::{There, Way};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    io::{self, Write},
    path::Path,
    process::ExitCode,
    time::{Duration, Instant, SystemTime},
};

/// What mailq shows of a message that everybody has, while its sender does not know.
const OWED: &str = "Deferred: the report to the sender";
const DATE: &str = "%a, %d %b %Y %H:%M:%S %z";

/// An error with its exit status. Sendmail writes most of its own to standard output.
#[derive(Debug)]
struct Said {
    text: String,
    status: u8,
}
impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.text)
    }
}
impl std::error::Error for Said {}
fn said(text: impl Into<String>, status: u8) -> io::Error {
    let text = text.into();
    io::Error::new(io::ErrorKind::InvalidInput, Said { text, status })
}
/// An error after which the same command can still do its work.
fn still(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}
fn usage(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
fn shown(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).escape_debug().to_string()
}

/// Whether the caller got the rights of another user or group with the command. The
/// environment then chooses no files and no hosts. No group gives root anything new.
fn elevated() -> bool {
    let (real, effective) = bu_sys::user_ids();
    real != effective || real != 0 && bu_sys::real_gid() != bu_sys::effective_gid()
}

fn seconds() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().try_into().unwrap_or(0))
}
fn moment(seconds: i64, format: &str, utc: bool) -> io::Result<String> {
    let failed = |e: bu_time::Error| io::Error::other(format!("the date: {e:?}"));
    let time = bu_time::Timestamp::new(seconds, 0).map_err(failed)?;
    let zone = std::env::var("TZ").ok().filter(|_| !elevated());
    let zone = if utc {
        None
    } else {
        bu_time::Zone::load(zone.as_deref()).ok()
    };
    zone.unwrap_or_else(bu_time::Zone::utc)
        .format(time, format)
        .map_err(failed)
}
fn now(format: &str) -> io::Result<String> {
    moment(seconds(), format, false)
}

/// A display name (RFC 5322, 3.4), in quotes where it needs them.
fn phrase(name: &[u8]) -> Vec<u8> {
    let name: Vec<u8> = name
        .iter()
        .map(|b| if b.is_ascii_control() { b' ' } else { *b })
        .collect();
    let plain = |b: &u8| b.is_ascii_alphanumeric() || b" !#$%&'*+-/=?^_`{|}~".contains(b);
    if name.iter().all(plain) {
        return name;
    }
    let mut quoted = vec![b'"'];
    for b in name {
        if matches!(b, b'"' | b'\\') {
            quoted.push(b'\\');
        }
        quoted.push(b);
    }
    quoted.push(b'"');
    quoted
}

/// Seven bits of each byte. One that would then end the line, and so let the text
/// speak to the relay or add a field, becomes a question mark.
fn seven(line: &[u8]) -> Vec<u8> {
    line.iter()
        .map(|&b| match b & 0x7f {
            0 | b'\n' | b'\r' if !b.is_ascii() => b'?',
            low => low,
        })
        .collect()
}

/// The caller's account name and full name, if there is an account.
fn caller() -> Option<(Vec<u8>, Vec<u8>)> {
    let uid = bu_sys::user_ids().0;
    let name = bu_sys::owner_name(uid)?.into_encoded_bytes();
    if name.is_empty() {
        return None;
    }
    let gecos = bu_sys::accounts::user(&name).map(|account| account.gecos);
    let mut full = Vec::new();
    // passwd(5): the name ends at the first comma, and an ampersand is the account name.
    for b in gecos.unwrap_or_default() {
        match b {
            b',' => break,
            b'&' => {
                full.push(name[0].to_ascii_uppercase());
                full.extend_from_slice(&name[1..]);
            }
            _ => full.push(b),
        }
    }
    Some((name, full))
}

/// Who has the message now.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    /// Somebody who gives it to the mail server of this host, if there is one.
    Client,
    /// -Am: the same for a relay that somebody named, and otherwise the mail server.
    Either,
    /// The mail server itself, which gives nothing back to itself.
    Server,
}

/// An open connection, and for which domain it is, or none for the relay.
struct Open {
    relay: Relay,
    route: Route,
    domain: Vec<u8>,
}

struct Service {
    role: Role,
    rules: Rules,
    /// The hosts of a domain that give no service, and why, for as long as this process runs. A
    /// domain without a host is one whose hosts nobody knows.
    lost: RefCell<BTreeMap<(Vec<u8>, Vec<u8>), Reply>>,
    site: Site,
    route: Route,
    queue: Queue,
    aliases: bool,
    verbose: bool,
    tag: String,
    /// The relay, which stays open for the next message.
    open: RefCell<Option<Open>>,
}

/// Where a message goes. The envelope can grow to the size `room`, and `led` is the size that a
/// note can have about whom a mail server of this host sent it to.
struct Plan {
    found: Vec<Stop>,
    led: usize,
    room: usize,
}

/// What became of a message.
#[derive(Default)]
struct Outcome {
    refused: Vec<(Recipient, Reply)>,
    /// The recipients that have it, and what to tell the sender. A relay that has DSN (RFC
    /// 3461) tells the sender itself.
    sent: Vec<(Recipient, Option<Fate>)>,
    had: Had,
}

impl Service {
    fn new(set: &Options) -> io::Result<Self> {
        Self::with(set, if set.server { Role::Either } else { Role::Client })
    }
    /// The service of the mail server.
    fn server(set: &Options) -> io::Result<Self> {
        Self::with(set, Role::Server)
    }
    fn with(set: &Options, role: Role) -> io::Result<Self> {
        let trusted = !elevated();
        if let Some(path) = set.queue.as_ref().filter(|p| !p.is_absolute()) {
            return Err(said(
                format!("QueuePath {} not absolute", path.display()),
                78,
            ));
        }
        if !trusted && (set.queue.is_some() || set.aliases.is_some() || set.settings.is_some()) {
            let text = "the queue, the aliases, and the configuration cannot be chosen with \
                the rights of a group";
            return Err(usage(text.into()));
        }
        let usual = match role {
            Role::Client => queue::DIRECTORY,
            Role::Either | Role::Server => queue::SERVER,
        };
        let directory = set.queue.clone().unwrap_or_else(|| usual.into());
        let settings = Settings::read(set.settings.as_deref())?;
        Ok(Self {
            role,
            rules: settings.rules_with(set)?,
            lost: RefCell::default(),
            site: Site::read(set.aliases.as_deref(), &settings)?,
            // The environment of the server is that of whoever started it.
            route: Route::new(trusted && role != Role::Server, settings)?,
            queue: Queue { directory },
            aliases: !set.plain,
            verbose: set.verbose,
            tag: set.tag.clone(),
            open: RefCell::new(None),
        })
    }

    fn log(&self, id: &str, address: &[u8], what: &str) {
        // LOG_MAIL and LOG_INFO. A system without a log still has its mail.
        let tag = format!("{}[{}]", self.tag, std::process::id());
        let text = format!("{id}: to=<{}>, stat={what}", shown(address));
        let _ = bu_syslog::local(22, tag.as_bytes(), text.as_bytes());
    }

    /// Show what happens with -v. An error of standard output changes nothing about the
    /// message, which somebody can have by then.
    fn say(&self, line: std::fmt::Arguments<'_>) {
        if self.verbose {
            let _ = writeln!(bu_sys::stdout(), "{line}");
        }
    }
    fn talk(&self, to: &[Recipient], what: &str) {
        let names: Vec<_> = to.iter().map(|r| shown(&r.address)).collect();
        self.say(format_args!("{}... {what}", names.join(",")));
    }

    /// Whether a mail server of this host gets the messages.
    fn gives(&self) -> bool {
        match self.role {
            Role::Client => self.route.here(),
            Role::Either => self.route.here() && self.route.named,
            Role::Server => false,
        }
    }

    /// The connection for a domain, if it is open still.
    fn kept(&self, domain: &[u8]) -> Option<Open> {
        let mut open = self.open.take()?;
        if open.domain == domain && open.relay.reset().is_ok() {
            return Some(open);
        }
        self.quit(open);
        None
    }

    fn connect(&self, to: &[Recipient]) -> Result<Open, Reply> {
        if let Some(open) = self.kept(b"") {
            return Ok(open);
        }
        self.talk(to, &format!("Connecting to {} via relay...", self.route));
        Ok(Open {
            relay: Relay::open(&self.route, self.verbose)?,
            route: self.route.clone(),
            domain: Vec::new(),
        })
    }

    /// The ways to the hosts that take the mail of a domain, the best one first.
    fn ways(&self, domain: &[u8]) -> Result<Vec<Route>, Reply> {
        let key = (domain.to_vec(), Vec::new());
        if let Some(reply) = self.lost.borrow().get(&key) {
            return Err(reply.clone());
        }
        let own = |name: &[u8]| self.site.is_own(name);
        match exchange::hosts(domain, own, exchange::ask) {
            Ok(hosts) => Ok(hosts.iter().map(|host| self.route.exchange(host, &self.site.host)).collect()),
            Err(reply) => {
                self.lost.borrow_mut().insert(key, reply.clone());
                Err(reply)
            }
        }
    }

    /// Connect to one of the hosts of a domain.
    fn reach(&self, domain: &[u8], route: Route, to: &[(Recipient, Reply)]) -> Result<Open, Reply> {
        let key = (domain.to_vec(), route.name().to_vec());
        if let Some(reply) = self.lost.borrow().get(&key) {
            return Err(reply.clone());
        }
        let names: Vec<_> = to.iter().map(|(r, _)| shown(&r.address)).collect();
        self.say(format_args!("{}... Connecting to {route} via esmtp...", names.join(",")));
        match Relay::open(&route, self.verbose) {
            Ok(relay) => Ok(Open {
                relay,
                route,
                domain: domain.to_vec(),
            }),
            Err(reply) => {
                self.lost.borrow_mut().insert(key, reply.clone());
                Err(reply)
            }
        }
    }

    /// Give the message to one host of a domain. Those whom it puts off come back, and can go to
    /// the next one. Whom it refuses for good goes to none, and neither does somebody for whom it
    /// may have the message, who would get two then.
    fn offer(
        &self,
        open: Open,
        envelope: &Envelope,
        to: Vec<(Recipient, Reply)>,
        message: &mut Saved,
        outcome: &mut Outcome,
    ) -> Vec<(Recipient, Reply)> {
        let to = to.into_iter().map(|(r, _)| r).collect();
        let mut left = Vec::new();
        for (recipient, reply, sure) in self.relay(open, envelope, to, message, outcome) {
            if sure && reply.later() {
                left.push((recipient, reply));
            } else {
                outcome.refused.push((recipient, reply));
            }
        }
        left
    }

    /// Try the hosts of a domain, one after the other (RFC 5321, section 5.1).
    fn pass_on(
        &self,
        domain: &[u8],
        ways: impl FnOnce() -> Result<Vec<Route>, Reply>,
        envelope: &Envelope,
        to: Vec<Recipient>,
        message: &mut Saved,
        outcome: &mut Outcome,
    ) {
        let nobody = Reply::trouble("no host takes the mail");
        let mut left: Vec<_> = to.into_iter().map(|r| (r, nobody.clone())).collect();
        // The first one that answers is the best one for the next message too, and stays open.
        let (mut first, mut known) = (None, None);
        if let Some(open) = self.kept(domain) {
            known = Some(open.route.name().to_vec());
            left = self.offer(open, envelope, left, message, outcome);
            if left.is_empty() {
                return;
            }
            first = self.open.take();
        }
        let mut answered = known.is_some();
        let ways = ways().unwrap_or_else(|reply| {
            // Those whom a host put off have its reply.
            if !answered {
                left.iter_mut().for_each(|one| one.1 = reply.clone());
            }
            Vec::new()
        });
        for route in ways {
            if known.as_deref() == Some(route.name()) {
                continue;
            }
            match self.reach(domain, route, &left) {
                Ok(open) => {
                    left = self.offer(open, envelope, left, message, outcome);
                    let open = self.open.take();
                    if !answered {
                        first = open;
                        answered = true;
                    } else if let Some(open) = open {
                        self.quit(open);
                    }
                }
                Err(reply) => {
                    // A host that refuses before the first message takes no mail at all, and the
                    // next one can. When all of them do, the message goes back, and it waits when
                    // one of them may still take it.
                    let away = reply.remote && !reply.later();
                    let known = |one: &Reply| away && one.later() && *one != nobody;
                    let others = left.iter_mut().filter(|one| !known(&one.1));
                    others.for_each(|one| one.1 = reply.clone());
                    if !reply.later() && !away {
                        break;
                    }
                }
            }
            if left.is_empty() {
                break;
            }
        }
        outcome.refused.append(&mut left);
        self.open.replace(first);
    }

    /// Whether mailertable has a way for the mail of a recipient, or cannot say.
    fn has_way(&self, recipient: &Recipient) -> bool {
        !matches!(self.site.tables.way(&recipient.address), Ok(None))
    }

    /// The ways to the hosts of a line of mailertable, in its order.
    fn hops(&self, there: &There) -> Result<Vec<Route>, Reply> {
        let port = match &there.port {
            Some(port) => {
                let known = bu_inet::service(port, b"tcp");
                known.map_err(|_| Reply::ours(451, &format!("4.3.5 no port {}", shown(port))))?
            }
            None => 25,
        };
        let mut ways = Vec::new();
        let mut done = Ok(());
        for (host, records) in &there.hosts {
            if *records {
                match self.ways(&host.to_ascii_lowercase()) {
                    Ok(found) => ways.extend(found),
                    Err(reply) => done = done.and(Err(reply)),
                }
            } else {
                ways.push(self.route.exchange(host, &self.site.host));
            }
        }
        if ways.is_empty() {
            done?;
        }
        Ok(ways.into_iter().map(|way| way.at(port)).collect())
    }

    /// Give the message to the hosts of the recipients' own domains, or to those that mailertable
    /// names for them.
    fn send_out(
        &self,
        envelope: &Envelope,
        to: Vec<Recipient>,
        message: &mut Saved,
        outcome: &mut Outcome,
    ) {
        let mut domains: BTreeMap<Vec<u8>, Vec<Recipient>> = BTreeMap::new();
        let mut tabled: BTreeMap<There, Vec<Recipient>> = BTreeMap::new();
        for recipient in to {
            match self.site.tables.way(&recipient.address) {
                Ok(Some(Way::There(there))) => {
                    tabled.entry(there).or_default().push(recipient);
                    continue;
                }
                Err(reply) => {
                    outcome.refused.push((recipient, reply));
                    continue;
                }
                Ok(_) => {}
            }
            let at = recipient.address.iter().rposition(|&b| b == b'@');
            let domain = at.map_or(&b""[..], |at| &recipient.address[at + 1..]);
            domains.entry(domain.to_ascii_lowercase()).or_default().push(recipient);
        }
        for (there, to) in tabled {
            // No domain has a colon.
            let key = [&there.mailer[..], b":", &there.place].concat();
            self.pass_on(&key, || self.hops(&there), envelope, to, message, outcome);
        }
        for (domain, to) in domains {
            self.pass_on(&domain, || self.ways(&domain), envelope, to, message, outcome);
        }
    }

    /// Give the message to an open relay, and return the recipients that it did not take, why, and
    /// whether that is sure.
    fn relay(
        &self,
        mut open: Open,
        envelope: &Envelope,
        to: Vec<Recipient>,
        message: &mut Saved,
        outcome: &mut Outcome,
    ) -> Vec<(Recipient, Reply, bool)> {
        let fate = (!open.relay.tells()).then_some(Fate::Relayed);
        let extras = Extras {
            eight: message.eight,
            size: message.size,
            headers: envelope.headers,
            id: &envelope.key,
        };
        let address = |r: &Recipient| self.site.qualify(&r.address);
        let addresses: Vec<_> = to
            .iter()
            .map(|r| To {
                address: address(r),
                notify: r.notify.clone().or_else(|| envelope.notify.clone()),
                original: r.original.clone(),
            })
            .collect();
        let mut refused = Vec::new();
        let done = open
            .relay
            .submit(&envelope.sender, &addresses, &extras, &mut refused, |out| {
                message.send(out, true)
            });
        let addresses: Vec<_> = to.iter().map(address).collect();
        let broken = match done {
            Ok(()) => {
                self.open.replace(Some(open));
                None
            }
            Err(e) => {
                let text = format!("{}: {}", open.route, bu_diag::file_error(&e));
                Some((Reply::trouble(&text), !open.relay.doubt))
            }
        };
        let mut left = Vec::new();
        for (recipient, address) in to.into_iter().zip(addresses) {
            let known = refused.iter().find(|(a, _)| *a == address);
            match known.map(|(_, reply)| (reply.clone(), true)).or_else(|| broken.clone()) {
                Some((reply, sure)) => left.push((recipient, reply, sure)),
                None => {
                    self.talk(std::slice::from_ref(&recipient), "Sent");
                    outcome.sent.push((recipient, fate));
                }
            }
        }
        left
    }

    /// Whom the recipients lead to, if no mail server of this host takes them. Nobody who
    /// has the message is among them.
    fn expand(&self, envelope: &Envelope) -> Plan {
        let mut theirs = Found::default();
        for address in &envelope.had.server {
            let recipient = Recipient::new(address.clone(), false);
            self.site.resolve(&recipient, &mut theirs);
        }
        let theirs = theirs.stops;
        // While an alias that the server took cannot be read, nobody knows whom it led to,
        // and the others wait.
        let unknown = theirs.iter().find_map(|(to, place)| match place {
            Err(reply) if reply.later() && !to.direct => Some(reply.clone()),
            _ => None,
        });
        let mut found = Found::default();
        let mut led = BTreeSet::new();
        for recipient in &envelope.recipients {
            let recipient = Recipient {
                direct: recipient.direct || !self.aliases,
                plain: recipient.plain || !self.aliases,
                ..recipient.clone()
            };
            let mut places = Found::default();
            self.site.resolve(&recipient, &mut places);
            let names = places.stops.iter().filter_map(address::person);
            led.extend(names.filter(|name| *name != recipient.address));
            match &unknown {
                Some(reply) if !recipient.direct => found.add(recipient, Err(reply.clone())),
                _ => {
                    for (to, place) in places.stops {
                        found.add(to, place);
                    }
                }
            }
        }
        let known = envelope.had.ours.iter().chain(&envelope.had.led).cloned();
        let had: BTreeSet<_> = known
            .chain(theirs.iter().filter_map(address::person))
            .collect();
        let mut found = found.stops;
        found.retain(|stop| address::known(stop).is_none_or(|name| !had.contains(&name)));
        led.retain(|name| !had.contains(name));
        let led = led.iter().map(|name| name.len() + 2).sum();
        let room = envelope.room(&found, led);
        if room as u64 > queue::LIMIT {
            // The queue could not note who of them has the message.
            let reply = Reply::ours(554, "5.5.3 Too many recipients");
            let all = envelope.recipients.iter();
            let found: Vec<_> = all.map(|r| (r.clone(), Err(reply.clone()))).collect();
            let room = envelope.room(&found, 0);
            return Plan {
                found,
                led: 0,
                room,
            };
        }
        Plan { found, led, room }
    }

    /// What to note about the recipients that a mail server of this host took. It goes
    /// through the aliases as they are at that moment, and they can change before the
    /// others get the message. `most` is the size that the names of all of them may have.
    fn taken(&self, envelope: &Envelope, sent: &[(Recipient, Option<Fate>)], most: usize) -> Had {
        let mut had = Had::default();
        for (recipient, _) in sent {
            let mut led = Found::default();
            self.site.resolve(recipient, &mut led);
            let waits = |(to, place): &address::Stop| {
                !to.direct && matches!(place, Err(reply) if reply.later())
            };
            if led.stops.iter().any(waits) {
                had.server.push(recipient.address.clone());
            } else {
                had.led.extend(led.stops.iter().filter_map(address::person));
            }
        }
        had.led.sort();
        had.led.dedup();
        // One note about each of them is enough.
        let known: BTreeSet<_> = envelope.had.ours.iter().chain(&envelope.had.led).collect();
        had.led.retain(|name| !known.contains(name));
        let own: BTreeSet<_> = sent.iter().map(|(r, _)| &r.address).collect();
        let new = had.led.iter().filter(|name| !own.contains(name));
        if new.map(|name| name.len() + 2).sum::<usize>() > most {
            // The aliases lead to more than there is room for. A note about each recipient
            // always fits, because it takes the place of the recipient.
            let (direct, other): (Vec<_>, Vec<_>) = sent.iter().partition(|(r, _)| r.direct);
            let address = |(r, _): &(Recipient, Option<Fate>)| r.address.clone();
            had.led = direct.into_iter().map(address).collect();
            had.server = other.into_iter().map(address).collect();
        }
        had
    }

    fn deliver(&self, envelope: &Envelope, plan: Plan, message: &mut Saved) -> Outcome {
        let mut outcome = Outcome::default();
        let mut closed = None;
        // A mail server would send the message again to those who have it, and does not
        // know of parts that failed.
        let failed = envelope.recipients.iter().any(|r| r.failed.is_some());
        let ours = failed || !envelope.had.ours.is_empty();
        if self.gives() && !ours {
            let to = envelope.recipients.clone();
            match self.connect(&to) {
                Ok(relay) => {
                    let left = self.relay(relay, envelope, to, message, &mut outcome);
                    outcome.refused.extend(left.into_iter().map(|(r, reply, _)| (r, reply)));
                    if !outcome.refused.is_empty() {
                        outcome.had = self.taken(envelope, &outcome.sent, plan.led);
                    }
                    return outcome;
                }
                Err(reply) => closed = Some(reply),
            }
        }
        // Without a mail server of this host, its mailboxes are ours to fill.
        let (mut away, mut nowhere) = (Vec::new(), Vec::new());
        for stop in plan.found {
            let name = address::person(&stop);
            let (recipient, place) = stop;
            let sender = &envelope.sender;
            let done = match place {
                Err(reply) => Err(reply),
                Ok(Place::Away) => {
                    away.push(recipient);
                    continue;
                }
                Ok(Place::Nowhere) => {
                    nowhere.push((recipient, Some(Fate::Delivered)));
                    continue;
                }
                Ok(Place::Mailbox(account)) => {
                    match self.mailbox(&account, recipient.last, envelope, message) {
                        // A mail server of this host has the right. Another host knows
                        // nothing of this mailbox, and then the message waits for root.
                        Err(local::Trouble::Denied(_)) if closed.is_none() && self.gives() => {
                            away.push(recipient);
                            continue;
                        }
                        Err(local::Trouble::Denied(reply) | local::Trouble::Other(reply)) => {
                            Err(reply)
                        }
                        Ok(()) => Ok(()),
                    }
                }
                Ok(Place::File(path, Rights { user, .. })) => {
                    rights::append(&user, &path, sender, message)
                }
                Ok(Place::Program(command, Rights { user, folder })) => {
                    rights::run(&user, &command, &folder, sender, message)
                }
            };
            match done {
                Ok(()) => {
                    self.talk(std::slice::from_ref(&recipient), "Sent");
                    outcome.had.ours.extend(name);
                    outcome.sent.push((recipient, Some(Fate::Delivered)));
                }
                Err(reply) => outcome.refused.push((recipient, reply)),
            }
        }
        if !away.is_empty() {
            let before = outcome.sent.len();
            if self.role != Role::Client {
                let to = std::mem::take(&mut away);
                let (own, rest) = to.into_iter().partition(|to| !self.route.named || self.has_way(to));
                away = rest;
                self.send_out(envelope, own, message, &mut outcome);
            }
            if !away.is_empty() {
            match closed.map_or_else(|| self.connect(&away), Err) {
                Ok(relay) => {
                    let left = self.relay(relay, envelope, away, message, &mut outcome);
                    outcome.refused.extend(left.into_iter().map(|(r, reply, _)| (r, reply)));
                }
                Err(reply) => {
                    let refused = away.into_iter().map(|r| (r, reply.clone()));
                    outcome.refused.extend(refused);
                }
            }
            }
            let sent = outcome.sent[before..].iter();
            outcome
                .had
                .ours
                .extend(sent.map(|(r, _)| r.address.clone()));
        }
        nowhere.retain(|one| !outcome.had.ours.contains(&one.0.address));
        outcome.sent.append(&mut nowhere);
        outcome
    }

    fn close(&self) {
        if let Some(open) = self.open.take() {
            self.quit(open);
        }
    }
    fn quit(&self, open: Open) {
        self.say(format_args!("Closing connection to {}", open.route));
        open.relay.quit();
    }

    fn mailbox(
        &self,
        name: &[u8],
        last: bool,
        envelope: &Envelope,
        message: &mut Saved,
    ) -> Result<(), local::Trouble> {
        // A group can write the mailboxes of others, and does not see where they want it.
        if !last {
            rights::unforwarded(name, &self.site.host).map_err(local::Trouble::Denied)?;
        }
        let gone = || local::Trouble::Other(Reply::ours(451, "4.3.0 the account is gone"));
        let uid = bu_sys::acl::user_id(name).ok_or_else(gone)?;
        let account = bu_sys::identity::session::account_by_uid(Path::new("/"), uid);
        let owner = local::Owner {
            name,
            uid,
            gid: account.ok_or_else(gone)?.gid,
        };
        if rights::is_slow(uid) {
            let text = format!("4.2.0 {}", rights::REST);
            return Err(local::Trouble::Other(Reply::ours(451, &text)));
        }
        let start = Instant::now();
        let directory = Path::new(local::DIRECTORY);
        let done = local::deliver(directory, &owner, &envelope.sender, message);
        if done.is_err() && start.elapsed() > local::WAIT {
            rights::hold(uid);
        }
        done
    }

    /// Give the senders of the header the names that genericstable has for them, in a message that
    /// came while nobody could say what those are.
    fn name(&self, unnamed: Unnamed, message: &mut Saved) -> io::Result<Result<(), Reply>> {
        let host = &self.site.host;
        let mut text = message.text()?;
        let mut mail = message::Message::header(&mut text)?;
        // A mail server of this host does it itself.
        if !self.gives() {
            if let Err(reply) = mail.rename(&self.site.tables, host) {
                // The line of the table can be repaired while the message waits.
                let text = reply.text.strip_prefix(&reply.status()).unwrap_or(&reply.text);
                return Ok(Err(Reply::ours(451, &format!("4.3.5 {}", text.trim_start()))));
            }
        }
        match unnamed {
            Unnamed::All => mail.complete(host),
            Unnamed::From => mail.complete_in(&[b"from"], host),
            Unnamed::Nothing => {}
        }
        let named = Saved::new(!elevated(), |out| {
            mail.write(out)?;
            out.write_all(b"\n")?;
            io::copy(&mut text, out).map(drop)
        })?;
        drop(text);
        *message = named;
        Ok(Ok(()))
    }

    /// The way of a message as `expand` has it, or none yet if its senders cannot get their names.
    fn plan(&self, envelope: &Envelope, message: &mut Saved) -> io::Result<Plan> {
        let Some(unnamed) = envelope.unnamed else {
            return Ok(self.expand(envelope));
        };
        Ok(match self.name(unnamed, message)? {
            Ok(()) => self.expand(envelope),
            Err(reply) => {
                let all = envelope.recipients.iter();
                let found: Vec<_> = all.map(|r| (r.clone(), Err(reply.clone()))).collect();
                Plan { room: envelope.room(&found, 0), found, led: 0 }
            }
        })
    }

    /// Give each list that has an owner a message of its own, which goes out under the owner's name, so
    /// that a report about a member goes there. The queue has these, and the result is their IDs, and who
    /// of them the sender wants to hear of: for the sender, the list has the message.
    fn part(&self, envelope: &mut Envelope, message: &mut Saved) -> (Vec<String>, Vec<(Fate, Line)>) {
        let (mut ids, mut owed) = (Vec::new(), Vec::new());
        // A mail server of this host does it itself, and a report has no list to go to.
        if envelope.sender.is_empty() || self.gives() || !self.aliases {
            return (ids, owed);
        }
        let owner = |to: &Recipient| self.site.owner(to).filter(|owner| *owner != envelope.sender);
        let all = envelope.recipients.iter().map(|to| (to.clone(), owner(to)));
        let (lists, rest): (Vec<_>, Vec<_>) = all.partition(|(_, owner)| owner.is_some());
        if lists.is_empty() {
            return (ids, owed);
        }
        envelope.recipients = rest.into_iter().map(|(to, _)| to).collect();
        // Whoever gets it as one of the others gets it once.
        let mut had = envelope.had.clone();
        had.ours.extend(self.expand(envelope).found.iter().filter_map(address::person));
        for (to, sender) in lists {
            let list = || -> io::Result<Envelope> {
                let list = Envelope {
                    id: queue::id(envelope.created)?,
                    sender: sender.unwrap_or_default(),
                    recipients: vec![Recipient { notify: None, original: None, ..to.clone() }],
                    had: had.clone(),
                    notify: None,
                    headers: None,
                    key: Vec::new(),
                    errors: b'm',
                    warned: false,
                    owed: Vec::new(),
                    ..envelope.clone()
                };
                self.queue.keep(&list, message)?;
                Ok(list)
            };
            match list() {
                Ok(list) => {
                    had.ours.extend(self.expand(&list).found.iter().filter_map(address::person));
                    ids.push(list.id);
                    owed.extend(self.owed(envelope, &[(to, Some(Fate::Delivered))]));
                }
                // It goes out under the sender's name then.
                Err(_) => envelope.recipients.push(to),
            }
        }
        (ids, owed)
    }

    /// Try to deliver, and keep the message for those who can still get it later. What is
    /// left are the recipients that do not get it, and whether some of them wait.
    fn attempt(&self, envelope: &Envelope, plan: Plan, message: &mut Saved) -> Settled {
        let outcome = self.deliver(envelope, plan, message);
        for (recipient, _) in &outcome.sent {
            self.log(&envelope.id, &recipient.address, "Sent");
        }
        let old = age(envelope) >= self.rules.patience;
        let (later, never): (Vec<_>, Vec<_>) = outcome
            .refused
            .into_iter()
            .partition(|(_, reply)| reply.later() && !old);
        for (recipient, reply) in &later {
            self.log(
                &envelope.id,
                &recipient.address,
                &format!("Deferred: {reply}"),
            );
            self.talk(
                std::slice::from_ref(recipient),
                &format!("Deferred: {reply}"),
            );
        }
        for (recipient, reply) in &never {
            self.log(&envelope.id, &recipient.address, &reply.to_string());
            self.talk(std::slice::from_ref(recipient), &reply.to_string());
        }
        Settled {
            sent: outcome.sent,
            had: outcome.had,
            later,
            never,
        }
    }

    /// Tell the sender about some recipients. A report has no sender. One that cannot be
    /// delivered goes to whoever looks after the mail, which is postmaster, or else root.
    fn report(
        &self,
        envelope: &Envelope,
        message: &mut Saved,
        fate: Fate,
        recipients: Vec<Line>,
    ) -> io::Result<Told> {
        let created = seconds();
        let id = queue::id(created)?;
        let lost = envelope.sender.is_empty();
        // What the queue does with the report if it cannot be delivered later either.
        let (to, errors) = match envelope.errors {
            _ if !lost => (envelope.sender.clone(), b'p'),
            b'r' => (self.site.qualify(b"root"), b'q'),
            _ => (self.site.qualify(b"postmaster"), b'r'),
        };
        let report = Report {
            host: &self.site.host,
            sender: &to,
            id: &id,
            key: &envelope.key,
            fate,
            recipients: &recipients,
            whole: fate == Fate::Failed
                && envelope.headers != Some(true)
                && !self.rules.privacy.no_body,
        };
        let mut text = Saved::new(!elevated(), |out| report.write(out, message))?;
        let mut own = Envelope {
            id: id.clone(),
            created,
            sender: Vec::new(),
            recipients: vec![Recipient::new(to.clone(), false)],
            had: Had::default(),
            notify: None,
            headers: None,
            key: Vec::new(),
            errors,
            reason: String::new(),
            // Nobody waits for a report.
            warned: true,
            owed: Vec::new(),
            held: None,
            unnamed: None,
        };
        loop {
            let settled = self.attempt(&own, self.expand(&own), &mut text);
            // An alias can lead to several people, and one of them is enough.
            let mut told = !settled.sent.is_empty();
            if !settled.later.is_empty() {
                own.wait_for(&self.site, &settled.later, settled.noted());
                told |= self.queue.keep(&own, &mut text).is_ok();
            }
            if told {
                return Ok(Told::Somebody);
            }
            if !settled.later.is_empty() {
                return Ok(Told::NobodyYet);
            }
            if own.errors == b'q' {
                return Ok(Told::Nobody);
            }
            if !lost {
                return self.tell(&own, &mut text, &settled);
            }
            // No account and no alias has the name postmaster on many systems.
            own.recipients[0].address = self.site.qualify(b"root");
            own.errors = b'q';
        }
    }

    /// Of whom the sender wants to hear that they have the message, and nobody else tells.
    fn owed(&self, envelope: &Envelope, sent: &[(Recipient, Option<Fate>)]) -> Vec<(Fate, Line)> {
        if envelope.sender.is_empty() {
            return Vec::new();
        }
        let line = |(r, fate): &(Recipient, Option<Fate>)| {
            let line = Line {
                address: r.address.clone(),
                reply: None,
                original: r.original.clone(),
            };
            fate.filter(|_| wants(envelope, r, "SUCCESS")).map(|fate| (fate, line))
        };
        sent.iter().filter_map(line).collect()
    }

    /// Tell the sender about those who have the message. What nobody has or keeps stays in `owed`.
    fn pay(
        &self,
        envelope: &Envelope,
        owed: &mut Vec<(Fate, Line)>,
        message: &mut Saved,
    ) -> io::Result<()> {
        let mut done = Ok(());
        for fate in [Fate::Delivered, Fate::Relayed] {
            let lines = owed.iter().filter(|(f, _)| *f == fate);
            let lines: Vec<_> = lines.map(|(_, line)| line.clone()).collect();
            if lines.is_empty() {
                continue;
            }
            match self.report(envelope, message, fate, lines) {
                Ok(Told::Somebody) => {}
                Ok(Told::Nobody) if age(envelope) >= self.rules.patience => {
                    let what = "Dropped a report: too old, and nobody takes it";
                    self.log(&envelope.id, &envelope.sender, what);
                }
                Ok(_) => continue,
                Err(e) => {
                    done = Err(e);
                    continue;
                }
            }
            owed.retain(|(f, _)| *f != fate);
        }
        done
    }

    /// Tell the sender about those who will not get the message.
    fn tell(
        &self,
        envelope: &Envelope,
        message: &mut Saved,
        settled: &Settled,
    ) -> io::Result<Told> {
        let names = self.lines(envelope, &settled.never, "FAILURE");
        if names.is_empty() {
            return Ok(Told::Somebody);
        }
        if envelope.errors == b'q' {
            if envelope.sender.is_empty() {
                let what = "Dropped a report that nobody takes";
                self.log(&envelope.id, b"root", what);
            }
            return Ok(Told::Somebody);
        }
        self.report(envelope, message, Fate::Failed, names)
    }

    /// Those of the recipients about whom the sender wants to hear this.
    fn lines(&self, envelope: &Envelope, all: &[(Recipient, Reply)], what: &str) -> Vec<Line> {
        let wanted = all.iter().filter(|(r, _)| wants(envelope, r, what));
        let line = |(r, reply): &(Recipient, Reply)| Line {
            address: self.site.qualify(&r.address),
            reply: Some(reply.clone()),
            original: r.original.clone(),
        };
        wanted.map(line).collect()
    }

    /// Submit the message on standard input.
    fn submit(&self, set: Options) -> io::Result<u8> {
        for address in &set.recipients {
            check(address)?;
        }
        // A user without an account has no address for an answer, and must name one.
        let (user, full) = match caller() {
            Some(known) => known,
            None if set.sender.is_none() => return Err(invalid()),
            None => (bu_sys::user_ids().0.to_string().into_bytes(), Vec::new()),
        };
        let own = set.sender.as_ref().is_none_or(|s| *s == user);
        let sender = match &set.sender {
            Some(address) => address,
            None => &user,
        };
        let mut paths = Vec::new();
        addresses(sender, &mut paths)?;
        if paths.len() != 1 && !sender.is_empty() && sender != b"<>" {
            return Err(invalid());
        }
        let host = &self.site.host;
        let short = paths.pop().unwrap_or_default();
        let sender = self.site.qualify(&short);
        if set.recipients.is_empty() && !set.extract {
            return Err(said("Recipient names must be specified", 64));
        }
        let stdin = io::stdin();
        let mut input = stdin.lock();
        let mut mail = message::parse(&mut input, set.recipients, set.extract, set.ignore_dot)?;
        if mail.recipients.is_empty() {
            // The original ends with 0, and then nobody hears that the message is lost.
            return Err(said("No recipient addresses found in header", 64));
        }
        let mut recipients: Vec<Recipient> = Vec::new();
        for address in std::mem::take(&mut mail.recipients) {
            check(&address)?;
            // The queue has to know of -n too.
            let recipient = Recipient {
                plain: set.plain,
                ..Recipient::new(self.site.qualify(&address), set.plain)
            };
            if !recipients.contains(&recipient) {
                recipients.push(recipient);
            }
        }
        let created = seconds();
        let id = queue::id(created)?;
        let hops = set.hops + mail.count(b"received");
        // A mail server of this host does that itself.
        let (mut renamed, mut unnamed) = (None, None);
        if !self.gives() {
            let found = self.site.tables.sender(&short, host);
            match found.and_then(|found| mail.rename(&self.site.tables, host).map(|()| found)) {
                Ok(found) => renamed = found,
                // The queue asks the table again.
                Err(_) => {
                    unnamed = Some(match (set.gateway, mail.has(b"from")) {
                        (false, _) => Unnamed::All,
                        (true, false) => Unnamed::From,
                        (true, true) => Unnamed::Nothing,
                    });
                }
            }
        }
        if !set.gateway && unnamed.is_none() {
            mail.complete(host);
        }
        let mut added: Vec<Vec<u8>> = Vec::new();
        let date = now(DATE)?;
        let to = match &recipients[..] {
            [one] => [b"\r\n\tfor ", &one.address[..], b"; "].concat(),
            _ => b";\r\n\t".to_vec(),
        };
        added.push(
            [
                &b"Received: (from "[..],
                &user,
                b"@localhost)\r\n\tby ",
                host,
                format!(" (Wonderland {}) id {id}", env!("CARGO_PKG_VERSION")).as_bytes(),
                &to,
                date.as_bytes(),
            ]
            .concat(),
        );
        if !mail.has(b"date") {
            added.push(format!("Date: {date}").into_bytes());
        }
        if !mail.has(b"from") {
            let from = match &renamed {
                Some(renamed) => renamed,
                None if unnamed.is_some() && short.is_empty() => &user,
                None if unnamed.is_some() => &short,
                None if sender.is_empty() => &self.site.qualify(&user),
                None => &sender,
            };
            let name = match &set.name[..] {
                b"" if own => &full,
                name => name,
            };
            let from = match name {
                b"" => from.clone(),
                name => [&phrase(name)[..], b" <", from, b">"].concat(),
            };
            added.push([b"From: ", &from[..]].concat());
        }
        if !mail.has(b"message-id") {
            let stamp = moment(created, "%Y%m%d%H%M", true)?;
            let host = String::from_utf8_lossy(host);
            added.push(format!("Message-Id: <{stamp}.{id}@{host}>").into_bytes());
        }
        if !own && bu_sys::user_ids().0 != 0 {
            let start = b"X-Authentication-Warning: ";
            let sender = shown(&sender);
            let user = [&start[..], host, b": ", &user, b" set sender to "].concat();
            added.push([&user, sender.as_bytes(), b" using -f"].concat());
        }
        let cut = |line: &[u8]| {
            if set.seven {
                seven(line)
            } else {
                line.to_vec()
            }
        };
        let mut message = Saved::new(!elevated(), |out| {
            for field in added.iter().chain(&mail.headers) {
                for part in field.split(|&b| b == b'\n') {
                    out.write_all(&cut(part.strip_suffix(b"\r").unwrap_or(part)))?;
                    out.write_all(b"\n")?;
                }
            }
            out.write_all(b"\n")?;
            if let Some(first) = &mail.first {
                out.write_all(&cut(first))?;
                if !mail.continued {
                    out.write_all(b"\n")?;
                }
            }
            if mail.done {
                return Ok(());
            }
            let mut continued = mail.continued;
            while let Some(line) = message::line(&mut input, set.ignore_dot, &mut continued, 65536)?
            {
                out.write_all(&cut(&line))?;
                if !continued {
                    out.write_all(b"\n")?;
                }
            }
            Ok(())
        })?;
        let mut envelope = Envelope {
            id,
            created,
            sender,
            recipients,
            had: Had::default(),
            notify: set.notify,
            headers: set.headers,
            key: set.key,
            errors: set.errors,
            reason: String::new(),
            warned: false,
            owed: Vec::new(),
            held: None,
            unnamed,
        };
        let lost = hops > self.rules.hops;
        if set.wait && !lost {
            return match self.queue.keep(&envelope, &mut message) {
                Ok(()) => Ok(0),
                Err(e) => Err(address::named(&self.queue.directory, &e)),
            };
        }
        let (lists, told) = match lost {
            true => Default::default(),
            false => self.part(&mut envelope, &mut message),
        };
        let mut settled = if lost {
            let reply = Reply::ours(554, "5.4.6 Too many hops");
            let all = envelope.recipients.iter();
            Settled {
                never: all.map(|r| (r.clone(), reply.clone())).collect(),
                ..Settled::default()
            }
        } else {
            let plan = self.plan(&envelope, &mut message)?;
            self.attempt(&envelope, plan, &mut message)
        };
        if !settled.later.is_empty() {
            let mut waiting = envelope.clone();
            waiting.wait_for(&self.site, &settled.later, settled.noted());
            if self.queue.keep(&waiting, &mut message).is_err() {
                // The caller hears that nobody keeps the message for these.
                settled.never.append(&mut settled.later);
            }
        }
        let mut owed = self.owed(&envelope, &settled.sent);
        owed.extend(told);
        if self.pay(&envelope, &mut owed, &mut message).is_err() || !owed.is_empty() {
            // The queue tries it again, as a message that waits for nobody else.
            let rest = Envelope {
                id: queue::id(created)?,
                recipients: Vec::new(),
                reason: OWED.into(),
                owed,
                ..envelope.clone()
            };
            if let Err(e) = self.queue.keep(&rest, &mut message) {
                let e = address::named(&self.queue.directory, &e);
                bu_sys::eprintln!("sendmail: the message was sent, and the report of it is lost: {e}");
            }
        }
        // Without a sender nobody gets a report, and the caller hears of it.
        let nobody = envelope.sender.is_empty() || envelope.notify.as_deref() == Some("NEVER");
        // Without a report the caller hears of each refused recipient.
        let told = !nobody
            && self
                .tell(&envelope, &mut message, &settled)
                .is_ok_and(|told| told == Told::Somebody);
        for id in &lists {
            self.one(id, false);
        }
        self.close();
        let Some((_, last)) = settled.never.last() else {
            return Ok(0);
        };
        let status = match last.code {
            // Whichever came last, a later attempt can still reach somebody.
            _ if settled.never.iter().any(|(_, reply)| reply.later()) => 75,
            550 | 551 | 553 if !last.text.starts_with("5.7.") => 67,
            _ => 69,
        };
        if set.errors == b'q' {
            return Ok(status);
        }
        if told {
            return Ok(if set.errors == b'e' { 0 } else { status });
        }
        for (recipient, reply) in &settled.never {
            let from = if reply.remote { "relay returned " } else { "" };
            bu_sys::eprintln!("sendmail: {}: {from}{reply}", shown(&recipient.address));
        }
        Ok(status)
    }

    /// Try each message of the queue once.
    fn run(&self, run: &Run) -> io::Result<()> {
        let ids = match self.queue.list() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            ids => ids.map_err(|e| address::named(&self.queue.directory, &e))?,
        };
        rights::start_over();
        for (i, id) in ids.iter().enumerate() {
            let chosen = match self.queue.envelope(id) {
                Ok(envelope) => run.takes(&envelope),
                // Another user's message is that user's to send.
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => false,
                Err(_) => run.may_take(id),
            };
            if !chosen {
                continue;
            }
            let path = self.queue.directory.join(id);
            let place = format!("(sequence {} of {})", i + 1, ids.len());
            self.say(format_args!("\nRunning {} {place}", path.display()));
            self.one(id, run.held);
        }
        self.close();
        Ok(())
    }

    /// Hold the messages of the queue that the run would take, or let them go.
    fn hold(&self, run: &Run, reason: Option<&str>) -> io::Result<()> {
        let ids = match self.queue.list() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            ids => ids.map_err(|e| address::named(&self.queue.directory, &e))?,
        };
        let change = |id: &str| -> io::Result<()> {
            // One that somebody works on is on its way already.
            let Some((mut envelope, _, _lock)) = self.queue.take(id)? else {
                return Ok(());
            };
            if run.takes(&envelope) && envelope.held.as_deref() != reason {
                envelope.held = reason.map(String::from);
                self.queue.write(&envelope)?;
            }
            Ok(())
        };
        let mut left = 0;
        for id in ids.iter().filter(|id| run.may_take(id)) {
            let Err(e) = change(id) else {
                continue;
            };
            let path = self.queue.directory.join(format!("qf{id}"));
            let gone = |e: io::Error| e.kind() == io::ErrorKind::NotFound;
            if e.kind() == io::ErrorKind::NotFound && path.symlink_metadata().is_err_and(gone) {
                continue;
            }
            bu_sys::eprintln!("sendmail: {}", address::named(&path, &e));
            left += 1;
        }
        match left {
            0 => Ok(()),
            1 => Err(still("one message stays as it was")),
            _ => Err(still(&format!("{left} messages stay as they were"))),
        }
    }

    /// Try one message of the queue, if nobody else does. One that is held goes only if that is
    /// what the run is for.
    fn one(&self, id: &str, held: bool) {
        let done = match self.queue.take(id) {
            Ok(Some((envelope, ..))) if envelope.held.is_some() != held => Ok(()),
            Ok(Some((envelope, message, _held))) => self.again(envelope, message),
            Ok(None) => Ok(()),
            // Somebody else was faster.
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        };
        if let Err(e) = done {
            let path = self.queue.directory.join(format!("qf{id}"));
            let text = address::named(&path, &e).to_string();
            bu_sys::eprintln!("sendmail: {text}");
            // In the background nobody sees standard error. LOG_MAIL and LOG_ERR.
            let tag = format!("{}[{}]", self.tag, std::process::id());
            let _ = bu_syslog::local(19, tag.as_bytes(), text.as_bytes());
        }
    }

    fn again(&self, mut envelope: Envelope, mut message: Saved) -> io::Result<()> {
        let (lists, owed) = self.part(&mut envelope, &mut message);
        if !lists.is_empty() {
            envelope.owed.extend(owed);
            // The lists have their own place in the queue now.
            if envelope.recipients.is_empty() && envelope.owed.is_empty() {
                self.queue.remove(&envelope.id)?;
            } else {
                self.queue.write(&envelope)?;
            }
        }
        let done = match envelope.recipients.is_empty() && envelope.owed.is_empty() {
            true => Ok(()),
            false => self.go(envelope, message),
        };
        for id in &lists {
            self.one(id, false);
        }
        done
    }

    fn go(&self, envelope: Envelope, mut message: Saved) -> io::Result<()> {
        let mut settled = Settled::default();
        let mut waiting = envelope.clone();
        // Without a recipient only a report is left to do.
        if !envelope.recipients.is_empty() {
            // The queue has to know who got the message, or they would get it again.
            let plan = self.plan(&envelope, &mut message)?;
            let room = self.queue.reserve(&envelope, plan.room)?;
            settled = self.attempt(&envelope, plan, &mut message);
            let left = [&settled.later[..], &settled.never].concat();
            waiting.wait_for(&self.site, &left, settled.had.clone());
            // And who of them the sender has to hear of, whenever this run ends. Those whom the
            // message does not reach stay until the sender knows.
            waiting.owed.extend(self.owed(&envelope, &settled.sent));
            if left.is_empty() {
                if waiting.owed.is_empty() {
                    return self.queue.remove(&envelope.id);
                }
                waiting.reason = OWED.into();
            }
            self.queue.replace(room, &waiting)?;
        }
        let noted = waiting.clone();
        let mut done = self.pay(&envelope, &mut waiting.owed, &mut message);
        // The sender hears once that a message waits longer than usual. A run that ends before the
        // queue knows of it leaves that to the next one.
        let names = self.lines(&envelope, &settled.later, "DELAY");
        let late = self.rules.warn.is_some_and(|warn| age(&envelope) >= warn);
        let due = late && !envelope.warned && !names.is_empty();
        if due && !envelope.sender.is_empty() && envelope.errors != b'q' {
            let until = envelope.created.saturating_add(self.rules.patience);
            match self.report(&envelope, &mut message, Fate::Delayed(until), names) {
                Ok(told) => waiting.warned = told == Told::Somebody,
                Err(e) => done = Err(e),
            }
        }
        let over = match self.tell(&envelope, &mut message, &settled) {
            Ok(Told::Somebody) => true,
            Ok(Told::Nobody) if age(&envelope) >= self.rules.patience => {
                for (recipient, _) in &settled.never {
                    let what = "Dropped: too old, and nobody takes the report";
                    self.log(&envelope.id, &recipient.address, what);
                }
                true
            }
            // Without a report the refused recipients stay, and are tried again.
            Ok(_) => false,
            Err(e) => {
                done = Err(e);
                false
            }
        };
        if over && !settled.never.is_empty() {
            waiting.wait_for(&self.site, &settled.later, settled.noted());
        }
        if waiting.recipients.is_empty() {
            waiting.reason = OWED.into();
        }
        let kept = if waiting.recipients.is_empty() && waiting.owed.is_empty() {
            self.queue.remove(&envelope.id)
        } else if waiting != noted {
            self.queue.write(&waiting)
        } else {
            Ok(())
        };
        kept.and(done)
    }

    /// What mailq(1) shows, of the messages that the run would take if there is one.
    fn list(&self, run: Option<&Run>) -> io::Result<()> {
        let directory = self.queue.directory.display();
        let mut ids = match self.queue.list() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            ids => ids.map_err(|e| address::named(&self.queue.directory, &e))?,
        };
        // One that cannot be read is shown with the reason.
        let all = Run::default();
        let run = run.unwrap_or(&all);
        let chosen = |id: &String| self.queue.envelope(id).map_or(true, |one| run.takes(&one));
        ids.retain(chosen);
        let mut out = bu_sys::stdout();
        if ids.is_empty() {
            writeln!(out, "{directory} is empty")?;
        } else {
            let s = if ids.len() == 1 { "" } else { "s" };
            writeln!(out, "\t\t{directory} ({} request{s})", ids.len())?;
            writeln!(
                out,
                "-----Q-ID----- --Size-- -----Q-Time----- ------------Sender/Recipient-----------"
            )?;
        }
        for id in &ids {
            let (envelope, size, busy, date) = match self.queue.envelope(id).and_then(|envelope| {
                let (size, busy) = self.queue.state(id)?;
                let date = moment(envelope.created, "%a %b %e %H:%M", false)?;
                Ok((envelope, size, busy, date))
            }) {
                Ok(found) => found,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => {
                    writeln!(out, "{id} ({})", bu_diag::file_error(&e))?;
                    continue;
                }
            };
            let busy = if busy { '*' } else { ' ' };
            writeln!(
                out,
                "{id}{busy}{size:>8} {date} <{}>",
                shown(&envelope.sender)
            )?;
            if let Some(reason) = &envelope.held {
                writeln!(out, "     QUARANTINE: {reason}")?;
            }
            if !envelope.reason.is_empty() {
                writeln!(out, "{:17}({})", "", envelope.reason)?;
            }
            for recipient in &envelope.recipients {
                writeln!(out, "\t\t\t\t\t <{}>", shown(&recipient.address))?;
            }
        }
        writeln!(out, "\t\tTotal requests: {}", ids.len())
    }

    /// Say where mail for each address would go.
    fn verify(&self, set: &Options) -> io::Result<u8> {
        let mut to = set.recipients.clone();
        if set.extract {
            let mut input = io::stdin().lock();
            to = message::parse(&mut input, to, true, set.ignore_dot)?.recipients;
        }
        if to.is_empty() {
            return Err(if set.extract {
                said("No recipient addresses found in header", 0)
            } else {
                said("Recipient names must be specified", 64)
            });
        }
        let mut status = 0;
        let mut seen = BTreeSet::new();
        for address in to {
            if let Err(e) = check(&address) {
                bu_sys::println!("{e}");
                status = 64;
                continue;
            }
            let mut found = Found::default();
            let recipient = Recipient {
                plain: !self.aliases,
                ..Recipient::new(address.clone(), !self.aliases)
            };
            self.site.resolve(&recipient, &mut found);
            let found = found.stops;
            // A name that leads to itself is shown as it was given.
            let one = found.len() == 1;
            // So is one that a line of virtusertable leads elsewhere.
            let led = self.site.tables.person(&address, |name| self.site.is_own(name));
            let led = led.ok().flatten().map(|led| self.site.qualify(&led));
            for (recipient, place) in found {
                let name = match self.site.local(&recipient.address) {
                    _ if one && led.as_ref().is_some_and(|led| led.eq_ignore_ascii_case(&recipient.address)) => &address,
                    Some(name) if !one || name != self.site.local(&address).unwrap_or(b"") => name,
                    Some(_) => &address,
                    None => &recipient.address,
                };
                if !seen.insert((name.to_vec(), format!("{place:?}"))) {
                    continue;
                }
                let name = shown(name);
                let user = shown(&recipient.address);
                match place {
                    Ok(Place::Mailbox(user)) => {
                        bu_sys::println!(
                            "{name}... deliverable: mailer local, user {}",
                            shown(&user)
                        )
                    }
                    Ok(Place::Nowhere) => {
                        bu_sys::println!("/dev/null... deliverable: mailer *file*, user /dev/null");
                    }
                    Ok(Place::File(path, _)) => {
                        let path = shown(&path);
                        bu_sys::println!("{path}... deliverable: mailer *file*, user {path}");
                    }
                    Ok(Place::Program(command, _)) => {
                        let command = shown(&command);
                        bu_sys::println!(
                            "\"|{command}\"... deliverable: mailer prog, user \"|{command}\""
                        );
                    }
                    Ok(Place::Away) if self.role != Role::Client && self.has_way(&recipient) => {
                        if let Ok(Some(Way::There(there))) = self.site.tables.way(&recipient.address) {
                            let (mailer, host) = (shown(&there.mailer), shown(&there.place));
                            bu_sys::println!("{name}... deliverable: mailer {mailer}, host {host}, user {user}");
                        }
                    }
                    Ok(Place::Away) if self.role != Role::Client && !self.route.named => {
                        let at = user.rfind('@').map_or(0, |at| at + 1);
                        let domain = &user[at..];
                        bu_sys::println!("{name}... deliverable: mailer esmtp, host {domain}., user {user}");
                    }
                    Ok(Place::Away) => bu_sys::println!(
                        "{name}... deliverable: mailer relay, host {}, user {user}",
                        self.route
                    ),
                    Err(reply) if reply.code == 550 => {
                        let text = reply.text.strip_prefix(&reply.status()).unwrap_or(&reply.text);
                        bu_sys::println!("{name}... {}", text.trim_start());
                        status = 67;
                    }
                    Err(reply) => {
                        bu_sys::println!("{name}... {reply}");
                        status = 69;
                    }
                }
            }
        }
        Ok(status)
    }
}

/// What the recipients of a message came to.
#[derive(Default)]
struct Settled {
    sent: Vec<(Recipient, Option<Fate>)>,
    had: Had,
    later: Vec<(Recipient, Reply)>,
    never: Vec<(Recipient, Reply)>,
}
impl Settled {
    /// Who has the message. Whoever waits can lead to the others again, and so those who get
    /// none count too, because the sender hears of them only once.
    fn noted(&self) -> Had {
        let mut had = self.had.clone();
        had.ours.extend(self.never.iter().map(|(r, _)| r.told()));
        had
    }
}

/// Whether somebody has a report, or keeps it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Told {
    Somebody,
    /// It may be taken later, and could not be kept until then.
    NobodyYet,
    /// The sender, postmaster, and root refuse it.
    Nobody,
}

/// How long a message has waited.
fn age(envelope: &Envelope) -> i64 {
    seconds().saturating_sub(envelope.created)
}

/// Whether the sender wants to hear this about a recipient.
fn wants(envelope: &Envelope, recipient: &Recipient, what: &str) -> bool {
    match recipient.notify.as_ref().or(envelope.notify.as_ref()) {
        Some(notify) => notify.split(',').any(|n| n == what),
        None => what != "SUCCESS",
    }
}

impl Envelope {
    /// Keep it for these, while others have had it.
    fn wait_for(&mut self, site: &Site, later: &[(Recipient, Reply)], had: Had) {
        self.recipients.clear();
        for (recipient, _) in later {
            // Several who wait can have one alias or one .forward file to thank for it.
            let known = recipient.source.is_some();
            if !known || !self.recipients.contains(recipient.waiting()) {
                self.recipients.push(recipient.waiting().clone());
            }
        }
        self.had.ours.extend(had.ours);
        self.had.server.extend(had.server);
        self.had.led.extend(had.led);
        for names in [&mut self.had.ours, &mut self.had.server, &mut self.had.led] {
            names.sort();
            names.dedup();
        }
        // Only an alias or a .forward file leads to somebody who has it.
        let leads = |r: &Recipient| {
            r.failed.is_none() && !r.last && (!r.direct || site.maybe_local(&r.address))
        };
        if !self.recipients.iter().any(leads) {
            self.had = Had::default();
        }
        self.reason = later
            .last()
            .map_or_else(String::new, |(_, reply)| format!("Deferred: {reply}"));
    }
}

/// Refuse what is no address of a person.
fn check(address: &[u8]) -> io::Result<()> {
    let refuse = |what: &str| Err(said(format!("{}... {what}", shown(address)), 64));
    match address {
        [b'|', ..] => refuse("Cannot mail directly to programs"),
        [b'/', ..] => refuse("Cannot mail directly to files"),
        [.., b'@'] => refuse("Hostname required"),
        [b'@', ..] => refuse("User address required"),
        _ => Ok(()),
    }
}

/// Read the aliases, and say what is in them. There is no other form of them to make.
fn count_aliases(path: Option<&Path>) -> io::Result<u8> {
    let path = path.map_or_else(address::default_aliases, Path::to_path_buf);
    let shown = path.display();
    let text = match std::fs::read(&path) {
        Ok(text) => text,
        Err(e) => {
            let e = bu_diag::file_error(&e);
            return Err(said(format!("newaliases: cannot open {shown}: {e}"), 0));
        }
    };
    let (aliases, wrong) = address::parse(&text);
    let mut out = bu_sys::stdout();
    let mut status = 0;
    for (line, what) in wrong {
        let what = match what {
            address::Wrong::NoColon => {
                status = 70;
                "missing colon".to_string()
            }
            address::Wrong::NoValue(name) => {
                status = 70;
                format!("{}:... missing value for alias", self::shown(&name))
            }
            address::Wrong::Again(name) => {
                let name = self::shown(&name);
                format!("{name}... Warning: duplicate alias name {name}")
            }
        };
        writeln!(out, "{shown}: line {line}: {what}")?;
    }
    let longest = aliases.values().map(Vec::len).max().unwrap_or(0);
    let total: usize = aliases
        .iter()
        .map(|(name, value)| name.len() + value.len())
        .sum();
    let count = aliases.len();
    writeln!(
        out,
        "{shown}: {count} aliases, longest {longest} bytes, {total} bytes total"
    )?;
    Ok(status)
}

/// Whether nobody chose one of the two queues, and there are two.
fn has_two(set: &Options) -> bool {
    !set.chosen && set.queue.is_none() && Path::new(queue::SERVER).is_dir()
}

/// Run the queue, and that of the mail server as well when root does it. With -Q nothing is sent.
fn run_all(set: &Options, run: &Run) -> io::Result<()> {
    let work = |service: Service| match &set.hold {
        Some(reason) => service.hold(run, reason.as_deref()),
        None => service.run(run),
    };
    let done = work(Service::new(set)?);
    if !has_two(set) || bu_sys::user_ids().0 != 0 {
        return done;
    }
    // What is wrong with one of them does not keep the other waiting.
    let other = Service::server(set).and_then(work);
    if let (Err(e), Err(_)) = (&done, &other) {
        bu_sys::eprintln!("sendmail: {}", bu_diag::file_error(e));
    }
    other.and(done)
}

fn start(argv: Vec<OsString>) -> io::Result<u8> {
    let Some(set) = options::read(&argv)? else {
        return Ok(0);
    };
    if let Some(name) = &set.login {
        let settings = Settings::read(set.settings.as_deref())?;
        return logins::add(name, settings.people.as_deref());
    }
    if set.hold.is_some() && !matches!((set.mode, &set.run), (Mode::Deliver, Some(Run { every: None, .. }))) {
        return Err(usage("-Q needs -q, and what follows it, to name the messages".into()));
    }
    match set.mode {
        Mode::Aliases => count_aliases(set.aliases.as_deref()),
        Mode::Queue => {
            let service = Service::new(&set)?;
            if !has_two(&set) {
                return service.list(set.run.as_ref()).map(|()| 0);
            }
            bu_sys::println!("MSP Queue status...");
            service.list(set.run.as_ref())?;
            bu_sys::println!("MTA Queue status...");
            Service::server(&set)?.list(set.run.as_ref()).map(|()| 0)
        }
        Mode::Server(front) => daemon::run(&set, front),
        Mode::Talk => daemon::stand(&set),
        Mode::Nothing => Ok(0),
        Mode::Verify => Service::new(&set)?.verify(&set),
        Mode::Deliver => match &set.run {
            None => Service::new(&set)?.submit(set),
            Some(Run { every: None, .. }) => {
                Service::new(&set)?;
                set.run
                    .as_ref()
                    .map_or(Ok(()), |run| run_all(&set, run))
                    .map(|()| 0)
            }
            Some(run) => {
                Service::new(&set)?;
                if !run.here {
                    detach(&argv[1..])?;
                    return Ok(0);
                }
                loop {
                    // Read what may have changed since the last time.
                    if let Err(e) = run_all(&set, run) {
                        bu_sys::eprintln!("sendmail: {}", bu_diag::file_error(&e));
                    }
                    std::thread::sleep(run.every.unwrap_or(Duration::from_secs(60)));
                }
            }
        },
    }
}

/// Go on in the background, in a session of its own.
fn detach(args: &[OsString]) -> io::Result<()> {
    use std::process::Stdio;
    let mut again = bu_sys::again("sendmail")?;
    // It comes first, because what follows -- is a recipient.
    again
        .arg("-qf")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    bu_sys::launch::new_session(&mut again, false);
    again.spawn().map(drop)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::rights::begin();
    // Whoever makes a file here reads it again later, whatever umask(2) the caller has.
    let mask = bu_sys::replace_umask(0o077);
    bu_sys::replace_umask(mask & !0o700);
    // The mail goes its way, whether or not somebody reads what happens to it. A mailbox or
    // a queue file at the limit of the file size is an error of a write, and not the end.
    let ignored = bu_sys::signal::Sigaction::ignore();
    let ready = bu_sys::outlive_reader()
        .and_then(|()| bu_sys::signal::sigaction(bu_sys::signal::SIGXFSZ, Some(&ignored), None));
    let e = match ready.and_then(|()| start(argv.collect())) {
        Ok(status) => return ExitCode::from(status),
        Err(e) => e,
    };
    if let Some(Said { text, status }) = e.get_ref().and_then(|e| e.downcast_ref()) {
        bu_sys::println!("{text}");
        return ExitCode::from(*status);
    }
    bu_sys::eprintln!("sendmail: {}", bu_diag::file_error(&e));
    ExitCode::from(match e.kind() {
        io::ErrorKind::InvalidInput => 64,
        io::ErrorKind::Other => 69,
        _ => 75,
    })
}
