//! nslookup: ask name servers, for one name or for a conversation.
use crate::{
    ask::{self, Family, Name, Reply, Rules, Server, Wait},
    talk::{self, place, say},
    text::{self, Layout, Style},
    wire::{self, Message, Record, ANY, AXFR, IXFR, NS, PTR, SOA},
};
use std::{
    ffi::OsString,
    fmt::Write as _,
    io::{self, BufRead, IsTerminal, Write as _},
    os::unix::ffi::OsStringExt,
    process::ExitCode,
};

const USAGE: &str = "\
Usage: nslookup [-OPTION]... [NAME [SERVER]]
       nslookup [-OPTION]... - SERVER
Ask a name server for the addresses of NAME, or for the name of an address.
Without NAME, or with - in its place, read names and commands from the standard
input.

  -type=TYPE       ask for this type, by its name or as TYPE and a number
  -class=CLASS     ask in this class: IN, CH, HS, or ANY
  -port=PORT       ask at this port
  -timeout=N       wait this many seconds for a reply
  -retry=N         ask this often
  -domain=NAME     use this search list
  -ndots=N         use the search list for names with fewer dots than this
  -nosearch        use no search list
  -norecurse       do not ask the server to ask others
  -vc              ask over TCP
  -fail            take a SERVFAIL reply, and ask no other server
  -debug           show the whole reply
  -all             show the options and the servers
  -version, --version
                   show the version
      --help       show this help

The commands are NAME, set OPTION, server [NAME], lserver [NAME], and exit.
";

/// The text for the standard error and the exit status.
struct Stop(Vec<u8>, u8);
type Result<T> = std::result::Result<T, Stop>;
fn stop<T>(status: u8, why: impl AsRef<[u8]>) -> Result<T> {
    Err(Stop([b"nslookup: ", why.as_ref(), b"\n"].concat(), status))
}

struct Nslookup {
    rules: Rules,
    /// How the user spelled the type and the class.
    ty: Option<(u16, String)>,
    class: String,
    search: Vec<Vec<u8>>,
    use_search: bool,
    ndots: usize,
    debug: bool,
    servers: Vec<Server>,
    answered: bool,
    failed: bool,
    /// Whether vc or novc has chosen between TCP and UDP.
    chosen: bool,
}
/// What an option's word stands for: one of a few spellings, or a word that
/// may be cut short after some letters.
fn meaning(word: &str) -> Option<&'static str> {
    let exact = [
        ("all", "all"),
        ("vc", "vc"),
        ("novc", "novc"),
        ("d2", "d2"),
        ("nod2", "nod2"),
        ("sil", "sil"),
        ("version", "version"),
    ];
    let short = [
        ("recurse", 3),
        ("norecurse", 5),
        ("search", 3),
        ("nosearch", 5),
        ("defname", 3),
        ("nodefname", 5),
        ("debug", 3),
        ("nodebug", 5),
        ("fail", 3),
        ("nofail", 5),
    ];
    let found = exact.iter().find(|(name, _)| *name == word);
    let cut = |(name, least): &&(&str, usize)| word.len() >= *least && name.starts_with(word);
    found
        .map(|(_, means)| *means)
        .or_else(|| short.iter().find(cut).map(|(name, _)| *name))
}
impl Nslookup {
    fn new() -> Result<Self> {
        let rules = Rules {
            comments: true,
            resolver: true,
            ..Rules::new(53, 3)
        };
        let config = match ask::configured(rules.port) {
            Ok(config) => config,
            Err(why) => return stop(1, why),
        };
        let wait = config.timeout.map_or(Wait::Usual, Wait::Seconds);
        let tries = config.attempts.unwrap_or(rules.tries);
        Ok(Self {
            servers: ask::resolver(&config, rules.port, Family::ANY),
            rules: Rules {
                wait,
                tries,
                ..rules
            },
            ty: None,
            class: "IN".into(),
            search: config.search,
            use_search: true,
            ndots: config.ndots.unwrap_or(1),
            debug: false,
            answered: false,
            failed: false,
            chosen: false,
        })
    }
    fn set(&mut self, option: &[u8]) {
        let option = String::from_utf8_lossy(option);
        let refuse = || say(&format!("*** Invalid option: {option}\n"));
        let number = |value: &str, what: &str, most: u32| {
            let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
            let why = match value.parse::<u32>().ok().filter(|n| *n <= most) {
                Some(n) if digits => return Some(n),
                _ if digits => "out of range",
                _ => "not a valid number",
            };
            say(&format!("invalid {what} '{value}': {why}\n"));
            None
        };
        if let Some((name, value)) = option.split_once('=') {
            match &name.to_ascii_lowercase()[..] {
                "class" | "cl" => match wire::class_number(value) {
                    Some(class) => (self.rules.class, self.class) = (class, value.into()),
                    None => say(&format!("unknown query class: {value}\n")),
                },
                "type" | "ty" | "querytype" | "query" | "qu" | "q" => {
                    match wire::type_number(value) {
                        Some(ty) => self.ty = Some((ty, value.into())),
                        None => say(&format!("unknown query type: {value}\n")),
                    }
                }
                "domain" | "do" => {
                    self.search = vec![value.into()];
                    self.search.retain(|name| !name.is_empty());
                    self.use_search = true;
                }
                "port" | "po" => {
                    if let Some(port) = number(value, "port", 65535) {
                        self.rules.port = port as u16;
                    }
                }
                "timeout" | "t" => {
                    if let Some(n) = number(value, "timeout", u32::MAX) {
                        self.rules.wait = if n == 0 {
                            Wait::Usual
                        } else {
                            Wait::Seconds(n.into())
                        };
                    }
                }
                "retry" | "ret" => {
                    if let Some(n) = number(value, "tries", u32::MAX) {
                        self.rules.tries = n;
                    }
                }
                "ndots" => {
                    if let Some(n) = number(value, "ndots", u32::MAX) {
                        self.ndots = n as usize;
                    }
                }
                _ => refuse(),
            }
            return;
        }
        let word = option.to_ascii_lowercase();
        let on = !word.starts_with("no");
        match meaning(&word) {
            Some("all") => self.show(),
            Some("vc" | "novc") => (self.rules.tcp, self.chosen) = (on, true),
            Some("recurse" | "norecurse") => self.rules.recurse = on,
            Some("search" | "nosearch" | "defname" | "nodefname") => self.use_search = on,
            Some("debug" | "nodebug") => self.debug = on,
            Some("fail" | "nofail") => self.rules.fail = on,
            Some("d2" | "nod2") => self.rules.steps = on,
            Some("sil") => {}
            _ => refuse(),
        }
    }
    fn address(&self, server: &Server) -> String {
        place(server.at(self.rules.port))
    }
    fn show_servers(&self) {
        for s in &self.servers {
            let address = self.address(s);
            say(&format!("Default server: {}\nAddress: {address}\n", s.name));
        }
    }
    /// The answer to `set all`.
    fn show(&self) {
        self.show_servers();
        let r = &self.rules;
        let flag = |on: bool, name: &str| format!("{}{name}", if on { "" } else { "no" });
        let timeout = match r.wait {
            Wait::Seconds(n) => n,
            _ => 0,
        };
        let ty = self.ty.as_ref().map_or("A", |(_, name)| name);
        let search: Vec<_> = self
            .search
            .iter()
            .map(|s| String::from_utf8_lossy(s))
            .collect();
        say(&format!(
            "\nSet options:\n  {}\t\t\t{}\t\t{}\n  {}\t\t{}\n  timeout = {timeout}\t\tretry = {}\tport = {}\t\
             ndots = {}\n  querytype = {ty:<8}\tclass = {}\n  srchlist = {}\n",
            flag(r.tcp, "vc"),
            flag(self.debug, "debug"),
            flag(r.steps, "d2"),
            flag(self.use_search, "search"),
            flag(r.recurse, "recurse"),
            r.tries,
            r.port,
            self.ndots,
            self.class,
            search.join("/")
        ));
    }
    fn use_server(&mut self, name: &[u8]) -> Result<()> {
        match Family::ANY.resolve(name, self.rules.port) {
            Ok(servers) => (self.servers, self.rules.resolver) = (servers, false),
            Err(why) => return stop(1, why),
        }
        Ok(())
    }
    fn lookup(&mut self, name: &[u8]) -> Result<()> {
        // An address stands for the name that its PTR record is at. Nobody
        // needs to hear which server knew it.
        let reverse = bu_inet::parse_ip(name).map(crate::reverse);
        let quiet = reverse.is_some() && self.ty.is_none();
        let ty = match (&reverse, &self.ty) {
            (Some(_), _) => Some(PTR),
            (None, given) => given.as_ref().map(|(ty, _)| *ty),
        };
        let given = name;
        let name = reverse.as_deref().unwrap_or(name);
        let search: &[_] = if self.use_search { &self.search } else { &[] };
        let names = match ask::names(name, self.ndots, search) {
            Ok(names) => names,
            Err(why) => return stop(if name.is_empty() { 1 } else { 10 }, why),
        };
        let first = ty.unwrap_or(1);
        let mut passed = Vec::new();
        let mut rules = self.rules.clone();
        // The answer to ANY is long, so the original asks for it over TCP.
        rules.tcp |= first == ANY && !self.chosen;
        let found = rules.search(&self.servers, &names, first, |reply, name| {
            if self.debug {
                passed.push(
                    self.introduction(reply) + &debug(&reply.message) + &failure(reply, name),
                );
            }
        });
        self.failed |= !passed.is_empty();
        for text in passed {
            say(&text);
        }
        let Some((reply, at)) = found else {
            self.failed = true;
            return Ok(());
        };
        if ty == Some(AXFR) || ty == Some(IXFR) && reply.rest.is_some() {
            let since = (ty == Some(IXFR)).then_some(rules.serial);
            let (whole, _) = ask::transfer(reply, since, |reply| {
                let head = self.introduction(reply);
                self.answer(reply, &names[at], head);
            });
            self.failed |= !whole;
            return Ok(());
        }
        let head = if quiet {
            String::new()
        } else {
            self.introduction(&reply)
        };
        let mut any = self.answer(&reply, &names[at], head);
        // After a truncated reply, the next question goes over TCP at once.
        rules.tcp |= reply.rest.is_some();
        if ty.is_none() && reply.message.rcode() == 0 {
            // The second question is about what an alias stands for.
            let target = ask::follow(&reply.message, &names[at].wire);
            let target = target.as_ref().unwrap_or(&names[at].wire);
            // The first reply counts, also one without an address: as in the
            // original, silence after it is no failure.
            let Some(reply) = rules.ask(&self.servers, target, &names[at].text, 28) else {
                return Ok(());
            };
            let name = Name {
                wire: target.clone(),
                text: String::new(),
            };
            any |= self.answer(&reply, &name, String::new());
            self.missing(any, names[at].own().as_bytes(), &reply);
            return Ok(());
        }
        if !quiet {
            self.missing(any, given, &reply);
        }
        let m = &reply.message;
        if m.rcode() == 0 && m.flags & 0x400 == 0 && !matches!(ty, None | Some(1 | 28)) {
            let more = m.sections[1..].iter().flatten().map(line);
            say(&format!(
                "\nAuthoritative answers can be found from:\n{}",
                more.collect::<String>()
            ));
        }
        Ok(())
    }
    fn missing(&self, any: bool, name: &[u8], last: &Reply) {
        if !any && last.message.rcode() == 0 {
            let name = String::from_utf8_lossy(name);
            say(&format!(
                "*** Can't find {}: No answer\n",
                wire::undotted(&name)
            ));
        }
    }
    fn introduction(&self, reply: &Reply) -> String {
        let s = &reply.server;
        format!("Server:\t\t{}\nAddress:\t{}\n\n", s.name, self.address(s))
    }
    /// Show a reply after `head`, and tell whether it has records. The first
    /// reply to a question, which has a head, says when it is second-hand.
    fn answer(&mut self, reply: &Reply, name: &Name, head: String) -> bool {
        let m = &reply.message;
        let mut out = head;
        let first = !out.is_empty();
        if self.debug {
            out += &debug(m);
        }
        if m.rcode() != 0 {
            self.failed = true;
            say(&(out + &failure(reply, name)));
            return false;
        }
        self.answered = true;
        if first && m.flags & 0x400 == 0 {
            out += "Non-authoritative answer:\n";
        }
        // A transfer keeps its order.
        let records = match reply.rest {
            Some(_) => m.sections[0].iter().collect(),
            None => m.records(0),
        };
        for r in records {
            if matches!(r.ty, 1 | 28) {
                let _ = writeln!(out, "Name:\t{}\nAddress: {}", owner(&r.name), data(r));
            } else {
                out += &line(r);
            }
        }
        say(&out);
        !m.sections[0].is_empty()
    }
    /// Run one line, and tell whether more may follow.
    fn command(&mut self, text: &[u8]) -> Result<bool> {
        let mut words = bu_inet::fields(text);
        let Some(word) = words.next() else {
            return Ok(true);
        };
        let argument = words.next();
        match (&word.to_ascii_lowercase()[..], argument) {
            (b"exit", _) => return Ok(false),
            (b"set", Some(option)) => self.set(option),
            (b"server" | b"lserver", Some(name)) => {
                self.use_server(name)?;
                self.show_servers();
            }
            (b"server" | b"lserver", None) => self.show_servers(),
            (b"help" | b"?", _) => {
                let word = String::from_utf8_lossy(word);
                say(&format!("The '{word}' command is not yet implemented.\n"));
            }
            (b"finger" | b"ls" | b"root" | b"view", _) => {
                let word = String::from_utf8_lossy(word);
                say(&format!("The '{word}' command is not implemented.\n"));
            }
            _ => self.lookup(word)?,
        }
        Ok(true)
    }
    fn converse(&mut self) -> Result<()> {
        let mut input = io::stdin().lock();
        let person = input.is_terminal();
        loop {
            if person {
                say("> ");
            }
            let mut text = Vec::new();
            match input.read_until(b'\n', &mut text) {
                Ok(0) => return Ok(()),
                Err(e) => return stop(1, format!("standard input: {}", bu_inet::reason(&e))),
                Ok(_) => {}
            }
            let text = text.strip_suffix(b"\n").unwrap_or(&text);
            // An empty line ends a conversation.
            if person && text.is_empty() || !self.command(text)? {
                return Ok(());
            }
        }
    }
}
fn owner(name: &[u8]) -> String {
    wire::undotted(&wire::name_text(name)).to_owned()
}
fn failure(reply: &Reply, name: &Name) -> String {
    let what = text::rcode(reply.message.rcode());
    format!("** server can't find {}: {what}\n", owner(&name.wire))
}
fn data(r: &Record) -> String {
    let style = Style::default();
    let layout = Layout {
        style: &style,
        split: None,
        short: false,
    };
    text::rdata(r, &layout)
}
/// A record's data after a tab, with the word for its type.
fn field(r: &Record) -> String {
    let word = match r.ty {
        1 => "internet address",
        NS => "nameserver",
        wire::CNAME => "canonical name",
        PTR => "name",
        11 => "protocol",
        15 => "mail exchanger",
        16 => "text",
        19 => "x25 address",
        20 => "isdn address",
        23 => "nsap_ptr",
        24 => "signature",
        30 => "next",
        28 => return format!("\thas AAAA address {}\n", data(r)),
        33 => "service",
        38 => "v6 address",
        // The other types of the first years stand under their own names.
        3 | 4 | 7..=9 | 13 | 14 | 17 | 18 | 21 | 22 | 25..=27 | 29 | 35..=37 | 39 => {
            &wire::type_name(r.ty).to_lowercase()
        }
        10 | 31 | 32 | 34 | 40 => &format!("rtype_{}", r.ty),
        SOA => return authority(&r.data),
        ty => &format!("rdata_{ty}"),
    };
    format!("\t{word} = {}\n", data(r))
}
fn authority(soa: &[u8]) -> String {
    let mut out = String::new();
    let mut rest = soa;
    for what in ["origin", "mail addr"] {
        let (name, next) = rest.split_at(wire::name_len(rest).unwrap_or(0));
        let _ = writeln!(out, "\t{what} = {}", owner(name));
        rest = next;
    }
    let names = ["serial", "refresh", "retry", "expire", "minimum"];
    for (what, n) in names.iter().zip(rest.chunks_exact(4)) {
        let n = u32::from_be_bytes([n[0], n[1], n[2], n[3]]);
        let _ = writeln!(out, "\t{what} = {n}");
    }
    out
}
fn line(r: &Record) -> String {
    let after = if r.ty == SOA { "\n" } else { "" };
    format!("{}{after}{}", owner(&r.name), field(r))
}
/// The whole of a reply, for -debug.
fn debug(m: &Message) -> String {
    let mut out = String::from("------------\n    QUESTIONS:\n");
    for q in &m.questions {
        let (ty, class) = (wire::type_name(q.ty), wire::class_name(q.class));
        let _ = writeln!(out, "\t{}, type = {ty}, class = {class}", owner(&q.name));
    }
    let titles = ["ANSWERS", "AUTHORITY RECORDS", "ADDITIONAL RECORDS"];
    for (section, title) in titles.iter().enumerate() {
        let _ = writeln!(out, "    {title}:");
        for r in m.records(section) {
            let (name, field) = (owner(&r.name), field(r));
            let _ = writeln!(out, "    ->  {name}\n{field}\tttl = {}", r.ttl);
        }
    }
    out + "------------\n"
}
fn run(words: &[Vec<u8>], version: &str) -> Result<u8> {
    // Neither text needs the servers.
    for word in words {
        match &word[..] {
            b"--help" => {
                say(USAGE);
                return Ok(0);
            }
            b"-version" | b"--version" => {
                say(&format!("{}\n", bu_diag::version_line("nslookup", version)));
                return Ok(0);
            }
            _ => {}
        }
    }
    let mut n = Nslookup::new()?;
    let mut names: Vec<&[u8]> = Vec::new();
    for word in words {
        match &word[..] {
            [b'-', option @ ..] if !option.is_empty() => n.set(option),
            name => names.push(name),
        }
    }
    if names.len() > 2 {
        return Err(Stop(USAGE.into(), 1));
    }
    if let Some(name) = names.get(1).filter(|name| **name != b"-") {
        n.use_server(name)?;
    }
    match names.first().copied() {
        None | Some(b"-") => n.converse()?,
        Some(name) => n.lookup(name)?,
    }
    say("\n");
    Ok((n.failed || !n.answered).into())
}
pub fn main(version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    let words: Vec<_> = argv.skip(1).map(OsString::into_vec).collect();
    let status = run(&words, version).unwrap_or_else(|Stop(text, status)| {
        let _ = io::stderr().write_all(&text);
        status
    });
    talk::finish("nslookup", status.into(), 1)
}
