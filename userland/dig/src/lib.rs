//! dig: ask name servers, and show their replies.
#![forbid(unsafe_code)]
mod ask;
mod options;
mod show;
mod text;
mod tsig;
mod wire;

use ask::{Outcome, Reply};
use options::{Lookup, Parser, Server, Session, Stop};
use std::{
    cell::RefCell,
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr},
    os::unix::ffi::{OsStrExt, OsStringExt},
    process::ExitCode,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use wire::{Message, Record, NS, SOA};

thread_local! {
    /// The command line that dig shows before its first output.
    static GREETING: RefCell<Option<String>> = const { RefCell::new(None) };
}
/// A closed pipe is no reason to complain.
fn say(text: &str) {
    let mut out = io::stdout().lock();
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}
fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}
/// The date as date(1) has it, in the local time zone.
fn date() -> String {
    let now = now();
    let zone = bu_time::Zone::load(std::env::var("TZ").ok().as_deref());
    let zone = zone.unwrap_or_else(|_| bu_time::Zone::utc());
    bu_time::Timestamp::new(now.as_secs() as i64, now.subsec_nanos())
        .and_then(|t| zone.format(t, "%a %b %d %H:%M:%S %Z %Y"))
        .unwrap_or_default()
}
impl Session {
    /// Show the command line, once.
    fn greet(&self) {
        if let Some(text) = GREETING.take().filter(|_| !self.short) {
            say(&text);
        }
    }
    fn greeting(&self, words: &[Vec<u8>], first: bool) {
        let mut text = String::new();
        if self.command {
            let words: String = words
                .iter()
                .map(|w| format!(" {}", String::from_utf8_lossy(w)))
                .collect();
            let version = env!("CARGO_PKG_VERSION");
            text = format!("; <<>> DiG Wonderland-{version} <<>>{words}\n");
            if first {
                text.insert(0, '\n');
                if self.found > 0 {
                    let more = if self.found == 1 { "" } else { "s" };
                    text += &format!("; ({} server{more} found)\n", self.found);
                }
                text += ";; global options: +cmd\n";
            }
        }
        GREETING.set(self.command.then_some(text));
    }
    fn took(&self, reply: &Reply) -> String {
        match self.micros {
            true => format!("{} us", reply.elapsed.as_micros()),
            false => format!("{} ms", reply.elapsed.as_millis()),
        }
    }
    fn place(&self, reply: &Reply) -> String {
        let ip = bu_inet::presentation(reply.server.address.ip());
        format!("{ip}#{}({})", self.port, reply.server.name)
    }
    /// Show a reply, and how it came.
    fn reply(&self, l: &Lookup, reply: &Reply) {
        let mut out = String::new();
        if self.short {
            if reply.transfer.is_none() {
                let ip = bu_inet::presentation(reply.server.address.ip());
                let from = format!(" from server {ip} in {}.", self.took(reply));
                let from = if l.identify { &from } else { "" };
                out = show::short(&reply.message, l, self, from, false);
            }
            return say(&out);
        }
        if reply.transfer.is_none() {
            self.greet();
            out = show::message(
                &reply.message,
                l,
                self,
                false,
                reply.cookie.as_deref(),
                None,
            );
        }
        if l.stats {
            let time = match self.micros {
                true => format!("{} usec", reply.elapsed.as_micros()),
                false => format!("{} msec", reply.elapsed.as_millis()),
            };
            let transport = if reply.tcp { "TCP" } else { "UDP" };
            out += &format!(
                ";; Query time: {time}\n;; SERVER: {} ({transport})\n;; WHEN: {}\n",
                self.place(reply),
                date()
            );
            out += &match reply.transfer {
                Some([records, messages]) => format!(
                    ";; XFR size: {records} records (messages {messages}, bytes {})\n",
                    reply.size
                ),
                None => format!(";; MSG SIZE  rcvd: {}\n", reply.size),
            };
            out += match &self.key {
                Some(None) => ";; WARNING -- TSIG key was not used.\n",
                Some(_) if !reply.verified => ";; WARNING -- Some TSIG could not be validated\n",
                _ => "",
            };
            out.push('\n');
        } else if l.identify {
            out += &format!(
                ";; Received {} bytes from {} in {}\n\n",
                reply.size,
                self.place(reply),
                self.took(reply)
            );
        }
        say(&out);
    }
    /// The servers of a lookup: its own, or the resolver's.
    fn servers(&self, l: &Lookup, resolver: &[SocketAddr]) -> Vec<Server> {
        let local = [SocketAddr::new(Ipv4Addr::LOCALHOST.into(), self.port)];
        let own = |address: &SocketAddr| Server {
            address: *address,
            name: bu_inet::presentation(address.ip()),
        };
        let mut servers = match (&l.servers[..], resolver) {
            ([], []) => local.iter().map(own).collect(),
            ([], found) => found.iter().map(own).collect(),
            (given, _) => given.to_vec(),
        };
        self.acceptable(&mut servers);
        servers
    }
    /// Leave out the servers of a family that is not to be asked, and say so
    /// when none is left.
    fn acceptable(&self, servers: &mut Vec<Server>) {
        servers.retain(|s| {
            let ip = s.address.ip();
            let fits = self.family(ip);
            if ip.is_ipv4() && !fits {
                say(&format!(";; Skipping mapped address '::ffff:{ip}'\n"));
            }
            fits
        });
        if servers.is_empty() {
            say(";; No acceptable nameservers\n");
        }
    }
    /// Run one lookup, and tell whether a server answered.
    fn run(&self, l: &Lookup) -> Result<bool, Stop> {
        let resolver = bu_dns::Resolver::load(self.port);
        let servers = self.servers(l, &resolver.servers);
        if servers.is_empty() {
            return Ok(true);
        }
        let text = String::from_utf8_lossy(&l.name).into_owned();
        let name = |origin: &[u8]| {
            let mut suffix = vec![0];
            if !origin.is_empty() {
                suffix = wire::name(origin, &[0])?;
            }
            wire::name(&l.name, &suffix)
        };
        let legal = |why| Stop::new(10, format!("'{text}' is not a legal name ({why})"));
        name(&[]).map_err(legal)?;
        if l.trace {
            return self.trace(l, &name(&[]).map_err(legal)?, &text, servers);
        }
        // A name with enough dots stands alone. Another goes through the
        // search list first.
        let list = match &self.domain {
            Some(domain) => vec![domain.clone()],
            None if self.search => resolver.search,
            None => Vec::new(),
        };
        let dots = l.name.iter().filter(|b| **b == b'.').count();
        let list = if dots >= self.ndots.unwrap_or(1) {
            Vec::new()
        } else {
            list
        };
        let greeting = GREETING.take();
        let count = list.len();
        for (at, origin) in list.into_iter().chain([Vec::new()]).enumerate() {
            GREETING.set(greeting.clone());
            let name = name(&origin).map_err(legal)?;
            let reply = match self.ask(l, &name, &text, &servers)? {
                Outcome::Reply(reply) => reply,
                other => return Ok(matches!(other, Outcome::Told)),
            };
            if l.ns_search {
                self.name_servers(l, &reply.message, &name, &text)?;
                return Ok(true);
            }
            let failed = reply.message.rcode() != 0;
            if !failed || at == count || l.show_search {
                self.reply(l, &reply);
            }
            if !failed {
                break;
            }
        }
        Ok(true)
    }
    /// The addresses of the servers that NS records name, of the families that
    /// may be asked. The addresses that come with the records save a question.
    fn delegated<'a>(
        &self,
        m: &Message,
        records: impl Iterator<Item = &'a Record>,
    ) -> Result<Vec<Server>, Stop> {
        let mut servers = Vec::new();
        let mut last = None;
        for r in records.filter(|r| r.ty == NS).take(16) {
            let name = wire::name_text(&r.data);
            let shown = if name.len() > 1 {
                name.trim_end_matches('.')
            } else {
                &name
            };
            let glue = m.sections[2]
                .iter()
                .filter(|a| a.name.eq_ignore_ascii_case(&r.data));
            let glue = glue.filter_map(|a| {
                bu_inet::socket_from_octets(&a.data, [0; 2])
                    .filter(|s| matches!(a.ty, 1 | 28) && self.family(s.ip()))
            });
            let before = servers.len();
            servers.extend(glue.take(16).map(|address| Server {
                address,
                name: shown.into(),
            }));
            if servers.len() > before {
                continue;
            }
            // Only an address loses the final dot: a name stays absolute.
            let literal = bu_inet::parse_ip(shown.as_bytes()).is_some();
            let ask = if literal { shown } else { &name };
            let found = self.resolve(ask.as_bytes()).unwrap_or_default();
            let found = found
                .into_iter()
                .filter(|s| literal || self.family(s.address.ip()));
            servers.extend(found.take(16).map(|s| Server {
                name: shown.into(),
                ..s
            }));
            if servers.len() == before {
                say(&format!("couldn't get address for '{shown}': failure\n"));
                last.get_or_insert(shown.to_owned());
            }
        }
        match last.filter(|_| servers.is_empty()) {
            Some(name) => Err(Stop::new(
                1,
                format!("couldn't get address for '{name}': no more"),
            )),
            None => {
                if !servers.is_empty() {
                    self.acceptable(&mut servers);
                }
                Ok(servers)
            }
        }
    }
    /// The SOA record that each of a zone's name servers has.
    fn name_servers(&self, l: &Lookup, m: &Message, name: &[u8], text: &str) -> Result<(), Stop> {
        let mut soa = l.clone();
        (soa.ty, soa.recurse, soa.ns_search) = (SOA, false, false);
        for server in self.delegated(m, m.sections[0].iter())? {
            GREETING.set(None);
            let Outcome::Reply(reply) = self.ask(&soa, name, text, &[server])? else {
                continue;
            };
            let ip = bu_inet::presentation(reply.server.address.ip());
            let from = format!(" from server {ip} in {}.", self.took(&reply));
            for r in reply.message.sections[0].iter().filter(|r| r.ty == SOA) {
                let layout = text::Layout {
                    style: &soa.style,
                    split: self.split,
                    short: true,
                };
                say(&format!("SOA {}{from}\n", text::rdata(r, &layout)));
            }
        }
        Ok(())
    }
    /// Follow the delegations from the root to the servers that know the name.
    fn trace(
        &self,
        l: &Lookup,
        name: &[u8],
        text: &str,
        mut servers: Vec<Server>,
    ) -> Result<bool, Stop> {
        let mut root = l.clone();
        (root.ty, root.class, root.recurse) = (NS, 1, true);
        for level in 0..32 {
            let reply = match level {
                0 => self.ask(&root, &[0], ".", &servers)?,
                _ => self.ask(l, name, text, &servers)?,
            };
            let reply = match reply {
                Outcome::Reply(reply) => reply,
                other => return Ok(matches!(other, Outcome::Told)),
            };
            self.reply(l, &reply);
            let m = &reply.message;
            let answered = !m.sections[0].is_empty();
            if m.rcode() != 0 || level > 0 && (answered || m.flags & 0x400 != 0) {
                return Ok(true);
            }
            servers = self.delegated(m, m.sections[0].iter().chain(&m.sections[1]))?;
            if servers.is_empty() {
                return Ok(true);
            }
        }
        Err(Stop::new(10, "too many referrals"))
    }
    /// Run a command line's lookups. The last of them gives the exit status.
    fn all(&self, lookups: &[Lookup]) -> Result<u8, Stop> {
        let mut status = 0;
        for l in lookups {
            status = if self.run(l)? { 0 } else { 9 };
            GREETING.set(None);
        }
        Ok(status)
    }
}
/// The words of a line from ~/.digrc or a batch file.
fn split(line: &[u8]) -> Vec<Vec<u8>> {
    let mut words: Vec<Vec<u8>> = Vec::new();
    let (mut open, mut quote) = (false, None);
    for &b in line {
        match (quote, b) {
            (Some(q), _) if q == b => quote = None,
            (None, b'"' | b'\'') => {
                quote = Some(b);
                if !open {
                    words.push(Vec::new());
                    open = true;
                }
            }
            (None, b' ' | b'\t' | b'\r') => open = false,
            _ => {
                if !open {
                    words.push(Vec::new());
                    open = true;
                }
                if let Some(word) = words.last_mut() {
                    word.push(b);
                }
            }
        }
    }
    words
}
fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    let text = text.strip_suffix(b"\n").unwrap_or(text);
    text.split(|b| *b == b'\n')
}
fn read_batch(path: &[u8]) -> Result<Vec<u8>, Stop> {
    let mut text = Vec::new();
    let read = match path {
        b"-" => io::stdin().read_to_end(&mut text),
        _ => {
            std::fs::File::open(OsStr::from_bytes(path)).and_then(|mut f| f.read_to_end(&mut text))
        }
    };
    if let Err(e) = read {
        eprintln!(
            "{}: {}",
            String::from_utf8_lossy(path),
            bu_diag::file_error(&e)
        );
        return Err(Stop::new(8, "couldn't open specified batch file"));
    }
    Ok(text)
}
/// Every line of a batch file is a command line that starts from the options
/// of the real one, whose own lookups come before it. What a line sets for the
/// whole run stays for the lines after it.
fn batch(session: &mut Session, text: &[u8], mut status: u8, mut first: bool) -> Result<u8, Stop> {
    if text.is_empty() {
        return Ok(status);
    }
    for line in lines(text) {
        let words = split(line);
        let lookup = session.lookup.clone();
        session.batch = None;
        let mut parser = Parser::new(session);
        if !parser.words(&words)? {
            return Ok(0);
        }
        let lookups = parser.finish();
        session.greeting(&words, first);
        first = false;
        status = session.all(&lookups)?;
        session.lookup = lookup;
    }
    Ok(status)
}
fn dig(words: &[Vec<u8>]) -> Result<u8, Stop> {
    let mut session = Session::default();
    let skip = words.iter().any(|w| {
        // -r may stand among other letters, before one that takes a value.
        w.strip_prefix(b"-").is_some_and(|w| {
            w.iter()
                .take_while(|b| matches!(b, b'4' | b'6' | b'm' | b'r' | b'u'))
                .any(|b| *b == b'r')
        })
    });
    let home = std::env::var_os("HOME").filter(|_| !skip);
    if let Some(text) =
        home.and_then(|h| std::fs::read(std::path::Path::new(&h).join(".digrc")).ok())
    {
        for line in lines(&text) {
            let mut parser = Parser::new(&mut session);
            if !parser.words(&split(line))? {
                return Ok(0);
            }
        }
    }
    let mut parser = Parser::new(&mut session);
    if !parser.words(words)? {
        return Ok(0);
    }
    let lookups = parser.finish();
    session.greeting(words, true);
    let file = session.batch.as_deref().map(read_batch).transpose()?;
    let status = session.all(&lookups)?;
    match file {
        Some(text) => batch(&mut session, &text, status, lookups.is_empty()),
        None => Ok(status),
    }
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let words: Vec<_> = argv.skip(1).map(OsString::into_vec).collect();
    match dig(&words) {
        Ok(status) => status.into(),
        Err(stop) => {
            let _ = io::stderr().write_all(&stop.text);
            stop.code()
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// A delegation to a name that is also an IPv4 address, and the records
    /// that come with it.
    fn delegation(glue: &[(u16, Vec<u8>)]) -> Message {
        let host = b"\x03127\x010\x010\x011\0".to_vec();
        let mut bytes = vec![0, 7, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, glue.len() as u8];
        let ns = [(vec![0], NS, &host)].into_iter();
        for (name, ty, data) in ns.chain(glue.iter().map(|(ty, data)| (host.clone(), *ty, data))) {
            bytes.extend(name);
            bytes.extend(ty.to_be_bytes());
            bytes.extend([0, 1, 0, 0, 0, 60, 0, data.len() as u8]);
            bytes.extend(data);
        }
        Message::read(&bytes)
    }
    #[test]
    fn delegations_keep_to_the_family_that_was_asked_for() {
        let six = std::net::Ipv6Addr::LOCALHOST.octets().to_vec();
        let both = delegation(&[(1, vec![192, 0, 2, 1]), (28, six)]);
        let none = delegation(&[]);
        let source = |text: &str| Session {
            source: Some(SocketAddr::new(text.parse().unwrap(), 0)),
            ..Session::default()
        };
        let four = Session {
            v4: true,
            ..Session::default()
        };
        let six = Session {
            v6: true,
            ..Session::default()
        };
        let found = |s: &Session, m: &Message| {
            let servers = s.delegated(m, m.sections[0].iter()).ok()?;
            Some(servers.iter().map(|s| s.address.ip().to_string()).collect())
        };
        let list = |all: &[&str]| -> Option<Vec<String>> {
            Some(all.iter().map(|a| a.to_string()).collect())
        };
        assert_eq!(
            found(&Session::default(), &both),
            list(&["192.0.2.1", "::1"])
        );
        for s in [four, source("127.0.0.1")] {
            assert_eq!(found(&s, &both), list(&["192.0.2.1"]));
            assert_eq!(found(&s, &none), list(&["127.0.0.1"]));
        }
        for s in [six, source("::1")] {
            assert_eq!(found(&s, &both), list(&["::1"]));
            assert_eq!(found(&s, &none), list(&[]));
        }
    }
    /// The query over TCP could leave from another address than -b's.
    #[test]
    fn a_truncated_reply_is_not_asked_again_without_the_source_address() {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        // A second query would find the port closed.
        let _tcp = std::net::TcpListener::bind(address).unwrap();
        let session = Session {
            port: address.port(),
            source: Some("127.0.0.1:0".parse().unwrap()),
            short: true,
            ..Session::default()
        };
        let worker = std::thread::spawn(move || {
            let mut packet = [0; 512];
            let (n, client) = server.recv_from(&mut packet).unwrap();
            // A reply (QR) that is cut short (TC).
            packet[2] = 0x82;
            server.send_to(&packet[..n], client).unwrap();
        });
        let name = Server {
            address,
            name: "one".into(),
        };
        let lookup = Lookup::default();
        let stop = session.ask(&lookup, b"\x03one\0", "one", &[name]).err();
        worker.join().unwrap();
        let text = String::from_utf8(stop.expect("the lookup must stop").text).unwrap();
        assert!(text.contains("-b is not supported over TCP"), "{text}");
    }
    /// A server can send anything. Whatever a record holds, and wherever a
    /// message ends, dig shows it or says that it cannot.
    #[test]
    fn no_reply_can_stop_the_program() {
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let session = Session::default();
        let mut wide = Lookup::default();
        wide.style.multiline = true;
        wide.style.comments = Some(true);
        let mut plain = Lookup::default();
        plain.style.crypto = false;
        plain.style.expand = true;
        for &(ty, ..) in wire::TYPES {
            for _ in 0..300 {
                // Small numbers make plausible lengths and labels.
                let len = random() as usize % 70;
                let most = if random() % 2 == 0 { 8 } else { 256 };
                let data: Vec<u8> = (0..len).map(|_| (random() % most) as u8).collect();
                let mut bytes = vec![0, 7, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 1];
                for ty in [ty, wire::OPT] {
                    bytes.push(0);
                    bytes.extend(ty.to_be_bytes());
                    bytes.extend([0, 1, 0, 0, 0, 60, 0, len as u8]);
                    bytes.extend(&data);
                }
                bytes.truncate(bytes.len() - random() as usize % 20);
                let message = Message::read(&bytes);
                for l in [&wide, &plain] {
                    show::message(&message, l, &session, false, Some(&data), None);
                    show::short(&message, l, &session, "", false);
                }
            }
        }
    }
}
