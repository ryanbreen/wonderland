//! The plug-in for nginx, and for teapot, which has the same settings: "Server names", "How
//! nginx processes a request", and the modules core, ssl, and rewrite in its documentation.
mod words;

use crate::answer::{Wanted, PATH};
use crate::site::{self, covers, word, Edit, Extra, Files, Site, Texts, MARK};
use crate::Run;
use bu_bytes::Charset;
use bu_pcre::{Options, Regex};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use words::Directive;

/// Files that include each other, and all of them.
const DEEP: usize = 64;
const MOST: usize = 10_000;

/// The settings of the servers that get a certificate. Whoever changes the file keeps it.
const OPTIONS: &str = "\
# TLS for the servers that a certificate was installed in. These are the settings that Mozilla
# recommends for most servers (https://ssl-config.mozilla.org/guidelines/5.7.json, intermediate).
# This file is written once. Change it if you like: it stays as you leave it.
ssl_protocols TLSv1.2 TLSv1.3;
ssl_ciphers ECDHE-ECDSA-AES128-GCM-SHA256:ECDHE-RSA-AES128-GCM-SHA256:ECDHE-ECDSA-AES256-GCM-SHA384:ECDHE-RSA-AES256-GCM-SHA384:ECDHE-ECDSA-CHACHA20-POLY1305:ECDHE-RSA-CHACHA20-POLY1305;
ssl_prefer_server_ciphers off;
ssl_session_cache shared:waxseal:10m;
ssl_session_timeout 1d;
ssl_session_tickets off;
";
/// A server that has one of these for itself has its own idea of TLS.
const OWN: [&str; 6] = [
    "ssl_protocols",
    "ssl_ciphers",
    "ssl_prefer_server_ciphers",
    "ssl_session_cache",
    "ssl_session_timeout",
    "ssl_session_tickets",
];

/// An address that a server listens on.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Listen {
    /// Empty for all addresses of IPv4.
    host: String,
    port: u16,
    tls: bool,
    quic: bool,
    default: bool,
    /// Whether what connects tells the address of a client first.
    proxy: bool,
}
impl Listen {
    /// None is a socket that is no port.
    fn read(words: &[Vec<u8>]) -> Option<Self> {
        let words: Vec<_> = words
            .iter()
            .map(|word| String::from_utf8_lossy(word))
            .collect();
        let place = words.get(1)?;
        if place.starts_with("unix:") {
            return None;
        }
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit());
        let end = place.rfind(']').map_or(0, |end| end + 1);
        let (host, port) = match place[end..].rfind(':') {
            Some(at) => (&place[..end + at], &place[end + at + 1..]),
            None if digits(place) => ("", &place[..]),
            None => (&place[..], "80"),
        };
        let has = |word: &str| words[2..].iter().any(|own| own == word);
        Some(Self {
            host: match host {
                "*" | "0.0.0.0" => String::new(),
                host => host.to_ascii_lowercase(),
            },
            port: port.parse().ok()?,
            tls: has("ssl"),
            quic: has("quic"),
            default: has("default_server") || has("default"),
            proxy: has("proxy_protocol"),
        })
    }
    fn plain(&self) -> bool {
        !self.tls && !self.quic
    }
    fn place(&self, port: u16) -> String {
        match &self.host[..] {
            "" => port.to_string(),
            host => format!("{host}:{port}"),
        }
    }
}

/// A directive of a server. One of an included file has the place of the include in it.
#[derive(Clone, Debug)]
struct Own {
    via: Option<(usize, usize)>,
    words: Vec<Vec<u8>>,
    from: usize,
    to: usize,
    /// The name of the first directive inside of its block, with its words.
    first: Vec<Vec<u8>>,
}
impl Own {
    fn is(&self, name: &str) -> bool {
        self.words[0] == name.as_bytes()
    }
    fn word(&self, index: usize) -> std::borrow::Cow<'_, str> {
        String::from_utf8_lossy(self.words.get(index).map_or(&[], Vec::as_slice))
    }
}
/// A server block.
#[derive(Clone, Debug)]
struct Server {
    file: PathBuf,
    /// The path by which it was included.
    shown: PathBuf,
    from: usize,
    to: usize,
    /// What is between its braces.
    start: usize,
    end: usize,
    own: Vec<Own>,
}
impl Server {
    fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Own> {
        self.own.iter().filter(move |own| own.is(name))
    }
    fn names(&self) -> Vec<String> {
        let words = self.all("server_name").flat_map(|own| &own.words[1..]);
        words
            .map(|word| {
                let word = String::from_utf8_lossy(word);
                match word.starts_with('~') {
                    true => word.into_owned(),
                    false => word.to_ascii_lowercase(),
                }
            })
            .collect()
    }
    fn listens(&self) -> Vec<Listen> {
        if self.all("listen").next().is_none() {
            return vec![Listen {
                host: String::new(),
                port: 80,
                tls: false,
                quic: false,
                default: false,
                proxy: false,
            }];
        }
        let all = self.all("listen");
        all.filter_map(|own| Listen::read(&own.words)).collect()
    }
    /// How well its best name fits, the best with the lowest number.
    fn fits(&self, name: &str) -> Option<(u8, usize)> {
        let names = self.names();
        let ranks = names.iter().filter_map(|own| rank(own, name));
        ranks.min()
    }
    fn key(&self) -> Key {
        (self.file.clone(), self.from)
    }
}
/// Which server a block is: its file, and where it begins.
type Key = (PathBuf, usize);

/// How well a name of a server fits: it alone, one with a star in front, one with a star at
/// its end, or a pattern. Of two with stars the longer one counts.
fn rank(own: &str, name: &str) -> Option<(u8, usize)> {
    if let Some(pattern) = own.strip_prefix('~') {
        let folds = Options {
            charset: Charset::default(),
            icase: true,
            whole: false,
        };
        let regex = Regex::with_options(pattern.as_bytes(), folds).ok()?;
        return regex.is_match(name).ok()?.then_some((3, 0));
    }
    let whole = own.strip_prefix('.').unwrap_or(own);
    if own == name || whole == name {
        return Some((0, 0));
    }
    let tail = own.strip_prefix('*').or(own.strip_prefix('.').map(|_| own));
    if let Some(tail) = tail {
        return (name.ends_with(tail) && name.len() > tail.len())
            .then(|| (1, usize::MAX - tail.len()));
    }
    let head = own.strip_suffix('*')?;
    (name.starts_with(head) && name.len() > head.len()).then(|| (2, usize::MAX - head.len()))
}

/// All that the settings say about HTTP.
#[derive(Default)]
struct Http {
    servers: Vec<Server>,
    /// The file with the block, and its closing brace.
    end: Option<(PathBuf, usize)>,
    /// Whether it says how long a name can be.
    sized: bool,
    /// The add_header directives that count for each server without one of its own.
    headers: Vec<Vec<u8>>,
    files: usize,
}
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Main,
    Http,
}

pub struct Nginx {
    main: PathBuf,
    texts: Texts,
    /// Where the authority asks, and where HTTPS goes.
    port: u16,
    tls: u16,
    options: PathBuf,
    http: Http,
}
impl Nginx {
    pub fn open(run: &Run, main: &Path) -> Result<Self, String> {
        let port = |key: &str, usual: u16| {
            let own = run.options.number(key);
            own.and_then(|own| own.try_into().ok()).unwrap_or(usual)
        };
        let mut own = Self {
            main: main.into(),
            texts: Texts::default(),
            port: port("http01_port", 80),
            tls: port("https_port", 443),
            options: run.folders.config.join("options-ssl-nginx.conf"),
            http: Http::default(),
        };
        own.read()?;
        Ok(own)
    }
    /// Look at all of the settings, as they are now.
    fn read(&mut self) -> Result<(), String> {
        let mut http = Http::default();
        self.file(&self.main.clone(), Place::Main, 0, &mut http)?;
        self.http = http;
        Ok(())
    }
    fn parse(&mut self, path: &Path, http: &mut Http) -> Result<(PathBuf, Vec<Directive>), String> {
        http.files += 1;
        if http.files > MOST {
            return Err("the settings include too many files".into());
        }
        let file = self.texts.open(path)?;
        let all = words::read(self.texts.text(&file));
        let all = all.map_err(|why| format!("{}: {why}", path.display()))?;
        Ok((file, all))
    }
    fn file(
        &mut self,
        path: &Path,
        place: Place,
        deep: usize,
        http: &mut Http,
    ) -> Result<(), String> {
        let (file, all) = self.parse(path, http)?;
        self.walk((path, &file), &all, place, deep, http)
    }
    /// The files that an include directive names.
    fn included(&self, own: &Directive, deep: usize) -> Result<Vec<PathBuf>, String> {
        if deep > DEEP {
            return Err("too many files include each other".into());
        }
        let Some(name) = own.words.get(1) else {
            return Ok(Vec::new());
        };
        let name = String::from_utf8_lossy(name);
        let above = self.main.parent().unwrap_or(Path::new("/"));
        let path = above.join(&*name);
        Ok(match name.contains(['*', '?', '[']) {
            true => site::glob(&path),
            false => vec![path],
        })
    }
    fn walk(
        &mut self,
        (shown, file): (&Path, &Path),
        all: &[Directive],
        place: Place,
        deep: usize,
        http: &mut Http,
    ) -> Result<(), String> {
        for own in all {
            match &own.block {
                None if own.is("include") => {
                    for path in self.included(own, deep)? {
                        self.file(&path, place, deep + 1, http)?;
                    }
                }
                None if place == Place::Http => {
                    http.sized |= own.is("server_names_hash_bucket_size");
                    if own.is("add_header") {
                        let text = &self.texts.text(file)[own.from..own.to];
                        http.headers.push(text.to_vec());
                    }
                }
                Some(block) if place == Place::Main && own.is("http") => {
                    http.end = Some((file.into(), block.to));
                    self.walk((shown, file), &block.inner, Place::Http, deep, http)?;
                }
                Some(block) if place == Place::Http && own.is("server") => {
                    let mut server = Server {
                        file: file.into(),
                        shown: shown.into(),
                        from: own.from,
                        to: own.to,
                        start: block.from,
                        end: block.to,
                        own: Vec::new(),
                    };
                    self.inside(&block.inner, None, deep, (http, &mut server))?;
                    http.servers.push(server);
                }
                _ => {}
            }
        }
        Ok(())
    }
    /// The directives of a server, also those of the files that it includes.
    fn inside(
        &mut self,
        all: &[Directive],
        via: Option<(usize, usize)>,
        deep: usize,
        (http, server): (&mut Http, &mut Server),
    ) -> Result<(), String> {
        for own in all {
            if own.is("include") {
                let via = via.or(Some((own.from, own.to)));
                for path in self.included(own, deep)? {
                    let (_, all) = self.parse(&path, http)?;
                    self.inside(&all, via, deep + 1, (http, server))?;
                }
                continue;
            }
            let block = own.block.as_ref();
            server.own.push(Own {
                via,
                words: own.words.clone(),
                from: own.from,
                to: own.to,
                first: block
                    .and_then(|block| block.inner.first())
                    .map(|own| own.words.clone())
                    .unwrap_or_default(),
            });
        }
        Ok(())
    }

    fn at(&self, key: &Key) -> Result<Server, String> {
        let found = self.http.servers.iter().find(|own| own.key() == *key);
        found
            .cloned()
            .ok_or_else(|| "a server block went away".into())
    }
    /// The servers that answer for a name on the ports of this kind. A client gets to the one
    /// whose name fits best among those that listen on the same address.
    fn answering(&self, name: &str, port: impl Fn(&Listen) -> bool) -> (Vec<Key>, Vec<Listen>) {
        let mut hosts: Vec<Listen> = Vec::new();
        for listen in self.http.servers.iter().flat_map(Server::listens) {
            if port(&listen) && !hosts.iter().any(|own| own.host == listen.host) {
                hosts.push(listen);
            }
        }
        // A certificate for all names below one is for each that a server has.
        let names: Vec<String> = match name.strip_prefix('*') {
            None => vec![name.into()],
            Some(tail) => {
                let all = self.http.servers.iter().flat_map(Server::names);
                let all = all.filter(|own| covers(name, own) || own == tail);
                all.collect::<BTreeSet<_>>().into_iter().collect()
            }
        };
        let (mut found, mut without) = (Vec::new(), Vec::new());
        for listen in hosts {
            let here = |own: &&Server| {
                let mut all = own.listens().into_iter();
                all.any(|own| port(&own) && own.host == listen.host)
            };
            let servers: Vec<_> = self.http.servers.iter().filter(here).collect();
            let before = found.len();
            for name in &names {
                let ranks = servers.iter().filter_map(|own| match name.contains('*') {
                    true => own.names().contains(name).then_some(((0, 0), *own)),
                    false => Some((own.fits(name.trim_start_matches('.'))?, *own)),
                });
                if let Some((_, best)) = ranks.min_by_key(|(rank, _)| *rank) {
                    found.push(best.key());
                }
            }
            if found.len() == before {
                without.push(listen);
            }
        }
        // From the end, so that a change leaves the places of those before it.
        found.sort();
        found.dedup();
        found.reverse();
        (found, without)
    }

    /// Put the contents of a file that a server includes in the place of the include, if one of
    /// these directives is in it. Another server can have the same file, and nothing of that one
    /// changes then.
    fn unfold(&mut self, key: &Key, names: &[&str]) -> Result<Server, String> {
        for _ in 0..DEEP {
            let server = self.at(key)?;
            let mut all = server.own.iter();
            let found = all.find(|own| own.via.is_some() && names.iter().any(|name| own.is(name)));
            let Some(via) = found.and_then(|own| own.via) else {
                return Ok(server);
            };
            let mut new = Vec::new();
            let text = self.texts.text(&key.0);
            let one = words::read(&text[via.0..via.1])?;
            let mut paths = Vec::new();
            for own in &one {
                paths.extend(self.included(own, 0)?);
            }
            for path in paths {
                let file = self.texts.open(&path)?;
                self.texts.takes(&key.0, &file);
                new.extend_from_slice(self.texts.text(&file).trim_ascii());
                new.push(b'\n');
            }
            let edit = Edit {
                from: via.0,
                to: via.1,
                new,
            };
            self.texts.edit(&key.0, vec![edit]);
            self.read()?;
        }
        Err("too many files include each other".into())
    }
    /// How the lines of a block begin.
    fn indent(&self, server: &Server) -> String {
        let text = self.texts.text(&server.file);
        let first = server.own.iter().find(|own| own.via.is_none());
        let line = first.map(|own| {
            let before = &text[server.start..own.from];
            let start = before.iter().rposition(|byte| *byte == b'\n');
            start.map(|start| before[start + 1..].to_vec())
        });
        let line = line.flatten().filter(|line| line.trim_ascii().is_empty());
        let line = line.and_then(|line| String::from_utf8(line).ok());
        line.unwrap_or_else(|| "    ".into())
    }
    /// Put lines at the end of a block.
    fn append(&self, server: &Server, lines: &[String]) -> Edit {
        let text = self.texts.text(&server.file);
        let indent = self.indent(server);
        let all = lines.iter().map(|line| format!("{indent}{line}\n"));
        let all: String = all.collect();
        let inside = &text[server.start..server.end];
        let line = inside.iter().rposition(|byte| *byte == b'\n');
        match line.filter(|at| inside[*at..].trim_ascii().is_empty()) {
            Some(at) => Edit::add(server.start + at + 1, all),
            None => Edit::add(server.end, format!("\n{all}")),
        }
    }

    /// Give a server a certificate, and an address for TLS if it has none.
    fn arm(&mut self, key: &Key, files: &Files) -> Result<(), String> {
        let certificates = [
            ("ssl_certificate", &files.whole),
            ("ssl_certificate_key", &files.key),
        ];
        let server = self.unfold(key, &certificates.map(|(name, _)| name))?;
        let text = self.texts.text(&server.file);
        let mut edits = Vec::new();
        let mut lines = Vec::new();
        let listens = server.listens();
        let new = listens.iter().all(Listen::plain);
        if new {
            if server.all("listen").next().is_none() {
                // One alone would take the place of the usual address.
                lines.push(format!("listen 80;{MARK}"));
            }
            let mut hosts: Vec<&Listen> = Vec::new();
            for own in &listens {
                if !hosts.iter().any(|known| known.host == own.host) {
                    hosts.push(own);
                }
            }
            for own in hosts {
                let proxy = if own.proxy { " proxy_protocol" } else { "" };
                lines.push(format!("listen {} ssl{proxy};{MARK}", own.place(self.tls)));
            }
        }
        for (name, path) in certificates {
            let line = format!("{name} {};", word(path)?);
            let mut all = server.all(name);
            match all.next() {
                None => lines.push(format!("{line}{MARK}")),
                Some(own) if text[own.from..own.to] != *line.as_bytes() => {
                    let rest = &text[own.to..];
                    let marked = rest.starts_with(MARK.as_bytes());
                    edits.push(Edit {
                        from: own.from,
                        to: own.to,
                        new: format!("{line}{}", if marked { "" } else { MARK }).into(),
                    });
                }
                Some(_) => {}
            }
            edits.extend(all.map(|own| Edit::cut(text, own.from, own.to)));
        }
        let own = |own: &Own| OWN.iter().any(|name| own.is(name));
        if new && !server.own.iter().any(own) {
            lines.push(format!("include {};{MARK}", word(&self.options)?));
        }
        if !lines.is_empty() {
            edits.push(self.append(&server, &lines));
        }
        self.texts.edit(&server.file, edits);
        if new && !self.texts.has(&self.options) {
            self.texts.write(&self.options.clone(), OPTIONS.into());
        }
        self.read()
    }
    /// Make a server for a name out of the one that takes the requests for unknown names.
    fn copy(&mut self, name: &str) -> Result<(), String> {
        let default = |own: &&Server| own.listens().iter().any(|own| own.default);
        let Some(server) = self.http.servers.iter().find(default).cloned() else {
            return Err(format!(
                "Could not automatically find a matching server block for {name}. Set the \
                 `server_name` directive to use the Nginx installer."
            ));
        };
        let server = self.unfold(&server.key(), &["listen", "server_name"])?;
        let text = &self.texts.text(&server.file);
        let mut edits = Vec::new();
        for own in server.all("server_name") {
            edits.push(Edit::cut(text, own.from, own.to));
        }
        for own in server.all("listen") {
            // Most of its words are for the address, and only one server can have them.
            let keeps = ["ssl", "quic", "http2", "proxy_protocol"];
            let words = own.words[2..]
                .iter()
                .map(|word| String::from_utf8_lossy(word));
            let words = words.filter(|word| keeps.contains(&&**word));
            let words: String = words.map(|word| format!(" {word}")).collect();
            edits.push(Edit {
                from: own.from,
                to: own.to,
                new: format!("listen {}{words};", own.word(1)).into(),
            });
        }
        let name = format!("server_name {name};{MARK}");
        edits.push(self.append(&server, &[name]));
        let mut new = Edit::all(&text[..server.to], edits);
        let copy = new.split_off(server.from);
        let new = [b"\n".to_vec(), copy].concat();
        self.texts
            .edit(&server.file, vec![Edit::add(server.to, new)]);
        self.read()
    }

    /// Whether a server sends everybody who asks for a name to HTTPS already.
    fn sends(&self, server: &Server, name: &str) -> bool {
        let there = |words: &[Vec<u8>]| {
            let is = words.first().is_some_and(|word| word == b"return");
            let to = words.get(2).or(words.get(1));
            is && to.is_some_and(|to| to.starts_with(b"https://"))
        };
        let asks: Vec<Vec<u8>> = condition(name)
            .split(' ')
            .map(|word| word.as_bytes().to_vec())
            .collect();
        server.own.iter().any(|own| {
            there(&own.words) || own.is("if") && own.words[1..] == asks && there(&own.first)
        })
    }
    fn redirect(&mut self, names: &[String]) -> Result<(), String> {
        let port = self.port;
        let mut servers: BTreeMap<Key, Vec<&String>> = BTreeMap::new();
        for name in names {
            for key in self
                .answering(name, |own| own.plain() && own.port == port)
                .0
            {
                servers.entry(key).or_default().push(name);
            }
        }
        for (key, all) in servers.iter().rev() {
            let server = self.at(key)?;
            let open: Vec<_> = all
                .iter()
                .filter(|name| !self.sends(&server, name))
                .collect();
            if open.is_empty() {
                continue;
            }
            let ifs = open.iter().map(|name| {
                let what = condition(name);
                format!("    if {what} {{\n        return 301 https://$host$request_uri;\n    }}{MARK}\n")
            });
            let ifs: String = ifs.collect();
            if server.listens().iter().all(Listen::plain) {
                let text = self.texts.text(&key.0);
                let rest = &text[server.start..];
                let line = rest.iter().position(|byte| !b" \t\r".contains(byte));
                let edit = match line.filter(|at| rest.get(*at) == Some(&b'\n')) {
                    Some(at) => Edit::add(server.start + at + 1, ifs),
                    None => Edit::add(server.start, format!("\n{ifs}")),
                };
                self.texts.edit(&key.0, vec![edit]);
            } else {
                self.split(key, all, &ifs)?;
            }
            self.read()?;
        }
        Ok(())
    }
    /// Give the plain addresses of a server to a new one, which sends everybody on. It goes
    /// behind the old one, so that no other server becomes the first for an address.
    fn split(&mut self, key: &Key, names: &[&String], ifs: &str) -> Result<(), String> {
        let server = self.unfold(key, &["listen", "server_name"])?;
        let text = self.texts.text(&key.0);
        let gone = |own: &&Own| {
            let listen = Listen::read(&own.words);
            listen.is_some_and(|listen| listen.plain() && listen.port == self.port)
        };
        let gone: Vec<&Own> = server.all("listen").filter(gone).collect();
        let mut edits: Vec<_> = gone
            .iter()
            .map(|own| Edit::cut(text, own.from, own.to))
            .collect();
        let whole = |own: &String| {
            let covered = |own: &str| names.iter().any(|name| covers(name, own));
            match own.strip_prefix('.') {
                Some(rest) => covered(rest) && covered(&format!("*.{rest}")),
                None => covered(own),
            }
        };
        let new = if server.names().iter().all(whole) {
            let mut new = format!("\nserver {{\n{ifs}").into_bytes();
            for own in gone.into_iter().chain(server.all("server_name")) {
                new.extend_from_slice(b"    ");
                new.extend_from_slice(&text[own.from..own.to]);
                new.push(b'\n');
            }
            new.extend_from_slice(format!("    return 404;{MARK}\n}}").as_bytes());
            new
        } else {
            // It still answers for the other names, as before.
            let options = self.options.as_os_str().as_encoded_bytes();
            let tls = |own: &&Own| {
                let listen = own.is("listen") && !gone.iter().any(|gone| gone.from == own.from);
                let safe = own.is("add_header") && own.word(1) == "Strict-Transport-Security";
                own.via.is_none() && (listen || safe || own.words[0].starts_with(b"ssl_"))
            };
            let mut cuts: Vec<_> = server
                .own
                .iter()
                .filter(tls)
                .map(|own| Edit::cut(text, own.from, own.to))
                .collect();
            let block = words::read(&text[server.from..server.to])?;
            let inner = block.iter().filter_map(|own| own.block.as_ref());
            let inner = inner.flat_map(|block| block.all("include"));
            for own in inner.filter(|own| own.words.get(1).is_some_and(|word| word == options)) {
                cuts.push(Edit::cut(
                    text,
                    server.from + own.from,
                    server.from + own.to,
                ));
            }
            cuts.push(Edit::add(server.start, format!("\n{ifs}")));
            let mut new = Edit::all(&text[..server.to], cuts);
            [b"\n".to_vec(), new.split_off(server.from)].concat()
        };
        edits.push(Edit::add(server.to, new));
        self.texts.edit(&key.0, edits);
        Ok(())
    }

    /// The servers with TLS that these names have.
    fn armed(&self, names: &[String]) -> BTreeSet<Key> {
        let all = names.iter();
        all.flat_map(|name| self.answering(name, |own| !own.plain()).0)
            .collect()
    }
}
/// What a redirect asks before it sends somebody on.
fn condition(name: &str) -> String {
    match name.strip_prefix("*.") {
        None => format!("($host = {name})"),
        Some(rest) => format!("($host ~ ^[^.]+\\.{}$)", rest.replace('.', "\\.")),
    }
}

impl Site for Nginx {
    fn names(&self) -> Result<Vec<String>, String> {
        let mut names: Vec<String> = Vec::new();
        for own in self.http.servers.iter().flat_map(Server::names) {
            let own = own.strip_prefix('.').unwrap_or(&own);
            let good = own.contains('.') && !own.contains('*');
            match crate::options::domain(own) {
                Ok(name) if good && !names.contains(&name) => names.push(name),
                _ => {}
            }
        }
        Ok(names)
    }

    fn answer(&mut self, wanted: &[Wanted]) -> Result<(), String> {
        let port = self.port;
        let mut servers: BTreeMap<Key, Vec<String>> = BTreeMap::new();
        let mut new = String::new();
        for one in wanted {
            let line = format!(
                "location = /{PATH}/{} {{ default_type text/plain; return 200 {}; }}",
                one.token, one.text
            );
            let (found, without) = self.answering(&one.name, |own| own.plain() && own.port == port);
            for key in &found {
                servers.entry(key.clone()).or_default().push(line.clone());
            }
            if !found.is_empty() && without.is_empty() {
                continue;
            }
            // No server has the name at one of the addresses that the authority can come to.
            new += "server {\n";
            for own in &without {
                let proxy = if own.proxy { " proxy_protocol" } else { "" };
                new += &format!("    listen {}{proxy};\n", own.place(port));
            }
            if without.is_empty() {
                new += &format!("    listen {port};\n");
            }
            new += &format!("    server_name {};\n    {line}\n}}\n", one.name);
        }
        let mut edits: BTreeMap<PathBuf, Vec<Edit>> = BTreeMap::new();
        for (key, lines) in &servers {
            let server = self.at(key)?;
            // Before all that could send the authority to another place.
            let first = format!("\n    rewrite ^(/{PATH}/.*) $1 break;");
            let own = edits.entry(key.0.clone()).or_default();
            own.push(Edit::add(server.start, first));
            own.push(self.append(&server, lines));
        }
        if !new.is_empty() {
            let Some((file, end)) = self.http.end.clone() else {
                return Err("The settings have no http block.".into());
            };
            let long = wanted.iter().any(|one| one.name.len() > 40);
            if long && !self.http.sized {
                new += "server_names_hash_bucket_size 512;\n";
            }
            let own = edits.entry(file).or_default();
            // Last, so that it never becomes the server for unknown names.
            own.push(Edit::add(end, format!("\n{new}")));
        }
        for (file, edits) in edits {
            self.texts.edit(&file, edits);
        }
        Ok(())
    }

    fn deploy(&mut self, name: &str, files: &Files) -> Result<Vec<PathBuf>, String> {
        for _ in 0..2 {
            let port = self.port;
            let mut found = self.answering(name, |own| !own.plain()).0;
            if found.is_empty() {
                found = self
                    .answering(name, |own| own.plain() && own.port == port)
                    .0;
            }
            if found.is_empty() {
                found = self.answering(name, Listen::plain).0;
            }
            let mut placed = Vec::new();
            for key in &found {
                self.arm(key, files)?;
                placed.push(self.at(key)?.shown);
            }
            if !placed.is_empty() {
                placed.sort();
                placed.dedup();
                return Ok(placed);
            }
            self.copy(name)?;
        }
        Err(format!("No server block for {name} could be made."))
    }

    fn enhance(&mut self, names: &[String], extra: Extra, files: &Files) -> Result<(), String> {
        let lines = |name: &str| match (extra, name) {
            (Extra::Hsts, _) => vec![format!(
                "add_header Strict-Transport-Security \"max-age=31536000\" always;{MARK}"
            )],
            (Extra::Staple, chain) => vec![
                format!("ssl_trusted_certificate {chain};{MARK}"),
                format!("ssl_stapling on;{MARK}"),
                format!("ssl_stapling_verify on;{MARK}"),
            ],
            _ => Vec::new(),
        };
        let lines = match extra {
            Extra::Redirect => return self.redirect(names),
            Extra::Steps => return Err(crate::steps::unknown()),
            Extra::Upgrade => {
                return Err(
                    "Upgrade-Insecure-Requests is not supported by the nginx plugin.".into(),
                )
            }
            Extra::Hsts => lines(""),
            Extra::Staple => lines(&word(&files.chain)?),
        };
        let armed = self.armed(names);
        if armed.is_empty() {
            return Err(format!(
                "No server block with TLS has the name {}. Install a certificate first.",
                names.join(" or ")
            ));
        }
        for key in armed.iter().rev() {
            let server = self.at(key)?;
            let headers = server.all("add_header").count();
            let mut lines = lines.clone();
            let there = match extra {
                Extra::Hsts => server.all("add_header").any(|own| {
                    own.word(1)
                        .eq_ignore_ascii_case("Strict-Transport-Security")
                }),
                _ => server.all("ssl_stapling").next().is_some(),
            };
            if there {
                continue;
            }
            if extra == Extra::Hsts && headers == 0 {
                // One of its own turns off those that it had from the block around it.
                let own = self.http.headers.iter();
                lines.extend(own.map(|text| format!("{}{MARK}", String::from_utf8_lossy(text))));
            }
            let edit = self.append(&server, &lines);
            self.texts.edit(&key.0, vec![edit]);
        }
        self.read()
    }

    fn texts(&self) -> &Texts {
        &self.texts
    }
}

#[cfg(test)]
mod tests;
