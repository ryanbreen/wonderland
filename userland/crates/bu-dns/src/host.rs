//! host: ask name servers, and say what they know in sentences.
use crate::{
    ask::{self, Family, Name, Reply, Rules, Server, Wait},
    talk::{self, say},
    text::{self, Layout, Style},
    wire::{self, Message, Record, ANY, AXFR, IXFR, NS, PTR, SOA},
};
use std::{
    ffi::OsString,
    fmt::Write as _,
    io::{self, Write as _},
    os::unix::ffi::OsStringExt,
    process::ExitCode,
};

const USAGE: &str = "\
Usage: host [OPTION]... NAME [SERVER]
Ask a name server for the addresses, the mail servers, and the HTTPS records of
NAME, or for the name of an address.

  -a          show all records and the whole reply, as -v -t ANY does
  -A          like -a, without RRSIG, NSEC, and NSEC3 records
  -c CLASS    ask in this class: IN, CH, HS, or ANY
  -C          compare the SOA records of the zone's name servers
  -d, -v      show the whole reply
  -l          list the zone NAME, with a transfer (AXFR)
  -N NDOTS    use the search list for names with fewer dots than this
  -p PORT     ask at this port
  -r          do not ask the server to ask others
  -R TRIES    ask again this often without a reply
  -s          take a SERVFAIL reply, and ask no other server
  -t TYPE     ask for this type, by its name or as TYPE and a number
  -T          ask over TCP
  -U          ask over UDP
  -w          wait for a reply without end
  -W SECONDS  wait this long for a reply
  -4, -6      ask over IPv4 only, or over IPv6 only
  -i, -m FLAG, -n
              have no effect
  -V, --version
              show the version
      --help  show this help
";

/// The text for the standard error and the exit status.
struct Stop(Vec<u8>, u8);
type Result<T> = std::result::Result<T, Stop>;
fn stop<T>(status: u8, why: impl AsRef<[u8]>) -> Result<T> {
    Err(Stop([b"host: ", why.as_ref(), b"\n"].concat(), status))
}
fn misused<T>(why: &str) -> Result<T> {
    Err(Stop(format!("host: {why}\n{USAGE}").into(), 1))
}

/// Which records of a zone -l lists.
#[derive(Clone, Copy)]
enum Listed {
    Hosts,
    Type(u16),
    All,
}
struct Host {
    rules: Rules,
    family: Family,
    verbose: bool,
    unsigned: bool,
    /// Without a type or a class, one name brings several questions.
    ty: Option<u16>,
    class: bool,
    list: bool,
    compare: bool,
    ndots: Option<usize>,
    name: Vec<u8>,
    server: Option<Vec<u8>>,
    /// Whether the server that the user named is still to be shown.
    introduce: bool,
}
fn number(value: &[u8], what: &str) -> Result<u32> {
    let text = String::from_utf8_lossy(value);
    match text.parse() {
        Ok(n) => Ok(n),
        Err(_) => stop(1, format!("invalid {what}: {text}")),
    }
}
impl Host {
    fn parse(words: &[Vec<u8>], version: &str) -> Result<Option<Self>> {
        let version = || say(&format!("{}\n", bu_diag::version_line("host", version)));
        let mut h = Self {
            rules: Rules::new(53, 2),
            family: Family::ANY,
            verbose: false,
            unsigned: false,
            ty: None,
            class: false,
            list: false,
            compare: false,
            ndots: None,
            name: Vec::new(),
            server: None,
            introduce: false,
        };
        let mut words = words.iter();
        let mut names = Vec::new();
        // As in the original, -t ANY asks over TCP, unless -U says otherwise.
        let (mut any, mut datagrams) = (false, false);
        while let Some(word) = words.next() {
            let mut letters = match &word[..] {
                b"--" => break,
                b"--help" => {
                    say(USAGE);
                    return Ok(None);
                }
                b"--version" => {
                    version();
                    return Ok(None);
                }
                [b'-', letters @ ..] if !letters.is_empty() => letters,
                // Options come before the first name.
                _ => {
                    names.push(word);
                    break;
                }
            };
            while let [letter, rest @ ..] = letters {
                letters = rest;
                let mut value = || match rest {
                    [] => words.next().map(|w| &w[..]),
                    _ => Some(std::mem::take(&mut letters)),
                };
                let given = match letter {
                    b'c' | b'm' | b'N' | b'p' | b'R' | b't' | b'W' => match value() {
                        Some(value) => value,
                        None => {
                            let letter = char::from(*letter);
                            return misused(&format!("option requires an argument -- {letter}"));
                        }
                    },
                    _ => &[],
                };
                let text = String::from_utf8_lossy(given);
                match letter {
                    b'a' | b'A' => {
                        (h.ty, h.verbose, h.unsigned) = (Some(ANY), true, *letter == b'A')
                    }
                    b'c' => match wire::class_number(&text) {
                        Some(class) => (h.rules.class, h.class) = (class, true),
                        None => return stop(2, format!("invalid class: {text}\n")),
                    },
                    // A type after -C is what the zone is asked for.
                    b'C' => (h.compare, h.ty) = (true, Some(NS)),
                    b'd' | b'v' => h.verbose = true,
                    // Reverse lookups once came in more than one form, and -m
                    // was for the original's own memory.
                    b'i' | b'm' | b'n' => {}
                    b'l' => {
                        (h.list, h.rules.tcp) = (true, true);
                        h.ty = if h.compare { Some(AXFR) } else { h.ty };
                    }
                    b'N' => h.ndots = Some(number(given, "number of dots")? as usize),
                    b'p' => match u16::try_from(number(given, "port")?) {
                        Ok(port) => h.rules.port = port,
                        Err(_) => return stop(1, format!("invalid port: {text}")),
                    },
                    b'r' => h.rules.recurse = false,
                    b'R' => h.rules.tries = number(given, "number of tries")?.max(1) + 1,
                    b's' => h.rules.fail = true,
                    b't' => match wire::type_number(&text) {
                        Some(ty) => {
                            (h.ty, h.rules.serial) = (Some(ty), 0);
                            any |= ty == ANY;
                        }
                        None => match text.split_once('=') {
                            Some((ty, serial)) if ty.eq_ignore_ascii_case("IXFR") => {
                                h.rules.serial = number(serial.as_bytes(), "serial number")?;
                                h.ty = Some(IXFR);
                            }
                            _ => return stop(2, format!("invalid type: {text}\n")),
                        },
                    },
                    b'T' | b'U' => {
                        datagrams = *letter == b'U';
                        h.rules.tcp = !datagrams;
                    }
                    b'V' => {
                        version();
                        return Ok(None);
                    }
                    b'w' => h.rules.wait = Wait::Forever,
                    b'W' => {
                        let n = number(given, "time")?;
                        if !matches!(h.rules.wait, Wait::Forever) {
                            h.rules.wait = Wait::Seconds(n.into());
                        }
                    }
                    b'4' | b'6' => {
                        let family = Family {
                            v4: *letter == b'4',
                            v6: *letter == b'6',
                        };
                        if !h.family.v4 && family.v4 || !h.family.v6 && family.v6 {
                            return stop(1, "only one of -4 and -6 allowed");
                        }
                        h.family = family;
                    }
                    _ => {
                        let letter = String::from_utf8_lossy(&[*letter]).into_owned();
                        return misused(&format!("illegal option -- {letter}"));
                    }
                }
            }
        }
        names.extend(words);
        let mut names = names.into_iter().cloned();
        match names.next() {
            Some(name) => h.name = name,
            None => return Err(Stop(USAGE.into(), 1)),
        }
        h.server = names.next();
        h.introduce = h.server.is_some();
        h.rules.tcp |= any && !datagrams;
        h.verbose |= h.ty == Some(AXFR) && !h.list;
        h.rules.trying = h.verbose;
        Ok(Some(h))
    }
    fn run(&mut self) -> Result<u8> {
        let config = match ask::configured(self.rules.port) {
            Ok(config) => config,
            Err(why) => return stop(1, why),
        };
        if let (Wait::Usual, Some(n)) = (self.rules.wait, config.timeout) {
            self.rules.wait = Wait::Seconds(n);
        }
        self.rules.resolver = self.server.is_none();
        let mut servers = match &self.server {
            Some(name) => match self.family.resolve(name, self.rules.port) {
                Ok(found) => found,
                Err(why) => return stop(1, why),
            },
            None => ask::resolver(&config, self.rules.port, self.family),
        };
        // An address stands for the name that its PTR record is at.
        let address = bu_inet::parse_ip(&self.name).filter(|_| !self.list);
        if let Some(ip) = address {
            self.name = crate::reverse(ip);
            self.ty = Some(PTR);
        }
        let ndots = self.ndots.or(config.ndots).unwrap_or(1);
        let mut names = match ask::names(&self.name, ndots, &config.search) {
            Ok(names) => names,
            Err(why) => return stop(1, why),
        };
        // This command writes the name for an IPv6 address without the last dot.
        if address.is_some_and(|ip| ip.is_ipv6()) {
            names.iter_mut().for_each(|name| name.text = name.own());
        }
        let searched = !config.search.is_empty() && ask::few_dots(&self.name, ndots);
        let alone = address.is_none() && !searched;
        self.family.acceptable(&mut servers);
        if servers.is_empty() {
            return Ok(1);
        }
        if self.compare {
            return self.compare(&servers, &names, alone);
        }
        if self.list || matches!(self.ty, Some(AXFR | IXFR)) {
            return Ok(self.transfer(&servers, &names).into());
        }
        let usual = self.ty.is_none() && !self.class;
        let first = self.ty.unwrap_or(1);
        let Some((reply, at)) = self.rules.search(&servers, &names, first, |_, _| {}) else {
            return Ok(1);
        };
        let name = &names[at];
        self.answer(&reply, name, first, usual);
        self.trailer(&reply, alone);
        if reply.message.rcode() != 0 {
            return Ok(1);
        }
        // After a truncated reply, the next questions go over TCP at once.
        self.rules.tcp |= reply.tcp;
        if usual {
            // The later questions are about what an alias stands for.
            let target = ask::follow(&reply.message, &name.wire).map(|wire| Name {
                text: wire::undotted(&wire::name_text(&wire)).to_owned(),
                wire,
            });
            let name = target.as_ref().unwrap_or(name);
            let mut failed = false;
            for ty in [28, 15, 65] {
                // The addresses are known, so silence about the rest is no failure.
                let Some(reply) = self.rules.ask(&servers, &name.wire, &name.text, ty) else {
                    continue;
                };
                self.rules.tcp |= reply.tcp;
                self.answer(&reply, name, ty, true);
                self.trailer(&reply, true);
                failed |= reply.message.rcode() != 0;
            }
            return Ok(failed.into());
        }
        Ok(0)
    }
    /// The server that the user named, before its first reply.
    fn introduction(&mut self, server: &Server) -> String {
        if !std::mem::take(&mut self.introduce) {
            return String::new();
        }
        format!(
            "Using domain server:\nName: {}\nAddress: {}\nAliases: \n\n",
            server.name,
            talk::place(server.address)
        )
    }
    fn answer(&mut self, reply: &Reply, name: &Name, ty: u16, usual: bool) {
        let mut out = self.introduction(&reply.server);
        let m = &reply.message;
        if m.rcode() != 0 {
            out += &format!("Host {}", failure(m, name));
        } else if self.verbose {
            out += &self.whole(m, Listed::All);
        } else if m.sections[0].is_empty() && !usual {
            let _ = writeln!(out, "{} has no {} record", name.own(), wire::type_name(ty));
        } else {
            for r in m.records(0) {
                out += &sentence(r);
            }
        }
        say(&out);
    }
    /// The size of the reply and the time that it took. The original tells
    /// twice about a name that does not exist when no search list was for it.
    fn trailer(&self, reply: &Reply, alone: bool) {
        if self.verbose {
            let line = ask::received(reply);
            say(&line);
            if alone && reply.message.rcode() == 3 {
                say(&line);
            }
        }
    }
    fn whole(&self, m: &Message, listed: Listed) -> String {
        let style = Style::default();
        let layout = layout(&style);
        let mut out = text::header(m);
        if !m.questions.is_empty() {
            out += "\n;; QUESTION SECTION:\n";
        }
        for q in &m.questions {
            out.push(';');
            // A list is not about the question's type.
            if matches!(listed, Listed::All) {
                out += &text::question(&q.name, q.ty, q.class, &style);
                out.push('\n');
            }
        }
        for (title, records) in ["ANSWER", "AUTHORITY", "ADDITIONAL"]
            .iter()
            .zip(&m.sections)
        {
            if records.is_empty() {
                continue;
            }
            let _ = writeln!(out, "\n;; {title} SECTION:");
            for r in records {
                if self.shows(listed, r.ty) {
                    out += &text::record(r, &layout);
                    out.push('\n');
                }
            }
        }
        out.push('\n');
        out
    }
    fn shows(&self, listed: Listed, ty: u16) -> bool {
        // RRSIG, NSEC, and NSEC3 records come with signed zones.
        let signs = matches!(ty, 46 | 47 | 50);
        let wanted = match listed {
            Listed::Hosts => matches!(ty, 1 | NS | PTR | 28),
            Listed::Type(one) => ty == one,
            Listed::All => true,
        };
        wanted && !(self.unsigned && signs)
    }
    /// Show a zone. An incomplete one is a failure.
    fn transfer(&mut self, servers: &[Server], names: &[Name]) -> bool {
        let listed = match (self.list, self.ty) {
            (true, None) => Listed::Hosts,
            (false, _) | (_, Some(AXFR)) => Listed::All,
            // -a asks for everything, and -t ANY alone lists addresses.
            (true, Some(ANY)) if self.verbose => Listed::All,
            (true, Some(ANY)) => Listed::Type(1),
            (true, Some(ty)) => Listed::Type(ty),
        };
        // -l lists all of a zone, whatever type it is to show.
        let changes = !self.list && self.ty == Some(IXFR);
        let ty = if changes { IXFR } else { AXFR };
        self.rules.tcp = true;
        let Some((reply, at)) = self.rules.search(servers, names, ty, |_, _| {}) else {
            return true;
        };
        let since = changes.then_some(self.rules.serial);
        let (whole, reply) = ask::transfer(reply, since, |reply| {
            let mut out = self.introduction(&reply.server);
            let m = &reply.message;
            if m.rcode() != 0 {
                out += &format!("Host {}", failure(m, &names[at]));
            } else if self.verbose {
                out += &self.whole(m, listed);
            } else {
                let shown = m.sections[0].iter().filter(|r| self.shows(listed, r.ty));
                out.extend(shown.map(sentence));
            }
            say(&out);
        });
        if whole {
            self.trailer(&reply, false);
        }
        !whole
    }
    /// The SOA record as each of the zone's name servers has it.
    fn compare(&mut self, servers: &[Server], names: &[Name], alone: bool) -> Result<u8> {
        let ty = self.ty.unwrap_or(NS);
        let transfer = matches!(ty, AXFR | IXFR);
        self.rules.tcp |= transfer;
        let Some((reply, at)) = self.rules.search(servers, names, ty, |_, _| {}) else {
            return Ok(1);
        };
        // A transfer names no servers to go on with.
        if transfer {
            return Ok(1);
        }
        let (m, name) = (&reply.message, &names[at]);
        let place = |server: &Server| {
            let ip = talk::address(server.address);
            format!("Nameserver {ip}:\n\t")
        };
        if m.rcode() == 3 && names.len() == 1 {
            let mut out = self.introduction(&reply.server);
            out += &format!("{}{}", place(&reply.server), failure(m, name));
            say(&out);
        }
        self.trailer(&reply, alone);
        let zone = m.sections[0].iter().filter(|r| r.ty == NS);
        let found = match self.family.delegated(m, zone, self.rules.port) {
            _ if m.rcode() != 0 => return Ok(1),
            Ok(found) if found.is_empty() => return Ok(1),
            Ok(found) => found,
            Err(why) => return stop(1, why),
        };
        // Each server is asked once.
        self.rules.recurse = false;
        (self.rules.tries, self.rules.quiet) = (1, true);
        let (mut status, mut reached) = (0, false);
        for server in found {
            let Some(reply) = self.rules.ask(&[server], &name.wire, &name.text, SOA) else {
                continue;
            };
            reached = true;
            self.rules.trying = false;
            let mut out = self.introduction(&servers[0]);
            let m = &reply.message;
            if m.rcode() != 0 {
                out += &format!("{}{}", place(&reply.server), failure(m, name));
                status = 1;
            } else if self.verbose {
                out += &self.whole(m, Listed::All);
            } else {
                out += &place(&reply.server);
                let soa = m.sections[0].iter().filter(|r| r.ty == SOA);
                let lines: Vec<_> = soa.map(sentence).collect();
                out += &lines.join("\t");
                if lines.is_empty() {
                    let _ = writeln!(out, "{} has no SOA record", name.own());
                }
            }
            say(&out);
            self.trailer(&reply, false);
        }
        if !reached {
            say(";; NS servers could not be reached\n");
            return Ok(1);
        }
        Ok(status)
    }
}
fn failure(m: &Message, name: &Name) -> String {
    let code = m.rcode();
    let what = text::rcode(code);
    // A name that does not exist is shown as the user gave it.
    let own = name.own();
    let name = if code == 3 { &name.text } else { &own };
    format!("{name} not found: {code}({what})\n")
}
fn layout(style: &Style) -> Layout<'_> {
    Layout {
        style,
        split: None,
        short: false,
    }
}
fn sentence(r: &Record) -> String {
    let words = match r.ty {
        1 => "has address",
        NS => "name server",
        wire::CNAME => "is an alias for",
        PTR => "domain name pointer",
        11 => "has well known services",
        13 => "host information",
        15 => "mail is handled by",
        16 => "descriptive text",
        19 => "x25 address",
        20 => "ISDN address",
        24 => "has signature",
        25 => "has key",
        28 => "has IPv6 address",
        29 => "location",
        65 => "has HTTP service bindings",
        ty => &format!("has {} record", wire::type_name(ty)),
    };
    let name = wire::name_text(&r.name);
    let data = text::rdata(r, &layout(&Style::default()));
    format!("{} {words} {data}\n", wire::undotted(&name))
}
pub fn main(version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    let words: Vec<_> = argv.skip(1).map(OsString::into_vec).collect();
    let status = match Host::parse(&words, version) {
        Ok(Some(mut host)) => host.run(),
        Ok(None) => Ok(0),
        Err(stop) => Err(stop),
    };
    let status = status.unwrap_or_else(|Stop(text, status)| {
        let _ = io::stderr().write_all(&text);
        status
    });
    talk::finish("host", status.into(), 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_later_reply_that_is_cut_short_moves_the_rest_to_tcp() {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let listener = std::net::TcpListener::bind(address).unwrap();
        let (tell, asked) = mpsc::channel();
        std::thread::spawn(move || {
            // The reply about IPv4 is whole, and the one about IPv6 is cut short.
            for flags in [0x80, 0x82] {
                let mut bytes = [0; 512];
                let (size, from) = socket.recv_from(&mut bytes).unwrap();
                bytes[2] = flags;
                socket.send_to(&bytes[..size], from).unwrap();
            }
            loop {
                let mut stream = talk::Stream(listener.accept().unwrap().0);
                let mut bytes = stream.message().unwrap();
                bytes[2] = 0x80;
                stream.send(&bytes).unwrap();
                tell.send(bytes[bytes.len() - 3]).unwrap();
            }
        });
        let port = address.port().to_string();
        let words = ["-W", "1", "-p", &port, "a.test.", "127.0.0.1"];
        let words = words.map(|word| word.as_bytes().to_vec());
        let mut host = Host::parse(&words, "").ok().flatten().unwrap();
        assert!(matches!(host.run(), Ok(0)));
        let second = std::time::Duration::from_secs(1);
        let types = [(); 3].map(|()| asked.recv_timeout(second).unwrap_or(0));
        assert_eq!(types, [28, 15, 65]);
    }
}
