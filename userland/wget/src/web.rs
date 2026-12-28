//! One file over HTTP: the requests that it takes, and what the log says about
//! them.
use super::*;
use bu_http::{Paced, Request, Response};
use letters::Letters;
use line::{reason, send, Body, Reply, User};
use links::Links;
use ntlm::Handshake;
use progress::{speed, Meter};

/// The schemes that this program speaks.
const SCHEMES: [&str; 4] = ["http", "https", "ftp", "ftps"];
/// Whether what comes before a "://" is one of them.
fn spoken(scheme: &[u8]) -> bool {
    let named = |name: &&str| scheme.eq_ignore_ascii_case(name.as_bytes());
    SCHEMES.iter().any(named)
}
/// Read a whole URL with `read`, which knows FTP over TLS as FTP alone.
fn covered(text: &[u8], read: impl Fn(&[u8]) -> Result<Url>) -> Result<Url> {
    if !text
        .get(..7)
        .is_some_and(|start| start.eq_ignore_ascii_case(b"ftps://"))
    {
        return read(text);
    }
    let mut url = read(&[b"ftp", &text[4..]].concat())?;
    url.scheme = Scheme::Ftps;
    Ok(url)
}
/// Read a URL as a person writes it: a name without a scheme is HTTP. The
/// error starts with the URL, and has no period.
pub(super) fn address(text: &[u8], opt: &Options) -> std::result::Result<Url, String> {
    let wrong = |text: &[u8], reason| Err(format!("{}: {reason}", masked(text)));
    let mut full = text.to_vec();
    let slashes = text.windows(3).position(|w| w == b"://");
    let place = split(text, b'/').0;
    let (name, port) = split(place, b':');
    let host = name.len() == place.len() || !port.is_empty() && port.iter().all(u8::is_ascii_digit);
    // An address for mail looks like a login at a host.
    let login = text.contains(&b'@') && !name.eq_ignore_ascii_case(b"mailto");
    if slashes.is_none() && (host || login) {
        full = [b"http://", text].concat();
        // As in the original, this is no part of the log, and -q leaves it.
        if !opt.background {
            let text = log::harmless(&masked(text));
            bu_sys::eprintln!("Prepended http:// to '{text}'");
        }
    } else if slashes.is_none_or(|at| !spoken(&text[..at])) {
        let letter = |b: &u8| b.is_ascii_alphanumeric() || b"+-".contains(b);
        return match !name.is_empty() && name.iter().all(letter) {
            true => wrong(text, "Unsupported scheme"),
            false => wrong(text, "Scheme missing"),
        };
    }
    let spelled = letters::spelled(&full, opt);
    covered(&spelled, Url::parse).or_else(|_| wrong(&full, flaw(&spelled)))
}
/// Why a URL with a scheme is none.
fn flaw(url: &[u8]) -> &'static str {
    let rest = url.windows(3).position(|w| w == b"://");
    let rest = &url[rest.map_or(0, |at| at + 3)..];
    let place = rest.split(|b| b"/?#".contains(b)).next();
    let place = place.unwrap_or_default();
    let host = place.rsplit(|b| *b == b'@').next().unwrap_or_default();
    let (name, port) = if let Some(inner) = host.strip_prefix(b"[") {
        let Some(end) = inner.iter().position(|b| *b == b']') else {
            return "Unterminated IPv6 numeric address";
        };
        let number = std::str::from_utf8(&inner[..end]).unwrap_or_default();
        if number.parse::<std::net::Ipv6Addr>().is_err() {
            return "Invalid IPv6 numeric address";
        }
        (&inner[..end], split(&inner[end + 1..], b':').1)
    } else {
        split(host, b':')
    };
    let number = std::str::from_utf8(port).ok();
    let fits =
        port.is_empty() || number.is_some_and(|port| port.parse::<u16>().is_ok_and(|n| n > 0));
    match name.is_empty() || fits {
        true => "Invalid host name",
        false => "Bad port number",
    }
}
/// Follow a reference. The scheme decides what the error is about. One that
/// has something else than a scheme before its colon is a path.
pub(super) fn resolve(base: &Url, reference: &[u8], opt: &Options) -> Result<Url> {
    let reference = reference.trim_ascii();
    let first = reference.split(|b| b"/?#".contains(b)).next();
    let first = first.unwrap_or_default();
    let (name, _) = split(first, b':');
    // The original takes no name with a period for a scheme, so the one of a host is a path.
    let scheme = |b: &u8| b.is_ascii_alphanumeric() || b"+-".contains(b);
    if first.contains(&b':') && (name.is_empty() || !name.iter().all(scheme)) {
        return base.resolve(&[b"./", reference].concat());
    }
    covered(&letters::spelled(reference, opt), |text| base.resolve(text))
}

/// The name of this program for servers, which know it by what is before the slash.
pub(super) const OWN: &str = concat!("Wget/", env!("CARGO_PKG_VERSION"), " (Wonderland)");

/// The User-Agent field, unless an empty one was asked for.
pub(super) fn agent(opt: &Options) -> Option<Vec<u8>> {
    match &opt.agent {
        Some(agent) => Some(agent.as_bytes().to_vec()).filter(|agent| !agent.is_empty()),
        None => Some(OWN.as_bytes().to_vec()),
    }
}
pub(super) fn proxy_login(proxy: &Url, opt: &Options) -> Option<Vec<u8>> {
    let given = (opt.proxy_user.as_ref(), opt.proxy_password.as_ref());
    let own = proxy.login.as_deref().filter(|_| given.0.is_none());
    let login = auth::Login::new(own, given.0, given.1).ok()??;
    Some(auth::basic_field(
        &[&login.user[..], &login.password].join(&b':'),
    ))
}

/// What a request asks for besides the URL.
#[derive(Default)]
struct Ask<'a> {
    verb: &'a [u8],
    offset: u64,
    since: Option<&'a str>,
    /// None for a request without a body, and Some(None) for a verb that comes
    /// without the body it could have.
    body: Option<&'a [u8]>,
    /// The user gave the body, which can be empty.
    given: bool,
    /// A cache between here and the server shall ask the server again.
    fresh: bool,
    referer: Option<&'a Url>,
}

fn request(
    url: &Url,
    proxy: Option<&Url>,
    opt: &Options,
    own: bool,
    once: bool,
    login: Option<(Vec<u8>, bool)>,
    ask: &Ask,
) -> Result<Request> {
    let place = place(url);
    // Only the proxy can log in to a server of FTP.
    let login_there = url.login.as_ref().filter(|_| url.scheme.is_ftp());
    let whole = match proxy.filter(|_| url.scheme != Scheme::Https) {
        Some(_) => [
            scheme(url).as_bytes(),
            b"://",
            &login_there.map_or(Vec::new(), |login| [login, &b"@"[..]].concat()),
            place.as_bytes(),
            &url.target,
        ]
        .concat(),
        None => url.target.clone(),
    };
    let mut request = Request::new(ask.verb, place.as_bytes(), &whole)?;
    for name in ["User-Agent", "Accept", "Accept-Encoding", "Connection"] {
        request.remove(name.as_bytes());
    }
    match (ask.referer, &opt.referer) {
        (None, Some(page)) => request.set(b"Referer", page.as_bytes())?,
        (Some(page), _) => {
            // RFC 9110 section 10.1.3 keeps the login out.
            let mut page = page.clone();
            page.login = None;
            request.set(b"Referer", show(&page).as_bytes())?
        }
        _ => {}
    }
    if let Some(since) = ask.since {
        request.set(b"If-Modified-Since", since.as_bytes())?;
    }
    if ask.offset > 0 {
        request.set(b"Range", format!("bytes={}-", ask.offset).as_bytes())?;
    }
    if opt.fresh || ask.fresh {
        request.set(b"Cache-Control", b"no-cache")?;
        request.set(b"Pragma", b"no-cache")?;
    }
    if let Some(agent) = agent(opt) {
        request.set(b"User-Agent", &agent)?;
    }
    request.set(b"Accept", b"*/*")?;
    let coding: &[u8] = if opt.decode && ask.offset == 0 {
        b"gzip"
    } else {
        b"identity"
    };
    request.set(b"Accept-Encoding", coding)?;
    let (early, late) = match login {
        Some((login, true)) => (Some(login), None),
        Some((login, false)) => (None, Some(login)),
        None => (None, None),
    };
    if let Some(login) = &early {
        request.set(b"Authorization", login)?;
    }
    request.set(b"Connection", if once { b"Close" } else { b"Keep-Alive" })?;
    if proxy.is_some() && !once {
        request.set(b"Proxy-Connection", b"Keep-Alive")?;
    }
    if let Some(proxy) = proxy.filter(|_| url.scheme != Scheme::Https) {
        if let Some(login) = proxy_login(proxy, opt) {
            request.set(b"Proxy-Authorization", &login)?;
        }
    }
    let size = ask.body.map(|body| body.len().to_string());
    if let Some(size) = &size {
        if ask.given {
            request.set(b"Content-Type", b"application/x-www-form-urlencoded")?;
        }
        request.set(b"Content-Length", size.as_bytes())?;
    }
    if !opt.no_cookies {
        if let Some(cookies) = opt.cookies.jar().field(url, now()) {
            request.set(b"Cookie", &cookies)?;
        }
    }
    // One of these takes the place of what is there already.
    for (name, value) in &opt.headers {
        // Another server gets no secret that is meant for the first one.
        let secret = ["authorization", "cookie", "host", "proxy-authorization"];
        let secret = secret
            .iter()
            .any(|s| name.eq_ignore_ascii_case(s.as_bytes()));
        if !secret || own {
            request.set(name, value)?;
        }
    }
    if let Some(size) = &size {
        // No other one can be right.
        request.set(b"Content-Length", size.as_bytes())?;
    }
    if let Some(login) = &late {
        request.set(b"Authorization", login)?;
    }
    Ok(request)
}

/// Whether a server asks for a login in a way that is known here.
fn known(reply: &Response) -> bool {
    let offers = |scheme| auth::offered(reply, b"WWW-Authenticate", scheme).is_some();
    offers(b"Digest") || offers(b"Basic") || offers(b"NTLM")
}
/// One request and its reply. A 401 is answered here if there is a login for
/// the server, so callers see the reply to an authorized request.
fn exchange<'a>(
    job: &mut Job<'a>,
    url: &Url,
    proxy: Option<Url>,
    ask: &Ask,
) -> Result<(Reply, Body<'a>)> {
    let opt = job.opt;
    let account = job.account(url);
    let who = job.accounts[account].auth.login(url).cloned();
    let mut ntlm = Handshake::default();
    for answers in 0.. {
        let account = &mut job.accounts[account];
        let body = ask.body.unwrap_or_default();
        let user = User {
            login: who.as_ref(),
            joins: ntlm.begun(),
            stays: ntlm.goes_on(),
        };
        let login = match &who {
            Some(who) if ntlm.begun() => ntlm.field(who)?,
            _ => account.auth.request_field(url, ask.verb, body),
        };
        let login = login.map(|login| (login, answers == 0));
        let once = opt.once() && !user.stays;
        let request = request(url, proxy.as_ref(), opt, account.own, once, login, ask)?;
        let head = ask.verb == b"HEAD";
        let body = ask.body.filter(|body| !body.is_empty() && !head);
        let (reply, input) = send(url, proxy.as_ref(), opt, &user, head, &request, body)?;
        if !opt.no_cookies {
            opt.cookies.jar().store(url, &reply.head, now(), |domain| {
                opt.note(format_args!(
                    "Cookie coming from {} attempted to set domain to {}\n",
                    log::plain(&url.host),
                    log::plain(domain)
                ));
            });
        }
        opt.learn(url, &reply.head);
        if reply.head.status != 401 {
            return Ok((reply, input));
        }
        // The original takes NTLM before the others.
        let token = who.as_ref().and_then(|_| ntlm.refused(&reply.head));
        if let Some(token) = token {
            // The connection stands for the login from now on.
            account.auth.forget();
            input.pass(reply.head, true);
            let token = String::from_utf8_lossy(&token).into_owned();
            let field = format!("NTLM {token}");
            opt.note(format_args!(
                "Authentication selected: {}\n",
                field.trim_end()
            ));
            continue;
        }
        let unknown = who.is_some() && !known(&reply.head);
        let answered = match ntlm.begun() {
            true => Err(auth::denied("the server refused the login")),
            false => account.auth.answer(url, &reply.head, answers),
        };
        let fields: Vec<Vec<u8>> = reply
            .head
            .headers(b"WWW-Authenticate")
            .map(<[u8]>::to_vec)
            .collect();
        input.skip(reply.head);
        if answered.is_err() {
            if unknown {
                opt.note(format_args!("Unknown authentication scheme.\n"));
            }
            opt.say(format_args!("\n"));
            opt.note(format_args!("Username/Password Authentication Failed.\n"));
            return Err(told(6));
        }
        let starts = |name: &[u8]| {
            let own = |field: &&Vec<u8>| {
                field
                    .get(..name.len())
                    .is_some_and(|start| start.eq_ignore_ascii_case(name))
            };
            fields.iter().find(own)
        };
        if let Some(field) = starts(b"Digest").or_else(|| starts(b"Basic")) {
            let field = String::from_utf8_lossy(field);
            opt.note(format_args!("Authentication selected: {field}\n"));
        }
    }
    unreachable!("a refused login ends the loop")
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Kind {
    Html,
    Css,
    /// No links to follow.
    Other,
}
impl Kind {
    fn links(self, opt: &Options, letters: Letters) -> Option<Links> {
        let mut links = match self {
            Self::Html => Links::page(opt.strict_comments),
            Self::Css => Links::css(),
            Self::Other => return None,
        };
        links.letters = letters;
        Some(links)
    }
}
/// What the suffix of a name says about a file.
fn named(name: &OsStr) -> Option<Kind> {
    let name = name.as_bytes().to_ascii_lowercase();
    if name.ends_with(b".html") || name.ends_with(b".htm") {
        Some(Kind::Html)
    } else {
        name.ends_with(b".css").then_some(Kind::Css)
    }
}
/// What the name of a local copy says about it. The suffix comes before the
/// query, unless -E added one at the end.
fn copied(opt: &Options, name: &OsStr) -> Option<Kind> {
    let path = split(name.as_bytes(), b'?').0;
    let added = named(name).filter(|_| opt.adjust);
    added.or_else(|| named(OsStr::from_bytes(path)))
}
/// Whether a file here can be a page that -k changed without a copy of what came. Its
/// links lead to files, so those to follow are only on the server.
pub(super) fn converted(opt: &Options, target: &Target) -> bool {
    if !opt.converts() || opt.backup || !opt.walks() {
        return false;
    }
    // A name such as `about` says nothing, and the first link in the file does, however
    // late that comes. The file can be a page or a style sheet.
    let found = || {
        let mut file = target.read().ok()?;
        let kinds = [Kind::Html, Kind::Css];
        let mut kinds = kinds.map(|kind| kind.links(opt, Letters::local(opt)));
        let mut text = vec![0; 64 * 1024];
        loop {
            let size = file.read(&mut text).ok()?;
            for links in kinds.iter_mut().flatten() {
                match size {
                    0 => links.finish(),
                    _ => links.write_all(&text[..size]).ok()?,
                }
                if !links.found.is_empty() {
                    return Some(true);
                }
            }
            if size == 0 {
                return Some(false);
            }
        }
    };
    copied(opt, &target.name).is_some() || found().unwrap_or(false)
}
/// The type of a reply, without its parameters.
pub(super) fn media(reply: &Response) -> Option<&[u8]> {
    Some(split(reply.header(b"Content-Type")?, b';').0.trim_ascii())
}
/// What a reply holds, if it gives a type. One without a type is a page to the
/// original.
fn page(reply: &Response) -> Option<Kind> {
    Some(match &media(reply)?.to_ascii_lowercase()[..] {
        b"text/html" | b"application/xhtml+xml" => Kind::Html,
        b"text/css" => Kind::Css,
        _ => Kind::Other,
    })
}
/// Whether a reply has another coding than the file, which --compression asks
/// for. A file that is an archive itself stays one, which its type or its name in
/// the URL tells: servers send such a file with this coding too.
fn packed(opt: &Options, reply: &Response, url: &Url) -> bool {
    let coding = reply.header(b"Content-Encoding").unwrap_or_default();
    let archive = media(reply).is_some_and(|kind| {
        [&b"application/x-gzip"[..], b"application/gzip"]
            .iter()
            .any(|own| kind.eq_ignore_ascii_case(own))
    });
    let path = url::decode(url.path()).to_ascii_lowercase();
    opt.decode
        && !archive
        && !path.ends_with(b".gz")
        && !path.ends_with(b".tgz")
        && (coding.eq_ignore_ascii_case(b"gzip") || coding.eq_ignore_ascii_case(b"x-gzip"))
}
/// Whether a reply leads to another place. A 300 without one is a page.
fn moves(reply: &Response) -> bool {
    match reply.status {
        300 => reply.header(b"Location").is_some(),
        status => matches!(status, 301..=303 | 307 | 308),
    }
}

/// What a caller wants from one URL.
#[derive(Default)]
pub(super) struct Want<'a> {
    /// The page with the link.
    pub referer: Option<&'a Url>,
    /// The file is one of many that links lead to.
    pub walk: bool,
    /// Find the links.
    pub reads: bool,
    /// The file has the rules for robots.
    pub rules: bool,
    /// The file is a list of URLs of the user.
    pub list: bool,
}
/// What came of a URL.
pub(super) struct Got {
    /// The URL after redirects.
    pub url: Url,
    pub target: Target,
    pub links: Option<Links>,
    /// The text of the rules for robots.
    pub text: Option<Vec<u8>>,
    /// The reply said that the file is HTML.
    pub html: bool,
    pub letters: Letters,
}

/// What a request is for.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// The file.
    Take,
    /// --spider: the header is enough.
    Check,
    /// The header, which decides whether to ask for the file.
    Look,
}
enum Step {
    Done,
    /// A redirect led on, or the header was good. Tries start over.
    Next,
    /// The server refuses to give the header alone.
    Whole,
    /// A part came that ends before the file does.
    Rest,
}
struct Fetch<'j, 'w, 'a> {
    job: &'j mut Job<'a>,
    opt: &'a Options,
    want: &'w Want<'w>,
    first: Url,
    url: Url,
    /// The URL before HSTS changed it, for -nv.
    plain: Option<Url>,
    target: Target,
    verb: Vec<u8>,
    body: Option<Vec<u8>>,
    mode: Mode,
    hops: usize,
    tries: u64,
    /// The server gave no header alone, so the request is a GET.
    whole: bool,
    /// The log says already that the server gives no time.
    timeless: bool,
    links: Option<Links>,
    text: Option<Vec<u8>>,
    html: bool,
    letters: Letters,
}

/// What the name of a file ends in that does not stay.
fn suffix(opt: &Options, want: &Want, url: &Url) -> &'static str {
    let listed = !opt.accept.is_empty() || !opt.reject.is_empty();
    let rejected = || listed && !spider::fits(opt, opt.file_name(url).as_bytes());
    if opt.checks() && (want.walk || want.list) {
        ".tmp.tmp"
    } else if opt.delete || opt.checks() && want.rules || !opt.checks() && rejected() {
        ".tmp"
    } else {
        ""
    }
}

/// Where the file of a URL goes.
fn aim(job: &Job, want: &Want, url: &Url) -> Result<Target> {
    let mut target = Target::new(job, url, suffix(job.opt, want, url))?;
    target.brief = job.opt.checks() && want.rules;
    Ok(target)
}

/// Get the file of a URL, trying again as the options allow.
pub(super) fn get(job: &mut Job<'_>, first: &Url, want: &Want) -> Result<Got> {
    let opt = job.opt;
    let (verb, body) = match opt.body()? {
        Some((verb, body)) if !want.rules => (verb.to_vec(), body),
        _ => (b"GET".to_vec(), None),
    };
    let checks = opt.checks() && !want.rules;
    let target = aim(job, want, first)?;
    let looks = opt.timestamp && opt.no_since && target.compares()
        || opt.given_name && (opt.timestamp || opt.resume);
    let looks = looks && !want.rules;
    let mut fetch = Fetch {
        job,
        opt,
        want,
        first: first.clone(),
        url: first.clone(),
        plain: None,
        target,
        verb,
        body,
        mode: match () {
            _ if checks => Mode::Check,
            _ if looks => Mode::Look,
            _ => Mode::Take,
        },
        hops: 0,
        tries: 0,
        whole: false,
        timeless: false,
        links: None,
        text: None,
        html: false,
        letters: Letters::remote(opt, None),
    };
    if fetch.keeps() && !opt.given_name {
        fetch.keep(true, None)?;
        return Ok(fetch.done());
    }
    fetch.job.pause();
    let result = fetch.run();
    if result.is_ok() || fetch.target.written {
        let page = fetch.target.written || result.is_ok();
        fetch.job.kept.record(&fetch.target, page)?;
    }
    result.map(|()| fetch.done())
}

impl<'a> Fetch<'_, '_, 'a> {
    fn done(self) -> Got {
        Got {
            url: self.url,
            target: self.target,
            links: self.links,
            text: self.text,
            html: self.html,
            letters: self.letters,
        }
    }
    /// Whether -nc keeps the local file. One that this run began is not one to
    /// keep.
    fn keeps(&self) -> bool {
        let opt = self.opt;
        opt.no_clobber && !opt.checks() && opt.output.is_none() && !self.target.written && {
            self.target.exists()
        }
    }
    fn keep(&mut self, tell: bool, kind: Option<Kind>) -> Result<()> {
        if tell {
            if self.tries == 0 {
                self.opt.patterns(&self.url);
            }
            let name = self.opt.shown(&self.target.dirs, &self.target.name);
            let name = bu_quote::locale(name);
            self.opt.say(format_args!(
                "File {name} already there; not retrieving.\n\n"
            ));
        }
        self.target.suffix.clear();
        self.target.spare = false;
        // Only its links count, so another try does not ask for the rest.
        self.target.offset = 0;
        self.note(None);
        self.reread(kind)
    }
    /// Whether /robots.txt led to another page. That page is not in the file of the
    /// rules for those who want it, unless the file has the page's own name.
    fn strays(&self) -> bool {
        let moved = || convert::key(&self.url) != convert::key(&self.first);
        self.want.rules && !self.opt.last_name && moved()
    }
    /// Note the file for links that lead to it.
    fn note(&mut self, css: Option<bool>) {
        let counts = self.opt.converts() || self.job.remembers;
        if counts && !self.target.spare && !self.strays() {
            let place = convert::Place {
                dirs: self.target.dirs.clone(),
                name: self
                    .opt
                    .output
                    .clone()
                    .unwrap_or_else(|| self.target.name.clone()),
                added: self.target.added,
            };
            if place.name != "-" {
                let urls = (&self.first, &self.url);
                let css = css.map(|css| (css, self.letters));
                self.job.saved.add(self.opt, urls, place, css);
            }
        }
    }
    /// Remember what the file is for the rest of the run. `new` says that all of it
    /// came now.
    fn came(&mut self, new: bool) {
        if self.job.remembers && !self.strays() {
            let path = self.opt.path(&self.target.dirs, &self.target.name);
            let urls = [&self.first, &self.url].map(|url| (url, self.job.login(url)));
            let came = convert::Came {
                walk: self.job.walks,
                new,
                read: self.want.reads && !self.want.rules,
            };
            self.job.saved.came(path, urls, came);
        }
    }
    /// The server has nothing newer than the file.
    fn stays(&mut self) {
        self.note(None);
        self.came(false);
    }
    fn run(&mut self) -> Result<()> {
        let opt = self.opt;
        loop {
            self.tries += 1;
            if self.url.scheme.is_ftp() && opt.proxy(&self.url)?.is_none() {
                if opt.checks() && self.want.list {
                    // Nothing comes, so there is no file for the time being.
                    self.target.suffix.clear();
                } else if !opt.checks() && (opt.delete || !self.target.exists()) {
                    // What -A and -R say about the name counts afterwards. The file
                    // goes then, so it must not take the place of one that is here.
                    self.target.suffix = ftp::suffix(opt).into();
                } else if !self.target.suffix.is_empty() {
                    self.target.judged = Some(self.target.name.clone());
                }
                // The first URL is that of a list. Links have their own way.
                let own = self.hops == 0;
                return ftp::moved(self.job, &self.url, &mut self.target, own);
            }
            match self.attempt() {
                Ok(Step::Done) => return Ok(()),
                Ok(Step::Next) => self.tries = 0,
                Ok(Step::Whole) => {}
                Ok(Step::Rest) => {
                    // The server did not fail, so there is no pause.
                    if self.tries >= opt.attempts() {
                        opt.say(format_args!("Giving up.\n\n"));
                        return Err(told(4));
                    }
                    opt.say(format_args!("Retrying.\n\n"));
                    self.target.again(self.job, false)?;
                }
                Err(error) => {
                    let whole = opt.decode && self.target.written;
                    if !self.job.again(&error, self.tries, self.target.stuck(whole)) {
                        return Err(told(verdict(&error).map_or(4, |told| told.code)));
                    }
                    self.target.again(self.job, opt.decode)?;
                }
            }
        }
    }
    /// The date of the local file, for a server that sends only newer ones.
    fn since(&self) -> Option<String> {
        let timed = self.opt.timestamp && !self.want.rules;
        let wanted = timed && !self.opt.no_since && self.mode == Mode::Take;
        self.target
            .modified
            .filter(|_| wanted)
            .and_then(format_date)
    }
    /// Send the request once, and take what comes.
    fn attempt(&mut self) -> Result<Step> {
        let opt = self.opt;
        let mode = self.mode;
        let mut url = self.url.clone();
        let plain = url.clone();
        if self.job.secured(&mut url) {
            opt.say(format_args!(
                "URL transformed to HTTPS due to an HSTS policy\n"
            ));
            self.url = url.clone();
            self.plain = Some(plain);
        }
        // What there is to say about a proxy was said the first time.
        opt.log.mute(self.tries > 1);
        let proxy = opt.proxy(&url);
        opt.log.mute(false);
        let proxy = proxy?;
        if self.tries == 1 && !self.whole {
            opt.patterns(&url);
        }
        if mode == Mode::Check && !self.whole {
            opt.say(format_args!(
                "Spider mode enabled. Check if remote file exists.\n"
            ));
        }
        opt.head(&url, self.tries);
        let head = mode == Mode::Look || mode == Mode::Check && !self.whole;
        let since = self.since();
        let empty = matches!(&self.verb[..], b"PUT" | b"POST").then_some(&b""[..]);
        let ask = Ask {
            verb: if head { b"HEAD" } else { &self.verb },
            offset: if mode == Mode::Take {
                self.target.offset
            } else {
                0
            },
            since: since.as_deref(),
            body: self.body.as_deref().or(empty).filter(|_| !head),
            given: self.body.is_some(),
            // The one that a proxy kept can be what failed.
            fresh: self.tries > 1 && proxy.is_some(),
            referer: self.want.referer,
        };
        let (reply, input) = exchange(self.job, &url, proxy, &ask)?;
        let status = reply.head.status;
        if moves(&reply.head) {
            return self.follow(reply.head, input, head);
        }
        if head && matches!(status, 500 | 501) && mode == Mode::Check {
            self.whole = true;
            self.verb = b"GET".to_vec();
            input.skip(reply.head);
            opt.brief(format_args!("{}:\n", show(&url)));
            // The GET that would settle it is another try.
            if self.tries >= opt.attempts() {
                return Err(told(4));
            }
            return Ok(Step::Whole);
        }
        if status == 304 && since.is_some() {
            let name = bu_quote::locale(self.target.shown(opt));
            opt.say(format_args!(
                "File {name} not modified on server. Omitting download.\n\n"
            ));
            input.skip(reply.head);
            self.stays();
            return self.reread(None).map(|()| Step::Done);
        }
        if status == 416 && ask.offset > 0 {
            input.skip(reply.head);
            self.target
                .same(Some(self.target.offset), [None, None], true)?;
            return self.complete(None);
        }
        let fine = matches!(status, 200..=300);
        if !fine && !(opt.content_on_error && mode == Mode::Take) {
            let url = self.url.clone();
            let reason = String::from_utf8_lossy(&reply.head.reason).into_owned();
            input.skip(reply.head);
            return Err(self.refuse(status, &reason, &url));
        }
        if status == 204 && mode != Mode::Check {
            input.skip(reply.head);
            self.job.files += 1;
            self.finish(0, None, 0, Duration::ZERO);
            return Ok(Step::Done);
        }
        match mode {
            Mode::Check => self.checked(reply.head, input),
            Mode::Look => self.looked(reply.head, input),
            Mode::Take => self.take(reply, input, fine),
        }
    }

    /// Go where a redirect leads.
    fn follow(&mut self, reply: Response, input: Body, head: bool) -> Result<Step> {
        let opt = self.opt;
        let status = reply.status;
        let place = reply.header(b"Location").map(<[u8]>::to_vec);
        let shown = String::from_utf8_lossy(place.as_deref().unwrap_or_default()).into_owned();
        match &place {
            None => opt.say(format_args!("Location: unspecified\n")),
            Some(_) => opt.say(format_args!("Location: {shown} [following]\n")),
        }
        if !head {
            input.skip(reply);
        }
        let Some(place) = place else {
            opt.brief(format_args!("{}:\n", show(&self.url)));
            opt.note(format_args!(
                "ERROR: Redirection ({status}) without location.\n"
            ));
            return Err(told(8));
        };
        let limit = opt.redirects.unwrap_or(20);
        if self.hops >= limit {
            opt.note(format_args!("{limit} redirections exceeded.\n"));
            return Err(told(8));
        }
        self.hops += 1;
        let next = Letters::moved(opt).text(&place);
        let next = resolve(&self.url, &next, opt).map_err(|_| {
            // Tell a scheme apart that this program does not speak.
            let at = place.windows(3).position(|w| w == b"://");
            let error = if at.is_some_and(|at| !spoken(&place[..at])) {
                "Unsupported scheme"
            } else {
                "Invalid host name"
            };
            opt.note(format_args!("{shown}: {error}.\n"));
            told(1)
        })?;
        // The wget manual: a POST becomes a GET, except after a 307.
        if matches!(status, 301 | 302) && self.verb == b"POST" || matches!(status, 300 | 303) {
            self.body = None;
            self.verb = b"GET".to_vec();
        }
        let before = std::mem::replace(&mut self.url, self.job.bare(next));
        if before.host == self.url.host {
            if let (Scheme::Http, Scheme::Https) = (before.scheme, self.url.scheme) {
                // Many a server sends its visitors to TLS, where what is for it is safer.
                self.job.secure(&before, &self.url);
            }
        }
        if self.target.nested && self.job.remembers {
            // The page of a directory that is here already, as /p leads to /p/. In a
            // file of its own it would be there twice.
            if let Some((place, links)) = self.job.reuse(&self.url, self.want.reads) {
                let way = (&self.first, &self.url);
                self.job.saved.lead(opt, way, place);
                if let Some((url, links)) = links {
                    (self.url, self.links) = (url, Some(links));
                }
                return Ok(Step::Done);
            }
            let login = self.job.login(&self.url);
            if self.job.saved.earlier(&self.url, &login, opt).is_some() {
                // An earlier walk found that it did not change, and has its links.
                self.target = Target::new(self.job, &self.url, "")?;
            }
        }
        self.plain = None;
        self.whole = false;
        // Who takes names from a server takes this one too, as in the original.
        if (opt.last_name || opt.given_name) && !self.url.scheme.is_ftp() {
            self.target = aim(self.job, self.want, &self.url)?;
        }
        Ok(Step::Next)
    }

    /// Report an error status.
    fn refuse(&mut self, status: u16, reason: &str, url: &Url) -> io::Error {
        let opt = self.opt;
        let url = show(url);
        let retries = opt.retry_codes.contains(&status);
        opt.brief(format_args!("{url}:\n"));
        if self.mode == Mode::Check {
            opt.note(format_args!(
                "Remote file does not exist -- broken link!!!\n"
            ));
            opt.say(format_args!("\n"));
            self.job.broken.insert(url.into_bytes(), ());
            return told(8);
        }
        if retries {
            return retry(4);
        }
        self.error(status, reason);
        told(8)
    }
    fn error(&self, status: u16, text: &str) {
        let text = if text.is_empty() {
            "(no description)"
        } else {
            text
        };
        self.opt
            .note(format_args!("{} ERROR {status}: {text}.\n", clock()));
        self.opt.say(format_args!("\n"));
    }

    /// The end of --spider for one file, or the start of reading its links.
    fn checked(&mut self, reply: Response, input: Body) -> Result<Step> {
        let opt = self.opt;
        let known = reply.status != 204;
        if known {
            self.measure(&reply, None);
        }
        let leads = page(&reply) != Some(Kind::Other) && known;
        if opt.recursive && leads {
            opt.say(format_args!(
                "Remote file exists and could contain links to other resources -- \
                 retrieving.\n\n"
            ));
            input.skip(reply);
            self.mode = Mode::Take;
            self.verb = b"GET".to_vec();
            return Ok(Step::Next);
        }
        opt.say(format_args!(
            "{}\n\n",
            if opt.recursive {
                "Remote file exists but does not contain any link -- not retrieving."
            } else if leads {
                "Remote file exists and could contain further links,\n\
                 but recursion is disabled -- not retrieving."
            } else {
                "Remote file exists."
            }
        ));
        let text = String::from_utf8_lossy(&reply.reason).into_owned();
        opt.brief(format_args!(
            "{} URL: {} {} {text}\n",
            clock(),
            show(&self.url),
            reply.status
        ));
        input.skip(reply);
        if self.want.walk || self.want.list {
            self.target.suffix = ".tmp".into();
            self.target.spare = true;
            // The list is missed when it is read.
            if !opt.recursive && !self.want.list {
                let name = self.target.shown(opt);
                opt.note(format_args!("{name}: No such file or directory\n"));
            }
        }
        Ok(Step::Done)
    }

    /// The header alone came. Ask for the file, unless it is here.
    fn looked(&mut self, reply: Response, input: Body) -> Result<Step> {
        let opt = self.opt;
        self.rename(&reply);
        if self.keeps() {
            let kind = page(&reply);
            input.skip(reply);
            self.mode = Mode::Take;
            return self.keep(false, kind).map(|()| Step::Done);
        }
        self.measure(&reply, None);
        let time = reply.header(b"Last-Modified").and_then(http_date);
        let kind = page(&reply);
        let length = announced(&reply);
        input.skip(reply);
        self.mode = Mode::Take;
        let (Some(local), true) = (self.target.modified, opt.timestamp) else {
            return Ok(Step::Next);
        };
        let name = bu_quote::locale(self.target.shown(opt));
        let size = self.target.size(opt);
        match time {
            None => {
                self.timeless = true;
                opt.say(format_args!(
                    "Last-modified header missing -- time-stamps turned off.\n"
                ));
            }
            Some(time) if local < time => {
                opt.say(format_args!("Remote file is newer, retrieving.\n\n"));
            }
            Some(_) if length.is_none() || size == length => {
                opt.say(format_args!(
                    "Server file no newer than local file {name} -- not retrieving.\n\n"
                ));
                self.stays();
                return self.reread(kind).map(|()| Step::Done);
            }
            Some(_) => {
                let size = size.unwrap_or(0);
                opt.say(format_args!(
                    "The sizes do not match (local {size}) -- retrieving.\n\n"
                ));
            }
        }
        // The next request is for the file, however old the local one is.
        self.target.modified = None;
        Ok(Step::Next)
    }

    /// Say that nothing is missing.
    fn complete(&mut self, kind: Option<Kind>) -> Result<Step> {
        self.opt.say(format_args!(
            "\n    The file is already fully retrieved; nothing to do.\n\n"
        ));
        self.stays();
        self.reread(kind).map(|()| Step::Done)
    }

    /// Take the name that the reply gives the file: that of
    /// --content-disposition, with the suffix that -E adds.
    fn rename(&mut self, reply: &Response) {
        let opt = self.opt;
        let given = opt.given_name.then(|| opt.named(reply)).flatten();
        let mut added = given.is_none() && self.target.added;
        let mut name = given.unwrap_or_else(|| self.target.name.clone());
        let kind = page(reply).unwrap_or(Kind::Html);
        if opt.adjust && opt.output.is_none() && Some(kind) != named(&name) {
            match kind {
                Kind::Html => name.push(".html"),
                Kind::Css => name.push(".css"),
                Kind::Other => {}
            }
            added = kind != Kind::Other;
        }
        if !self.target.written {
            self.target.added = added;
            self.target.rename(self.job, &self.first, name);
        }
    }

    /// Say how long the file is. A part comes with what is here and its size.
    fn measure(&self, reply: &Response, part: Option<(u64, u64)>) {
        let opt = self.opt;
        let sized = |n: u64| match n {
            0..1024 => n.to_string(),
            _ => format!("{n} ({})", human(n)),
        };
        let mut text = match (part, announced(reply)) {
            _ if opt.ignore_length => "ignored".into(),
            (Some((had, rest)), _) => {
                format!("{}, {} remaining", sized(had + rest), sized(rest))
            }
            (None, None) => "unspecified".into(),
            (None, Some(size)) => sized(size),
        };
        if let Some(kind) = media(reply) {
            text += &format!(" [{}]", String::from_utf8_lossy(kind));
        }
        opt.say(format_args!("Length: {text}\n"));
    }

    /// Save the body of a reply.
    fn take(&mut self, reply: Reply, mut input: Body, fine: bool) -> Result<Step> {
        let opt = self.opt;
        let Reply { head: reply, raw } = reply;
        let had = self.target.offset;
        if !fine && opt.resume && had > 0 {
            // What comes with an error is no part of the file that is here, and
            // must not replace it.
            let (status, url) = (reply.status, self.url.clone());
            let text = String::from_utf8_lossy(&reply.reason).into_owned();
            input.skip(reply);
            return Err(self.refuse(status, &text, &url));
        }
        let partial = reply.status == 206 && had > 0;
        let old = self.target.name.clone();
        self.rename(&reply);
        if partial && old != self.target.name {
            // The bytes on disk belong to another file if this one has another
            // name, so ask again for what that one lacks.
            return Ok(Step::Next);
        }
        if self.keeps() {
            return self.keep(false, page(&reply)).map(|()| Step::Done);
        }
        let length = reply.length();
        self.letters = Letters::remote(opt, reply.header(b"Content-Type"));
        let kind = Some(page(&reply).unwrap_or(Kind::Html));
        self.html = kind == Some(Kind::Html);
        let fresh = !self.target.written;
        if fine && !partial && fresh && had > 0 && length.is_some_and(|n| n <= had) {
            return self.complete(kind);
        }
        let start = if partial { had } else { 0 };
        let (rest, whole) = if partial {
            let field = reply.header(b"Content-Range").unwrap_or_default();
            let (size, whole) = range(field, had)?;
            if length.is_some_and(|n| n != size) {
                return Err(io::Error::other("invalid partial content length"));
            }
            (Some(size), Some(whole))
        } else {
            (length, length)
        };
        let marks = [&b"ETag"[..], b"Last-Modified"].map(|name| reply.header(name));
        let size = whole.filter(|_| !opt.ignore_length);
        self.target.same(size, marks, partial)?;
        let field = reply.header(b"Last-Modified");
        let time = field.and_then(http_date);
        if let (Some(local), Some(time), false) = (self.target.modified, time, partial) {
            let fine = fine && !self.want.rules;
            let same = length.is_none() || self.target.size(opt) == length;
            if fine && local >= time && same {
                let name = bu_quote::locale(self.target.shown(opt));
                opt.say(format_args!(
                    "Server ignored If-Modified-Since header for file {name}.\n\
                     You might want to add --no-if-modified-since option.\n\n"
                ));
                self.stays();
                return self.reread(kind).map(|()| Step::Done);
            }
        }
        if fine {
            let left = whole.filter(|_| partial).map(|whole| (had, whole - had));
            self.measure(&reply, left);
        }
        let dated = opt.timestamp && !self.timeless && !self.want.rules;
        let trouble = match field {
            None if dated => Some((true, "missing -- time-stamps turned off")),
            Some(_) if time.is_none() => Some((false, "invalid -- time-stamp ignored")),
            _ => None,
        };
        let status = reply.status;
        let text = String::from_utf8_lossy(&reply.reason).into_owned();
        let packed = packed(opt, &reply, &self.url) && !partial;
        // A part can be the start of what this run saves, for --start-pos, or go
        // on with an earlier try. Otherwise the file has what came before it.
        let reads = self.want.reads && fine;
        let mut tee = match !partial || had == self.target.lead {
            true => Tee {
                links: kind
                    .filter(|_| reads)
                    .and_then(|kind| kind.links(opt, self.letters)),
                text: self.want.rules.then(Vec::new),
                skip: if partial { 0 } else { self.target.lead },
            },
            false => Tee {
                links: self.links.take(),
                text: self.text.take(),
                skip: 0,
            },
        };
        let first = self.first.clone();
        self.target.open(self.job, &first, partial)?;
        let name = self.target.shown(opt);
        let stdout = opt.output.as_deref() == Some(OsStr::new("-"));
        opt.say(format_args!(
            "Saving to: {}\n",
            bu_quote::locale(if stdout {
                OsStr::new("STDOUT")
            } else {
                name.as_ref()
            })
        ));
        let total = whole.filter(|_| !opt.ignore_length);
        let mut sent = Ok(());
        if opt.save_headers && !partial {
            sent = self.target.preface(self.job.output.as_ref(), &raw);
        }
        let mut meter = Meter::new(opt, &name, start, total);
        let mut out = Sink {
            out: Paced::new(self.target.writer(self.job, partial), Some(opt.rate), None),
            tee: &mut tee,
            error: None,
        };
        let mut body = Part(reply.body(&mut input), rest.filter(|_| partial));
        let mut result = Ok((0, 0));
        if sent.is_ok() {
            result = if packed {
                unpack(&mut body, &mut out, &mut meter)
            } else {
                copy(&mut body, &mut out, &mut meter)
            };
            if result.is_ok() {
                // The rest can be shorter than what was here before.
                sent = out.flush();
            }
        }
        let failed = out.error.take().or(sent.err());
        drop(out);
        (self.links, self.text) = (tee.links, tee.text);
        let spent = meter.finish();
        input.record(result.is_err() || failed.is_some());
        self.job.spent += spent;
        if let Some(error) = failed {
            return Err(self.target.unwritable(opt, &error));
        }
        let (wire, size) = match result {
            Ok(sizes) => sizes,
            Err((error, wire)) => {
                self.job.received = self.job.received.saturating_add(wire);
                let speed = speed(wire, spent, opt.progress.bits);
                let at = start + wire;
                let end = whole.map(|n| format!("/{n}")).unwrap_or_default();
                // The end can come in the line between two chunks as well.
                let cut = error.kind() == io::ErrorKind::UnexpectedEof || bu_http::Cut::is(&error);
                let what = match cut {
                    true => format!("Connection closed at byte {at}."),
                    false => format!("Read error at byte {at}{end} ({}).", reason(&error)),
                };
                opt.say(format_args!("{} ({speed}) - {what} ", clock()));
                let broken = error.kind() == io::ErrorKind::InvalidData && !cut && !packed;
                // The server did what these two ask for, and would do it once more
                // (RFC 9110 section 9.2.2, and RFC 5789). An error can come after that as well.
                let acts = matches!(&self.verb[..], b"POST" | b"PATCH");
                if broken || acts {
                    opt.say(format_args!("Giving up.\n\n"));
                    return Err(told(if broken { 7 } else { 4 }));
                }
                return Err(retry(4));
            }
        };
        input.keep();
        if fine {
            self.job.received = self.job.received.saturating_add(wire);
        }
        let here = start + size;
        if let Some(whole) = whole.filter(|whole| partial && here < *whole) {
            let speed = speed(wire, spent, opt.progress.bits);
            opt.say(format_args!(
                "{} ({speed}) - The server sent only a part, up to byte {here}/{whole}. ",
                clock()
            ));
            return Ok(Step::Rest);
        }
        // Not before the last part, as a tag can stand in two of them.
        if let Some(links) = &mut self.links {
            links.finish();
        }
        self.target.stamp(self.job, time.filter(|_| fine));
        if !fine {
            self.opt.brief(format_args!("{}:\n", show(&self.url)));
            self.error(status, &text);
            return Err(told(8));
        }
        match trouble {
            Some((true, text)) => opt.note(format_args!("Last-modified header {text}.\n")),
            Some((false, text)) => opt.say(format_args!("Last-modified header {text}.\n")),
            None => {}
        }
        self.job.files += 1;
        if opt.xattr {
            self.describe();
        }
        self.finish(here, total.filter(|_| !packed), wire, spent);
        let css = kind.filter(|kind| *kind != Kind::Other);
        self.note(css.map(|kind| kind == Kind::Css));
        self.came(true);
        if partial && self.links.is_none() {
            return self.reread(kind).map(|()| Step::Done);
        }
        Ok(Step::Done)
    }
    /// The last line about a file.
    fn finish(&self, size: u64, total: Option<u64>, wire: u64, spent: Duration) {
        let opt = self.opt;
        let total = total.map(|n| format!("/{n}")).unwrap_or_default();
        let name = self.target.shown(opt);
        let speed = speed(wire, spent, opt.progress.bits);
        let time = clock();
        if opt.output.as_deref() == Some(OsStr::new("-")) {
            opt.say(format_args!(
                "{time} ({speed}) - written to stdout [{size}{total}]\n\n"
            ));
        } else {
            let quoted = bu_quote::locale(&name);
            opt.say(format_args!(
                "{time} ({speed}) - {quoted} saved [{size}{total}]\n\n"
            ));
        }
        let url = self.plain.as_ref().unwrap_or(&self.url);
        let url = show(&self.job.bare(url.clone()));
        opt.brief(format_args!(
            "{time} URL:{url} [{size}{total}] -> \"{name}\" [{}]\n",
            self.tries
        ));
    }
    /// --xattr: write where the file came from into its attributes.
    fn describe(&self) {
        let start = (self.hops > 0).then(|| {
            let first = &self.first;
            format!("{}://{}", scheme(first), place(first))
        });
        self.target.describe(self.job, &self.url, start);
    }

    /// A 304, a 416, or -nc leaves the local file, and its links still count.
    /// These replies need not describe the document (RFC 9110 sections 15.4.5
    /// and 15.5.17). `kind` is what the caller knows. Otherwise a suffix such
    /// as `.html` decides. For a name such as `about`, ask the server if the
    /// file has links to follow, but not with -nc.
    fn reread(&mut self, kind: Option<Kind>) -> Result<()> {
        let opt = self.opt;
        if self.want.rules {
            if self.text.is_none() {
                let mut text = Vec::new();
                if let Ok(file) = self.target.read() {
                    file.take(RULES).read_to_end(&mut text)?;
                }
                self.text = Some(text);
            }
            return Ok(());
        }
        if !self.want.reads || kind == Some(Kind::Other) {
            return Ok(());
        }
        // -nc sent no request for `/p` kept as `p/index.html`. That name is
        // ours, and only the server knows if `/p` leads to `/p/`, where links
        // start.
        let ours = opt.no_clobber && self.target.nested;
        let kind = kind.or_else(|| copied(opt, &self.target.name).filter(|_| !ours));
        if opt.output.is_some() {
            // With -O the page is somewhere inside the combined file.
            if kind.is_some() || self.inquire()? != Kind::Other {
                return Err(io::Error::other(
                    "cannot read links back from a combined output file",
                ));
            }
            return Ok(());
        }
        let file = self.target.read()?;
        if self.target.file.is_none() && self.job.kept.has(&file)? {
            // With -nd -nc this is another page of the same name.
            return Ok(());
        }
        let mut file = self.target.original(opt).unwrap_or(file);
        let mut scan = |kind: Kind, letters| -> Result<Option<Links>> {
            let Some(mut links) = kind.links(opt, letters) else {
                return Ok(None);
            };
            file.rewind()?;
            io::copy(&mut file, &mut links)?;
            links.finish();
            Ok(Some(links).filter(|links| !links.found.is_empty()))
        };
        self.links = match kind {
            Some(kind) => scan(kind, self.letters)?,
            // As in GNU wget, -nc asks no one about a file that is here.
            None if opt.no_clobber && !ours => None,
            // Do not ask about a file without links.
            None if scan(Kind::Html, self.letters)?.is_none()
                && scan(Kind::Css, self.letters)?.is_none() =>
            {
                None
            }
            None => {
                let kind = self.inquire()?;
                scan(kind, self.letters)?
            }
        };
        Ok(())
    }
    /// Ask for the type of a file that is complete on disk, and note its
    /// encoding and the URL that its links start from, which is the last one
    /// after redirects. Some
    /// servers refuse HEAD or leave the type out of its reply (RFC 9110
    /// section 9.3.2), so fall back to the header of a GET and drop the
    /// connection. A GET without a type gives a page, as in a first download.
    /// The log has nothing of it unless it fails.
    fn inquire(&mut self) -> Result<Kind> {
        self.opt.log.mute(true);
        let head = self.header(b"HEAD");
        let known = head.ok().and_then(|(reply, url)| {
            let kind = page(&reply).filter(|_| (200..300).contains(&reply.status));
            Some((kind?, reply, url))
        });
        let whole = match known {
            Some(_) => None,
            None => Some(self.header(b"GET")),
        };
        self.opt.log.mute(false);
        let (kind, reply, url) = match known {
            Some(known) => known,
            None => {
                let (reply, url) = whole.expect("asked above")?;
                if !(200..300).contains(&reply.status) {
                    let reason = String::from_utf8_lossy(&reply.reason);
                    return Err(self.refuse(reply.status, &reason, &url));
                }
                (page(&reply).unwrap_or(Kind::Html), reply, url)
            }
        };
        self.letters = Letters::remote(self.opt, reply.header(b"Content-Type"));
        self.url = url;
        Ok(kind)
    }
    /// The header of the reply that the URL leads to, and the URL that gave it.
    fn header(&mut self, verb: &[u8]) -> Result<(Response, Url)> {
        let mut url = self.url.clone();
        for _ in 0..=self.opt.redirects.unwrap_or(20) {
            self.job.secured(&mut url);
            let ask = Ask {
                verb,
                ..Ask::default()
            };
            let (reply, input) = exchange(self.job, &url, self.opt.proxy(&url)?, &ask)?;
            let reply = reply.head;
            let place = reply.header(b"Location").filter(|_| moves(&reply));
            let Some(place) = place else {
                return Ok((reply, url));
            };
            url = resolve(&url, place, self.opt)?;
            input.skip(reply);
        }
        Err(told(8))
    }
}

/// The most text that rules for robots can have (RFC 9309 section 2.5).
const RULES: u64 = 512 * 1024;

/// The length that a reply gives for its file, whose bytes a reply to HEAD
/// leaves out.
fn announced(reply: &Response) -> Option<u64> {
    match reply.length() {
        Some(0) if reply.status != 204 => {
            let field = reply.header(b"Content-Length")?;
            std::str::from_utf8(field).ok()?.trim().parse().ok()
        }
        length => length,
    }
}

/// Who else reads a file as it arrives.
struct Tee {
    links: Option<Links>,
    text: Option<Vec<u8>>,
    /// How much of the start --start-pos leaves out of the file, and so here.
    skip: u64,
}
/// The output of a transfer, which remembers its own errors.
struct Sink<'a, W> {
    out: W,
    tee: &'a mut Tee,
    error: Option<io::Error>,
}
impl<W: Write> Write for Sink<'_, W> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        if let Err(error) = self.out.write_all(data) {
            let kind = error.kind();
            self.error = Some(error);
            return Err(kind.into());
        }
        let skip = self.tee.skip.min(data.len() as u64);
        self.tee.skip -= skip;
        let saved = &data[skip as usize..];
        if let Some(links) = &mut self.tee.links {
            links.write_all(saved)?;
        }
        if let Some(text) = &mut self.tee.text {
            let room = (RULES as usize).saturating_sub(text.len());
            text.extend(&saved[..saved.len().min(room)]);
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> Result<()> {
        self.out.flush().inspect_err(|error| {
            self.error = Some(error.kind().into());
        })
    }
}
/// The bytes that came, and those that were written. An error has the former.
type Copied = std::result::Result<(u64, u64), (io::Error, u64)>;
/// The rest of a file, which has to be as long as its Content-Range says.
struct Part<R>(R, Option<u64>);
impl<R: Read> Read for Part<R> {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let n = self.0.read(buffer)?;
        if let Some(left) = &mut self.1 {
            if n == 0 && !buffer.is_empty() && *left > 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            *left = left
                .checked_sub(n as u64)
                .ok_or_else(|| io::Error::other("the part is longer than the server said"))?;
        }
        Ok(n)
    }
}
pub(super) fn copy(body: &mut impl Read, out: &mut impl Write, meter: &mut Meter) -> Copied {
    let mut buffer = vec![0; 64 * 1024];
    let mut count = 0;
    loop {
        let n = match body.read(&mut buffer) {
            Ok(0) => return Ok((count, count)),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err((e, count)),
        };
        out.write_all(&buffer[..n]).map_err(|e| (e, count))?;
        count += n as u64;
        meter.add(n as u64);
    }
}
/// Copy a body that is a gzip file.
fn unpack(body: &mut impl Read, out: &mut impl Write, meter: &mut Meter) -> Copied {
    struct Counted<'m, 'o, R>(R, &'m mut Meter<'o>, u64, Option<io::Error>);
    impl<R: Read> Read for Counted<'_, '_, R> {
        fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
            let n = self.0.read(buffer).map_err(|e| {
                let kind = e.kind();
                self.3 = Some(e);
                io::Error::from(kind)
            })?;
            self.1.add(n as u64);
            self.2 += n as u64;
            Ok(n)
        }
    }
    struct Written<W>(W, u64);
    impl<W: Write> Write for Written<W> {
        fn write(&mut self, data: &[u8]) -> Result<usize> {
            let n = self.0.write(data)?;
            self.1 += n as u64;
            Ok(n)
        }
        fn flush(&mut self) -> Result<()> {
            self.0.flush()
        }
    }
    let mut input = BufReader::new(Counted(body, meter, 0, None));
    let mut out = Written(out, 0);
    let options = &mut Default::default();
    let result = bu_flate::decode_live(&mut input, &mut out, bu_flate::Format::Gzip, options);
    let own = input.get_mut();
    let count = own.2;
    match (own.3.take(), result) {
        (Some(e), _) => Err((e, count)),
        (None, Err(e)) => Err((e, count)),
        (None, Ok(_)) => Ok((count, out.1)),
    }
}

#[test]
fn what_came_of_a_gzip_body_goes_out_before_the_rest_is_there() {
    use std::{cell::RefCell, rc::Rc};
    type Page = Rc<RefCell<Vec<u8>>>;
    struct Slow(Page, bool);
    impl Read for Slow {
        fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
            if std::mem::replace(&mut self.1, true) {
                assert_eq!(*self.0.borrow(), b"event\n");
                return Ok(0);
            }
            // The header of a gzip file, and a stored block that is not the last.
            let part = b"\x1f\x8b\x08\0\0\0\0\0\0\x03\0\x06\0\xf9\xffevent\n";
            buffer[..part.len()].copy_from_slice(part);
            Ok(part.len())
        }
    }
    struct Shared(Page);
    impl Write for Shared {
        fn write(&mut self, data: &[u8]) -> Result<usize> {
            self.0.borrow_mut().write(data)
        }
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }
    let page = Page::default();
    let opt = Options::default();
    let mut meter = Meter::new(&opt, &Name("-".into()), 0, None);
    let mut body = Slow(page.clone(), false);
    assert!(unpack(&mut body, &mut Shared(page), &mut meter).is_err());
}
