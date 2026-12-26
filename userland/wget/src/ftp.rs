//! Files, directories, and whole trees over FTP, with TLS (RFC 4217) or without.
//! Passive transfers ignore the advertised address and reuse the control peer.
use super::*;
use bu_http::Paced;
use bu_tls::{Client, Doubts, Watch};
use line::{passed, reason, Way};
use progress::{speed, Meter};
use std::{
    cell::Cell,
    collections::HashSet,
    fmt::Arguments,
    sync::{Arc, Mutex, PoisonError},
};

/// The most text that one directory can have.
const LISTING: u64 = 64 * 1024 * 1024;

/// A line of a listing.
struct Item {
    name: Vec<u8>,
    kind: Kind,
    size: Option<u64>,
    time: Option<SystemTime>,
    mode: u32,
}
#[derive(Clone, PartialEq)]
enum Kind {
    File,
    Directory,
    Link(Vec<u8>),
    /// A device, a pipe, or something else that no one can get.
    Other,
}
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// Read a line in the form of `ls -l`, or in that of Windows.
fn item(line: &[u8]) -> Option<Item> {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let kind = match line.first()? {
        b'-' => Kind::File,
        b'd' => Kind::Directory,
        b'l' => Kind::Link(Vec::new()),
        b'0'..=b'9' => return windows(line),
        _ => Kind::Other,
    };
    let mut words = Vec::new();
    let mut at = 0;
    while at < line.len() {
        if line[at].is_ascii_whitespace() {
            at += 1;
            continue;
        }
        let word = line[at..].iter().take_while(|b| !b.is_ascii_whitespace());
        let end = at + word.count();
        words.push((at, std::str::from_utf8(&line[at..end]).unwrap_or("")));
        at = end;
    }
    let mode = words.first()?.1.bytes().skip(1).take(9);
    let mode = mode.fold(0, |mode, b| {
        mode << 1 | u32::from(!matches!(b, b'-' | b'S' | b'T'))
    });
    // The columns before the date differ. The size stands right before it.
    let date = (2..words.len()).find(|&at| {
        let next = |step: usize| words.get(at + step).map_or("", |word| word.1);
        MONTHS.iter().any(|m| m.eq_ignore_ascii_case(words[at].1))
            && next(1).parse::<u8>().is_ok()
            && (next(2).contains(':') || next(2).parse::<u16>().is_ok())
    })?;
    let (_, last) = *words.get(date + 2)?;
    let start = words.get(date + 2)?.0 + last.len() + 1;
    let mut name = line.get(start..)?.trim_ascii_start().to_vec();
    let mut kind = kind;
    if let Kind::Link(to) = &mut kind {
        if let Some(at) = name.windows(4).position(|w| w == b" -> ") {
            *to = name.split_off(at)[4..].to_vec();
        }
    }
    // Some servers add the marks of `ls -F`.
    let mark = match kind {
        Kind::File if mode & 0o111 != 0 => b'*',
        Kind::Directory => b'/',
        Kind::Link(_) => b'@',
        _ => 0,
    };
    if name.len() > 1 && name.last() == Some(&mark) {
        name.pop();
    }
    if name.is_empty() {
        return None;
    }
    Some(Item {
        name,
        kind,
        size: words[date - 1].1.parse().ok(),
        time: moment(words[date].1, words[date + 1].1, last),
        mode,
    })
}
/// Read a line as `10-23-12  10:05AM  <DIR>  name`. The time can be one of 24 hours,
/// and a year with four digits can come first.
fn windows(line: &[u8]) -> Option<Item> {
    let mut rest = line;
    let mut word = || {
        let text = rest.trim_ascii_start();
        let size = text.iter().take_while(|b| !b.is_ascii_whitespace()).count();
        let (word, more) = text.split_at(size);
        rest = more;
        std::str::from_utf8(word).ok()
    };
    let (date, clock, size) = (word()?, word()?, word()?);
    let name = rest.trim_ascii_start().to_vec();
    let mut parts = date.split(['-', '/', '.']).map(str::parse::<usize>);
    let mut part = || parts.next()?.ok();
    let (a, b, c) = (part()?, part()?, part()?);
    let (year, month, day) = if a > 31 { (a, b, c) } else { (c, a, b) };
    let clock = clock.to_ascii_uppercase();
    let half = clock.strip_suffix("AM").or(clock.strip_suffix("PM"));
    let (hour, minute) = half.unwrap_or(&clock).split_once(':')?;
    let mut hour: u8 = hour.parse().ok()?;
    if half.is_some() {
        hour = hour % 12 + if clock.ends_with("PM") { 12 } else { 0 };
    }
    let month = MONTHS.get(month.checked_sub(1)?)?;
    let time = format!("{day} {month} {year:02} {hour}:{minute}");
    let kind = match size {
        size if size.starts_with('<') => Kind::Directory,
        _ => Kind::File,
    };
    (!name.is_empty()).then(|| Item {
        name,
        size: size.replace(',', "").parse().ok(),
        time: bu_http::date::parse(time.as_bytes()).and_then(instant),
        mode: if kind == Kind::File { 0o644 } else { 0o755 },
        kind,
    })
}
/// Read a listing of OpenVMS: `NAME.TYPE;VERSION  size  day-month-year time  [owner]  (protection)`.
/// A long name has the rest of its columns on the next line. Only the newest version
/// of a file, which comes first, can be had by a name without one.
fn versions(text: &[u8]) -> Vec<Item> {
    let mut found = Vec::<Item>::new();
    let mut open = false;
    let mut seen = HashSet::new();
    for line in text.split(|b| *b == b'\n') {
        let mut words = line
            .split(u8::is_ascii_whitespace)
            .filter(|word| !word.is_empty());
        let name = words.clone().next().and_then(|word| {
            let end = word.iter().rposition(|b| *b == b';')?;
            let (name, version) = (&word[..end], &word[end + 1..]);
            let whole = !version.is_empty() && version.iter().all(u8::is_ascii_digit);
            (whole && !name.is_empty()).then_some(name)
        });
        if let Some(name) = name {
            // It can look like a date.
            words.next();
            let dir = name.len().checked_sub(4).filter(|&at| at > 0);
            let dir = dir.filter(|&at| name[at..].eq_ignore_ascii_case(b".DIR"));
            let (kind, mode) = match dir {
                Some(_) => (Kind::Directory, 0o755),
                None => (Kind::File, 0o644),
            };
            let name = name[..dir.unwrap_or(name.len())].to_vec();
            open = seen.insert((name.clone(), dir.is_some()));
            if !open {
                continue;
            }
            let (size, time) = (None, None);
            found.push(Item {
                name,
                kind,
                size,
                time,
                mode,
            });
        }
        let Some(item) = found.last_mut().filter(|item| open && item.time.is_none()) else {
            continue;
        };
        let date = words.find(|word| word.iter().filter(|b| **b == b'-').count() == 2);
        let (Some(date), Some(clock)) = (date, words.next()) else {
            continue;
        };
        let date = String::from_utf8_lossy(date).replace('-', " ");
        let text = format!("{date} {}", String::from_utf8_lossy(clock));
        item.time = bu_http::date::parse(text.as_bytes()).and_then(instant);
    }
    found
}
/// The lines of a listing, or none if it has a form that is not known.
fn items(text: &[u8]) -> Option<Vec<Item>> {
    let lines = || text.split(|b| *b == b'\n').map(<[u8]>::trim_ascii);
    let items = text.split(|b| *b == b'\n').filter_map(item);
    let mut items = Vec::from_iter(items);
    if items.is_empty() {
        // A single line that looks like it is not enough where others say more.
        items = versions(text);
    }
    // The last two are of OpenVMS.
    let marks: [&[u8]; 3] = [b"total ", b"Directory ", b"Total of 0 "];
    let known = |line: &[u8]| line.is_empty() || marks.iter().any(|mark| line.starts_with(mark));
    (!items.is_empty() || lines().all(known)).then_some(items)
}
/// The URL of something in the directory of another one.
fn below(url: &Url, item: &Item) -> Url {
    let end: &[u8] = match item.kind {
        Kind::Directory => b"/",
        _ => b"",
    };
    let mut next = url.clone();
    next.target = [url.dir(), &quoted(&item.name), end].concat();
    next
}
/// Whether a name of a listing can be one of the directory.
fn proper(item: &Item) -> bool {
    !matches!(&item.name[..], b"." | b"..") && !item.name.iter().any(|b| matches!(b, b'/' | 0))
}
/// The time of a line. One without a year is of the last twelve months.
fn moment(month: &str, day: &str, last: &str) -> Option<SystemTime> {
    let read = |year: i64, clock: &str| {
        let text = format!("{day} {month} {year:04} {clock}");
        bu_http::date::parse(text.as_bytes())
    };
    let seconds = if last.contains(':') {
        let now = now();
        let year = 1970 + now / 31_556_952;
        let near = |year| read(year, last).filter(|time| *time <= now + 86400);
        near(year + 1)
            .or_else(|| near(year))
            .or_else(|| near(year - 1))?
    } else {
        read(last.parse().ok()?, "00:00")?
    };
    instant(seconds)
}

/// A name as a URL has it, where every character that means something in one is
/// escaped (RFC 3986 section 2.2). The original leaves these marks alone.
fn quoted(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &b in name {
        match b {
            _ if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) => out.push(b),
            _ => out.extend(format!("%{b:02X}").bytes()),
        }
    }
    out
}

/// A page with links to what a directory has.
fn index(url: &Url, items: &[Item]) -> Vec<u8> {
    // A name need not be UTF-8.
    let text = |bytes: &[u8]| {
        let mut out = Vec::new();
        for &c in bytes {
            match c {
                b'&' => out.extend(b"&amp;"),
                b'<' => out.extend(b"&lt;"),
                b'>' => out.extend(b"&gt;"),
                b'"' => out.extend(b"&quot;"),
                b' ' => out.extend(b"&#32;"),
                c => out.push(c),
            }
        }
        out
    };
    let place = format!("{}:{}", line::bracketed(&url.host), url.port);
    let kind = scheme(url);
    let dir = url::decode(url.dir());
    let dir = match dir.strip_suffix(b"/").unwrap_or(&dir) {
        b"" => b"/",
        dir => dir,
    };
    let title = [b"Index of ", &*text(dir), b" on ", place.as_bytes()].concat();
    let mut page = b"<!DOCTYPE HTML PUBLIC \"-//IETF//DTD HTML 2.0//EN\">\n<html>\n<head>\n\
        <title>"
        .to_vec();
    page.extend([&title[..], b"</title>\n</head>\n<body>\n<h1>", &title].concat());
    page.extend(b"</h1>\n<hr>\n<pre>\n");
    for item in items {
        let time = item.time.and_then(|time| {
            let time = seconds(time)?;
            let form = if time % 86400 == 0 {
                "%Y %b %d"
            } else {
                "%Y %b %d %H:%M"
            };
            Zone::utc().format(Timestamp::new(time, 0).ok()?, form).ok()
        });
        let slash = if item.kind == Kind::Directory {
            "/"
        } else {
            ""
        };
        let word = match item.kind {
            Kind::File => "File",
            Kind::Directory => "Directory",
            Kind::Link(_) => "Link",
            Kind::Other => "Not sure",
        };
        let link = String::from_utf8_lossy(&quoted(&item.name)).into_owned();
        let dir = String::from_utf8_lossy(url.dir());
        let row = format!(
            "  {:17}  {word:11} <a href=\"{kind}://{place}{}{link}{slash}\">",
            time.unwrap_or("time unknown".into()),
            dir.replace('"', "%22"),
        );
        page.extend(
            [
                row.as_bytes(),
                &text(&item.name),
                slash.as_bytes(),
                b"</a> ",
            ]
            .concat(),
        );
        match (&item.kind, item.size) {
            (Kind::File, Some(size)) => page.extend(format!(" ({size} bytes)").bytes()),
            (Kind::Link(to), _) => page.extend([b"-> ", &*text(to)].concat()),
            _ => {}
        }
        page.push(b'\n');
    }
    page.extend(b"</pre>\n</body>\n</html>\n");
    page
}

/// What the options say about FTP over TLS.
#[derive(Default)]
pub(super) struct Cover {
    /// TLS begins with the connection, and the server needs no AUTH.
    pub implicit: bool,
    /// Data connections do not take up the session of the control connection.
    pub anew: bool,
    /// Only the control connection has TLS.
    pub clear_data: bool,
    /// Go on without TLS if the server has none.
    pub fallback: bool,
}
/// The port for TLS from the start.
const IMPLICIT: u16 = 990;
/// A URL with the port that the connection really goes to.
fn landed(opt: &Options, url: &Url) -> Url {
    let mut url = url.clone();
    if url.scheme == Scheme::Ftps && opt.cover.implicit && url.port == standard(url.scheme) {
        url.port = IMPLICIT;
    }
    url
}
/// The sessions that a server lets others take up. The last one stays, as a
/// server need not give another. Each has the certificates of the server, which
/// can take a megabyte, so only the newest few count.
#[derive(Default)]
struct Tickets(Mutex<Vec<bu_tls::Session>>);
const TICKETS: usize = 8;
impl Tickets {
    fn take(&self) -> Option<bu_tls::Session> {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match all.len() {
            0 | 1 => all.last().cloned(),
            _ => all.pop(),
        }
    }
}
impl Watch for Tickets {
    fn session(&self, session: bu_tls::Session) {
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if all.len() == TICKETS {
            all.remove(0);
        }
        all.push(session)
    }
}
/// A connection, of commands or of data.
enum Talk {
    Clear(TcpStream),
    Secure(Box<Client<TcpStream>>),
}
impl Read for Talk {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        match self {
            Self::Clear(stream) => stream.read(buf),
            Self::Secure(client) => client.read(buf),
        }
    }
}
impl Write for Talk {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        match self {
            Self::Clear(stream) => stream.write(data),
            Self::Secure(client) => client.write(data),
        }
    }
    fn flush(&mut self) -> Result<()> {
        match self {
            Self::Clear(stream) => stream.flush(),
            Self::Secure(client) => client.flush(),
        }
    }
}

/// A control connection after the login.
struct Session<'a> {
    opt: &'a Options,
    input: BufReader<Talk>,
    /// The connection below TLS.
    tcp: TcpStream,
    host: Vec<u8>,
    tickets: Arc<Tickets>,
    /// What is wrong with the certificate that the user takes all the same.
    doubt: Cell<Doubts>,
    /// Data connections have TLS too.
    private: bool,
    /// The server is not one of Unix, so LIST may not know -a. That is not settled yet.
    odd: bool,
    /// The user hears that its listings are read as if they were of Unix.
    strange: bool,
    /// What LIST gets.
    all: &'static [u8],
    /// The server runs OpenVMS, where a directory is DISK:[NAME.NAME].
    vms: bool,
    /// The directory that the login led to, and the one it is in now.
    home: Vec<u8>,
    here: Option<Vec<u8>>,
}
/// What an FTP server gets from a user without a password.
pub(super) const PASSWORD: &str = "-wget@";
/// A start of a connection that is none.
fn broken(opt: &Options) -> io::Error {
    opt.note(format_args!("Error in server response. Closing.\n"));
    retry(4)
}
impl<'a> Session<'a> {
    /// Connect and log in. Only a server that the user named, which `own` tells,
    /// gets the login of the options.
    fn open(opt: &'a Options, url: &Url, kind: u8, own: bool) -> Result<Self> {
        let login = opt.login(url, own)?;
        let given = opt.ftp_user.as_ref().or(opt.user.as_ref());
        let given = given.filter(|_| own);
        if url.scheme == Scheme::Ftps {
            opt.security.ready(opt)?;
        }
        let (stream, _) = opt.dial(&url.host, landed(opt, url).port)?;
        let mut own = Self {
            opt,
            input: BufReader::new(Talk::Clear(stream.try_clone()?)),
            tcp: stream,
            host: url.host.clone(),
            tickets: Arc::default(),
            doubt: Cell::default(),
            private: false,
            odd: false,
            strange: false,
            all: b"-a",
            vms: false,
            home: b"/".to_vec(),
            here: None,
        };
        let mut covered = url.scheme == Scheme::Ftps;
        if covered && opt.cover.implicit {
            own.cover().inspect_err(|_| {
                opt.note(format_args!(
                    "Server does not like implicit FTPS connections.\n"
                ));
            })?;
        }
        let greeting = own.reply().map_err(|_| broken(opt))?;
        if !greeting.starts_with(b"2") {
            return Err(broken(opt));
        }
        if covered && !opt.cover.implicit {
            covered = own.ask()?;
        }
        let (user, password) = match login {
            Some(login) => (login.user, login.password),
            None => {
                let name = split(url.login.as_deref().unwrap_or_default(), b':').0;
                let name = Some(url::decode(name))
                    .filter(|name| !name.is_empty())
                    .or_else(|| Some(given?.as_bytes().to_vec()));
                (name.unwrap_or(b"anonymous".to_vec()), PASSWORD.into())
            }
        };
        let shown = String::from_utf8_lossy(&user).into_owned();
        opt.say(format_args!("Logging in as {shown} ... "));
        if opt.show {
            opt.always(format_args!("\n"));
        }
        let mut answer = own.send("USER", &user)?;
        if !answer.starts_with(b"2") && !answer.starts_with(b"3") {
            // It can have too many users now.
            opt.say(format_args!("\n"));
            opt.note(format_args!("The server refuses login.\n"));
            return Err(retry(4));
        }
        if answer.starts_with(b"3") {
            answer = own.send("PASS", &password)?;
        }
        if !answer.starts_with(b"2") {
            opt.say(format_args!("\n"));
            opt.note(format_args!("Login incorrect.\n"));
            return Err(told(6));
        }
        own.step(format_args!("Logged in!\n"));
        if covered {
            own.protect()?;
        }
        own.step(format_args!("==> SYST ... "));
        let system = own.send("SYST", b"")?;
        let mut names = system.split(|b| !b.is_ascii_alphanumeric());
        own.vms = names.nth(1).is_some_and(|w| w.eq_ignore_ascii_case(b"vms"));
        own.odd = !own.vms && !system.windows(4).any(|w| w.eq_ignore_ascii_case(b"unix"));
        let known: [&[u8]; 3] = [b"unix", b"windows_nt", b"macos"];
        let has = |name: &&[u8]| {
            let mut parts = system.windows(name.len());
            parts.any(|part| part.eq_ignore_ascii_case(name))
        };
        own.strange = !own.vms && !known.iter().any(has);
        if own.vms {
            own.all = b"";
        }
        own.step(format_args!("done.    ==> PWD ... "));
        let answer = own.send("PWD", b"")?;
        let quoted = answer.split(|b| *b == b'"').nth(1);
        if let Some(home) = quoted.filter(|home| !home.is_empty()) {
            own.home = home.to_vec();
        }
        let kind = [kind.to_ascii_uppercase()];
        let letter = char::from(kind[0]);
        own.step(format_args!("done.\n==> TYPE {letter} ... "));
        if !own.send("TYPE", &kind)?.starts_with(b"2") {
            own.step(format_args!("\n"));
            opt.say(format_args!(
                "Unknown type `{letter}', closing control connection.\n"
            ));
            return Err(told(8));
        }
        own.step(format_args!("done.  "));
        Ok(own)
    }
    /// Speak TLS over a connection. That of data, for which `again` is set, takes
    /// up the session of this one, which shows the server that both have the
    /// same client.
    fn secure(&self, tcp: TcpStream, again: bool) -> Result<Talk> {
        let opt = self.opt;
        let resume = again && !opt.cover.anew;
        if resume {
            opt.note(format_args!("Resuming SSL session in data connection.\n"));
        }
        let session = self.tickets.take().filter(|_| resume);
        let way = Way {
            ftp: true,
            session,
            watch: (!again).then(|| self.tickets.clone() as Arc<dyn Watch>),
            doubt: Some(&self.doubt),
        };
        let (_, client) = opt.security.wrap(opt, tcp, &self.host, way)?;
        Ok(Talk::Secure(Box::new(client)))
    }
    /// Go on with TLS on this connection.
    fn cover(&mut self) -> Result<()> {
        self.input = BufReader::new(self.secure(self.tcp.try_clone()?, false)?);
        Ok(())
    }
    /// Ask the server for TLS, and tell whether there is any.
    fn ask(&mut self) -> Result<bool> {
        let opt = self.opt;
        self.step(format_args!("==> AUTH TLS ... "));
        if !self.send("AUTH", b"TLS")?.starts_with(b"234") {
            let text = "Server does not support AUTH TLS.";
            if opt.cover.fallback {
                opt.note(format_args!("{text} Falling back to FTP.\n"));
                return Ok(false);
            }
            opt.note(format_args!("{text}\n"));
            return Err(told(1));
        }
        // What came with the reply came without TLS, so anyone can have sent it.
        if !self.input.buffer().is_empty() {
            return Err(broken(opt));
        }
        self.cover()?;
        self.step(format_args!(" done.\n"));
        Ok(true)
    }
    /// Agree on what data connections have (RFC 4217 section 8 and 9).
    fn protect(&mut self) -> Result<()> {
        let level = if self.opt.cover.clear_data { "C" } else { "P" };
        for (verb, arg, end) in [("PBSZ", "0", "  "), ("PROT", level, "\n")] {
            self.step(format_args!("==> {verb} {arg} ... "));
            if !self.send(verb, arg.as_bytes())?.starts_with(b"2") {
                self.opt.note(format_args!(
                    "Server did not accept the '{verb} {arg}' command.\n"
                ));
                return Err(told(1));
            }
            self.step(format_args!("done.{end}"));
        }
        self.private = !self.opt.cover.clear_data;
        Ok(())
    }
    /// Start TLS on a data connection, if this session agreed on that.
    fn begin(&self, data: TcpStream) -> Result<Talk> {
        if !self.private {
            return Ok(Talk::Clear(data));
        }
        self.secure(data, true).map_err(|error| {
            // The next connection may fare better, unless no one vouches for it.
            match verdict(&error) {
                Some(told) if told.code == 4 => retry(4),
                _ => error,
            }
        })
    }
    /// What the log has in place of the commands and replies of -S.
    fn step(&self, text: Arguments<'_>) {
        if !self.opt.show {
            self.opt.say(text)
        }
    }
    fn receive(&mut self) -> Result<Vec<u8>> {
        self.reply().map_err(|_| self.broken())
    }
    /// A reply that says nothing of the file. The next try has a new connection.
    fn broken(&self) -> io::Error {
        self.step(format_args!("\n"));
        self.opt.note(format_args!(
            "Error in server response, closing control connection.\n"
        ));
        retry(4)
    }
    /// What the server says of a transfer that ended. `known` is what the line
    /// about it begins with.
    fn verdict(&mut self, known: &str) -> Result<Vec<u8>> {
        self.reply().map_err(|_| {
            let opt = self.opt;
            opt.note(format_args!("{known}Control connection closed.\n"));
            retry(4)
        })
    }
    fn reply(&mut self) -> Result<Vec<u8>> {
        let mut text = Vec::new();
        let reply = bu_ftp::reply(&mut self.input, &mut text);
        let text = String::from_utf8_lossy(&text);
        if self.opt.show {
            self.opt.note(format_args!("{text}"));
        } else {
            self.opt.trace(format_args!("{text}"));
        }
        reply
    }
    fn send(&mut self, verb: &str, arg: &[u8]) -> Result<Vec<u8>> {
        self.write(verb, arg)?;
        self.receive()
    }
    fn write(&mut self, verb: &str, arg: &[u8]) -> Result<()> {
        let mut line = verb.as_bytes().to_vec();
        if !arg.is_empty() {
            line.push(b' ');
            line.extend(arg)
        }
        if line.iter().any(|b| matches!(b, 0 | 10 | 13)) {
            self.opt.note(format_args!("wget: invalid FTP operand\n"));
            return Err(told(8));
        }
        if self.opt.show || self.opt.debug {
            let shown = match verb {
                "PASS" => "PASS Turtle Power!".into(),
                _ => String::from_utf8_lossy(&line) + "\r",
            };
            let start = if self.opt.show { "" } else { "\n" };
            self.opt.always(format_args!("{start}--> {shown}\n\n"));
        }
        line.extend(b"\r\n");
        self.input.get_mut().write_all(&line).map_err(|error| {
            self.opt
                .note(format_args!("Write failed, closing control connection.\n"));
            let _ = error;
            retry(4)
        })
    }
    /// Go to the directory of a URL.
    fn enter(&mut self, url: &Url) -> Result<()> {
        let dir = url::decode(url.dir());
        let dir = dir.strip_prefix(b"/").unwrap_or(&dir);
        let own = dir.strip_suffix(b"/").unwrap_or(dir);
        let dir = match own {
            b"" => self.home.clone(),
            // A name with a slash would not fit after the one of the home.
            dir if self.vms => dir.to_vec(),
            dir if dir.starts_with(b"/") || self.home == b"/" => {
                [b"/", dir.strip_prefix(b"/").unwrap_or(dir)].concat()
            }
            dir => {
                // On Windows this can be C:\ftp or C:/.
                let home = self.home.strip_suffix(b"/").unwrap_or(&self.home);
                [home, b"/", dir].concat()
            }
        };
        let fresh = self.here.is_none();
        if self.here.as_ref() == Some(&dir) {
            self.opt.say(format_args!("==> CWD not required.\n"));
            return Ok(());
        }
        if fresh && dir == self.home {
            self.opt.say(format_args!("==> CWD not needed.\n"));
            self.here = Some(dir);
            return Ok(());
        }
        let shown = log::plain(&dir);
        let mut steps = vec![(1, dir.clone())];
        if self.vms {
            if !dir.starts_with(b"/") && dir != self.home {
                steps.insert(0, (0, self.home.clone()));
            }
            // After a path of names with slashes, this leads back to names of OpenVMS.
            if dir.contains(&b'/') {
                steps.push((2, b"[]".to_vec()));
            }
        }
        for (number, step) in steps {
            self.step(format_args!("==> CWD ({number}) {shown} ... "));
            let answer = self.send("CWD", &step)?;
            if !answer.starts_with(b"2") {
                if !answer.starts_with(b"5") {
                    return Err(self.broken());
                }
                let name = bu_quote::locale(OsStr::from_bytes(own));
                self.opt.say(format_args!("\n"));
                self.opt.note(format_args!("No such directory {name}.\n\n"));
                return Err(told(8));
            }
            self.step(format_args!("done.\n"));
        }
        self.here = Some(dir);
        Ok(())
    }
    /// Get a data connection ready.
    fn data(&mut self) -> Result<Data> {
        let peer = self.tcp.peer_addr()?;
        let verb = match (self.opt.active, peer.is_ipv4()) {
            (true, true) => "PORT",
            (true, false) => "EPRT",
            (false, true) => "PASV",
            (false, false) => "EPSV",
        };
        self.step(format_args!("==> {verb} ... "));
        let failed = |own: &Self, text: Arguments<'_>, error| {
            own.step(format_args!("\n"));
            own.opt.note(format_args!("{text}.\n"));
            error
        };
        let data = if self.opt.active {
            let address = self.tcp.local_addr()?.ip();
            let listener = std::net::TcpListener::bind((address, 0))?;
            let port = listener.local_addr()?.port();
            let arg = match address {
                std::net::IpAddr::V4(address) => {
                    let place = address.to_string().replace('.', ",");
                    format!("{place},{},{}", port >> 8, port & 255)
                }
                address => format!("|2|{address}|{port}|"),
            };
            if !self.send(verb, arg.as_bytes())?.starts_with(b"2") {
                return Err(failed(self, format_args!("Invalid PORT"), retry(4)));
            }
            Data::Waits(listener, peer.ip())
        } else {
            let answer = self.send(verb, b"")?;
            if !answer.starts_with(b"2") {
                let text = format_args!("Cannot initiate {verb} transfer");
                return Err(failed(self, text, told(8)));
            }
            let Ok(port) = bu_ftp::passive_port(&answer) else {
                let text = format_args!("Cannot parse {verb} response");
                return Err(failed(self, text, retry(4)));
            };
            let mut address = peer;
            address.set_port(port);
            let (limit, read) = self.opt.limits();
            let ip = address.ip();
            self.opt
                .trace(format_args!("trying to connect to {ip} port {port}\n"));
            let from = self.opt.origin()?;
            let stream = line::connect(from, address, limit).map_err(|error| {
                let reason = reason(&error);
                self.opt.say(format_args!("\n"));
                self.opt.note(format_args!(
                    "couldn't connect to {ip} port {port}: {reason}\n"
                ));
                retry(4)
            })?;
            stream.set_read_timeout(read)?;
            stream.set_write_timeout(read)?;
            Data::Open(stream)
        };
        self.step(format_args!("done.    "));
        Ok(data)
    }
}
enum Data {
    Open(TcpStream),
    /// The server connects, and nobody else may.
    Waits(std::net::TcpListener, std::net::IpAddr),
}
impl Data {
    fn stream(self, opt: &Options) -> Result<TcpStream> {
        let (listener, peer) = match self {
            Self::Open(stream) => return Ok(stream),
            Self::Waits(listener, peer) => (listener, peer),
        };
        let (_, read) = opt.limits();
        listener.set_nonblocking(true)?;
        let begun = Instant::now();
        loop {
            match listener.accept() {
                Ok((stream, from)) if from.ip() == peer => {
                    stream.set_nonblocking(false)?;
                    stream.set_read_timeout(read)?;
                    return Ok(stream);
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if read.is_some_and(|limit| begun.elapsed() >= limit) {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// What comes over a data connection, with the first part of it at hand.
struct Feed {
    data: Talk,
    begun: Instant,
    buffer: Vec<u8>,
    first: Option<Result<usize>>,
}
impl Feed {
    fn new(data: Talk) -> Self {
        let mut own = Self {
            data,
            begun: Instant::now(),
            buffer: vec![0; 64 * 1024],
            first: None,
        };
        own.first = Some(own.read());
        own
    }
    fn read(&mut self) -> Result<usize> {
        loop {
            match self.data.read(&mut self.buffer) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                came => return came,
            }
        }
    }
    /// The next part, which is empty at the end.
    fn next(&mut self) -> Result<&[u8]> {
        let size = self.first.take().unwrap_or_else(|| self.read())?;
        Ok(&self.buffer[..size])
    }
    /// Whether anything came. A server can refuse a connection of TLS 1.3 once
    /// the handshake is over on this side.
    fn brings(&self) -> bool {
        matches!(self.first, Some(Ok(1..)))
    }
}

/// The files of one operand, over one control connection.
struct Visit<'j, 'a> {
    job: &'j mut Job<'a>,
    opt: &'a Options,
    session: Option<Session<'a>>,
    /// There was a connection already.
    landed: bool,
    /// A transfer failed, and the session can go on.
    steady: bool,
    /// The letter of TYPE.
    kind: u8,
    /// The user named the server.
    own: bool,
    /// The caller reads the file, and removes it if it does not stay.
    lent: bool,
}
/// The last part of a URL as it is written.
fn last(url: &Url) -> &[u8] {
    url.target.rsplit(|b| *b == b'/').next().unwrap_or_default()
}
/// Whether a name is a pattern.
fn wild(name: &[u8]) -> bool {
    name.iter().any(|b| b"*?[".contains(b))
}
/// Take the `;type=` off a URL (RFC 1738 section 3.2.2). There is no query in one of
/// FTP, so a question mark is a part of the path.
fn typed(url: &Url) -> (Url, u8) {
    let mut url = url.clone();
    let end = url.target.len().saturating_sub(7);
    let kind = url.target[end..].to_ascii_lowercase();
    let kind = match kind.strip_prefix(b";type=") {
        Some([kind @ (b'a' | b'i' | b'd')]) => {
            url.target.truncate(end);
            if *kind == b'd' && !url.target.ends_with(b"/") {
                url.target.push(b'/');
            }
            *kind
        }
        _ => b'i',
    };
    let parts = Vec::from_iter(url.target.split(|b| *b == b'?'));
    url.target = parts.join(&b"%3F"[..]);
    (url, kind)
}

/// Get what an operand or a line of a list leads to. `own` tells whether it is
/// one of the user.
pub(super) fn fetch(job: &mut Job<'_>, url: &Url, own: bool) -> Result<()> {
    visit(job, url, job.opt.recursive, own)
}
/// Get a file that a page links to.
pub(super) fn linked(job: &mut Job<'_>, url: &Url) -> Result<()> {
    visit(job, url, false, false)
}
/// What a file that does not stay has after its name, so that it takes the place
/// of no other. One that gets a number needs nothing else.
pub(super) fn suffix(opt: &Options) -> &'static str {
    match opt.delete && opt.replaces() {
        true => ".tmp",
        false => "",
    }
}
fn visit(job: &mut Job<'_>, url: &Url, deep: bool, own: bool) -> Result<()> {
    let opt = job.opt;
    let (plain, kind) = typed(url);
    let mut visit = Visit {
        job,
        opt,
        session: None,
        landed: false,
        steady: false,
        kind: if kind == b'd' { b'a' } else { kind },
        own,
        lent: false,
    };
    let path = plain.path().to_vec();
    let name = url::decode(&path[plain.dir().len()..]);
    let pattern = !opt.no_glob && wild(last(url));
    if deep || pattern || opt.timestamp && !name.is_empty() {
        return visit.tree(&plain, url, &name, pattern, deep, 0);
    }
    if name.is_empty() {
        let mut target = Target::new(visit.job, &plain, "")?;
        return visit.directory(&plain, &mut target);
    }
    let mut target = Target::new(visit.job, &plain, suffix(opt))?;
    visit.single(&plain, url, &mut target)
}
/// Go on from a redirect of an HTTP server, or get a list of URLs, for which
/// `own` is set.
pub(super) fn moved(job: &mut Job<'_>, url: &Url, target: &mut Target, own: bool) -> Result<()> {
    let opt = job.opt;
    let (plain, kind) = typed(url);
    let mut visit = Visit {
        job,
        opt,
        session: None,
        landed: false,
        steady: false,
        kind: if kind == b'd' { b'a' } else { kind },
        own,
        lent: true,
    };
    if plain.path().ends_with(b"/") {
        return visit.directory(&plain, target);
    }
    visit.single(&plain, url, target)
}

impl<'a> Visit<'_, 'a> {
    /// The connection, which is where a file starts unless one is open.
    fn session(&mut self, url: &Url) -> Result<&mut Session<'a>> {
        if self.session.is_none() {
            self.session = Some(Session::open(self.opt, url, self.kind, self.own)?);
            self.landed = true;
        }
        let session = self.session.as_mut().expect("opened above");
        session.enter(url)?;
        Ok(session)
    }
    /// A URL as the log has it. Once there is a connection, that tells the port,
    /// as in GNU wget.
    fn place(&self, url: &Url) -> Url {
        match self.landed {
            true => landed(self.opt, url),
            false => url.clone(),
        }
    }
    fn show(&self, url: &Url) -> String {
        show(&self.place(url))
    }
    /// After a failed transfer, drop the session, unless the server told on it
    /// what happened.
    fn leave(&mut self) {
        if !std::mem::take(&mut self.steady) {
            self.session = None;
        }
    }
    fn head(&self, shown: &Url, name: &Name, tries: u64) {
        let shown = self.show(shown);
        let name = bu_quote::locale(name);
        let turn = match tries {
            1 => "          ".into(),
            _ => format!("  (try:{tries:2})"),
        };
        self.opt
            .say(format_args!("--{}--  {shown}\n{turn} => {name}\n", clock()));
    }
    /// Take the data connection, with TLS if there is to be any, and wait for
    /// what it brings first.
    fn feed(&self, data: Data) -> Result<Feed> {
        let data = data.stream(self.opt).map_err(|error| {
            self.opt.note(format_args!("accept: {}\n", reason(&error)));
            retry(4)
        })?;
        let session = self.session.as_ref().expect("the caller has one");
        Ok(Feed::new(session.begin(data)?))
    }
    /// Copy a data connection to its end, and return the size and the time.
    fn copy(
        &mut self,
        mut feed: Feed,
        out: &mut dyn Write,
        name: &Name,
        had: u64,
        whole: Option<u64>,
        failed: &mut Option<io::Error>,
    ) -> Result<(u64, Duration)> {
        let opt = self.opt;
        let session = self.session.as_mut().expect("the caller has one");
        let mut meter = Meter::new(opt, name, had, whole).since(feed.begun);
        let mut count = 0;
        let mut trouble = None;
        loop {
            match feed.next() {
                Ok([]) => break,
                Ok(part) => {
                    if let Err(error) = out.write_all(part) {
                        *failed = Some(error);
                        break;
                    }
                    count += part.len() as u64;
                    meter.add(part.len() as u64);
                }
                Err(e) => {
                    trouble = Some(e);
                    break;
                }
            }
        }
        if failed.is_none() && trouble.is_none() {
            *failed = out.flush().err();
        }
        let spent = meter.finish();
        self.job.spent += spent;
        if let Some(error) = trouble {
            let cut = error.kind() == io::ErrorKind::UnexpectedEof;
            let text = match &feed.data {
                Talk::Secure(_) if cut => "The TLS connection was non-properly terminated.".into(),
                _ => reason(&error),
            };
            opt.note(format_args!(
                "{} ({}) - Data connection: {text}; ",
                clock(),
                speed(count, spent, opt.progress.bits),
            ));
            // A server that is silent here has nothing to say there either.
            if !passed(&error) {
                if opt.show {
                    opt.note(format_args!("\n"));
                }
                let answer = session.verdict("")?;
                if !answer.starts_with(b"2") {
                    opt.note(format_args!("Data transfer aborted.\n"));
                }
                self.steady = true;
            }
            return Err(retry(4));
        }
        Ok((count, spent))
    }

    /// Read a directory. `shown` is the URL of the file or the directory that
    /// the list is for.
    fn list(&mut self, url: &Url, shown: &Url) -> Result<Vec<u8>> {
        let opt = self.opt;
        let dirs = opt.folders(url);
        let name = opt.placed(&dirs, OsStr::new(".listing"));
        let mut tries = 0;
        loop {
            tries += 1;
            self.head(shown, &name, tries);
            match self.listing(url, shown, &name, tries) {
                Ok(text) => {
                    if opt.keep_listing || opt.no_index && url.path().ends_with(b"/") {
                        let mut target = Target::apart(self.job, url, ".listing".into())?;
                        target.open(self.job, url, false)?;
                        target.writer(self.job, false).write_all(&text)?;
                        if opt.xattr {
                            target.describe(self.job, &self.place(url), None);
                        }
                        self.job.received = self.job.received.saturating_add(text.len() as u64);
                        self.job.files += 1;
                    } else {
                        let name = bu_quote::locale(&name);
                        opt.say(format_args!("Removed {name}.\n"));
                    }
                    return Ok(text);
                }
                Err(error) => {
                    self.leave();
                    if !self.job.again(&error, tries, false) {
                        return Err(told(verdict(&error).map_or(4, |told| told.code)));
                    }
                }
            }
        }
    }
    fn listing(&mut self, url: &Url, shown: &Url, name: &Name, tries: u64) -> Result<Vec<u8>> {
        let opt = self.opt;
        let mut session = self.session(url)?;
        let mut data = session.data()?;
        session.step(format_args!("==> LIST ... "));
        let mut answer = session.send("LIST", session.all)?;
        if session.odd && !answer.starts_with(b"1") {
            answer = session.send("LIST", b"")?;
            if answer.starts_with(b"1") {
                // That settles it for the directories that follow too.
                (session.odd, session.all) = (false, b"");
            }
        }
        if !answer.starts_with(b"1") {
            return Err(self.unlisted(&answer));
        }
        session.step(format_args!("done.\n"));
        let mut text = Bounded(Vec::new());
        let mut failed = None;
        let (mut size, mut spent);
        loop {
            let feed = self.feed(data)?;
            (size, spent) = self.copy(feed, &mut text, name, 0, None, &mut failed)?;
            if failed.is_some() {
                opt.note(format_args!("wget: the listing is too long\n"));
                return Err(told(4));
            }
            session = self.session.as_mut().expect("the transfer used it");
            let speed = speed(size, spent, opt.progress.bits);
            let known = format!("{} ({speed}) - ", clock());
            if !session.verdict(&known)?.starts_with(b"2") {
                opt.note(format_args!("{known}Data transfer aborted.\n"));
                self.steady = true;
                return Err(retry(4));
            }
            if !std::mem::take(&mut session.odd) || !text.0.is_empty() {
                break;
            }
            session.all = b"";
            // Such a server can take -a for the name of a file.
            data = session.data()?;
            session.step(format_args!("==> LIST ... "));
            let answer = session.send("LIST", b"")?;
            if !answer.starts_with(b"1") {
                // The empty list before says nothing of this directory.
                return Err(self.unlisted(&answer));
            }
            session.step(format_args!("done.\n"));
        }
        if opt.show {
            let rows = String::from_utf8_lossy(&text.0).replace('\r', "");
            opt.note(format_args!("{rows}"));
        }
        let shown = self.show(shown);
        if !opt.checks() {
            self.finish(&shown, name, size, size, spent, tries);
        } else {
            opt.brief(format_args!(
                "{} URL: {shown} [{size}] -> \"{name}\" [{tries}]\n",
                clock()
            ));
        }
        if self.session.as_ref().is_some_and(|session| session.strange) {
            opt.note(format_args!(
                "Unsupported listing type, trying Unix listing parser.\n"
            ));
        }
        Ok(text.0)
    }
    /// What to make of a refusal to list a directory.
    fn unlisted(&mut self, answer: &[u8]) -> io::Error {
        let opt = self.opt;
        if !answer.starts_with(b"5") {
            let session = self.session.as_ref().expect("the caller has one");
            return session.broken();
        }
        self.steady = true;
        if !opt.show {
            opt.say(format_args!("\n"));
        }
        opt.note(format_args!(
            "No such file or directory {}.\n\n",
            bu_quote::locale(".")
        ));
        told(8)
    }
    /// The last line about a file.
    fn finish(&self, shown: &str, name: &Name, size: u64, came: u64, spent: Duration, tries: u64) {
        let opt = self.opt;
        let speed = speed(came, spent, opt.progress.bits);
        let time = clock();
        if name.0 == "-" {
            opt.say(format_args!(
                "{time} ({speed}) - written to stdout [{size}]\n\n"
            ));
        } else {
            let quoted = bu_quote::locale(name);
            opt.say(format_args!(
                "{time} ({speed}) - {quoted} saved [{size}]\n\n"
            ));
        }
        opt.brief(format_args!(
            "{time} URL: {shown} [{size}] -> \"{name}\" [{tries}]\n"
        ));
    }

    /// Save a directory as a page.
    fn directory(&mut self, url: &Url, target: &mut Target) -> Result<()> {
        let opt = self.opt;
        let text = self.list(url, url)?;
        if opt.no_index || opt.checks() {
            return Ok(());
        }
        let mut items = self.items(&text).unwrap_or_default();
        items.retain(proper);
        let page = index(&self.place(url), &items);
        target.open(self.job, url, false)?;
        let name = target.shown(opt);
        {
            let mut out = target.writer(self.job, false);
            out.write_all(&page)?;
            out.flush()?;
        }
        let (name, size) = (bu_quote::locale(name), page.len());
        opt.say(format_args!("Wrote HTML-ized index to {name} [{size}].\n"));
        Ok(())
    }

    /// What a listing has. One in a form that is not known does not pass for that of
    /// an empty directory without a word.
    fn items(&self, text: &[u8]) -> Option<Vec<Item>> {
        let items = items(text);
        let told = self.session.as_ref().is_some_and(|session| session.strange);
        if items.is_none() && !told {
            self.opt.note(format_args!(
                "wget: the server lists files in an unknown form\n"
            ));
        }
        items
    }
    /// Get the files of a directory that fit a name, and with `deep` what is
    /// below it. `shown` is the URL that the log has for it.
    #[allow(clippy::too_many_arguments)]
    fn tree(
        &mut self,
        url: &Url,
        shown: &Url,
        name: &[u8],
        pattern: bool,
        deep: bool,
        depth: usize,
    ) -> Result<()> {
        let opt = self.opt;
        // Below the root of the server, the files go to work/a and not to %2Fwork/a.
        let mut url = url.clone();
        if let [b'/', b'%', b'2', b'F' | b'f', rest @ ..] = &url.target[..] {
            url.target = [b"//", rest].concat();
        }
        let url = &url;
        let text = self.list(url, shown)?;
        Target::apart(self.job, url, ".listing".into())?.enter(self.job, url)?;
        let url = &self.place(url);
        let items = match name.is_empty() || pattern {
            true => self.items(&text),
            false => items(&text),
        };
        if items.is_none() && name.is_empty() {
            return Err(told(8));
        }
        let items = items.unwrap_or_default();
        let items = self.chosen(items, url, name, pattern);
        if items.is_empty() && !name.is_empty() {
            let shown = bu_quote::locale(OsStr::from_bytes(name));
            if pattern {
                opt.say(format_args!("No matches on pattern {shown}.\n"));
                return Ok(());
            }
            if !spider::fits(opt, name) {
                return Ok(());
            }
            // A list can leave a file out that the server has.
            let mut target = Target::new(self.job, url, suffix(opt))?;
            return self.file(url, url, &mut target, None);
        }
        for item in &items {
            if self.job.over() {
                self.job.status = 1;
                return Ok(());
            }
            let shown = bu_quote::locale(OsStr::from_bytes(&item.name));
            match item.kind {
                Kind::Directory if deep => continue,
                Kind::Directory => {
                    opt.note(format_args!("Skipping directory {shown}.\n"));
                    continue;
                }
                Kind::Other => {
                    opt.note(format_args!("{shown}: unknown/unsupported file type.\n"));
                    continue;
                }
                _ => {}
            }
            let next = below(url, item);
            let link = matches!(item.kind, Kind::Link(_));
            let result = match &item.kind {
                Kind::Link(to) if opt.keep_symlinks => {
                    let name = opt.file_name(&next);
                    Target::apart(self.job, &next, name)?.link(self.job, &next, to)
                }
                _ => {
                    let mut target = Target::new(self.job, &next, suffix(opt))?;
                    self.file(&next, &next, &mut target, Some(item))
                }
            };
            if let Err(error) = result {
                // A link can well lead to a directory, or to nothing.
                let lost = verdict(&error).is_some_and(|told| told.code == 8);
                if !(link && lost && (deep || pattern)) {
                    self.job.fail(&error);
                }
            }
        }
        let level = opt.level.unwrap_or(5);
        if !deep || level != 0 && depth + 1 >= level {
            return Ok(());
        }
        for item in items.iter().filter(|item| item.kind == Kind::Directory) {
            if self.job.over() {
                self.job.status = 1;
                return Ok(());
            }
            let next = below(url, item);
            if !spider::inside(opt, &next) {
                let path = url::decode(next.path());
                let path = path.strip_prefix(b"/").unwrap_or(&path);
                let path = path.strip_suffix(b"/").unwrap_or(path);
                opt.say(format_args!(
                    "Not descending to {} as it is excluded/not-included.\n",
                    bu_quote::locale(OsStr::from_bytes(path))
                ));
                continue;
            }
            if let Err(error) = self.tree(&next, &next, b"", false, true, depth + 1) {
                self.job.fail(&error);
            }
        }
        Ok(())
    }

    /// The items of a listing that the run wants. Of several with one name the last
    /// counts, and a link only if it has the name for itself.
    fn chosen(&self, items: Vec<Item>, url: &Url, name: &[u8], pattern: bool) -> Vec<Item> {
        let opt = self.opt;
        let mut last: HashMap<Vec<u8>, usize> = HashMap::new();
        for (index, item) in items.iter().enumerate() {
            let own = last.entry(item.name.clone()).or_insert(index);
            if !matches!(item.kind, Kind::Link(_)) || matches!(items[*own].kind, Kind::Link(_)) {
                *own = index;
            }
        }
        let wanted = |(index, item): &(usize, Item)| {
            let fits = match name {
                b"" => true,
                _ if pattern => bu_walk::matches_bytes(name, &item.name, opt.ignore_case),
                _ => item.name == name,
            };
            let shown = || bu_quote::locale(OsStr::from_bytes(&item.name));
            if !fits || matches!(&item.name[..], b"." | b"..") {
                return false;
            }
            if !proper(item) || last[&item.name] != *index {
                opt.say(format_args!("Rejecting {} (Invalid Entry).\n", shown()));
                return false;
            }
            if item.kind != Kind::Directory && !spider::fits(opt, &item.name) {
                opt.say(format_args!("Rejecting {}.\n", shown()));
                return false;
            }
            let next = below(url, item);
            if !name.is_empty() && !pattern || spider::matches(opt, &next) {
                return true;
            }
            opt.say(format_args!(
                "{} is excluded/not-included through regex.\n",
                show(&next)
            ));
            false
        };
        let items = items.into_iter().enumerate().filter(wanted);
        items.map(|(_, item)| item).collect()
    }

    /// Whether -nc keeps the local file.
    fn keeps(&self, target: &Target) -> bool {
        let opt = self.opt;
        opt.no_clobber && !opt.checks() && opt.output.is_none() && target.exists()
    }
    /// Get the file of a URL that names it. Only a listing has its permissions.
    fn single(&mut self, url: &Url, shown: &Url, target: &mut Target) -> Result<()> {
        let mut item = None;
        let opt = self.opt;
        if (opt.keep_mode || opt.timestamp) && !opt.checks() && !self.keeps(target) {
            let name = url::decode(&url.path()[url.dir().len()..]);
            let text = self.list(url, shown)?;
            let mut items = items(&text).unwrap_or_default().into_iter();
            item = items.find(|item| item.name == name && item.kind != Kind::Directory);
        }
        self.file(url, shown, target, item.as_ref())
    }

    /// Get one file. `item` is its line in the listing, if there was one.
    fn file(
        &mut self,
        url: &Url,
        shown: &Url,
        target: &mut Target,
        item: Option<&Item>,
    ) -> Result<()> {
        let opt = self.opt;
        let quoted = bu_quote::locale(target.shown(opt));
        if self.keeps(target) {
            opt.say(format_args!(
                "File {quoted} already there; not retrieving.\n"
            ));
            self.note(url, target);
            return Ok(());
        }
        let known = item.filter(|item| !matches!(item.kind, Kind::Link(_)));
        let size = known.and_then(|item| item.size);
        let time = known.and_then(|item| item.time);
        if let (true, Some(local), Some(time)) = (opt.timestamp, target.modified, time) {
            let own = target.size(opt);
            let same = size.is_none() || own == size;
            if local >= time && same {
                opt.say(format_args!(
                    "Remote file no newer than local file {quoted} -- not retrieving.\n"
                ));
                self.note(url, target);
                return Ok(());
            }
            if local < time {
                opt.say(format_args!(
                    "Remote file is newer than local file {quoted} -- retrieving.\n\n"
                ));
            } else {
                let own = own.unwrap_or(0);
                opt.say(format_args!(
                    "The sizes do not match (local {own}) -- retrieving.\n\n"
                ));
            }
        }
        self.job.pause();
        let mut tries = 0;
        let mut spool = None;
        loop {
            tries += 1;
            self.head(shown, &target.planned(opt), tries);
            let result = self.transfer(url, shown, target, size, tries, &mut spool);
            let Err(error) = result else {
                break;
            };
            self.leave();
            if !self.job.again(&error, tries, false) {
                return Err(told(verdict(&error).map_or(4, |told| told.code)));
            }
            target.again(self.job, false)?;
        }
        if opt.checks() {
            return Ok(());
        }
        if let (true, Some(item)) = (opt.keep_mode, known) {
            if target.permit(self.job, item.mode).is_err() {
                let name = target.shown(opt);
                opt.note(format_args!("Failed to set permissions for {name}.\n"));
            }
        }
        if opt.xattr {
            target.describe(self.job, &self.place(url), None);
        }
        if opt.output.is_none() {
            target.stamp(self.job, item.and_then(|item| item.time));
        }
        if opt.delete && opt.output.is_none() {
            if !self.lent {
                opt.say(format_args!("Removing {}.\n", target.shown(opt)));
                target.remove()?;
            }
            return Ok(());
        }
        self.note(url, target);
        Ok(())
    }
    /// Note the file for links that lead to it.
    fn note(&mut self, url: &Url, target: &Target) {
        if self.opt.converts() && self.opt.output.is_none() {
            let place = convert::Place {
                dirs: target.dirs.clone(),
                name: target.name.clone(),
                added: target.added,
            };
            self.job.saved.add(self.job.opt, (url, url), place, None);
        }
    }
    /// Record what all tries together got of a file.
    fn archive(&self, url: &Url, spool: &mut Option<warc::Spool>) {
        if let (Some(archive), Some(spool)) = (&self.opt.archive, spool.take()) {
            let mut bare = self.place(url);
            bare.login = None;
            let session = self.session.as_ref();
            let peer = session.and_then(|own| own.tcp.peer_addr().ok());
            archive.resource(self.opt, &show(&bare), peer.map(|own| own.ip()), spool);
        }
    }
    /// Ask for the file once. `spool` has what earlier tries got of it, for the
    /// archive.
    fn transfer(
        &mut self,
        url: &Url,
        shown: &Url,
        target: &mut Target,
        listed: Option<u64>,
        tries: u64,
        spool: &mut Option<warc::Spool>,
    ) -> Result<()> {
        let opt = self.opt;
        let name = url::decode(&url.path()[url.dir().len()..]);
        let label = log::plain(&name);
        let named = bu_quote::locale(OsStr::from_bytes(&name));
        let missing = || {
            opt.note(format_args!("No such file {named}.\n\n"));
            told(8)
        };
        let session = self.session(url)?;
        // A list can have a zero for a size that it does not know.
        let listed = listed.filter(|size| *size > 0);
        let mut size = listed;
        if listed.is_none() {
            session.step(format_args!("==> SIZE {label} ... "));
            let answer = session.send("SIZE", &name)?;
            size = std::str::from_utf8(answer.strip_prefix(b"213 ").unwrap_or_default())
                .ok()
                .and_then(|text| text.trim().parse().ok());
            // The messages say nothing of a size that is zero.
            match size.filter(|size| *size > 0) {
                Some(size) => session.step(format_args!("{size}\n")),
                None => session.step(format_args!("done.\n\n")),
            }
        }
        if opt.checks() {
            drop(session.data()?);
            // The list tells whether the file is there.
            if !opt.recursive {
                self.session.as_mut().expect("opened above").here = None;
            }
            let text = self.list(url, shown)?;
            let mut items = items(&text).unwrap_or_default().into_iter();
            opt.say(format_args!("\n"));
            if !items.any(|item| item.name == name) {
                opt.note(format_args!("No such file {named}.\n"));
                return Err(told(8));
            }
            opt.note(format_args!("File {named} exists.\n"));
            return Ok(());
        }
        let session = self.session.as_mut().expect("opened above");
        let had = target.offset;
        // An output that takes nothing back has its part in any case, and a file whose
        // size is that of the part counts as complete below.
        if target.onward || size == Some(had) {
            target.same(size, [None, None], true)?;
        }
        // A file that this run began to write is whole at its very size alone.
        if had > 0 && size.is_some_and(|size| size == had || size < had && !target.written) {
            opt.say(format_args!("File has already been retrieved.\n"));
            let shown = self.show(shown);
            self.finish(&shown, &target.shown(opt), had, 0, Duration::ZERO, tries);
            self.archive(url, spool);
            return Ok(());
        }
        let data = session.data()?;
        let mut append = false;
        if had > 0 {
            session.step(format_args!("==> REST {had} ... "));
            append = session
                .send("REST", had.to_string().as_bytes())?
                .starts_with(b"3");
            if append {
                session.step(format_args!("done.    \n"));
            } else {
                session.step(format_args!("\nREST failed, starting from scratch.\n\n"));
            }
        }
        target.same(size, [None, None], append)?;
        session.step(format_args!("==> RETR {label} ... "));
        let answer = session.send("RETR", &name)?;
        if !answer.starts_with(b"1") {
            if !answer.starts_with(b"5") {
                return Err(session.broken());
            }
            self.steady = true;
            if !opt.show {
                opt.say(format_args!("\n"));
            }
            return Err(missing());
        }
        session.step(format_args!("done.\n"));
        let private = session.private;
        let start = if append { had } else { 0 };
        let length = || {
            let Some(size) = size.filter(|size| *size > 0) else {
                return;
            };
            let sized = |n: u64| match n {
                0..1024 => n.to_string(),
                _ => format!("{n} ({})", human(n)),
            };
            let rest = match start {
                0 => String::new(),
                _ => format!(", {} remaining", sized(size.saturating_sub(start))),
            };
            let end = if listed.is_none() {
                " (unauthoritative)"
            } else {
                ""
            };
            opt.say(format_args!("Length: {}{rest}{end}\n", sized(size)));
        };
        // The log has the length before what it says about TLS.
        if private {
            length();
        }
        let feed = self.feed(data)?;
        // An older file stays as it is until there is something in its place.
        let brings = feed.brings();
        if brings {
            target.begin(self.job, url, append).map_err(|_| told(3))?;
        }
        if !private {
            length();
        }
        let mut place = target.planned(opt);
        let mut failed = None;
        if brings && !append || spool.is_none() {
            *spool = opt.archive.as_ref().and_then(|own| own.spool(opt));
        }
        let result = {
            // The output borrows the job, which the count of time needs too.
            let output = self.job.output.take();
            let mut out = match brings {
                true => target.writer_to(output.as_ref(), append),
                false => Box::new(io::sink()),
            };
            let mut paced = Paced::new(&mut out, Some(opt.rate), None);
            let mut tee = warc::Tee(&mut paced, spool);
            let result = self.copy(feed, &mut tee, &place, start, size, &mut failed);
            drop(paced);
            drop(out);
            self.job.output = output;
            result
        };
        if let Some(error) = failed {
            return Err(target.unwritable(opt, &error));
        }
        let (count, spent) = result?;
        self.job.received = self.job.received.saturating_add(count);
        let session = self.session.as_mut().expect("the transfer used it");
        let known = format!(
            "{} ({}) - ",
            clock(),
            speed(count, spent, opt.progress.bits)
        );
        let answer = session.verdict(&known)?;
        let whole = start + count;
        if !answer.starts_with(b"2") || size.is_some_and(|size| size > whole) {
            opt.note(format_args!("{known}Data transfer aborted.\n"));
            self.steady = true;
            return Err(retry(4));
        }
        if !brings {
            // The rest of the file, or all of it, is empty.
            target.begin(self.job, url, append).map_err(|_| told(3))?;
            let output = self.job.output.as_ref();
            let done = target.writer_to(output, append).flush();
            done.map_err(|error| target.unwritable(opt, &error))?;
            place = target.shown(opt);
            if !append {
                // What an earlier try got is no part of the file.
                *spool = opt.archive.as_ref().and_then(|own| own.spool(opt));
            }
        }
        self.job.files += 1;
        self.finish(&self.show(shown), &place, whole, count, spent, tries);
        self.archive(url, spool);
        Ok(())
    }
}
/// Text that must not grow without end.
struct Bounded(Vec<u8>);
impl Write for Bounded {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        if (self.0.len() + data.len()) as u64 > LISTING {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.0.extend(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

#[test]
fn listing_lines() {
    let read = |line: &str| item(line.as_bytes());
    let file =
        read("-rw-r-----    1 0        0               6 Jan 01  2025 sp ace.txt\r").unwrap();
    assert_eq!(
        (&file.name[..], file.size, file.mode),
        (&b"sp ace.txt"[..], Some(6), 0o640)
    );
    let start = UNIX_EPOCH + Duration::from_secs(1_735_689_600);
    assert_eq!(file.time, Some(start));
    let link = read("lrwxrwxrwx 1 0 0 7 Jan 01 2025 link -> one.txt").unwrap();
    assert!(link.name == b"link" && link.kind == Kind::Link(b"one.txt".to_vec()));
    // No group, and a time in place of the year.
    let recent = read("drwxr-xr-x 2 user 4096 Mar 3 12:30 sub").unwrap();
    assert!(recent.kind == Kind::Directory && recent.time <= Some(SystemTime::now()));
    // The marks of ls -F are no part of a name, and spaces at its end are.
    for (line, name) in [
        ("drwxr-xr-x 2 0 0 9 JAN 01 2025 sub/", "sub"),
        ("-rwxr-xr-x 1 0 0 9 jan 01 2025 run*", "run"),
        ("-rw-r--r-- 1 0 0 9 Jan 01 2025 a  ", "a  "),
        ("01-01-25  12:00AM       <DIR>          a b", "a b"),
        ("01-01-2025  00:00            1,234 c", "c"),
    ] {
        let found = read(line).unwrap();
        assert_eq!(found.name, name.as_bytes(), "{line}");
        assert_eq!(found.time, Some(start), "{line}");
    }
    let row = read("01-01-25  03:04PM  1,234 c").unwrap();
    assert!(row.size == Some(1234) && row.kind == Kind::File);
    assert_eq!(row.time, Some(start + Duration::from_secs(54_240)));
    assert!(read("total 8").is_none());
    // Such an entry can be there, and is nothing to get.
    for name in ["a/b", "..", "."] {
        let line = format!("-rw-r--r-- 1 0 0 6 Jan 01 2025 {name}");
        assert!(read(&line).is_none_or(|item| !proper(&item)), "{name}");
    }
    assert!(items(b"").is_some_and(|items| items.is_empty()));
    // Of OpenVMS: an older version, a long name, one like a date, a directory, and a file without rights.
    let found = items(
        b"\r\nDirectory DISK$USER:[ANON]\r\n\r\n\
        LOGIN.COM;3    2/4   1-JAN-2025 00:00:00  [ANON,FTP]  (RWED,RWED,RE,)\r\n\
        LOGIN.COM;2    2/4   1-JAN-2024 00:00:00  [ANON,FTP]  (RWED,RWED,RE,)\r\n\
        A_RATHER_LONG_NAME.DAT;1\r\n          12   1-JAN-2025 00:00  [ANON]  (RWED,,,)\r\n\
        A-B-C.TXT;1    2/4   1-JAN-2025 00:00:00  [ANON,FTP]  (RWED,RWED,RE,)\r\n\
        SUB.DIR;1      1/1   1-JAN-2025 00:00:00  [ANON,FTP]  (RWE,RWE,RE,)\r\n\
        SECRET.LIS;1   %RMS-E-PRV, insufficient privilege\r\n\r\nTotal of 5 files, 6/12 blocks.\r\n",
    );
    let found = found.unwrap();
    let rows = found.iter().map(|item| {
        let dir = item.kind == Kind::Directory;
        (&item.name[..], dir, item.time.is_some_and(|at| at == start))
    });
    let expected: [(&[u8], bool, bool); 5] = [
        (b"LOGIN.COM", false, true),
        (b"A_RATHER_LONG_NAME.DAT", false, true),
        (b"A-B-C.TXT", false, true),
        (b"SUB", true, true),
        (b"SECRET.LIS", false, false),
    ];
    assert_eq!(Vec::from_iter(rows), expected);
    let mixed = items(b"note;1 of today\r\n-rw-r--r-- 1 0 0 6 Jan 01 2025 a\r\n");
    assert_eq!(mixed.unwrap()[0].name, b"a");
    assert!(items(b"+i8388621.48594,m825718503,r,s280,\tdjb.html\r\n").is_none());
}
