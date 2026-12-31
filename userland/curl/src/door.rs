//! Logins at a server or at an HTTP proxy: which way to log in comes first,
//! and the ways that take several requests over one connection.
use super::{options::Options, split, ticket::Entry, trace, Result, BAD};
use bu_http::{
    auth::{self, Auth, Gate, Login},
    url::Url,
    Response,
};
use bu_ntlm::{Challenge, Wrong};
use std::time::{Instant, SystemTime};

/// A way to log in, the best one first. Of those that the options allow and
/// that the server offers, the best one counts.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Way {
    Negotiate,
    Bearer,
    Digest,
    Ntlm,
    Basic,
}
const WAYS: [(Way, &str, &str); 4] = [
    (Way::Negotiate, "negotiate", "proxy-negotiate"),
    (Way::Digest, "digest", "proxy-digest"),
    (Way::Ntlm, "ntlm", "proxy-ntlm"),
    (Way::Basic, "basic", "proxy-basic"),
];

/// The ways that the options allow.
#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Ways(Vec<Way>);
impl Ways {
    /// Every option for a server adds a way.
    pub(crate) fn server(opts: &Options) -> Self {
        let any = opts.has("anyauth");
        let own = WAYS.iter().filter(|(_, name, _)| {
            if any {
                !opts.lacks(name)
            } else {
                opts.has(name)
            }
        });
        let mut own: Vec<_> = own.map(|(way, ..)| *way).collect();
        if opts.has("oauth2-bearer") {
            let at = usize::from(own.first() == Some(&Way::Negotiate));
            own.insert(at, Way::Bearer);
        }
        Self::or_basic(own)
    }
    /// For a proxy, one option counts, whatever their order.
    pub(crate) fn proxy(opts: &Options) -> Self {
        if opts.has("proxy-anyauth") {
            return Self(WAYS.iter().map(|(way, ..)| *way).collect());
        }
        let all = [Way::Negotiate, Way::Ntlm, Way::Digest];
        let own = all.into_iter().find(|way| {
            let known = WAYS.iter().find(|(own, ..)| own == way);
            known.is_some_and(|(.., name)| opts.has(name))
        });
        Self::or_basic(own.into_iter().collect())
    }
    fn or_basic(ways: Vec<Way>) -> Self {
        Self(if ways.is_empty() {
            vec![Way::Basic]
        } else {
            ways
        })
    }
    pub(crate) fn has(&self, way: Way) -> bool {
        self.0.contains(&way)
    }
    /// The only way, which needs no question from the server.
    pub(crate) fn only(&self) -> Option<Way> {
        match self.0[..] {
            [way] => Some(way),
            _ => None,
        }
    }
}

/// The last message of NTLM.
pub(crate) fn answer(challenge: &Challenge, who: &bu_ntlm::Login) -> Result<Vec<u8>> {
    let mut own = [0; 8];
    if bu_sys::random_bytes(&mut own).ok() != Some(own.len()) {
        return Err(BAD);
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let time = bu_ntlm::time(now.map_or(0, |now| now.as_secs()));
    let proof = bu_ntlm::prove(challenge, who, own, time);
    let text = bu_ntlm::authenticate(challenge, who, &proof, b"WORKSTATION");
    // The reference makes its answer in this much memory, and fails when
    // there is more to say.
    const MOST: usize = 1024;
    const HEAD: usize = 64;
    if HEAD + proof.lm.len() + proof.nt.len() > MOST {
        return Err((27, "Out of memory"));
    }
    if text.len() >= MOST {
        return Err((27, "user + domain + hostname too big"));
    }
    Ok(text)
}

/// How far NTLM is on one connection, which it logs in as a whole.
#[derive(Default)]
enum Step {
    #[default]
    Fresh,
    /// The server asked for NTLM without a challenge.
    Asked,
    Challenged(Challenge),
    Answered,
    /// The connection knows the user.
    Known,
}
#[derive(Default)]
pub(crate) struct Handshake(Step, Vec<u8>);
impl Handshake {
    /// One on a connection that has this binding, which is empty without TLS.
    pub(crate) fn over(binding: Vec<u8>) -> Self {
        Self(Step::Fresh, binding)
    }
    /// Go on over another connection, which has this binding.
    pub(crate) fn bind(&mut self, binding: Vec<u8>) {
        self.1 = binding;
    }
    /// The message for the next request, or None once the connection knows
    /// the user.
    fn message(&mut self, login: &Login) -> Result<Option<Vec<u8>>> {
        let who = bu_ntlm::Login::new(&login.user, &login.password);
        let Step::Challenged(challenge) = &self.0 else {
            let known = matches!(self.0, Step::Known | Step::Answered);
            return Ok((!known).then(|| bu_ntlm::negotiate(&who)));
        };
        let text = answer(challenge, &who)?;
        self.0 = Step::Answered;
        Ok(Some(text))
    }
    /// Whether the connection took part in one.
    pub(crate) fn begun(&self) -> bool {
        !matches!(self.0, Step::Fresh)
    }
    /// A reply that refuses nothing.
    pub(crate) fn passed(&mut self) {
        if matches!(self.0, Step::Answered) {
            self.0 = Step::Known;
        }
    }
    /// Take the token of a refusal, and tell whether another request can do
    /// better.
    fn refused(&mut self, token: &[u8]) -> bool {
        let wrong = match (&self.0, token) {
            (Step::Answered, _) => "NTLM handshake rejected",
            (Step::Asked, b"") => "NTLM handshake failure (internal error)",
            (_, b"") => {
                if matches!(self.0, Step::Known) {
                    trace::info("NTLM auth restarted");
                }
                self.0 = Step::Asked;
                return true;
            }
            _ => match auth::unbase64(token).map(|token| Challenge::read(&token)) {
                Some(Ok(challenge)) => {
                    self.0 = Step::Challenged(challenge);
                    return true;
                }
                Some(Err(wrong)) => {
                    const BAD: &str = "NTLM handshake failure (bad type-2 message)";
                    if wrong == Wrong::Info {
                        trace::info(&format!(
                            "{BAD}. Target Info Offset Len is set incorrect by the peer"
                        ));
                    }
                    BAD
                }
                None => "",
            },
        };
        if !wrong.is_empty() {
            trace::info(wrong);
        }
        trace::info("NTLM authentication problem, ignoring.");
        self.0 = Step::Fresh;
        false
    }
}

/// The ways that need one answer at most, with the part of a site that they
/// are for.
enum Plain {
    Server(Box<Auth>),
    Proxy(Gate),
}

/// The login for a server or for a proxy during one transfer.
pub(crate) struct Door {
    ways: Ways,
    login: Option<Login>,
    /// The field with the token of --oauth2-bearer.
    token: Option<Vec<u8>>,
    /// Whether the token goes out, and then nothing else does.
    bears: bool,
    plain: Plain,
    /// Whether NTLM is the way.
    ntlm: bool,
    /// Whether Negotiate is the way. Each request has its own token.
    negotiates: bool,
    /// The sign-in for it, if the server may know the user.
    entry: Option<Entry>,
    /// The name of the proxy.
    host: Vec<u8>,
    /// The answers with Digest so far.
    answers: usize,
    /// Whether the server refused a login already.
    asked: bool,
    /// Whether the server took the first request of a handshake, or one that
    /// only asks for a challenge, and so asks for no login.
    open: bool,
    /// Whether a challenge for Digest came.
    challenged: bool,
    /// The way whose answer the server did not take, which -v shows.
    pub(crate) failed: Option<&'static str>,
}
/// Whose a connection is: a user and the password.
pub(crate) type Owner = (Vec<u8>, Vec<u8>);
/// What a login adds to a request.
#[derive(Default)]
pub(crate) struct Pass {
    /// The value of the field.
    pub(crate) field: Option<Vec<u8>>,
    /// Whether the field goes out beside one that the user gives.
    pub(crate) firm: bool,
    /// Fields that a signature needs.
    pub(crate) more: Vec<(Vec<u8>, Vec<u8>)>,
}
impl Door {
    /// `trusted` tells whether the server may know the token.
    pub(crate) fn server(opts: &Options, url: &Url, login: Option<Login>, trusted: bool) -> Self {
        let ways = Ways::server(opts);
        let mut auth = Auth::new(url.clone(), login.clone());
        if ways.only() == Some(Way::Basic) {
            auth.send_basic();
        }
        let token = opts.get("oauth2-bearer").filter(|_| trusted);
        let entry = ways.has(Way::Negotiate) && trusted;
        Self {
            token: token.map(|token| [b"Bearer ", token].concat()),
            entry: entry.then(|| Entry::new(opts, "service-name", "HTTP", "insecure")),
            ..Self::new(ways, login, Plain::Server(Box::new(auth)))
        }
    }
    pub(crate) fn proxy(opts: &Options, login: Login, host: &[u8]) -> Self {
        let gate = Gate::new(login.clone());
        let ways = Ways::proxy(opts);
        let entry = ways.has(Way::Negotiate);
        Self {
            entry: entry.then(|| Entry::new(opts, "proxy-service-name", "HTTP", "proxy-insecure")),
            host: host.to_vec(),
            ..Self::new(ways, Some(login), Plain::Proxy(gate))
        }
    }
    /// Look for tickets until this time at most.
    pub(crate) fn until(mut self, until: Option<Instant>) -> Self {
        if let Some(entry) = &mut self.entry {
            entry.until = until;
        }
        self
    }
    fn new(ways: Ways, login: Option<Login>, plain: Plain) -> Self {
        Self {
            ntlm: ways.only() == Some(Way::Ntlm) && login.is_some(),
            negotiates: ways.only() == Some(Way::Negotiate),
            entry: None,
            host: Vec::new(),
            token: None,
            bears: ways.only() == Some(Way::Bearer),
            ways,
            login,
            plain,
            answers: 0,
            asked: false,
            open: false,
            challenged: false,
            failed: None,
        }
    }
    /// Whether the login is for this URL. A proxy has one for all.
    fn covers(&self, url: &Url) -> bool {
        match &self.plain {
            Plain::Server(auth) => auth.covers(url),
            Plain::Proxy(_) => true,
        }
    }
    /// Another request of the transfer, after a redirect.
    pub(crate) fn turn(&mut self) {
        (self.answers, self.asked, self.open) = (0, false, false);
        self.bears = self.ways.only() == Some(Way::Bearer);
    }
    /// Go on without a login, as the server took a request that only opens a
    /// handshake, or asks for a challenge.
    pub(crate) fn waive(&mut self) {
        self.open = true;
    }
    /// Whether the server took a request that asks for a challenge, and never
    /// sent one.
    pub(crate) fn waived(&self) -> bool {
        self.open && !self.challenged
    }
    /// Whose connection a request to this URL can use, if the connection knows
    /// anyone.
    pub(crate) fn owner(&self, url: &Url) -> Option<Owner> {
        let covers = self.covers(url);
        if let Some(login) = self.login.as_ref().filter(|_| covers) {
            let whole = self.ways.has(Way::Ntlm) || self.entry.is_some();
            return whole.then(|| (login.user.clone(), login.password.clone()));
        }
        // A ticket needs no name.
        self.signs(url).then(Owner::default)
    }
    /// Whether the login is one of a whole connection, which only HTTP/1.1
    /// has.
    pub(crate) fn binds(&self, url: &Url) -> bool {
        self.ntlm && !self.open && self.covers(url)
    }
    /// Whether requests to this URL carry a token of Kerberos. A server can take that for a
    /// login of the whole connection.
    pub(crate) fn signs(&self, url: &Url) -> bool {
        self.negotiates && self.entry.is_some() && self.covers(url)
    }
    /// Whether the next request only opens a handshake, or asks for the
    /// challenge of Digest where that is the only way. Its body would go out
    /// for nothing, so it has none.
    pub(crate) fn opens(&self, shake: &Handshake, url: &Url) -> bool {
        let digest = self.ways.only() == Some(Way::Digest) && self.login.is_some();
        let asks = digest && !self.challenged && !self.open && self.covers(url);
        asks || self.binds(url) && matches!(shake.0, Step::Fresh | Step::Asked)
    }
    /// The login for the next request.
    pub(crate) fn pass(
        &mut self,
        shake: &mut Handshake,
        url: &Url,
        (verb, target, body): (&[u8], &[u8], &[u8]),
    ) -> Result<Pass> {
        if self.bears {
            return Ok(Pass {
                field: self.token.clone(),
                ..Pass::default()
            });
        }
        if self.signs(url) {
            let (whose, host) = match self.plain {
                Plain::Server(_) => ("Server", &url.host),
                Plain::Proxy(_) => ("Proxy", &self.host),
            };
            let entry = self.entry.as_mut();
            let token = entry.map(|entry| entry.token(host, &shake.1)).transpose()?;
            let user = self.login.as_ref().map(|login| &login.user[..]);
            let user = String::from_utf8_lossy(user.unwrap_or_default());
            trace::info(&format!("{whose} auth using Negotiate with user '{user}'"));
            let text = token.flatten().map(|token| {
                let token = auth::base64(&bu_krb5::spnego::offer(&token));
                [b"Negotiate ", &token[..]].concat()
            });
            return Ok(Pass {
                field: text,
                firm: true,
                ..Pass::default()
            });
        }
        if !self.binds(url) {
            let field = match &mut self.plain {
                Plain::Server(auth) => auth.request_field(url, verb, body),
                Plain::Proxy(gate) => gate.field(verb, target, body),
            };
            return Ok(Pass {
                field,
                ..Pass::default()
            });
        }
        let Some(login) = &self.login else {
            return Ok(Pass::default());
        };
        let whose = match self.plain {
            Plain::Server(_) => "Server",
            Plain::Proxy(_) => "Proxy",
        };
        let text = shake.message(login)?;
        let user = String::from_utf8_lossy(&login.user);
        trace::info(&format!("{whose} auth using NTLM with user '{user}'"));
        Ok(Pass {
            field: text.map(|text| [b"NTLM ", &auth::base64(&text)[..]].concat()),
            firm: true,
            ..Pass::default()
        })
    }
    /// Whether the login for the next request covers its body.
    pub(crate) fn hashes(&self) -> bool {
        match &self.plain {
            Plain::Server(auth) => auth.hashes_body(),
            Plain::Proxy(gate) => gate.hashes_body(),
        }
    }
    /// Take a refusal, and tell whether another request can do better. `lasts` tells whether
    /// the connection takes one.
    pub(crate) fn refused(
        &mut self,
        shake: &mut Handshake,
        url: &Url,
        reply: &Response,
        lasts: bool,
    ) -> bool {
        if self.open && self.ntlm || !self.covers(url) {
            return false;
        }
        let field: &[u8] = match self.plain {
            Plain::Server(_) => b"WWW-Authenticate",
            Plain::Proxy(_) => b"Proxy-Authenticate",
        };
        let offered = |way: &[u8]| auth::offered(reply, field, way);
        if let Some(entry) = &mut self.entry {
            let token = offered(b"Negotiate");
            if self.negotiates {
                // A token is all that there is to say.
                entry.check(&token.unwrap_or_default());
                entry.tell();
                return false;
            }
            let fresh = !self.bears && !self.ntlm && !self.asked && self.answers == 0;
            let known = self.login.is_some() || self.token.is_some();
            if token.is_some() && fresh && known {
                self.negotiates = true;
                return true;
            }
        }
        if self.token.is_some() && offered(b"Bearer").is_some() {
            if self.bears {
                self.failed = Some("Bearer");
            }
            return !std::mem::replace(&mut self.bears, true);
        }
        if self.bears || self.login.is_none() {
            return false;
        }
        let token = offered(b"NTLM");
        if self.ntlm {
            let step = token.as_ref().is_some_and(|token| shake.refused(token));
            // The handshake is about the connection, which has to stay.
            if step && token.is_some_and(|token| !token.is_empty()) && !lasts {
                trace::info("Connection closure while negotiating auth (HTTP 1.0?)");
                return false;
            }
            return step;
        }
        if self.ways.has(Way::Digest) {
            let found = match &mut self.plain {
                Plain::Server(auth) => auth.challenge(url, reply, self.answers, false),
                Plain::Proxy(gate) if self.answers == 0 => gate.challenge(reply, false),
                Plain::Proxy(_) => Err(auth::denied("")),
            };
            if found.is_ok() {
                self.answers += 1;
                self.challenged = true;
                return true;
            }
            // A refused answer ends it, whatever else the server offers.
            if self.answers > 0 {
                self.failed = Some("Digest");
                return false;
            }
        }
        if let Some(token) = token.filter(|_| self.ways.has(Way::Ntlm)) {
            self.ntlm = true;
            return shake.refused(&token);
        }
        let basic = self.ways.has(Way::Basic) && offered(b"Basic").is_some();
        if !basic {
            return false;
        }
        if self.asked || self.ways.only().is_some() {
            self.failed = Some("Basic");
            return false;
        }
        self.asked = true;
        match &mut self.plain {
            Plain::Server(auth) => auth.send_basic(),
            Plain::Proxy(gate) => gate.start_basic(),
        }
        true
    }
}

/// Show that the server did not take the answer to this way.
pub(crate) fn complain(way: Option<&str>) {
    if let Some(way) = way {
        trace::info(&format!("{way} authentication problem, ignoring."));
    }
}
impl Door {
    /// Check a reply that refuses nothing. The original goes on even if the server did not
    /// prove who it is.
    pub(crate) fn proven(&mut self, url: &Url, reply: &Response) -> Result<()> {
        if !self.signs(url) {
            return Ok(());
        }
        let field: &[u8] = match self.plain {
            Plain::Server(_) => b"WWW-Authenticate",
            Plain::Proxy(_) => b"Proxy-Authenticate",
        };
        let token = auth::offered(reply, field, b"Negotiate").unwrap_or_default();
        match self.entry.as_mut().is_none_or(|entry| entry.check(&token)) {
            true => Ok(()),
            false => Err((94, "the server did not prove who it is with Negotiate")),
        }
    }
}

/// The login of a proxy, written USER:PASSWORD.
pub(crate) fn read(login: &[u8]) -> Login {
    let (user, password) = split(login, b':');
    Login {
        user: user.to_vec(),
        password: password.to_vec(),
    }
}

/// The reference's answers.
#[test]
fn ways() {
    use Way::*;
    let ways = |args: &str| {
        let args: Vec<_> = args.split(' ').filter(|arg| !arg.is_empty()).collect();
        let opts = super::options::sample(&args);
        (Ways::server(&opts).0, Ways::proxy(&opts).0)
    };
    for (args, server, proxy) in [
        ("", &[Basic][..], &[Basic][..]),
        ("--ntlm --basic", &[Ntlm, Basic], &[Basic]),
        ("--ntlm --digest", &[Digest, Ntlm], &[Basic]),
        ("--ntlm --no-ntlm", &[Basic], &[Basic]),
        ("--anyauth", &[Negotiate, Digest, Ntlm, Basic], &[Basic]),
        ("--oauth2-bearer x", &[Bearer], &[Basic]),
        ("--oauth2-bearer x --basic", &[Bearer, Basic], &[Basic]),
        ("--anyauth --no-ntlm", &[Negotiate, Digest, Basic], &[Basic]),
        ("--negotiate", &[Negotiate], &[Basic]),
        (
            "--negotiate --oauth2-bearer x --digest",
            &[Negotiate, Bearer, Digest],
            &[Basic],
        ),
        ("--proxy-ntlm --proxy-negotiate", &[Basic], &[Negotiate]),
        ("--proxy-ntlm --proxy-digest", &[Basic], &[Ntlm]),
        ("--proxy-digest --proxy-basic", &[Basic], &[Digest]),
        (
            "--proxy-ntlm --proxy-anyauth",
            &[Basic],
            &[Negotiate, Digest, Ntlm, Basic],
        ),
    ] {
        assert_eq!(ways(args), (server.to_vec(), proxy.to_vec()), "{args}");
    }
}

/// One type 2 message, and none after the answer to it.
#[test]
fn a_handshake_ends() {
    let login = read(b"user:pass");
    let mut message = b"NTLMSSP\0\x02\0\0\0".to_vec();
    message.resize(32, 0);
    let token = auth::base64(&message);
    let mut shake = Handshake::default();
    let next = |shake: &mut Handshake| {
        let text = shake.message(&login).ok().flatten();
        text.map(|text| text[8])
    };
    assert_eq!(next(&mut shake), Some(1));
    // A proxy that closes each connection does not get another for ever.
    assert!(shake.refused(b""));
    shake.bind(b"next".to_vec());
    assert!(!shake.refused(b""));
    assert!(shake.refused(&token));
    assert_eq!(next(&mut shake), Some(3));
    assert!(!shake.refused(&token));
    assert!(shake.refused(&token));
    assert_eq!(next(&mut shake), Some(3));
    shake.passed();
    assert_eq!(next(&mut shake), None);
    assert!(shake.refused(b""));
    assert_eq!(next(&mut shake), Some(1));
}
