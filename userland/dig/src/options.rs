//! The command line: options with a dash, options with a plus sign, and the
//! names, types, classes, and servers between them.
use crate::{
    text::Style,
    tsig::{self, Key},
    wire::{self, class_number, type_number, IXFR, NS, PTR},
};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    process::ExitCode,
    time::Duration,
};

/// Why dig stops: the text for the standard error and the exit status.
#[derive(Debug)]
pub struct Stop {
    pub text: Vec<u8>,
    pub status: u8,
}
impl Stop {
    pub fn new(status: u8, text: impl Into<Vec<u8>>) -> Self {
        let mut line = b"dig: ".to_vec();
        line.extend(text.into());
        line.push(b'\n');
        Self { text: line, status }
    }
    fn usage(option: &str) -> Self {
        Self {
            text: format!("Invalid option: {option}\n{USAGE}\nTry 'dig -h' for the options.\n")
                .into(),
            status: 1,
        }
    }
    pub fn code(&self) -> ExitCode {
        self.status.into()
    }
}
type Result<T> = std::result::Result<T, Stop>;

pub const USAGE: &str = "\
Usage: dig [@SERVER] [OPTION...] [NAME] [TYPE] [CLASS] [+OPTION...]
Options before the first NAME hold for every query, and later ones for the last NAME.";
const HELP: &str = "
  -4, -6             use only IPv4, or only IPv6
  -b ADDRESS[#PORT]  send from this address
  -c CLASS           ask for this class (IN, CH, HS, or ANY)
  -f FILE            read the lines of FILE (- for the standard input) as command lines
  -k FILE            sign the queries with the key in FILE
  -m                 accepted, and does nothing
  -p PORT            ask at this port
  -q NAME            ask for NAME, whatever it looks like
  -r                 do not read ~/.digrc
  -t TYPE            ask for this type
  -u                 show times in microseconds
  -x ADDRESS         ask for the name of an address
  -y [HMAC:]NAME:KEY sign the queries with this key
  -h, --help         show this help
  -v, --version      show the version

Each of these also has a +no form:
  +aaflag, +aaonly, +adflag, +cdflag, +raflag, +rdflag, +recurse, +tcflag, +zflag
                     set a flag in the query
  +cookie[=HEX], +dnssec, +do, +edns[=VERSION], +ednsflags[=N], +ednsnegotiation,
  +ednsopt=CODE[:HEX], +expire, +keepalive, +nsid, +padding=N, +subnet=ADDRESS[/N]
                     choose what the EDNS record holds
  +tcp, +vc, +ignore, +badcookie, +fail, +besteffort
                     choose how to ask, and what to do with the reply
  +search, +showsearch, +nssearch, +trace
                     look through the search list, the name servers, or the delegations
  +all, +answer, +additional, +authority, +cmd, +comments, +question, +stats,
  +qr, +identify, +short, +showbadcookie, +showbadvers, +onesoa
                     choose the parts to show
  +class, +crypto, +expandaaaa, +multiline, +rrcomments, +split[=N], +ttlid,
  +ttlunits, +unknownformat
                     choose how records look
  +fuzztime[=TIME], +header-only, +opcode=CODE
                     change the query for a test

These take a value only:
  +bufsize[=N], +domain=NAME, +ndots=N, +qid=N, +retry=N, +timeout=N, +tries=N
";
pub fn help() -> String {
    format!("{USAGE}\n{HELP}")
}

/// One address of one server, with the name that the user gave it.
#[derive(Clone)]
pub struct Server {
    pub address: SocketAddr,
    pub name: String,
}
/// One question and everything that the options say about it.
#[derive(Clone)]
pub struct Lookup {
    pub name: Vec<u8>,
    pub ty: u16,
    pub class: u16,
    pub serial: u32,
    type_given: bool,
    class_given: bool,
    pub servers: Vec<Server>,

    pub flags: u16,
    pub recurse: bool,
    pub ad: bool,
    pub opcode: u16,
    pub header_only: bool,
    pub id: Option<u16>,

    pub edns: Option<u8>,
    pub size: Option<u16>,
    pub dnssec: bool,
    pub compact: bool,
    pub edns_flags: u16,
    pub negotiate: bool,
    pub nsid: bool,
    pub expire: bool,
    pub keepalive: bool,
    pub cookie: Option<Option<Vec<u8>>>,
    pub subnet: Option<(IpAddr, u8)>,
    pub options: Vec<(u16, Vec<u8>)>,
    pub padding: u16,

    pub tcp: bool,
    tcp_given: bool,
    pub ignore: bool,
    pub fail: bool,
    pub best_effort: bool,
    pub bad_cookie: bool,
    pub tries: u32,
    pub fuzz: Option<u64>,

    pub show_search: bool,
    pub ns_search: bool,
    pub trace: bool,

    pub question: bool,
    question_given: bool,
    pub answer: bool,
    pub authority: bool,
    pub additional: bool,
    pub comments: bool,
    comments_given: bool,
    pub stats: bool,
    pub query: bool,
    pub identify: bool,
    pub show_bad_cookie: bool,
    pub show_bad_version: bool,
    pub one_soa: bool,
    pub style: Style,
}
impl Default for Lookup {
    fn default() -> Self {
        Self {
            name: Vec::new(),
            ty: 1,
            class: 1,
            serial: 0,
            type_given: false,
            class_given: false,
            servers: Vec::new(),
            flags: 0,
            recurse: true,
            ad: true,
            opcode: 0,
            header_only: false,
            id: None,
            edns: Some(0),
            size: None,
            dnssec: false,
            compact: false,
            edns_flags: 0,
            negotiate: true,
            nsid: false,
            expire: false,
            keepalive: false,
            cookie: Some(None),
            subnet: None,
            options: Vec::new(),
            padding: 0,
            tcp: false,
            tcp_given: false,
            ignore: false,
            fail: true,
            best_effort: true,
            bad_cookie: true,
            tries: 3,
            fuzz: None,
            show_search: false,
            ns_search: false,
            trace: false,
            question: true,
            question_given: false,
            answer: true,
            authority: true,
            additional: true,
            comments: true,
            comments_given: false,
            stats: true,
            query: false,
            identify: false,
            show_bad_cookie: false,
            show_bad_version: false,
            one_soa: false,
            style: Style::default(),
        }
    }
}
impl Lookup {
    /// Take a type. A transfer shows only its records unless the options ask
    /// for more, and it goes over TCP.
    fn set_type(&mut self, ty: u16, serial: Option<u32>) {
        self.ty = ty;
        if serial.is_some() || ty == wire::AXFR {
            self.question = self.question_given;
            self.comments = self.comments_given;
        }
        if let Some(serial) = serial {
            self.serial = serial;
            self.tcp |= !self.tcp_given;
        }
    }
    /// Asking for something in the EDNS record brings the record back.
    fn use_edns(&mut self) {
        self.edns.get_or_insert(0);
    }
    pub fn transfer(&self) -> bool {
        matches!(self.ty, IXFR | wire::AXFR)
    }
}

/// What holds for the whole run.
#[derive(Clone)]
pub struct Session {
    pub lookup: Lookup,
    pub short: bool,
    pub command: bool,
    pub split: Option<usize>,
    pub port: u16,
    pub source: Option<SocketAddr>,
    pub v4: bool,
    pub v6: bool,
    pub micros: bool,
    pub timeout: Duration,
    pub ndots: Option<usize>,
    pub search: bool,
    pub domain: Option<Vec<u8>>,
    /// The key to sign with, or none in it when the one given is no good.
    pub key: Option<Option<Key>>,
    /// How many addresses the last `@SERVER` has.
    pub found: usize,
    pub batch: Option<Vec<u8>>,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            lookup: Lookup::default(),
            short: false,
            command: true,
            split: None,
            port: 53,
            source: None,
            v4: false,
            v6: false,
            micros: false,
            timeout: Duration::from_secs(5),
            ndots: None,
            search: false,
            domain: None,
            key: None,
            found: 0,
            batch: None,
        }
    }
}
impl Session {
    /// Whether -4, -6, and the family of the -b address allow this address.
    pub fn family(&self, ip: IpAddr) -> bool {
        match ip {
            IpAddr::V4(_) => !self.v6 && self.source.is_none_or(|s| s.is_ipv4()),
            IpAddr::V6(_) => !self.v4 && self.source.is_none_or(|s| s.is_ipv6()),
        }
    }
    /// A server's addresses, of the families that may be asked. An IPv4 one
    /// can stand alone, for `acceptable` to tell about.
    pub fn resolve(&self, name: &[u8]) -> Result<Vec<Server>> {
        let text = String::from_utf8_lossy(name);
        let bad = |why| {
            Stop::new(
                1,
                [b"couldn't get address for '", name, b"': ", why].concat(),
            )
        };
        if name.is_empty() || name.contains(&b'#') {
            return Err(bad(b"not found"));
        }
        // The root has no address, and no resolver needs to say so.
        if name == b"." {
            return Err(bad(b"failure"));
        }
        // This host has its name in the hosts file, with no final dot.
        let host = if name == b"localhost." {
            b"localhost"
        } else {
            name
        };
        let mut found = bu_inet::endpoints(host, self.port).map_err(|_| bad(b"failure"))?;
        found.sort_by_key(|a| *a != SocketAddr::new(Ipv6Addr::LOCALHOST.into(), self.port));
        let mut servers: Vec<Server> = Vec::new();
        for address in found {
            let left_out = address.is_ipv6() && !self.family(address.ip());
            if !left_out && !servers.iter().any(|s| s.address == address) {
                servers.push(Server {
                    address,
                    name: text.clone().into_owned(),
                })
            }
        }
        if servers.is_empty() {
            return Err(bad(b"address family not supported"));
        }
        let six = servers.iter().any(|s| s.address.is_ipv6());
        if six && !self.family(Ipv4Addr::UNSPECIFIED.into()) {
            servers.retain(|s| s.address.is_ipv6());
        }
        Ok(servers)
    }
}

/// The plus options by name, with the shortest form that dig takes.
const PLUS: &[(&str, usize)] = &[
    ("aaflag", 2),
    ("aaonly", 3),
    ("adflag", 2),
    ("additional", 3),
    ("all", 2),
    ("answer", 2),
    ("authority", 2),
    ("badcookie", 2),
    ("besteffort", 2),
    ("bufsize", 2),
    ("cdflag", 2),
    ("class", 2),
    ("cmd", 2),
    ("coflag", 2),
    ("comments", 3),
    ("cookie", 3),
    ("crypto", 2),
    ("defname", 2),
    ("dnssec", 4),
    ("do", 2),
    ("domain", 3),
    ("edns", 4),
    ("ednsflags", 5),
    ("ednsnegotiation", 5),
    ("ednsopt", 5),
    ("expandaaaa", 4),
    ("expire", 4),
    ("fail", 2),
    ("fuzztime", 2),
    ("header-only", 2),
    ("identify", 3),
    ("ignore", 2),
    ("keepalive", 5),
    ("keepopen", 5),
    ("multiline", 2),
    ("ndots", 2),
    ("nsid", 3),
    ("nssearch", 3),
    ("onesoa", 2),
    ("opcode", 2),
    ("padding", 2),
    ("qid", 2),
    ("qr", 2),
    ("question", 2),
    ("raflag", 2),
    ("rdflag", 2),
    ("recurse", 3),
    ("retry", 3),
    ("rrcomments", 2),
    ("search", 2),
    ("short", 4),
    ("showbadcookie", 8),
    ("showbadvers", 8),
    ("showsearch", 5),
    ("split", 2),
    ("stats", 2),
    ("subnet", 2),
    ("tcflag", 3),
    ("tcp", 3),
    ("timeout", 2),
    ("trace", 3),
    ("tries", 3),
    ("ttlid", 3),
    ("ttlunits", 4),
    ("unknownformat", 3),
    ("vc", 1),
    ("zflag", 1),
];
/// Options that the reference has and this program does not.
const ABSENT: &[(&str, usize)] = &[
    ("dns64prefix", 4),
    ("http-plain", 10),
    ("http-plain-get", 11),
    ("https", 5),
    ("https-get", 6),
    ("idn", 3),
    ("proxy", 5),
    ("proxy-plain", 6),
    ("tls", 3),
    ("tls-ca", 6),
    ("tls-certfile", 6),
    ("tls-hostname", 5),
    ("tls-keyfile", 5),
    ("yaml", 1),
];
fn find(list: &[(&'static str, usize)], word: &str) -> Option<&'static str> {
    let word = word.to_ascii_lowercase();
    let fits =
        |o: &&(&'static str, usize)| o.0 == word || word.len() >= o.1 && o.0.starts_with(&word);
    list.iter().find(fits).map(|o| o.0)
}

/// A number from an option. The complaint about a bad one is two lines, the
/// first on the standard output.
fn number(text: &str, what: &str, most: u32, status: u8) -> Result<u32> {
    read_number(text, what, most, 10)
        .ok_or_else(|| Stop::new(status, format!("Couldn't parse {what}")))
}
/// As `number`, without dig's own complaint.
fn read_number(text: &str, what: &str, most: u32, base: u32) -> Option<u32> {
    let digits = !text.is_empty() && text.chars().all(|c| c.is_digit(base));
    let value = digits.then(|| u32::from_str_radix(text, base).unwrap_or(u32::MAX));
    let why = match value {
        Some(n) if n <= most => return Some(n),
        Some(_) => "out of range",
        None => "not a valid number",
    };
    crate::say(&format!("invalid {what} '{text}': {why}\n"));
    None
}
fn hex(text: &str) -> Result<Vec<u8>> {
    let bad = || Stop::new(1, "bad hex encoding");
    let digit = |b: u8| char::from(b).to_digit(16).map(|d| d as u8);
    if text.len() % 2 != 0 {
        return Err(bad());
    }
    let pair = |p: &[u8]| Some(digit(p[0])? << 4 | digit(p[1])?);
    text.as_bytes()
        .chunks(2)
        .map(pair)
        .collect::<Option<_>>()
        .ok_or_else(bad)
}
/// `ADDRESS[/PREFIX]`, where an IPv4 address with a prefix may leave out its
/// last parts, and 0 is an empty prefix.
fn subnet(text: &str) -> Result<(IpAddr, u8)> {
    let bad = || Stop::new(1, format!("invalid address '{text}'"));
    let (address, prefix) = match text {
        "0" => ("0", Some("0")),
        _ => text
            .split_once('/')
            .map_or((text, None), |(a, p)| (a, Some(p))),
    };
    let mut full = address.to_owned();
    if prefix.is_some() && !address.contains(':') {
        for _ in address.split('.').count()..4 {
            full += ".0";
        }
    }
    let ip = bu_inet::parse_ip(full.as_bytes()).ok_or_else(bad)?;
    let most = if ip.is_ipv4() { 32 } else { 128 };
    let prefix = match prefix {
        None => most,
        Some(p) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => {
            p.parse().unwrap_or(most).min(most)
        }
        Some(_) => {
            let text = format!("invalid prefix length in '{text}': not a valid number");
            return Err(Stop::new(1, text));
        }
    };
    Ok((ip, prefix))
}
const EDNS_OPTIONS: &[(&str, u16)] = &[
    ("LLQ", 1),
    ("UL", 2),
    ("NSID", 3),
    ("DAU", 5),
    ("DHU", 6),
    ("N3U", 7),
    ("ECS", 8),
    ("EXPIRE", 9),
    ("COOKIE", 10),
    ("KEEPALIVE", 11),
    ("PADDING", 12),
    ("PAD", 12),
    ("CHAIN", 13),
    ("KEY-TAG", 14),
    ("EDE", 15),
    ("CLIENT-TAG", 16),
    ("SERVER-TAG", 17),
    ("REPORT-CHANNEL", 18),
    ("RC", 18),
];
fn edns_option(value: &str) -> Result<(u16, Vec<u8>)> {
    let (code, data) = value.split_once(':').unwrap_or((value, ""));
    let known = EDNS_OPTIONS.iter().find(|o| o.0.eq_ignore_ascii_case(code));
    let code = match known {
        Some(o) => o.1,
        None => read_number(code, "ednsopt", 65535, 10)
            .ok_or_else(|| Stop::new(1, format!("bad edns code point: {code}")))?
            as u16,
    };
    Ok((code, hex(data)?))
}

/// The name that asks for an address's name. Text that is no address gives
/// its parts in reverse, so a shorter network works too.
fn reverse(text: &str) -> Vec<u8> {
    match bu_inet::parse_ip(text.as_bytes()) {
        Some(ip @ IpAddr::V6(_)) => bu_dns::reverse(ip),
        _ => {
            let parts: Vec<_> = text.rsplit('.').collect();
            (parts.join(".") + ".in-addr.arpa.").into()
        }
    }
}

/// The lookups of one command line. Before the first name, the options change
/// the session's own lookup, which every name then starts from.
pub struct Parser<'a> {
    pub session: &'a mut Session,
    pub lookups: Vec<Lookup>,
    /// Whether a word may still be a type or a class.
    open: bool,
}
impl<'a> Parser<'a> {
    pub fn new(session: &'a mut Session) -> Self {
        Self {
            session,
            lookups: Vec::new(),
            open: true,
        }
    }
    fn current(&mut self) -> &mut Lookup {
        self.lookups.last_mut().unwrap_or(&mut self.session.lookup)
    }
    fn begin(&mut self, name: &[u8]) -> &mut Lookup {
        let mut lookup = self.session.lookup.clone();
        lookup.name = name.to_vec();
        self.lookups.push(lookup);
        self.current()
    }
    /// Read the words. Nothing is left to do after `-h` and `-v`.
    pub fn words(&mut self, words: &[Vec<u8>]) -> Result<bool> {
        let mut words = words.iter();
        while let Some(word) = words.next() {
            match word.as_slice() {
                [b'@', server @ ..] => {
                    let mut servers = self.session.resolve(server)?;
                    self.session.found = servers.len();
                    self.current().servers.append(&mut servers)
                }
                [b'+', option @ ..] => self.plus(&String::from_utf8_lossy(option))?,
                b"--help" => {
                    crate::say(&help());
                    return Ok(false);
                }
                b"--version" => {
                    version();
                    return Ok(false);
                }
                [b'-', first, ..] if *first != b'-' => {
                    let text = String::from_utf8_lossy(&word[1..]).into_owned();
                    let mut next = words.clone().next().map(Vec::as_slice);
                    let before = next.is_some();
                    if !self.dash(&text, &mut next)? {
                        return Ok(false);
                    }
                    if before && next.is_none() {
                        words.next();
                    }
                }
                _ => self.word(word)?,
            }
        }
        Ok(true)
    }
    fn word(&mut self, word: &[u8]) -> Result<()> {
        if self.open {
            let text = String::from_utf8_lossy(word).into_owned();
            if self.take_type(&text)? || self.take_class(&text) {
                return Ok(());
            }
        }
        self.begin(word);
        Ok(())
    }
    fn take_type(&mut self, text: &str) -> Result<bool> {
        let serial = match text.get(..5) {
            Some(start) if start.eq_ignore_ascii_case("ixfr=") => {
                Some(number(&text[5..], "serial number", u32::MAX, 1)?)
            }
            _ => None,
        };
        let ty = match serial {
            Some(_) => IXFR,
            None => match type_number(text).filter(|ty| *ty != IXFR) {
                Some(ty) => ty,
                None => return Ok(false),
            },
        };
        let lookup = self.current();
        if lookup.type_given {
            eprintln!(";; Warning, extra type option");
        }
        lookup.type_given = true;
        lookup.set_type(ty, serial);
        Ok(true)
    }
    fn take_class(&mut self, text: &str) -> bool {
        let Some(class) = class_number(text) else {
            return false;
        };
        let lookup = self.current();
        if lookup.class_given {
            eprintln!(";; Warning, extra class option");
        }
        lookup.class_given = true;
        lookup.class = class;
        true
    }
    /// One word of dash options. The last of them may take the next word, and
    /// then leaves `next` empty. False ends the run.
    fn dash(&mut self, text: &str, next: &mut Option<&[u8]>) -> Result<bool> {
        for (at, option) in text.char_indices() {
            let after = &text[at + option.len_utf8()..];
            match option {
                '4' | '6' => {
                    let s = &mut self.session;
                    *(if option == '4' { &mut s.v4 } else { &mut s.v6 }) = true;
                    if s.v4 && s.v6 {
                        return Err(Stop::new(1, "only one of -4 and -6 allowed"));
                    }
                    continue;
                }
                'm' => continue,
                // main has looked for it.
                'r' => continue,
                'u' => {
                    self.session.micros = true;
                    continue;
                }
                'h' => {
                    crate::say(&help());
                    return Ok(false);
                }
                'v' => {
                    version();
                    return Ok(false);
                }
                'i' | 'n' => return Err(Stop::new(1, format!("-{option} removed"))),
                'b' | 'c' | 'f' | 'k' | 'p' | 'q' | 't' | 'x' | 'y' => {}
                _ => return Err(Stop::usage(&format!("-{text}"))),
            }
            let bytes = match (after, next.take()) {
                ("", Some(word)) => word.to_vec(),
                ("", None) => return Err(Stop::usage(&format!("-{text}"))),
                (_, word) => {
                    *next = word;
                    after.into()
                }
            };
            let value = String::from_utf8_lossy(&bytes).into_owned();
            match option {
                'b' => self.session.source = Some(source(&value)?),
                'c' => {
                    self.open = false;
                    if !self.take_class(&value) {
                        eprintln!(";; Warning, ignoring invalid class {value}");
                    }
                }
                'f' => self.session.batch = Some(bytes),
                'k' => match tsig::file(&bytes) {
                    Ok(key) => self.session.key = Some(Some(key)),
                    Err(why) => eprintln!("Couldn't read key from {value}: {why}"),
                },
                'p' => self.session.port = number(&value, "port number", 65535, 1)? as u16,
                'q' => _ = self.begin(&bytes),
                't' => {
                    self.open = false;
                    if !self.take_type(&value)? {
                        eprintln!(";; Warning, ignoring invalid type {value}");
                    }
                }
                'x' => {
                    let name = reverse(&value);
                    self.begin(&name).ty = PTR;
                }
                _ => {
                    let Some(key) = tsig::argument(&value) else {
                        return Err(Stop::usage(&format!("-{text}")));
                    };
                    self.session.key = Some(key);
                }
            }
            return Ok(true);
        }
        Ok(true)
    }
    fn plus(&mut self, text: &str) -> Result<()> {
        let bad = || Stop::usage(&format!("+{}", text.split('=').next().unwrap_or(text)));
        let (word, value) = text
            .split_once('=')
            .map_or((text, None), |(w, v)| (w, Some(v)));
        let negated = word.get(..2).filter(|no| no.eq_ignore_ascii_case("no"));
        let (word, on) = match negated {
            Some(_) => (&word[2..], false),
            None => (word, true),
        };
        let given = value.filter(|v| !v.is_empty());
        let Some(option) = find(PLUS, word) else {
            return match find(ABSENT, word) {
                // What is never on can be turned off.
                Some(_) if !on => Ok(()),
                Some(name) => Err(Stop::new(1, format!("+{name} is not supported"))),
                None => Err(bad()),
            };
        };
        // Some options are for the whole run.
        match option {
            "cmd" => self.session.command = on,
            "short" => {
                self.session.short = on;
                if on {
                    self.session.command = false;
                    let l = self.current();
                    l.answer = true;
                    l.style.comments = Some(false);
                    l.question = false;
                    l.authority = false;
                    l.additional = false;
                    l.comments = false;
                    l.stats = false;
                }
            }
            "all" => self.session.command = on,
            "search" => self.session.search = on,
            "defname" => {
                eprintln!(";; +[no]defname option is deprecated; use +[no]search");
                self.session.search = on
            }
            "domain" if on => {
                let domain = given.ok_or_else(bad)?;
                self.session.domain = Some(domain.into());
            }
            "ndots" if on => {
                let n = number(given.ok_or_else(bad)?, "ndots", 65535, 10)?;
                self.session.ndots = Some(n as usize)
            }
            "timeout" if on => {
                let n = number(given.ok_or_else(bad)?, "timeout", 65535, 10)?;
                self.session.timeout = Duration::from_secs(n.max(1).into())
            }
            "split" => {
                self.session.split = match (on, given) {
                    (false, _) => Some(0),
                    (true, None) => None,
                    (true, Some(n)) => {
                        let n = number(n, "split", 65535, 10)? as usize;
                        if n % 4 != 0 {
                            let up = n.next_multiple_of(4);
                            eprintln!(
                                ";; Warning, split must be a multiple of 4; adjusting to {up}"
                            );
                        }
                        Some(n.next_multiple_of(4))
                    }
                }
            }
            "domain" | "ndots" | "timeout" => return Err(bad()),
            _ => {}
        }
        let l = self.current();
        let mut flag = |bit: u16| l.flags = l.flags & !bit | if on { bit } else { 0 };
        match option {
            "aaflag" | "aaonly" => flag(0x400),
            "tcflag" => flag(0x200),
            "raflag" => flag(0x80),
            "zflag" => flag(0x40),
            "cdflag" => flag(0x10),
            "adflag" => l.ad = on,
            "rdflag" | "recurse" => l.recurse = on,
            "all" => {
                l.question = on;
                l.answer = on;
                l.authority = on;
                l.additional = on;
                l.comments = on;
                l.stats = on;
            }
            "question" => {
                l.question = on;
                l.question_given = on;
            }
            "answer" => l.answer = on,
            "authority" => l.authority = on,
            "additional" => l.additional = on,
            "comments" => {
                l.comments = on;
                l.comments_given = on;
            }
            "stats" => l.stats = on,
            "qr" => l.query = on,
            "identify" => l.identify = on,
            "onesoa" => l.one_soa = on,
            "showbadcookie" => l.show_bad_cookie = on,
            "showbadvers" => l.show_bad_version = on,
            "showsearch" => l.show_search = on,
            "nssearch" => {
                l.ns_search = on;
                if on {
                    l.trace = false;
                    l.recurse = true;
                    l.stats = false;
                    l.comments = false;
                    l.question = false;
                    l.ty = NS;
                    l.type_given = true;
                    self.session.command = false;
                }
            }
            "trace" => {
                l.trace = on;
                if on {
                    l.recurse = false;
                    l.identify = true;
                    l.stats = false;
                    l.comments = false;
                    l.additional = false;
                    l.question = false;
                    l.dnssec = true;
                }
            }
            "class" => l.style.class = on,
            "crypto" => l.style.crypto = on,
            "expandaaaa" => l.style.expand = on,
            "multiline" => l.style.multiline = on,
            "rrcomments" => l.style.comments = Some(on),
            "ttlid" => l.style.ttl = on,
            "ttlunits" => {
                l.style.units = on;
                l.style.ttl = true;
            }
            "unknownformat" => l.style.unknown = on,

            "tcp" | "vc" => {
                l.tcp = on;
                l.tcp_given = true;
            }
            "ignore" => l.ignore = on,
            "fail" => l.fail = on,
            "besteffort" => l.best_effort = on,
            "badcookie" => l.bad_cookie = on,
            "tries" if on => {
                l.tries = number(given.ok_or_else(bad)?, "tries", u32::MAX, 10)?.max(1)
            }
            "retry" if on => {
                let n = number(given.ok_or_else(bad)?, "retries", u32::MAX, 10)?;
                l.tries = n.saturating_add(1)
            }
            "fuzztime" => {
                let time = given
                    .map(|t| number(t, "fuzztime", u32::MAX, 10))
                    .transpose()?;
                l.fuzz = on.then(|| time.unwrap_or(1646972129).into())
            }
            "header-only" => l.header_only = on,
            "opcode" => {
                l.opcode = 0;
                if on {
                    l.opcode = opcode(given.ok_or_else(bad)?)?
                }
            }
            "qid" => {
                l.id = None;
                if on {
                    l.id = Some(number(given.ok_or_else(bad)?, "qid", 65535, 10)? as u16)
                }
            }

            "edns" => {
                l.edns = None;
                if on {
                    l.edns = Some(given.map_or(Ok(0), |v| number(v, "edns", 255, 10))? as u8)
                }
            }
            "bufsize" if on => {
                l.use_edns();
                let size = given.map_or(Ok(1232), |v| number(v, "buffer size", 65535, 10))?;
                l.size = Some(size as u16)
            }
            "dnssec" | "do" => {
                l.dnssec = on;
                if on {
                    l.use_edns()
                }
            }
            "coflag" => l.compact = on,
            "ednsflags" => {
                l.edns_flags = 0;
                if on {
                    l.use_edns();
                    let value = given.unwrap_or("0");
                    let (digits, base) = match value.strip_prefix("0x") {
                        Some(hex) => (hex, 16),
                        None => (value, 10),
                    };
                    let n = read_number(digits, "ednsflags", 65535, base)
                        .ok_or_else(|| Stop::new(10, "Couldn't parse ednsflags"))?;
                    // DO and CO have options of their own.
                    l.edns_flags = n as u16 & 0x3fff
                }
            }
            "ednsnegotiation" => l.negotiate = on,
            "ednsopt" => match given {
                _ if !on => l.options.clear(),
                None => return Err(Stop::new(10, "ednsopt no code point specified")),
                Some(value) => l.options.push(edns_option(value)?),
            },
            "nsid" => {
                l.nsid = on;
                if on {
                    l.use_edns()
                }
            }
            "expire" => l.expire = on,
            "keepalive" => l.keepalive = on,
            "cookie" => {
                l.cookie = None;
                if on {
                    l.use_edns();
                    l.cookie = Some(given.map(hex).transpose()?)
                }
            }
            "subnet" => {
                l.subnet = None;
                if on {
                    l.use_edns();
                    l.subnet = Some(subnet(given.ok_or_else(bad)?)?)
                }
            }
            "padding" if on => {
                l.use_edns();
                l.padding = number(given.ok_or_else(bad)?, "padding", 512, 10)? as u16
            }
            "tries" | "retry" | "bufsize" | "padding" => return Err(bad()),
            // Every query over TCP has its own connection.
            _ => {}
        }
        Ok(())
    }
    /// The lookups, or the one for the root's name servers when there is no
    /// name.
    pub fn finish(mut self) -> Vec<Lookup> {
        if self.lookups.is_empty() && self.session.batch.is_none() {
            let lookup = self.begin(b".");
            lookup.ty = NS;
        }
        self.lookups
    }
}
fn version() {
    crate::say(&bu_diag::version_line("dig", env!("CARGO_PKG_VERSION")));
    crate::say("\n");
}
pub const OPCODES: [&str; 7] = [
    "QUERY",
    "IQUERY",
    "STATUS",
    "RESERVED3",
    "NOTIFY",
    "UPDATE",
    "RESERVED6",
];
pub fn opcode_name(code: u16) -> String {
    let name = OPCODES.get(usize::from(code));
    name.map_or_else(|| format!("RESERVED{code}"), |n| (*n).into())
}
fn opcode(text: &str) -> Result<u16> {
    match (0..16).find(|n| opcode_name(*n).eq_ignore_ascii_case(text)) {
        Some(n) => Ok(n),
        None => Ok(number(text, "opcode", 15, 10)? as u16),
    }
}
/// `ADDRESS[#PORT]` to send from.
fn source(text: &str) -> Result<SocketAddr> {
    let (address, port) = text.split_once('#').map_or((text, "0"), |p| p);
    let port = number(port, "port number", 65535, 1)? as u16;
    let bad = || Stop::new(1, format!("invalid address {address}"));
    let ip = bu_inet::parse_ip(address.as_bytes()).ok_or_else(bad)?;
    Ok(SocketAddr::new(ip, port))
}
/// The first `prefix` bits of an address, in as few bytes as hold them.
pub fn prefix_bytes(ip: IpAddr, prefix: u8) -> Vec<u8> {
    let bits = match ip {
        IpAddr::V4(a) => u128::from(a.to_bits()) << 96,
        IpAddr::V6(a) => a.to_bits(),
    };
    let kept = bits & u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0);
    let kept = if prefix == 128 { bits } else { kept };
    kept.to_be_bytes()[..usize::from(prefix).div_ceil(8)].to_vec()
}
/// The address that the bytes of a client subnet begin.
pub fn prefix_address(family: u16, bytes: &[u8]) -> Option<IpAddr> {
    let mut all = [0; 16];
    all.get_mut(..bytes.len())?.copy_from_slice(bytes);
    match family {
        1 if bytes.len() <= 4 => Some(Ipv4Addr::new(all[0], all[1], all[2], all[3]).into()),
        2 => Some(Ipv6Addr::from(all).into()),
        _ => None,
    }
}
