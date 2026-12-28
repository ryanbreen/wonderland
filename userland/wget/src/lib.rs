//! Byte-oriented file downloads over HTTP, HTTPS, and FTP.
#![forbid(unsafe_code)]
use bu_http::{
    auth,
    cookies::{Dialect, Jar},
    url,
};
mod ask;
mod convert;
mod ftp;
mod guard;
mod hsts;
mod letters;
mod line;
mod links;
mod log;
mod names;
mod netrc;
mod ntlm;
mod options;
mod priority;
mod progress;
#[cfg(test)]
mod safety_tests;
#[cfg(test)]
mod site_tests;
mod spider;
mod table;
mod target;
#[cfg(test)]
mod tests;
mod warc;
mod web;
use bu_sys::Entry;
use bu_time::{Timestamp, Zone};
use options::Options;
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Result, Seek, SeekFrom, Write},
    net::TcpStream,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
    },
    path::Path,
    process::ExitCode,
    rc::Rc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use target::{entry, Name, Target};
use url::{split, Scheme, Url};

/// A size with one decimal below ten units.
fn human(bytes: u64) -> String {
    let mut scaled = bytes as f64;
    let mut unit = 0;
    while scaled >= 1024.0 && unit < 6 {
        scaled /= 1024.0;
        unit += 1;
    }
    let digits = usize::from(unit > 0 && scaled < 10.0);
    let suffix = ["", "K", "M", "G", "T", "P", "E"][unit];
    format!("{scaled:.digits$}{suffix}")
}

/// The time that is this many seconds after 1970 began, or before that.
fn instant(seconds: i64) -> Option<SystemTime> {
    let way = Duration::from_secs(seconds.unsigned_abs());
    match seconds {
        0.. => UNIX_EPOCH.checked_add(way),
        _ => UNIX_EPOCH.checked_sub(way),
    }
}
/// The whole seconds of a time, down from a part of one.
fn seconds(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(since) => since.as_secs().try_into().ok(),
        Err(before) => {
            let way = before.duration();
            let whole = i64::try_from(way.as_secs()).ok()?;
            Some(-whole - i64::from(way.subsec_nanos() > 0))
        }
    }
}
fn http_date(bytes: &[u8]) -> Option<SystemTime> {
    instant(bu_http::date::parse(bytes)?)
}
fn format_date(t: SystemTime) -> Option<String> {
    Some(bu_http::date::format(seconds(t)?))
}
/// The size of the part that goes on at an offset, and that of the whole file. A
/// server can leave the unit out, or not know how long the file is. A part need not go
/// up to the end of the file.
fn range(value: &[u8], offset: u64) -> Result<(u64, u64)> {
    let invalid = || io::Error::other("unexpected Content-Range");
    let span = match value.get(..5) {
        Some(unit) if unit.eq_ignore_ascii_case(b"bytes") => {
            let rest = &value[5..];
            rest.strip_prefix(b":").unwrap_or(rest).trim_ascii_start()
        }
        _ => value,
    };
    let (bounds, total) = split(span, b'/');
    let (start, end) = split(bounds, b'-');
    let number = |s: &[u8]| {
        std::str::from_utf8(s)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(invalid)
    };
    let end = number(end)?.checked_add(1).ok_or_else(invalid)?;
    let total = match total {
        b"*" => None,
        _ => Some(number(total)?),
    };
    if offset == 0 || number(start)? != offset || end <= offset {
        return Err(invalid());
    }
    let whole = total.unwrap_or(end);
    if whole < end {
        return Err(invalid());
    }
    Ok((end - offset, whole))
}

/// An error that the log has already.
#[derive(Debug)]
struct Told {
    code: u8,
    /// Another try could work.
    again: bool,
}
impl std::fmt::Display for Told {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "failed with status {}", self.code)
    }
}
impl std::error::Error for Told {}
fn told(code: u8) -> io::Error {
    io::Error::other(Told { code, again: false })
}
fn retry(code: u8) -> io::Error {
    io::Error::other(Told { code, again: true })
}
fn verdict(error: &io::Error) -> Option<&Told> {
    error.get_ref()?.downcast_ref()
}

/// A server with the login for it.
struct Account {
    auth: auth::Auth,
    /// The user named the server, so it gets the user's own headers.
    own: bool,
}

/// Whether a link starts with a scheme, as the original sees one.
fn schemed(link: &[u8]) -> bool {
    let name = link.split(|b| *b == b':').next().unwrap_or_default();
    let fits = |b: &u8| b.is_ascii_alphanumeric() || b"+-".contains(b);
    name.len() < link.len() && !name.is_empty() && name.iter().all(fits)
}

/// The links of a page, and the URL that they start from.
type Leads = (Url, links::Links);

struct Job<'a> {
    opt: &'a Options,
    output: Option<File>,
    status: u8,
    /// Bytes of file data received, the files, and the time that they took.
    received: u64,
    files: u64,
    spent: Duration,
    /// A file was asked for, so --wait applies to the next.
    begun: bool,
    saved: convert::Saved,
    /// The files of the walk that goes on.
    kept: target::Kept,
    accounts: Vec<Account>,
    /// The rules for robots of each server, and whether it has a file with them.
    rules: HashMap<Vec<u8>, (Vec<u8>, bool)>,
    /// The links of a robots.txt that is a page. The file of -O has those of others
    /// too, so they cannot be read from there.
    aside: HashMap<Vec<u8>, Leads>,
    /// The URLs that --spider found to lead nowhere.
    broken: table::Table<()>,
    /// The run keeps its files and walks, so it asks for none of them twice.
    remembers: bool,
    /// A walk takes the files that an earlier one of this run got, with their links.
    shares: bool,
    /// How many walks began.
    walks: usize,
    /// The URL as the user gave it, before --use-askpass filled in a login.
    typed: Option<Url>,
}
impl<'a> Job<'a> {
    fn new(opt: &'a Options) -> Self {
        Self {
            opt,
            output: None,
            status: 0,
            received: 0,
            files: 0,
            spent: Duration::ZERO,
            begun: false,
            saved: convert::Saved::default(),
            kept: target::Kept::default(),
            accounts: Vec::new(),
            rules: HashMap::new(),
            aside: HashMap::new(),
            broken: table::Table::default(),
            remembers: false,
            shares: false,
            walks: 0,
            typed: None,
        }
    }
    /// The quota stops -r and -i between files. The current file is completed,
    /// and URLs given as operands are still fetched.
    fn over(&self) -> bool {
        self.opt.quota != 0 && self.received > self.opt.quota
    }
    /// Report an error that the log does not have yet, and keep its status.
    fn fail(&mut self, error: &io::Error) {
        use io::ErrorKind::*;
        let code = match verdict(error) {
            Some(told) => told.code,
            None => {
                self.opt
                    .note(format_args!("wget: {}\n", bu_inet::reason(error)));
                match error.kind() {
                    _ if auth::is_denied(error) => 6,
                    PermissionDenied | WriteZero | StorageFull | BrokenPipe => 3,
                    _ => 4,
                }
            }
        };
        self.note(code)
    }
    /// Keep the lowest nonzero status, except that 1 yields to every other.
    fn note(&mut self, code: u8) {
        if self.status <= 1 || code > 1 && code < self.status {
            self.status = code
        }
    }
    /// Whether to try again after an error, and the pause before that.
    /// `stuck` says that nothing can continue what arrived.
    fn again(&self, error: &io::Error, tries: u64, stuck: bool) -> bool {
        let opt = self.opt;
        if !verdict(error).is_some_and(|told| told.again) {
            if verdict(error).is_none() {
                opt.note(format_args!("wget: {}\n", bu_inet::reason(error)));
            }
            return false;
        }
        if stuck || tries >= opt.attempts() {
            opt.say(format_args!("Giving up.\n\n"));
            return false;
        }
        opt.say(format_args!("Retrying.\n\n"));
        let longest = opt.retry_wait.unwrap_or(Duration::from_secs(10));
        std::thread::sleep(Duration::from_secs(tries).min(longest));
        true
    }
    /// Wait between files, for -w, by 0.5 to 1.5 times that with --random-wait.
    fn pause(&mut self) {
        let wait = self.opt.wait.filter(|_| self.begun);
        self.begun = true;
        let Some(mut wait) = wait else {
            return;
        };
        let mut random = [0; 2];
        if self.opt.random_wait && bu_sys::random_bytes(&mut random).is_ok() {
            wait = wait.mul_f64(0.5 + f64::from(u16::from_ne_bytes(random)) / 65536.0);
        }
        std::thread::sleep(wait);
    }

    /// The account for a server, which is one of ~/.netrc unless the user
    /// named the server.
    fn account(&mut self, url: &Url) -> usize {
        let known = self.accounts.iter().position(|own| own.auth.covers(url));
        known.unwrap_or_else(|| {
            let login = self.opt.kept(url, None).ok().flatten();
            let auth = auth::Auth::new(url.clone(), login);
            self.accounts.push(Account { auth, own: false });
            self.accounts.len() - 1
        })
    }
    /// The login that a request for a URL can use.
    fn login(&mut self, url: &Url) -> Option<auth::Login> {
        let at = self.account(url);
        self.accounts[at].auth.login(url).cloned()
    }
    /// Take the login that the user gave for a server. `own` says that the user
    /// named the server, and not a list from the network.
    fn welcome(&mut self, url: &Url, own: bool) -> Result<()> {
        let known = self.accounts.iter().position(|own| own.auth.covers(url));
        let mut own = own;
        if let Some(at) = known {
            let before = self.accounts[at].own;
            if (before || !own) && url.login.is_none() {
                return Ok(());
            }
            own |= before;
            self.accounts.remove(at);
        }
        let mut origin = url.clone();
        origin.login = None;
        let mut auth = auth::Auth::new(origin, self.opt.login(url, own)?);
        if self.opt.eager && own {
            auth.send_basic();
        }
        self.accounts.push(Account { auth, own });
        Ok(())
    }
    /// Turn a URL into one with TLS if its host asked for that. Each request goes
    /// through here first, those after a redirect too. The same host over TLS
    /// gets what the user gave for it.
    fn secured(&mut self, url: &mut Url) -> bool {
        let plain = url.clone();
        let changed = self.opt.secured(url);
        if changed {
            self.secure(&plain, url);
        }
        changed
    }
    /// Let the same host over TLS have what the user gave for it.
    fn secure(&mut self, plain: &Url, url: &Url) {
        let known = self.accounts.iter().find(|own| own.auth.covers(plain));
        let next = self.accounts.iter().any(|own| own.auth.covers(url));
        if known.is_some_and(|own| own.own) && !next {
            let mut named = url.clone();
            named.login.clone_from(&plain.login);
            let _ = self.welcome(&named, true);
        }
    }

    /// Take a login back out of a URL that --use-askpass put in. The original
    /// has it in the first request alone. Another server gets nothing of it, and
    /// neither does FTP on the same host, which would log in with it.
    fn bare(&self, mut url: Url) -> Url {
        let same = |typed: &&Url| {
            typed.host == url.host && (!url.scheme.is_ftp() || typed.allows(&url, false))
        };
        if let Some(typed) = self.typed.as_ref().filter(same) {
            url.login.clone_from(&typed.login);
        }
        url
    }
    /// Get what a URL of the user leads to. The error ends the run.
    fn fetch(&mut self, raw: &[u8]) -> Result<()> {
        let opt = self.opt;
        let raw = &letters::Letters::local(opt).text(raw);
        let mut url = match web::address(raw, opt) {
            Ok(url) => url,
            Err(text) => {
                opt.note(format_args!("{text}.\n"));
                self.note(1);
                return Ok(());
            }
        };
        if let Some(program) = &opt.ask_program {
            self.typed = Some(url.clone());
            ask::login(program, &mut url)?;
        }
        self.open(url, true);
        self.typed = None;
        Ok(())
    }
    /// The same for a URL that can be read. `own` says that the user named its
    /// server.
    fn open(&mut self, url: Url, own: bool) {
        let opt = self.opt;
        opt.ask(Some(&url).filter(|_| own));
        self.kept = target::Kept::default();
        let proxied = url.scheme.is_ftp() && opt.proxy(&url).is_ok_and(|p| p.is_some());
        let result = if url.scheme.is_ftp() && !proxied {
            ftp::fetch(self, &url, own)
        } else {
            self.welcome(&url, own).and_then(|()| {
                if opt.walks() {
                    self.walk(url);
                    return Ok(());
                }
                let got = web::get(self, &url, &web::Want::default())?;
                self.tidy(&got.target, false);
                Ok(())
            })
        };
        if let Err(error) = result {
            self.fail(&error)
        }
    }
    fn walk(&mut self, root: Url) {
        let mut walk = spider::Walk::new(root);
        self.walks += 1;
        while let Some((url, page, depth)) = walk.next(self.opt) {
            if self.over() {
                return;
            }
            if let Err(error) = self.step(&mut walk, &url, page.as_deref(), depth) {
                self.fail(&error)
            }
        }
    }
    /// The file that this run has for a URL already, with the links to follow in it,
    /// if `reads` wants them and this walk does not have them yet.
    fn reuse(&mut self, url: &Url, reads: bool) -> Option<(Rc<convert::Place>, Option<Leads>)> {
        let login = self.login(url);
        let (place, came) = self.saved.earlier(url, &login, self.opt)?;
        let own = came.walk == self.walks;
        if own && (came.read || !reads) {
            return Some((place, None));
        }
        if !came.new || !own && !self.shares {
            return None;
        }
        if !reads {
            return Some((place, None));
        }
        let links = match self.opt.output {
            Some(_) => self.aside.remove(&convert::key(url)),
            None => self.saved.links(&place, self.opt),
        };
        Some((place, links))
    }
    /// Get one file of a walk, and queue its links.
    fn step(
        &mut self,
        walk: &mut spider::Walk,
        url: &Url,
        page: Option<&Url>,
        depth: usize,
    ) -> Result<()> {
        let opt = self.opt;
        if url.scheme.is_ftp() && opt.proxy(url)?.is_none() {
            return ftp::linked(self, url);
        }
        let reads = walk.reads(opt, depth);
        if depth > 0 && url.target == b"/robots.txt" && !self.remembers {
            // The rules came from there, and the file did not stay.
            let known = self.rules.get(&origin(url));
            if known.is_some_and(|(_, found)| *found) {
                opt.trace(format_args!("Already read \"{}\".\n", show(url)));
                return Ok(());
            }
        }
        if let Some((place, links)) = self.reuse(url, reads) {
            let name = opt.placed(&place.dirs, &place.name);
            opt.trace(format_args!(
                "Already downloaded \"{}\", reusing it from \"{name}\".\n",
                show(url)
            ));
            return match links {
                Some((base, links)) => self.lead(walk, base, links, depth, &name),
                None => Ok(()),
            };
        }
        let want = web::Want {
            referer: page,
            walk: true,
            reads,
            ..web::Want::default()
        };
        let got = web::get(self, url, &want)?;
        let result = match got.links {
            Some(links) => self.lead(walk, got.url, links, depth, &got.target.shown(opt)),
            None => Ok(()),
        };
        self.tidy(&got.target, false);
        result
    }
    /// Queue the links of a page, unless it asks robots not to follow them.
    fn lead(
        &mut self,
        walk: &mut spider::Walk,
        page: Url,
        links: links::Links,
        depth: usize,
        name: &Name,
    ) -> Result<()> {
        let opt = self.opt;
        if links.closed && !opt.no_robots {
            opt.say(format_args!(
                "nofollow attribute found in {name}. Will not follow any links on this page\n"
            ));
            return Ok(());
        }
        let base = self.bare(page);
        walk.follow(&base, links, depth, opt, &mut |url| self.barred(url))
    }
    /// Whether the server's rules for robots bar a URL.
    fn barred(&mut self, url: &Url) -> bool {
        let opt = self.opt;
        let origin = origin(url);
        if !self.rules.contains_key(&origin) {
            opt.say(format_args!("Loading robots.txt; please ignore errors.\n"));
            let want = web::Want {
                rules: true,
                reads: opt.output.is_some(),
                ..web::Want::default()
            };
            let mut at = url.clone();
            at.target = b"/robots.txt".to_vec();
            let (mut text, mut found) = (Vec::new(), false);
            // RFC 9309 section 2.3.1.3: without a file there are no rules.
            match web::get(self, &at, &want) {
                Ok(got) => {
                    if let Some(links) = got.links {
                        self.aside.insert(convert::key(&at), (got.url, links));
                    }
                    self.tidy(&got.target, true);
                    text = got.text.unwrap_or_default();
                    // A page there can have links to follow.
                    found = !got.html;
                }
                Err(error) if verdict(&error).is_none() => {
                    opt.note(format_args!("wget: {}\n", bu_inet::reason(&error)));
                }
                Err(_) => {}
            }
            self.rules.insert(origin.clone(), (text, found));
        }
        spider::blocked(&self.rules[&origin].0, url.path())
    }
    /// Remove a file that was only read for its links, or that --spider or
    /// --delete-after does not keep.
    fn tidy(&mut self, target: &Target, rules: bool) {
        let opt = self.opt;
        if opt.output.is_some() || !(opt.delete || opt.checks() && opt.walks() || target.spare) {
            return;
        }
        let name = target.shown(opt);
        let judged = target.judged.as_ref().unwrap_or(&target.name);
        if opt.delete || opt.checks() || rules {
            opt.say(format_args!("Removing {name}.\n"));
        } else if !opt.walks() || spider::fits(opt, judged.as_bytes()) {
            // The list has the plain name only.
            return;
        } else {
            opt.say(format_args!(
                "Removing {name} since it should be rejected.\n"
            ));
        }
        if let Err(error) = target.remove() {
            opt.note(format_args!("unlink: {}\n", bu_inet::reason(&error)));
        }
        if !rules && opt.walks() {
            opt.say(format_args!("\n"));
        }
    }

    /// Get the URLs of an input file, which can be a URL itself.
    fn list(&mut self, name: &OsStr) {
        let opt = self.opt;
        let shown = Name(name.to_owned());
        // The file with the text, which is another one for a list from a server.
        let mut place = Name(name.to_owned());
        let mut html = opt.html;
        let base = opt.base.as_ref();
        let mut letters = letters::Letters::local(opt);
        let base = base.map(|base| letters.text(base.as_bytes()));
        let mut start = base.and_then(|base| web::address(&base, opt).ok());
        let known = [&b"http://"[..], b"https://", b"ftp://", b"ftps://"];
        let remote = known.iter().any(|start| name.as_bytes().starts_with(start));
        let whole = letters.text(name.as_bytes());
        // A server that gives the list does not get to say who hears of a login.
        let from = remote.then(|| web::address(&whole, opt).ok());
        let from = from.flatten();
        let text = if name == "-" {
            let mut text = Vec::new();
            io::stdin().lock().read_to_end(&mut text).map(|_| text)
        } else if remote {
            let got = self.remote(&whole);
            got.map_or(Ok(Vec::new()), |got| {
                html |= got.html;
                letters = got.letters;
                if opt.base.is_none() {
                    start = Some(got.url.clone());
                }
                place = got.target.planned(opt);
                if opt.checks() && opt.output.is_some() {
                    place.0.push(&got.target.suffix);
                }
                got.target.text(self)
            })
        } else {
            std::fs::read(name)
        };
        let text = text.unwrap_or_else(|error| {
            opt.note(format_args!("{place}: {}\n", bu_inet::reason(&error)));
            Vec::new()
        });
        let mut found: Vec<Url> = Vec::new();
        if html {
            let mut links = links::Links::page(opt.strict_comments);
            links.letters = letters;
            let _ = links.write_all(&text);
            links.finish();
            // A page can lead to more than files, so what is no URL is no error.
            let whole = |start: &Option<Url>, link: &[u8]| match start {
                Some(start) => web::resolve(start, link, opt).ok(),
                None if schemed(link) => {
                    let url = link.windows(3).any(|w| w == b"://");
                    url.then(|| web::address(link, opt).ok())?
                }
                None => {
                    let link = log::plain(link);
                    opt.note(format_args!(
                        "{place}: Cannot resolve incomplete link {link}.\n"
                    ));
                    None
                }
            };
            let bases = links.bases.iter();
            let bases = bases.map(|(base, _)| whole(&start, base).or_else(|| start.clone()));
            let bases: Vec<_> = bases.collect();
            for (link, mark) in links.found.iter().zip(&links.marks) {
                let url = match links.base(mark) {
                    Some(at) => whole(&bases[at], link),
                    None => whole(&start, link),
                };
                found.extend(url.filter(|_| mark.tag != "form"));
            }
        } else {
            let lines = text.split(|b| *b == b'\n').map(<[u8]>::trim_ascii);
            for line in lines.filter(|line| !line.is_empty()) {
                let mut line = letters.text(line);
                if let Some(start) = start.as_ref().filter(|_| line.starts_with(b"//")) {
                    // The rest is a whole address, which can have a login.
                    let whole = show(start);
                    line = [split(whole.as_bytes(), b':').0, b":", &line]
                        .concat()
                        .into();
                }
                let whole = start
                    .as_ref()
                    .and_then(|start| web::resolve(start, &line, opt).ok());
                match whole.map_or_else(|| web::address(&line, opt), Ok) {
                    Ok(url) => found.push(url),
                    Err(text) => {
                        opt.note(format_args!("{place}: Invalid URL {text}\n"));
                        self.note(1);
                    }
                }
            }
        }
        if found.is_empty() {
            opt.note(format_args!("No URLs found in {shown}.\n"));
        }
        for url in found {
            if self.over() {
                self.status = 1;
                return;
            }
            let own = from.as_ref().is_none_or(|from| from.allows(&url, false));
            self.open(url, own)
        }
    }
    /// Download a list of URLs. With -O it goes there too, as in the original.
    fn remote(&mut self, name: &[u8]) -> Option<web::Got> {
        let url = match web::address(name, self.opt) {
            Ok(url) => url,
            Err(text) => {
                self.opt.note(format_args!("{text}.\n"));
                self.note(1);
                return None;
            }
        };
        self.opt.ask(Some(&url));
        let got = self.welcome(&url, true).and_then(|()| {
            let want = web::Want {
                list: true,
                ..web::Want::default()
            };
            web::get(self, &url, &want)
        });
        got.map_err(|error| self.fail(&error)).ok()
    }

    fn run(&mut self, urls: Vec<OsString>) -> Result<()> {
        let opt = self.opt;
        let begun = Instant::now();
        if let Some(name) = opt.output.as_ref().filter(|name| *name != "-") {
            if opt.no_clobber && Path::new(name).exists() {
                let name = bu_quote::locale(name);
                opt.say(format_args!("File {name} already there; not retrieving.\n"));
                self.status = 1;
                return Ok(());
            }
            // Also with -c, which then has nothing to go on with. An older file
            // can be a link to one that must not change.
            if opt.unlink && !opt.checks() {
                let _ = std::fs::remove_file(name);
            }
            // --spider writes nothing, so what is there stays.
            let file = (!opt.checks()).then(|| {
                OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(!opt.resume)
                    .open(name)
            });
            match file.transpose() {
                Ok(file) => self.output = file,
                Err(e) => {
                    let name = name.to_string_lossy();
                    // The original says so with -q too.
                    opt.always(format_args!("{name}: {}\n", bu_inet::reason(&e)));
                    self.status = 1;
                    return Ok(());
                }
            }
        }
        let reads = opt.recursive || opt.converts();
        if let Some(name) = opt.output.as_ref().filter(|_| reads) {
            // Standard output is no such file, wherever it goes.
            let regular = match &self.output {
                _ if name == "-" => false,
                Some(file) => file.metadata()?.is_file(),
                None => std::fs::metadata(name).map_or(true, |about| about.is_file()),
            };
            if !regular {
                bu_sys::eprintln!(
                    "-k or -r can be used together with -O only if outputting to a regular file."
                );
                self.status = 1;
                return Ok(());
            }
        }
        if let Some(name) = &opt.load_cookies {
            match std::fs::read(name) {
                Ok(text) => opt.cookies.jar().load(&text, now()),
                Err(e) => opt.note(format_args!(
                    "Cannot open cookies file {}: {}\n",
                    bu_quote::locale(name),
                    bu_inet::reason(&e)
                )),
            }
        }
        spider::begin_log(opt);
        opt.open_hsts();
        let many = urls.len() != 1 || opt.walks();
        self.remembers = opt.walks() && !opt.checks() && !opt.delete;
        let several = urls.len() > 1 || opt.input.is_some();
        self.shares = self.remembers && several && opt.output.is_none();
        for arg in urls {
            self.fetch(arg.as_bytes())?
        }
        if let Some(name) = &opt.input {
            self.list(name);
        }
        if opt.spider && opt.recursive {
            self.report_broken();
        }
        // Empty files alone are not worth a sum.
        if (many || opt.input.is_some()) && self.received > 0 {
            self.total(begun.elapsed());
        }
        if let Some(name) = opt.save_cookies.as_ref().filter(|_| !opt.no_cookies) {
            let mut text = format!(
                "# HTTP Cookie File\n# Generated by Wget (Wonderland) on {}.\n# Edit at your own risk.\n\n",
                clock()
            )
            .into_bytes();
            text.extend(opt.cookies.jar().lines(opt.keep_session, now()));
            // The files that came count, so this is a message alone.
            let _ = std::fs::write(name, text).inspect_err(|e| {
                let what = match e.kind() {
                    io::ErrorKind::StorageFull => "Error closing",
                    _ => "Cannot open cookies file",
                };
                let (name, why) = (bu_quote::locale(name), bu_inet::reason(e));
                opt.note(format_args!("{what} {name}: {why}\n"));
            });
        }
        opt.save_hsts();
        if opt.converts() {
            let start = Instant::now();
            drop(self.output.take());
            let count = std::mem::take(&mut self.saved).convert(opt)?;
            let time = progress::lasted(start.elapsed());
            let time = time.trim_end_matches('s');
            opt.say(format_args!(
                "Converted links in {count} files in {time} seconds.\n"
            ));
        }
        Ok(())
    }
    fn report_broken(&self) {
        let opt = self.opt;
        let count = self.broken.len();
        match count {
            0 => opt.note(format_args!("Found no broken links.\n\n")),
            _ => {
                let end = if count == 1 { "" } else { "s" };
                let list = self.broken.iter().map(|(url, ())| log::plain(url));
                let list = list.collect::<Vec<_>>().join("\n");
                opt.note(format_args!(
                    "Found {count} broken link{end}.\n\n{list}\n\n"
                ));
            }
        }
    }
    /// The closing lines of a run with more than one file.
    fn total(&self, all: Duration) {
        let opt = self.opt;
        opt.note(format_args!(
            "FINISHED --{}--\nTotal wall clock time: {}\n\
             Downloaded: {} files, {} in {} ({})\n",
            clock(),
            progress::lasted(all),
            self.files,
            human(self.received),
            progress::lasted(self.spent),
            progress::speed(self.received, self.spent, opt.progress.bits),
        ));
        if self.over() {
            opt.note(format_args!(
                "Download quota of {} EXCEEDED!\n",
                human(opt.quota)
            ));
        }
    }
}

/// The local time, as the log has it.
fn clock() -> String {
    let zone = std::env::var("TZ").ok();
    let zone = Zone::load(zone.as_deref()).unwrap_or_else(|_| Zone::utc());
    let now = Timestamp::new(now(), 0);
    now.and_then(|t| zone.format(t, "%Y-%m-%d %H:%M:%S"))
        .unwrap_or_default()
}
fn now() -> i64 {
    seconds(SystemTime::now()).unwrap_or(0)
}
fn scheme(url: &Url) -> &'static str {
    match url.scheme {
        Scheme::Http => "http",
        Scheme::Https => "https",
        Scheme::Ftp => "ftp",
        Scheme::Ftps => "ftps",
    }
}
/// What the rules for robots go by.
fn origin(url: &Url) -> Vec<u8> {
    [scheme(url).as_bytes(), place(url).as_bytes()].join(&b' ')
}
/// The port that a URL of this kind leaves out.
fn standard(scheme: Scheme) -> u16 {
    match scheme {
        Scheme::Http => 80,
        Scheme::Https => 443,
        Scheme::Ftp | Scheme::Ftps => 21,
    }
}
/// The host, with a port unless it is the usual one.
fn place(url: &Url) -> String {
    let host = line::bracketed(&url.host);
    if url.port == standard(url.scheme) {
        host
    } else {
        format!("{host}:{}", url.port)
    }
}
/// A URL as the messages have it, without its password.
fn show(url: &Url) -> String {
    let login = match &url.login {
        Some(login) => {
            let (user, _) = split(login, b':');
            let secret = if login.contains(&b':') {
                ":*password*"
            } else {
                ""
            };
            format!("{}{secret}@", String::from_utf8_lossy(user))
        }
        None => String::new(),
    };
    let target = String::from_utf8_lossy(&url.target);
    format!("{}://{login}{}{target}", scheme(url), place(url))
}

/// A URL that cannot be read, without its password.
fn masked(text: &[u8]) -> String {
    let start = text.windows(3).position(|w| w == b"://");
    let start = start.map_or(0, |at| at + 3);
    let end = text[start..].iter().position(|b| b"/?#".contains(b));
    let end = end.map_or(text.len(), |at| start + at);
    let shown = String::from_utf8_lossy;
    let Some(login) = text[start..end].iter().rposition(|b| *b == b'@') else {
        return shown(text).into_owned();
    };
    let (user, secret) = split(&text[start..start + login], b':');
    let mask = if secret.is_empty() { "" } else { ":*password*" };
    let rest = &text[start + login..];
    format!(
        "{}{}{mask}{}",
        shown(&text[..start]),
        shown(user),
        shown(rest)
    )
}

/// Go on without the terminal, and say so.
fn leave(opt: &Options) -> Result<bool> {
    let pid = match bu_sys::shell::fork()? {
        bu_sys::shell::Fork::Parent(pid) => pid,
        bu_sys::shell::Fork::Child => {
            let _ = bu_sys::process::setsid();
            return Ok(false);
        }
    };
    let mut text = format!("Continuing in background, pid {pid}.\n");
    if let Some(name) = opt.chosen() {
        text += &format!("Output will be written to {}.\n", bu_quote::locale(name));
    }
    io::stdout().lock().write_all(text.as_bytes())?;
    Ok(true)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let argv: Vec<OsString> = argv.skip(1).collect();
    let (mut opt, urls) = match Options::parse(argv.iter().cloned()) {
        Ok(v) => v,
        Err(options::Stop(text, 0)) => {
            bu_sys::restore_sigpipe();
            let mut out = io::stdout().lock();
            let done = out.write_all(text.as_bytes()).and_then(|()| out.flush());
            return ExitCode::from(if done.is_ok() { 0 } else { 3 });
        }
        Err(options::Stop(text, code)) => {
            bu_sys::eprint!("{text}");
            return ExitCode::from(code);
        }
    };
    if let Some(message) = opt.conflict() {
        bu_sys::eprint!("{message}");
        return ExitCode::FAILURE;
    }
    if opt.ask_password {
        match ask::password(&opt) {
            Some(password) => {
                opt.password = Some(password);
                (opt.http_password, opt.ftp_password) = (None, None)
            }
            None => return ExitCode::FAILURE,
        }
    }
    if let Err(e) = opt.open_log() {
        bu_sys::eprintln!("wget: {e}");
        return ExitCode::FAILURE;
    }
    if opt.background {
        match leave(&opt) {
            Ok(false) => {}
            Ok(true) => return ExitCode::SUCCESS,
            Err(e) => {
                bu_sys::eprintln!("wget: {}", bu_inet::reason(&e));
                return ExitCode::FAILURE;
            }
        }
    }
    if let Err(e) = opt.log.outlive_the_terminal() {
        bu_sys::eprintln!("wget: {}", bu_inet::reason(&e));
        return ExitCode::FAILURE;
    }
    opt.settle();
    for arg in &argv {
        let word = [b"\"", arg.as_bytes(), b"\" "].concat();
        opt.warc.arguments.extend(word);
    }
    if warc::begin(&mut opt).is_err() {
        return ExitCode::FAILURE;
    }
    opt.trace(format_args!(
        "DEBUG output created by Wget {} (Wonderland) on {}.\n\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS
    ));
    let mut job = Job::new(&opt);
    if let Err(e) = job.run(urls) {
        job.fail(&e)
    }
    if opt.archive.as_ref().is_some_and(|own| !own.finish(&opt)) {
        job.note(3)
    }
    ExitCode::from(job.status)
}
