use super::cert::Judge;
use super::exchange::Secrets;
use super::hello::*;
use super::keylog::Diary;
use super::*;
use std::cell::Cell;
use std::ops::Range;
use std::path::PathBuf;
use std::{io::ErrorKind::WouldBlock, sync::Arc, time::Instant};

/// Certificates that the user trusts.
#[derive(Default)]
pub struct Authorities {
    named: Vec<Vec<u8>>,
    /// Directories whose files count too.
    more: Vec<PathBuf>,
}
impl Authorities {
    pub(super) fn new(named: Vec<Vec<u8>>) -> Self {
        let more = Vec::new();
        Self { named, more }
    }
    /// Read PEM or DER certificates. Those of servers count too, for themselves.
    /// None when the text holds none.
    pub fn read(text: &[u8]) -> Option<Self> {
        let mut roots = Vec::new();
        cert::import(text, false, &mut roots);
        (!roots.is_empty()).then(|| Self::new(roots))
    }
    /// The same, but without the certificates of servers.
    pub fn issuers(text: &[u8]) -> Option<Self> {
        let mut roots = Vec::new();
        cert::import(text, true, &mut roots);
        (!roots.is_empty()).then(|| Self::new(roots))
    }
    /// Read every certificate file in a directory, without the certificates of
    /// servers. A directory without an authority leaves no one to trust.
    pub fn directory(path: &std::path::Path) -> Self {
        let mut roots = Vec::new();
        cert::collect(path, true, &mut roots, |_| true);
        Self::new(roots)
    }
    /// The files of a directory whose names are hashes, as those that
    /// c_rehash(1ssl) makes: eight digits, a period, and a number. They are read
    /// once the other authorities do not vouch for a server.
    pub fn hashed(path: &std::path::Path) -> Self {
        Self {
            named: Vec::new(),
            more: vec![path.to_path_buf()],
        }
    }
    pub(super) fn named(&self) -> &[Vec<u8>] {
        &self.named
    }
    /// Trust the others too.
    pub fn join(&mut self, others: Self) {
        self.named.extend(others.named);
        self.more.extend(others.more);
    }
    /// Those that were read, and then, if they are not enough, all of them.
    pub(super) fn judge<T>(&self, judge: impl Fn(&[Vec<u8>]) -> Result<T, u8>) -> Result<T, u8> {
        let first = judge(&self.named);
        if first.is_ok() || self.more.is_empty() {
            return first;
        }
        let mut all = self.named.clone();
        for path in &self.more {
            cert::collect(path, false, &mut all, |name| {
                let hash = name.get(..9).is_some_and(|hash| {
                    let hex = |b: &u8| b.is_ascii_digit() || matches!(b, b'a'..=b'f');
                    hash[..8].iter().all(hex) && hash[8] == b'.'
                });
                hash && name.len() > 9 && name[9..].iter().all(u8::is_ascii_digit)
            });
        }
        judge(&all)
    }
}

/// Who may vouch for the server's name.
#[derive(Clone, Copy, Default)]
pub enum Trust<'a> {
    #[default]
    System,
    /// These authorities, in place of the system's.
    Only(&'a Authorities),
    /// The caller tells once the first message is on its way, as to read many
    /// authorities takes a while. It gets the number of bytes that went ahead of
    /// the handshake.
    Later(&'a dyn Fn(usize) -> io::Result<Grounds>),
    /// No one needs to. The server still proves that it has the key of the
    /// certificate it shows.
    Anyone,
    /// The caller looks at the certificates that the server shows, with its own first, and an
    /// error of it ends the handshake.
    Shown(&'a dyn Fn(&[Vec<u8>]) -> io::Result<()>),
    /// These, for a client that looks at all that is wrong before it sends
    /// anything, and may go on. The doubts go here, unless a session goes on,
    /// which shows no certificate. Only authorities vouch for a server then, and
    /// a certificate that is trusted as such does not vouch for itself. It has
    /// to be one for signatures, and SHA-224 is not enough for that of an
    /// authority.
    Noted(&'a Trust<'a>, &'a Cell<Doubts>),
}

/// What `Trust::Later` finds.
#[derive(Default)]
pub struct Grounds {
    /// No one needs to vouch for the server.
    pub anyone: bool,
    /// None is the system's.
    pub authorities: Option<Authorities>,
    /// As in the settings.
    pub revoked: Option<Revocations>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Version {
    /// The first two are weak, so they are only for a user who names them.
    Tls10,
    Tls11,
    Tls12,
    #[default]
    Tls13,
}
impl Version {
    /// The last byte of what stands for it on the wire. TLS 1.3 says that it is 1.2 there.
    pub(super) fn minor(self) -> u8 {
        match self {
            Self::Tls10 => 1,
            Self::Tls11 => 2,
            Self::Tls12 | Self::Tls13 => 3,
        }
    }
}

/// What a connection asks for and accepts.
#[derive(Clone, Copy)]
pub struct Settings<'a> {
    pub trust: Trust<'a>,
    /// The protocols to offer (RFC 7301), the preferred one first.
    pub protocols: &'a [&'a [u8]],
    /// Shown when the server asks for a certificate.
    pub identity: Option<&'a Identity>,
    pub oldest: Version,
    pub newest: Version,
    /// The suites, the groups, and the signature schemes to offer and to
    /// accept, as in `names`. An empty list is all of them.
    pub suites: &'a [u16],
    /// Without a list of suites, offer those with AES-CCM too.
    pub ccm: bool,
    pub groups: &'a [u16],
    pub schemes: &'a [u16],
    /// With TLS 1.2, go on only if the server binds the secret to the whole
    /// handshake (RFC 7627), or only if the HMAC of a CBC suite covers what is
    /// encrypted (RFC 7366).
    pub extended: bool,
    pub outside: bool,
    /// The groups that the first message already has a key for, if not the first.
    pub shares: &'a [u16],
    /// Take RSA keys and fields of 1024 bits, which are weak, and not from 2048 on.
    pub short: bool,
    /// What the authorities revoked. Then each of a chain has to have a list, or,
    /// with `Trust::Noted`, may not be in one.
    pub revoked: Option<&'a Revocations>,
    /// Leave it to the caller to refuse a certificate for another name, which
    /// `named` tells, so that it can say more about it.
    pub unnamed: bool,
    /// Do not tell the server which name it is asked for (RFC 6066 section 3).
    pub silent: bool,
    /// Ask for records with at most this much data, which is 512, 1024, 2048, or 4096 (RFC 6066
    /// section 4). A server need not grant it. The caller keeps to it for what it sends.
    pub fragment: Option<u16>,
    /// How many certificates may come between that of the server and its authority, for one
    /// that these settings trust.
    pub depth: Option<usize>,
    /// The time that it is at least, in seconds since 1970, for a host whose clock can be lost
    /// (RFC 8915 section 8.5). It is tried when a certificate is not valid yet by the clock, and
    /// never ends one. It is not for `Trust::System` of macOS, which has its own.
    pub since: i64,
    /// Ask for the status of the server's certificate, which `status` tells.
    pub status: bool,
    /// Take this up again if the server still knows it.
    pub session: Option<&'a Session>,
    /// Say that a ticket of TLS 1.2 is welcome too (RFC 5077), which lets a server that keeps
    /// nothing go on with a session.
    pub tickets: bool,
    /// What a session that allows it sends ahead of the handshake, where
    /// someone could send it once more (RFC 8446 section 8). The server need not
    /// take it, which `Client::early` tells.
    pub early: Option<&'a [u8]>,
    pub watch: Option<&'a Arc<dyn Watch>>,
    /// Where the secrets of the connection go, for whoever may read them.
    pub keys: Option<&'static KeyLog>,
    /// The name and the password for a login by SRP (RFC 5054), which only TLS 1.2
    /// has. It needs one of its suites. Some of these have no certificate of the
    /// server, which proves itself by the password alone. `Client::certificates`
    /// is empty then.
    pub login: Option<Login<'a>>,
}
pub type Login<'a> = (&'a [u8], &'a [u8]);
impl Settings<'_> {
    /// The number that stands for the size of `fragment`.
    pub(super) fn fragment(&self) -> Option<u8> {
        let sizes = [512, 1024, 2048, 4096];
        let at = sizes.iter().position(|size| Some(*size) == self.fragment)?;
        Some(at as u8 + 1)
    }
    /// The suites of TLS up to 1.2 to offer.
    pub(super) fn older(&self) -> impl Iterator<Item = &'static Suite> + '_ {
        let older = OLDER.iter().filter(|_| self.oldest <= Version::Tls12);
        let newest = self.newest.min(Version::Tls12);
        older.filter(move |suite| {
            let login = matches!(suite.by, By::Password | By::PasswordRsa);
            let fits = self.takes(suite.id) && (self.login.is_some() || !login);
            fits && suite.under(newest).is_some()
        })
    }
    /// Whether a server can choose a suite with this number.
    pub(super) fn takes(&self, id: u16) -> bool {
        match self.suites.is_empty() {
            true => names::common(id, self.ccm),
            false => self.suites.contains(&id),
        }
    }
}
impl Default for Settings<'_> {
    fn default() -> Self {
        Self {
            trust: Trust::System,
            protocols: &[],
            identity: None,
            oldest: Version::Tls12,
            newest: Version::Tls13,
            suites: &[],
            ccm: false,
            groups: &[],
            schemes: &[],
            extended: false,
            outside: false,
            shares: &[],
            short: false,
            revoked: None,
            unnamed: false,
            silent: false,
            fragment: None,
            depth: None,
            since: i64::MIN,
            status: false,
            session: None,
            tickets: false,
            early: None,
            watch: None,
            keys: None,
            login: None,
        }
    }
}

/// Who may vouch for the server, once the caller told.
pub(super) struct Jury<'a> {
    who: Who<'a>,
    revoked: Option<Revocations>,
    lists: Option<&'a Revocations>,
    doubt: Option<&'a Cell<Doubts>>,
}
enum Who<'a> {
    Anyone,
    Caller(&'a dyn Fn(&[Vec<u8>]) -> io::Result<()>),
    /// macOS answers for itself, and elsewhere files name the authorities.
    #[cfg(target_os = "macos")]
    System,
    Named(&'a Authorities),
    Found(Authorities),
}
impl<'a> Jury<'a> {
    /// `ahead` is how many bytes went out before the handshake.
    pub(super) fn call(settings: &Settings<'a>, ahead: usize) -> io::Result<Self> {
        let (trust, doubt) = match settings.trust {
            Trust::Noted(trust, doubt) => (*trust, Some(doubt)),
            trust => (trust, None),
        };
        let mut revoked = None;
        let who = match trust {
            Trust::Later(find) => {
                let grounds = find(ahead)?;
                revoked = grounds.revoked;
                match grounds.authorities {
                    _ if grounds.anyone => Who::Anyone,
                    Some(own) => Who::Found(own),
                    None => Self::system(doubt.is_some())?,
                }
            }
            Trust::System => Self::system(doubt.is_some())?,
            Trust::Only(named) => Who::Named(named),
            Trust::Anyone => Who::Anyone,
            Trust::Shown(look) => Who::Caller(look),
            Trust::Noted(..) => return Err(io::Error::other("one trust inside another")),
        };
        Ok(Self {
            who,
            revoked,
            lists: settings.revoked,
            doubt,
        })
    }
    #[cfg(target_os = "macos")]
    fn system(_: bool) -> io::Result<Who<'a>> {
        Ok(Who::System)
    }
    /// Without a store no one vouches for the server, which is only worth a note
    /// to a client that goes on.
    #[cfg(not(target_os = "macos"))]
    fn system(goes_on: bool) -> io::Result<Who<'a>> {
        let found = cert::anchors();
        Ok(Who::Found(Authorities::new(match goes_on {
            true => found.unwrap_or_default(),
            false => found?,
        })))
    }
    /// Check that someone vouches for the certificate of the server, and return
    /// the certificates from there up to that one. `signs` tells whether the
    /// server has to sign with its key.
    pub(super) fn trusted(
        &self,
        chain: &[Vec<u8>],
        host: &[u8],
        settings: &Settings,
        signs: bool,
    ) -> io::Result<Vec<Vec<u8>>> {
        let revoked = self.revoked.as_ref().or(self.lists);
        let judge = match &self.who {
            Who::Anyone => Judge::Anyone,
            Who::Caller(look) => {
                look(chain)?;
                Judge::Anyone
            }
            #[cfg(target_os = "macos")]
            Who::System => Judge::System(revoked),
            Who::Named(own) => Judge::Roots(own, revoked),
            Who::Found(own) => Judge::Roots(own, revoked),
        };
        let judge = match self.doubt {
            Some(doubt) => Judge::Noted(&judge, doubt),
            None => judge,
        };
        cert::trusted(chain, host, settings, signs, judge)
    }
}

/// Blocking transport. A truncated stream is an error, including EOF
/// without an authenticated close_notify. Each direction has its own keys.
pub struct Client<S: Read + Write> {
    stream: S,
    tx: Traffic,
    rx: Traffic,
    met: Met,
    /// The bytes that went ahead of the handshake, and those that the server took.
    ahead: usize,
    early: usize,
    watch: Option<Arc<dyn Watch>>,
    /// What arrived, from the start of the next record on.
    raw: Vec<u8>,
    next: Range<usize>,
    /// Where the data of the record before that waits, decrypted in its place.
    plain: Range<usize>,
    post: Vec<u8>,
    closed: bool,
    finished: bool,
    failed: bool,
}
/// The most records in a row that can carry no data.
const IDLE: usize = 1000;
/// Room for what arrives, which holds a few of the largest records.
const ROOM: usize = 4 * (5 + 18432);
/// When a record this large has not all arrived, others may well follow it, so
/// they are read too. After a small one the stream can end up with someone else.
const LARGE: usize = 4096;

/// What the handshake told.
impl<S: Read + Write> std::ops::Deref for Client<S> {
    type Target = Met;
    fn deref(&self) -> &Met {
        &self.met
    }
}

impl<S: Read + Write> Client<S> {
    pub fn connect(stream: S, host: &[u8], settings: &Settings) -> io::Result<Self> {
        wait::now(Self::begin(stream, host, settings))
    }
    /// The same for a stream that does not block. Whenever more has to come first, the future
    /// is pending, and it wakes nobody: poll it again once there is something to read. All that
    /// goes out is written at once, so the stream has to take it even if it cannot send it yet.
    pub async fn begin(stream: S, host: &[u8], settings: &Settings<'_>) -> io::Result<Self> {
        Self::start(stream, host, settings, None).await
    }
    pub(super) async fn start(
        mut stream: S,
        host: &[u8],
        settings: &Settings<'_>,
        link: Option<dtls::Link>,
    ) -> io::Result<Self> {
        let mut hs = Handshake {
            version: settings.newest,
            watch: settings.watch.cloned(),
            link,
            ..Handshake::default()
        };
        let agreed = Self::agree(&mut stream, &mut hs, host, settings).await;
        let agreed = agreed.inspect_err(|error| {
            if let Some(code) = Fault::answer(error) {
                let _ = hs.refuse(&mut stream, code);
            }
        })?;
        let mut client = Self::new(stream, agreed.tx, agreed.rx, agreed.met);
        client.ahead = hs.ahead;
        client.early = agreed.early;
        client.watch = settings.watch.cloned();
        Ok(client)
    }
    async fn agree(
        stream: &mut S,
        hs: &mut Handshake,
        host: &[u8],
        settings: &Settings<'_>,
    ) -> io::Result<older::Agreed> {
        let groups = exchange::offered(settings);
        let schemes = schemes(settings);
        // Without one, TLS 1.2 still has the exchanges that need no curve.
        if groups.is_empty() && settings.newest == Version::Tls13 {
            return Err(Fault::NoGroup.into());
        }
        // TLS before 1.2 has no names for them.
        if schemes.is_empty() && settings.newest >= Version::Tls12 {
            return Err(Fault::NoScheme.into());
        }
        let modern = settings.newest == Version::Tls13;
        let older = settings.oldest <= Version::Tls12;
        let kept = settings.session.filter(|kept| {
            let same = |suite: &Suite| suite.bits == kept.suite.bits;
            let mut own = MODERN.iter().filter(|suite| settings.takes(suite.id));
            kept.fresh()
                && match kept.version {
                    Version::Tls13 => modern && own.any(same),
                    own => {
                        let fits = settings.oldest <= own && own <= settings.newest;
                        fits && settings.takes(kept.suite.id)
                    }
                }
        });
        let ticket = kept.filter(|kept| kept.version == Version::Tls13);
        let data = settings.early.unwrap_or_default();
        // Early data goes with the suite of the ticket, and counts only while
        // the server settles on the same protocol (section 4.2.10).
        let ahead = ticket.map_or(0, |ticket| {
            let fits = ticket.protocol.as_ref().is_none_or(|own| {
                let mut offered = settings.protocols.iter();
                offered.any(|other| other == own)
            });
            let fits = fits && settings.takes(ticket.suite.id);
            if fits {
                ticket.early.min(data.len())
            } else {
                0
            }
        });
        let mut secrets = Secrets::default();
        if modern {
            // The server of a ticket has shown which group it takes. A share for
            // another one can cost a second ClientHello. A list of the caller says
            // which shares there are.
            let known = ticket.filter(|_| settings.groups.is_empty());
            let known = known.map(|ticket| ticket.group);
            secrets = match known.filter(|group| groups.contains(group)) {
                Some(group) => Secrets::new(&[group]),
                None => Secrets::new(&exchange::shared(settings, &groups)),
            }?;
        }
        let offer = Offer {
            host,
            protocols: settings.protocols,
            modern,
            older,
            settings,
            groups: &groups,
            schemes: &schemes,
            session: match kept {
                Some(kept) if kept.version < Version::Tls13 => kept.name.clone(),
                _ if modern => random::<32>()?.to_vec(),
                _ => Vec::new(),
            },
            parameters: None,
            ticket: ticket.map(|ticket| (ticket, ahead > 0)),
        };
        let own_random = random()?;
        let diary = Diary::new(settings, &own_random);
        hs.log = offer.message(&secrets, &own_random)?;
        let mut early = None;
        if let Some(ticket) = ticket.filter(|_| ahead > 0) {
            let bits = ticket.suite.bits;
            let secret = session::early(bits, &ticket.secret);
            let secret = derive(bits, &secret, b"c e traffic", &hs.log);
            diary.add("CLIENT_EARLY_TRAFFIC_SECRET", &secret);
            let mut keys = Traffic::new(ticket.suite, secret);
            let mut out = Vec::new();
            hs.say(&mut out, 1, &hs.log)?;
            hs.change(&mut out)?;
            for part in data[..ahead].chunks(16384) {
                keys.send(&mut out, 23, part)?;
            }
            stream.write_all(&out)?;
            stream.flush()?;
            early = Some(keys);
            hs.ahead = ahead;
        } else {
            hs.say(stream, 1, &hs.log)?;
        }
        let jury = Jury::call(settings, hs.ahead)?;
        let mut hello = hs.next(stream, None, 2).await?;
        let reply = Reply::parse(&hello[4..])?;
        if !settings.takes(reply.suite) {
            return Err(invalid("the server chose a suite that was not offered"));
        }
        if !reply.modern() {
            if !offer.older {
                return Err(invalid("the server has no TLS 1.3"));
            }
            if reply.version < settings.oldest {
                return Err(Fault::Version.into());
            }
            ensure(reply.version <= settings.newest)?;
            // RFC 8446 section 4.1.3: a server with TLS 1.3, or with 1.2, says so
            // here, so no one in between can take the newer version away.
            let mark = &reply.random[24..];
            let newer = reply.version < Version::Tls12 && settings.newest >= Version::Tls12;
            if offer.modern && mark == b"DOWNGRD\x01"
                || (offer.modern || newer) && mark == b"DOWNGRD\x00"
            {
                return Err(invalid("someone lowered the TLS version"));
            }
            let raw = hello.clone();
            hs.log.extend(raw);
            // Without a login, a suite that needs one proves nothing.
            ensure(settings.older().any(|suite| suite.id == reply.suite))?;
            let both = (&reply, &own_random);
            return older::handshake(stream, hs, both, &groups, host, settings, &jury).await;
        }
        ensure(offer.modern && hs.pending.is_empty())?;
        let mut ticket = ticket;
        let mut promised = None;
        if reply.retries() {
            let retry = retry_request(&reply, &offer.session)?;
            ticket = ticket.filter(|ticket| ticket.suite.bits == retry.suite.bits);
            if let Some(group) = retry.group {
                // Section 4.2.8: one that was offered, and had no share.
                ensure(groups.contains(&group) && !secrets.has(group))?;
                secrets.add(group)?;
                secrets.only(group);
            }
            let again = hello_again(&hs.log, &hello, &retry, &secrets, ticket)?;
            // Both go out at once: some servers hold their answer back until the
            // system acknowledges what they said to a first small part.
            let mut out = Vec::new();
            if early.take().is_none() {
                hs.change(&mut out)?;
            }
            hs.say(&mut out, 3, &again)?;
            stream.write_all(&out)?;
            stream.flush()?;
            hs.log = retried(retry.suite.bits, &hs.log, &hello, &again);
            promised = Some(retry.suite);
            hello = hs.next(stream, None, 2).await?;
            ensure(hs.pending.is_empty())?;
        }
        let reply = Reply::parse(&hello[4..])?;
        let (suite, group, key, resumed) = server_hello(&reply, &offer.session, ticket)?;
        let ticket = ticket.filter(|_| resumed);
        // Only a group with a share can be the one.
        ensure(match promised {
            Some(kept) => kept == suite,
            None => settings.takes(suite.id),
        })?;
        let shared = secrets.shared(group, key)?;
        hs.log.extend(&hello);
        let secret = ticket.map(|ticket| &ticket.secret[..]);
        let mut keys = Schedule::new(suite, secret, &shared, &hs.log);
        diary.handshake(&keys);
        keys.client.watch.clone_from(&hs.watch);
        keys.server.watch.clone_from(&hs.watch);

        let offered = settings.protocols;
        let fragment = settings.fragment();
        let (protocol, taken) = Self::extensions(stream, hs, &mut keys, offered, fragment).await?;
        // A server takes early data only with the ticket that goes with it.
        let sound = ticket.is_some_and(|t| t.suite == suite && t.protocol == protocol);
        ensure(!taken || early.is_some() && sound)?;
        let mut requested = None;
        let (Shown { chain, status }, scheme, path) = if let Some(ticket) = ticket {
            let shown = Shown {
                chain: ticket.chain.clone(),
                status: None,
            };
            (shown, None, Vec::new())
        } else {
            let server = &mut keys.server;
            Self::certified(stream, hs, server, &mut requested, host, settings, &jury).await?
        };
        let finished = hs.next(stream, Some(&mut keys.server), 20).await?;
        ensure(hs.pending.is_empty() && ct_eq(&finished[4..], &keys.server.finished(&hs.log)))?;
        hs.log.extend(finished);
        let (tx, rx) = keys.application(&hs.log);
        diary.application(&keys, &tx, &rx, &hs.log);
        let exporter = Some(Exporter::new(&keys, &hs.log));

        let mut out = Vec::new();
        if promised.is_none() && early.is_none() {
            hs.change(&mut out)?;
        }
        if let Some(keys) = early.as_mut().filter(|_| taken) {
            let end = message(5, &[]);
            keys.watch.clone_from(&hs.watch);
            keys.say(&mut out, &end)?;
            hs.log.extend(end);
        }
        for own in answers(
            &mut hs.log,
            requested.as_ref(),
            settings.identity,
            &keys.client,
        )? {
            keys.client.say(&mut out, &own)?;
        }
        stream.write_all(&out)?;
        stream.flush()?;
        let session = Session {
            version: Version::Tls13,
            suite,
            group,
            secret: keys.resumption(&hs.log),
            name: Vec::new(),
            ticket: Vec::new(),
            mask: 0,
            life: Default::default(),
            since: Instant::now(),
            past: Default::default(),
            early: 0,
            extended: true,
            protocol,
            chain,
        };
        Ok(older::Agreed {
            tx,
            rx,
            met: Met {
                session,
                resumed,
                status,
                scheme,
                path,
                asked: requested,
                field: 0,
                short: settings.short,
                exporter,
            },
            early: if taken { ahead } else { 0 },
        })
    }
    /// Read the server's certificates and its proof that they are its own, and
    /// tell the scheme of that, and the certificates up to an authority.
    async fn certified(
        stream: &mut S,
        hs: &mut Handshake,
        keys: &mut Traffic,
        requested: &mut Option<Asked>,
        host: &[u8],
        settings: &Settings<'_>,
        jury: &Jury<'_>,
    ) -> io::Result<(Shown, Option<u16>, Vec<Vec<u8>>)> {
        let mut certs = hs.next_one_of(stream, Some(keys), &[11, 13]).await?;
        if certs[0] == 13 {
            *requested = Some(request(&certs[4..])?);
            hs.log.extend(certs);
            certs = hs.next(stream, Some(keys), 11).await?;
        }
        let shown = Shown::modern(&certs[4..], settings.status)?;
        let path = jury.trusted(&shown.chain, host, settings, true)?;
        hs.log.extend(certs);
        let verify = hs.next(stream, Some(keys), 15).await?;
        let past = (keys.suite.bits, &hs.log[..]);
        let scheme = proven(&verify[4..], &shown.chain, settings, past)?;
        hs.log.extend(&verify);
        Ok((shown, Some(scheme), path))
    }
    pub(super) fn new(stream: S, tx: Traffic, rx: Traffic, met: Met) -> Self {
        Self {
            stream,
            tx,
            rx,
            met,
            ahead: 0,
            early: 0,
            watch: None,
            raw: vec![0; ROOM],
            next: 0..0,
            plain: 0..0,
            post: Vec::new(),
            closed: false,
            finished: false,
            failed: false,
        }
    }
    /// Read EncryptedExtensions, and return the protocol it chose, and whether
    /// the server took the early data.
    async fn extensions(
        stream: &mut S,
        hs: &mut Handshake,
        keys: &mut Schedule,
        offered: &[&[u8]],
        fragment: Option<u8>,
    ) -> io::Result<(Option<Vec<u8>>, bool)> {
        let ee = hs.next(stream, Some(&mut keys.server), 8).await?;
        let mut body = &ee[4..];
        let mut ext = vector(&mut body, 2)?;
        ensure(body.is_empty())?;
        let mut seen = Vec::new();
        let mut protocol = None;
        while !ext.is_empty() {
            let kind = number(&mut ext, 2)?;
            let mut value = vector(&mut ext, 2)?;
            ensure(!seen.contains(&kind))?;
            seen.push(kind);
            match kind {
                0 if value.is_empty() => {}
                1 if fragment.is_some_and(|own| value == [own]) => {}
                10 => {
                    codes(&mut value)?;
                    ensure(value.is_empty())?;
                }
                16 => protocol = Some(chosen(value, offered)?),
                42 if value.is_empty() => {}
                _ => return Err(invalid("unexpected encrypted extension")),
            }
        }
        hs.log.extend(&ee);
        Ok((protocol, seen.contains(&42)))
    }
    /// Tell the watch of the session of TLS up to 1.2 that began here, once the caller
    /// accepts the server. Its next connection does not have the status of the
    /// certificate to look at, so a session that the caller refused must not go
    /// on. The tickets of TLS 1.3 only come as the caller reads.
    pub fn keep(&self) {
        let new = !self.resumed && !self.session.name.is_empty();
        if let Some(watch) = &self.watch {
            if new && self.session.version < Version::Tls13 {
                watch.session(self.session.clone());
            }
        }
    }
    /// How many bytes went ahead of the handshake. That is none with a session
    /// that got too old.
    pub fn ahead(&self) -> usize {
        self.ahead
    }
    /// How many bytes the server took ahead of the handshake. The others are
    /// still to be sent.
    pub fn early(&self) -> usize {
        self.early
    }
    /// Say that no more data follows, and go on with reading (RFC 8446 section 6.1). Nothing can
    /// be written after this.
    pub fn finish(&mut self) -> io::Result<()> {
        if self.finished || self.failed {
            return Ok(());
        }
        self.finished = true;
        self.tx.send(&mut self.stream, 21, &[1, 0])
    }
    /// End TLS and leave the stream to the caller, which goes on in the clear.
    /// With `first` this side says so before the server does.
    pub fn end(&mut self, first: bool) -> io::Result<()> {
        ensure(!self.failed && !self.buffered())?;
        if first {
            self.failed = true;
            self.tx.send(&mut self.stream, 21, &[1, 0])?;
            self.stream.flush()?;
            self.failed = false;
        }
        while !self.closed {
            ensure(self.read(&mut [0])? == 0)?;
        }
        // Nothing more goes out through TLS, not even an end.
        self.failed = true;
        // The caller could not get at this.
        ensure(self.next.is_empty())
    }
    /// Whether decrypted data waits to be read.
    pub fn buffered(&self) -> bool {
        !self.plain.is_empty()
    }
    /// Whether something came that the stream does not tell of any more: data that nobody read, a
    /// part of a record, or the end.
    pub fn holds(&self) -> bool {
        self.buffered() || self.closed || !self.next.is_empty()
    }
    pub fn get_ref(&self) -> &S {
        &self.stream
    }
    pub fn get_mut(&mut self) -> &mut S {
        &mut self.stream
    }
    /// Whether nothing waits that a next request would take for its reply:
    /// no data, no part of a record, and no end. The stream must not block
    /// now, and what else came, such as a session ticket, is handled.
    pub fn quiet(&mut self) -> bool {
        let waits = self.read(&mut [0]).is_err_and(|e| e.kind() == WouldBlock);
        waits && self.next.is_empty()
    }
    /// Put data behind that which is in `out`, up to so many bytes. As with `read`, none is the
    /// end.
    pub fn pull(&mut self, out: &mut Vec<u8>, most: usize) -> io::Result<usize> {
        if most > 0 {
            self.wait()?;
        }
        let size = most.min(self.plain.len());
        out.extend(&self.raw[self.plain.start..][..size]);
        self.plain.start += size;
        Ok(size)
    }
    /// Read until there is data, or the end.
    fn wait(&mut self) -> io::Result<()> {
        ensure(!self.failed)?;
        let mut idle = 0;
        while !self.closed && !self.buffered() {
            idle += 1;
            ensure(idle <= IDLE)?;
            let arrived = self.arrive();
            // A pause does no harm, as the part that arrived is kept.
            self.failed = !arrived.as_ref().is_err_and(|e| e.kind() == WouldBlock);
            arrived?;
            self.refill()?;
            self.failed = false;
        }
        Ok(())
    }
    /// Read up to the end of the next record. After WouldBlock, another call
    /// goes on from there.
    fn arrive(&mut self) -> io::Result<()> {
        loop {
            let size = match self.raw[self.next.clone()] {
                [a, b, c, high, low, ..] => {
                    // Nothing waits for the rest of a record that is no good.
                    ensure(self.rx.fits(&[a, b, c, high, low]))?;
                    5 + usize::from(u16::from_be_bytes([high, low]))
                }
                _ => 5,
            };
            let Some(left) = size.checked_sub(self.next.len()).filter(|n| *n > 0) else {
                return Ok(());
            };
            if self.next.start + size > ROOM {
                self.raw.copy_within(self.next.clone(), 0);
                self.next = 0..self.next.len();
            }
            let end = self.next.end;
            let most = if left < LARGE { left } else { ROOM - end };
            match self.stream.read(&mut self.raw[end..end + most]) {
                Ok(0) => return Err(Fault::Cut.into()),
                Ok(n) => self.next.end += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
    /// Take the record that arrived.
    fn refill(&mut self) -> io::Result<()> {
        let (header, rest) = self.raw[self.next.clone()]
            .split_first_chunk_mut::<5>()
            .ok_or(Fault::Cut)?;
        let size = usize::from(u16::from_be_bytes([header[3], header[4]]));
        self.rx.tell(false, Piece::Header, header);
        let start = self.next.start + 5;
        self.next.start = start + size;
        let (kind, own) = self.rx.opened(*header, &mut rest[..size])?;
        let own = start + own.start..start + own.end;
        let data = &self.raw[own.clone()];
        if kind == 21 {
            self.rx.tell(false, Piece::Alert, data);
        }
        match kind {
            22 if !data.is_empty() => {
                self.post.extend(data);
                while let Some(n) = complete(&self.post)? {
                    self.rx.tell(false, Piece::Message, &self.post[..n]);
                    let session = &self.met.session;
                    match (session.version, self.post[0]) {
                        (Version::Tls13, 4) => {
                            let bits = session.suite.bits;
                            let secret = &session.secret;
                            let make =
                                |nonce: &[u8]| label(bits, secret, b"resumption", nonce, bits / 8);
                            let body = &self.post[4..n];
                            let ticket = Session::ticket(body, make, session)?;
                            if let (Some(ticket), Some(watch)) = (ticket, &self.watch) {
                                watch.session(ticket);
                            }
                        }
                        (Version::Tls13, 24)
                            if n == self.post.len() && n == 5 && self.post[4] <= 1 =>
                        {
                            self.rx.update();
                            if self.post[4] == 1 {
                                self.update()?;
                            }
                        }
                        (Version::Tls13, _) => {
                            return Err(invalid("unexpected post-handshake message"));
                        }
                        // HelloRequest. This client declines to renegotiate
                        // (RFC 5246 section 7.2.2).
                        (_, 0) if n == 4 => {
                            self.tx.send(&mut self.stream, 21, &[1, 100])?;
                        }
                        _ => return Err(invalid("unexpected post-handshake message")),
                    }
                    self.post.drain(..n);
                }
            }
            23 if self.post.is_empty() => self.plain = own,
            21 if self.post.is_empty() => match data[..] {
                [1 | 2, 0] => self.closed = true,
                // user_canceled, which a close follows, and up to TLS 1.2 any
                // other warning.
                [1, 90] => {}
                [1, _] if self.session.version < Version::Tls13 => {}
                _ => return Err(alert(data)),
            },
            _ => return Err(invalid("unexpected TLS record")),
        }
        Ok(())
    }
    /// A server that hangs up may have said why, which tells more than an error
    /// of the stream.
    fn reason(&mut self, error: io::Error) -> io::Error {
        if matches!(error.kind(), WouldBlock | io::ErrorKind::TimedOut) {
            return error;
        }
        for _ in 0..IDLE {
            match self.arrive().and_then(|()| self.refill()) {
                Ok(()) if !self.closed => {}
                Err(own) if matches!(Fault::of(&own), Some(Fault::Alert(_))) => return own,
                _ => break,
            }
        }
        error
    }
    /// Tell the server that new keys follow, and change to them.
    fn update(&mut self) -> io::Result<()> {
        self.tx.say(&mut self.stream, &message(24, &[0]))?;
        self.tx.update();
        Ok(())
    }
}

impl<S: Read + Write> Drop for Client<S> {
    /// Say that no more data follows, so the server can tell this end from a
    /// connection that someone cut (RFC 8446 section 6.1).
    fn drop(&mut self) {
        if self.failed || self.finished {
            return;
        }
        let watch = self.tx.watch.take();
        if let Some(watch) = &watch {
            watch.farewell(true);
        }
        let _ = self.tx.send(&mut self.stream, 21, &[1, 0]);
        if let Some(watch) = &watch {
            watch.farewell(false);
        }
    }
}

/// Check the body of a server's CertificateVerify, which signs the messages
/// before it, and tell its scheme. `past` is the bits of the hash and those
/// messages.
pub(super) fn proven(
    mut body: &[u8],
    chain: &[Vec<u8>],
    settings: &Settings,
    past: (usize, &[u8]),
) -> io::Result<u16> {
    let scheme = number(&mut body, 2)? as u16;
    ensure(schemes(settings).contains(&scheme))?;
    let signature = vector(&mut body, 2)?;
    ensure(body.is_empty())?;
    let proof = cert::Proof {
        modern: true,
        scheme,
        message: &signed("server", past.0, past.1),
        signature,
    };
    cert::proven(chain, &proof)?;
    Ok(scheme)
}
/// Add the client's last messages to the log, and return them: the certificate
/// that the server asked for, if it did, and Finished.
pub(super) fn answers(
    log: &mut Vec<u8>,
    requested: Option<&Asked>,
    identity: Option<&Identity>,
    keys: &Traffic,
) -> io::Result<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    let mut add = |log: &mut Vec<u8>, own: Vec<u8>| {
        log.extend(&own);
        out.push(own);
    };
    if let Some(asked) = requested {
        let signer = identity.and_then(|own| Some((own, own.scheme(&asked.schemes, true)?)));
        let list = signer.map(|(own, _)| &own.chain[..]).unwrap_or_default();
        let list: Vec<u8> = list
            .iter()
            .flat_map(|der| [sized(3, der), vec![0, 0]].concat())
            .collect();
        add(log, message(11, &[vec![0], sized(3, &list)].concat()));
        if let Some((own, scheme)) = signer {
            let signature = own.sign(scheme, &signed("client", keys.suite.bits, log))?;
            add(log, message(15, &extension(scheme, &signature)));
        }
    }
    let end = message(20, &keys.finished(log));
    add(log, end);
    Ok(out)
}

/// What a server says when it asks for a certificate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    /// The kinds of certificates by their numbers in RFC 5246 section 7.4.4, before TLS 1.3.
    pub kinds: Vec<u8>,
    /// The signature schemes, two bytes for each.
    pub schemes: Vec<u8>,
    /// The names of the authorities that it takes, in DER.
    pub names: Vec<Vec<u8>>,
}
/// The names of a list of authorities.
pub(crate) fn authorities(mut list: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    let mut names = Vec::new();
    while !list.is_empty() {
        names.push(vector(&mut list, 2)?.to_vec());
    }
    Ok(names)
}
/// A TLS 1.3 CertificateRequest, which has an empty context here (RFC 8446 sections 4.3.2 and
/// 4.2.4).
pub(super) fn request(mut body: &[u8]) -> io::Result<Asked> {
    ensure(vector(&mut body, 1)?.is_empty())?;
    let mut extensions = vector(&mut body, 2)?;
    ensure(body.is_empty())?;
    let mut schemes = None;
    let mut names = Vec::new();
    while !extensions.is_empty() {
        let kind = number(&mut extensions, 2)?;
        let mut data = vector(&mut extensions, 2)?;
        if kind == 13 {
            let list = codes(&mut data)?;
            ensure(schemes.is_none() && data.is_empty())?;
            schemes = Some(list.to_vec());
        }
        if kind == 47 {
            names = authorities(vector(&mut data, 2)?)?;
        }
    }
    let schemes =
        schemes.ok_or_else(|| invalid("a certificate request without signature schemes"))?;
    Ok(Asked {
        kinds: Vec::new(),
        schemes,
        names,
    })
}

impl<S: Read + Write> Read for Client<S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        ensure(!self.failed)?;
        if !out.is_empty() {
            self.wait()?;
        }
        let size = out.len().min(self.plain.len());
        out[..size].copy_from_slice(&self.raw[self.plain.start..][..size]);
        self.plain.start += size;
        Ok(size)
    }
}
impl<S: Read + Write> Write for Client<S> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        // The end of what the server says ends only that way with TLS 1.3 (section 6.1).
        let ended = self.closed && self.session.version < Version::Tls13;
        ensure(!self.failed && !ended && !self.finished)?;
        let n = data.len().min(16384);
        if n > 0 {
            self.failed = true;
            if self.tx.worn() && self.session.version == Version::Tls13 {
                self.update()?;
            }
            let sent = self.tx.send(&mut self.stream, 23, &data[..n]);
            sent.map_err(|error| self.reason(error))?;
            self.failed = false;
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
