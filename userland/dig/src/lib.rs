//! dig: ask name servers, and show their replies.
#![forbid(unsafe_code)]
mod ask;
mod options;
mod show;
mod tsig;
mod way;
mod yaml;

use ask::{Outcome, Reply};
use bu_dns::{
    ask::{absolute, few_dots, spelled, wide, Server},
    now,
    talk::{self, say},
    text,
    wire::{self, Message, Record, NS, SOA},
};
use options::{configured, Lookup, Parser, Session, Stop};
use std::{
    cell::RefCell,
    ffi::{OsStr, OsString},
    io::{self, IsTerminal, Read, Write},
    net::Ipv6Addr,
    os::unix::ffi::{OsStrExt, OsStringExt},
    process::ExitCode,
};

thread_local! {
    /// The command line that dig shows before its first output.
    static GREETING: RefCell<Option<String>> = const { RefCell::new(None) };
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
        if !self.short {
            self.introduce();
        }
    }
    /// The same even with +short, which hides it only from an answer.
    fn introduce(&self) {
        if let Some(text) = GREETING.take() {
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
                let short = if self.brief { " +short" } else { "" };
                text += &format!(";; global options:{short} +cmd\n");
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
        let place = talk::place(reply.address);
        format!("{place}({})", reply.server.name)
    }
    /// Show a reply, and how it came.
    fn reply(&self, l: &Lookup, reply: &Reply) {
        let mut out = String::new();
        if self.yaml && reply.transfer.is_none() {
            let (trip, sent) = (reply.trip(), reply.cookie.as_deref());
            let brief = self.short || l.brief;
            say(&yaml::message(
                &reply.message,
                l,
                self,
                &trip,
                sent,
                None,
                brief,
            ));
        }
        if self.yaml && !self.short {
            return;
        }
        if self.short {
            if reply.transfer.is_none() {
                let ip = talk::address(reply.server.address);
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
            let transport = l.travel.name(reply.way);
            out += &format!(
                ";; Query time: {time}\n;; SERVER: {} ({transport})\n",
                self.place(reply)
            );
            if let Some(proxy) = &l.travel.proxy {
                let plain = if proxy.ahead && reply.way.secure() {
                    " (plain)"
                } else {
                    ""
                };
                out += &format!(";; CLIENT PROXY HEADER{plain}: ");
                out += &match proxy.ends.map(|ends| ends.map(talk::place)) {
                    Some([from, to]) => format!("source: {from}, destination: {to}\n"),
                    None => "LOCAL\n".into(),
                };
            }
            out += &format!(";; WHEN: {}\n", date());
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
    fn servers(&self, l: &Lookup, config: &bu_dns::Resolver) -> Vec<Server> {
        let mut servers = match &l.servers[..] {
            [] => bu_dns::ask::resolver(config, 0, self.families()),
            given => given.to_vec(),
        };
        self.families().acceptable(&mut servers);
        servers
    }
    /// Run one lookup, and tell whether a server answered.
    fn run(&self, l: &Lookup) -> Result<bool, Stop> {
        let mut l = l.clone();
        let l = &mut l;
        let [letters, shown] = l.idn.map(|on| on.map(|on| on && wide()));
        let letters = letters.unwrap_or_else(bu_dns::ask::letters);
        l.style.letters =
            shown.unwrap_or_else(|| bu_dns::ask::letters() && io::stdout().is_terminal());
        let resolver = configured()?;
        let servers = self.servers(l, &resolver);
        if servers.is_empty() {
            return Ok(true);
        }
        let text = String::from_utf8_lossy(&l.name).into_owned();
        if letters {
            l.name = spelled(&l.name);
        }
        let l = &*l;
        let name = |origin: &[u8]| {
            let mut suffix = vec![0];
            if letters && !origin.is_empty() {
                suffix = wire::name(&spelled(origin), &[0])?;
            } else if !origin.is_empty() {
                suffix = wire::name(origin, &[0])?;
            }
            wire::name(&l.name, &suffix)
        };
        let legal = |why| Stop::new(10, format!("'{text}' is not a legal name ({why})"));
        name(&[]).map_err(legal)?;
        if l.trace {
            return self.trace(l, &name(&[]).map_err(legal)?, &text, servers);
        }
        // A name with enough dots, or one at its end, stands alone. Another
        // goes through the search list first.
        let list = match &self.domain {
            Some(domain) => vec![domain.clone()],
            None if self.search => resolver.search,
            None => Vec::new(),
        };
        let ndots = self.ndots.or(resolver.ndots).unwrap_or(1);
        let list = if few_dots(&l.name, ndots) && !absolute(&l.name) {
            list
        } else {
            Vec::new()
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
            if l.prefixes {
                let mut l = l.clone();
                let shown = std::mem::replace(&mut l.answer, false);
                (l.authority, l.additional) = (false, false);
                if self.yaml {
                    self.reply(&l, &reply);
                }
                for (prefix, size) in prefixes(&reply.message).iter().filter(|_| shown) {
                    say(&format!("{prefix}/{size}\n"));
                }
                if !self.yaml {
                    self.reply(&l, &reply);
                }
                return Ok(true);
            }
            if l.ns_search {
                return self.name_servers(l, &reply.message, &name, &text);
            }
            // Only a name that does not exist gives way to the next one.
            let failed = reply.message.rcode() == 3;
            if !failed || at == count || l.show_search {
                self.reply(l, &reply);
            }
            if !failed {
                // What was shown is a part of the zone, and then the zone.
                return Ok(!reply.torn);
            }
        }
        Ok(true)
    }
    /// The addresses of the servers that NS records name.
    fn delegated<'a>(
        &self,
        m: &Message,
        records: impl Iterator<Item = &'a Record>,
    ) -> Result<Vec<Server>, Stop> {
        let found = self.families().delegated(m, records, 0);
        found.map_err(|why| Stop::new(1, why))
    }
    /// The SOA record that each of a zone's name servers has. Each is asked
    /// once, and it is a failure when none answers.
    fn name_servers(&self, l: &Lookup, m: &Message, name: &[u8], text: &str) -> Result<bool, Stop> {
        let mut soa = l.clone();
        (soa.ty, soa.recurse, soa.ns_search) = (SOA, false, false);
        (soa.tries, soa.quiet) = (1, true);
        let servers = self.delegated(m, m.sections[0].iter())?;
        let mut reached = servers.is_empty();
        for server in servers {
            GREETING.set(None);
            let Outcome::Reply(reply) = self.ask(&soa, name, text, &[server])? else {
                continue;
            };
            reached = true;
            if self.yaml {
                self.reply(&soa, &reply);
            }
            let ip = talk::address(reply.server.address);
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
        if !reached {
            talk::note(";; NS servers could not be reached\n");
        }
        Ok(reached)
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
                0 => self.ask(&root, &[0], text, &servers)?,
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
                return Ok(!reply.torn);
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
        talk::strict(self.yaml);
        let mut status = 0;
        for l in lookups {
            status = if self.run(l)? { 0 } else { 9 };
            GREETING.set(None);
        }
        Ok(status)
    }
}
/// The prefixes of IPv6 behind which a server's network has IPv4. They stand in
/// front of the two addresses that ipv4only.arpa has there (RFC 7050).
fn prefixes(m: &Message) -> Vec<(Ipv6Addr, usize)> {
    let mut seen: Vec<([u8; 16], usize, u8)> = Vec::new();
    let mut found = Vec::new();
    let addresses = m.sections[0].iter().filter(|r| r.ty == wire::AAAA);
    for ip in addresses.filter_map(|r| <[u8; 16]>::try_from(&r.data[..]).ok()) {
        for size in [32, 40, 48, 56, 64, 96] {
            let (before, after) = ip.split_at(size / 8);
            // The byte from bit 64 on is not a part of the address behind the
            // prefix (RFC 6052 section 2.2).
            let gap = if size < 96 { 8 - size / 8 } else { after.len() };
            let parts = after.iter().enumerate().filter(|(at, _)| *at != gap);
            let inside: Vec<_> = parts.take(4).map(|(_, b)| *b).collect();
            let [192, 0, 0, last @ (170 | 171)] = inside[..] else {
                continue;
            };
            let mut prefix = [0; 16];
            prefix[..before.len()].copy_from_slice(before);
            let whole = (Ipv6Addr::from(prefix), size);
            // One of the two alone can be there by chance.
            if seen.contains(&(prefix, size, last ^ 1)) && !found.contains(&whole) {
                found.push(whole);
            }
            seen.push((prefix, size, last));
        }
    }
    found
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
        bu_sys::eprintln!(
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
    let mut session = Session::new()?;
    session.take_families(words)?;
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
    let status = match dig(&words) {
        Ok(status) => status.into(),
        Err(stop) => {
            let _ = io::stderr().write_all(&stop.text);
            stop.code()
        }
    };
    talk::finish("dig", status, 10)
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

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
    /// Another address than -b's would tell the server of another client.
    #[test]
    fn a_truncated_reply_is_asked_for_again_from_the_same_address() {
        let server = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let listener = std::net::TcpListener::bind(address).unwrap();
        let any = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let source = any.local_addr().unwrap();
        drop(any);
        let session = Session {
            port: Some(address.port()),
            source: Some(source),
            short: true,
            ..Session::default()
        };
        let worker = std::thread::spawn(move || {
            let mut packet = [0; 512];
            let (n, client) = server.recv_from(&mut packet).unwrap();
            // A reply (QR) that is cut short (TC).
            packet[2] = 0x82;
            server.send_to(&packet[..n], client).unwrap();
            let (stream, again) = listener.accept().unwrap();
            let mut stream = talk::Stream(stream);
            let mut whole = stream.message().unwrap();
            whole[2] = 0x80;
            stream.send(&whole).unwrap();
            [client, again]
        });
        let name = Server {
            address,
            name: "one".into(),
        };
        let lookup = Lookup::default();
        let outcome = session.ask(&lookup, b"\x03one\0", "one", &[name]);
        assert_eq!(worker.join().unwrap(), [source; 2]);
        assert!(matches!(outcome, Ok(Outcome::Reply(_))));
    }
    /// A part of a zone is no success, and dig asks for all of it again. If that comes, the
    /// output has both.
    #[test]
    fn a_transfer_that_ends_early_is_no_reply() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = std::thread::spawn(move || {
            for (at, stream) in listener.incoming().take(8).enumerate() {
                let mut stream = talk::Stream(stream.unwrap());
                let mut reply = stream.message().unwrap();
                // The question, and one SOA record of the zone.
                reply.truncate(12 + 5 + 4);
                (reply[2], reply[7], reply[11]) = (0x84, 1, 0);
                reply.extend([0xc0, 12, 0, 6, 0, 1, 0, 0, 0, 60, 0, 22, 0, 0]);
                reply.extend([0; 20]);
                if at == 5 {
                    // The second try is refused.
                    (reply[3], reply[7]) = (5, 0);
                    reply.truncate(12 + 5 + 4);
                }
                stream.send(&reply).unwrap();
                match at {
                    // The last record of a zone is the first one again.
                    3 => stream.send(&reply).unwrap(),
                    // An answer that breaks off with an error, and one that makes no sense.
                    6 => {
                        reply[3] = 5;
                        stream.send(&reply).unwrap();
                    }
                    7 => stream.send(&reply[..20]).unwrap(),
                    _ => {}
                }
            }
        });
        let mut lookup = Lookup::default();
        (lookup.ty, lookup.tries) = (wire::AXFR, 2);
        let name = Server { address, name: "one".into() };
        let session = Session { port: Some(address.port()), short: true, ..Session::default() };
        let ask = || session.ask(&lookup, b"\x03one\0", "one", &[name.clone()]);
        assert!(matches!(ask(), Ok(Outcome::Silent)));
        assert!(matches!(ask(), Ok(Outcome::Reply(reply)) if reply.torn));
        for _ in 0..3 {
            assert!(matches!(ask(), Ok(Outcome::Torn)));
        }
        worker.join().unwrap();
    }
    /// As in the original, whose replies to class ANY have the class of the zone.
    #[test]
    fn any_class_takes_the_class_of_the_first_record() {
        let read = |asked: u8, classes: &[u8]| {
            let mut bytes = vec![0, 7, 0x84, 0, 0, 1, 0, classes.len() as u8, 0, 0, 0, 0];
            bytes.extend([0, 0, 1, 0, asked]);
            for class in classes {
                bytes.extend([0, 0, 1, 0, *class, 0, 0, 0, 60, 0, 4, 192, 0, 2, 1]);
            }
            Message::read(&bytes).broken.is_none()
        };
        assert!(read(255, &[1, 1]) && read(255, &[3]) && read(1, &[1]));
        assert!(!read(255, &[1, 3]) && !read(1, &[3]));
    }
    /// A server can send anything. Whatever a record holds, and wherever a
    /// message ends, dig shows it or says that it cannot. Nothing of it is a
    /// command to the terminal, or a line that dig did not begin.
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
                    let text = show::message(&message, l, &session, false, Some(&data), None);
                    let short = show::short(&message, l, &session, "", false);
                    for text in [text, short] {
                        let fine = |c: char| matches!(c, '\n' | '\t') || !c.is_control();
                        assert!(text.chars().all(fine), "{ty}: {text:?}");
                    }
                }
            }
        }
    }
}
