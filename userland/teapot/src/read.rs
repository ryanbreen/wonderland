//! Read a configuration: its blocks, its included files, and what comes of them at the end.
use crate::{
    cache,
    charset::Table,
    conf::*,
    directives::{
        self,
        proxy::{self, Draft, Wanted},
        Does,
    },
    lex::{End, Source},
    limits::Use,
    listen::{self, Address, Listen, Options, Site},
    log::{self, failure, Files, Format, STDERR},
    names::ServerNames,
    proxy::To,
    refused,
    sessions::{Declared, Memory},
    status::Staplers,
    tls,
    upstream::Group,
    value::{Names, Pattern, Value},
};
use bu_time::Zone;
use std::{
    cell::RefCell,
    ffi::{OsStr, OsString},
    fs, io,
    net::Ipv4Addr,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::DirBuilderExt,
    },
    path::{Path, PathBuf},
    rc::Rc,
};

/// Why a configuration does not hold.
pub enum Fault {
    /// Wrong at the place that the reader is at.
    Here(String),
    /// One whose text has its place, or needs none.
    Placed(Level, String),
}
impl From<String> for Fault {
    fn from(text: String) -> Self {
        Self::Here(text)
    }
}
impl From<&str> for Fault {
    fn from(text: &str) -> Self {
        Self::Here(text.into())
    }
}
pub type Outcome = Result<(), Fault>;
/// What the servers share, whether there are keys, and what authorities say of certificates.
type Furnished = (Memory, bool, Staplers);
/// The same, and the groups of other servers.
type Finished = (Furnished, Vec<Rc<Group>>);

/// What there is to tell once every line of a configuration was read, and none is wrong.
pub const HOLDS: &str = "syntax is ok";

/// What the command line says of the configuration.
pub struct Ways {
    pub path: Vec<u8>,
    pub prefix: Vec<u8>,
    /// The parameter of -g.
    pub directives: Vec<u8>,
    /// The file of the messages that have no error_log.
    pub error_log: Option<Vec<u8>>,
}
impl Ways {
    /// A path of the configuration, which can be relative to its folder, or to the prefix.
    pub fn whole(&self, word: &[u8], is_configuration: bool) -> Vec<u8> {
        if word.starts_with(b"/") {
            return word.into();
        }
        let base = match is_configuration {
            true => match self.path.iter().rposition(|byte| *byte == b'/') {
                Some(end) => &self.path[..=end],
                None => b"",
            },
            false => &self.prefix[..],
        };
        [base, word].concat()
    }
}

pub struct ServerName {
    pub text: Vec<u8>,
    pub pattern: Option<Rc<Pattern>>,
}

pub struct Reader<'a> {
    pub main: Main,
    pub nodes: Vec<Node>,
    pub servers: Vec<Server>,
    /// The names of each server, with their patterns.
    pub server_names: Vec<Vec<ServerName>>,
    pub maps: Vec<Lookup>,
    pub charsets: Vec<Table>,
    pub names: Names,
    pub logs: Files,
    pub formats: Vec<Rc<Format>>,
    pub sites: Vec<Site>,
    /// The memory that the workers share.
    pub zones: Vec<Declared>,
    /// The caches, each with where it is.
    pub caches: Vec<(cache::Plan, String)>,
    pub hostname: Vec<u8>,
    /// The same as the system writes it.
    pub host: Vec<u8>,
    /// The directives without an effect that came, each with its block.
    pub idle: Vec<(usize, &'static str)>,
    /// The pools of threads that directives name, each with its place.
    pub pools: Vec<(Vec<u8>, String)>,
    /// The block that directives go to, and its place.
    pub at: usize,
    pub place: u16,
    pub ways: &'a Ways,
    /// The files that were read, for -T.
    pub dump: Vec<(String, Vec<u8>)>,
    /// The servers that proxy_pass asks for, and the block of some of them.
    pub groups: Vec<Wanted>,
    pub draft: Option<Draft>,
    has_events: bool,
    has_http: bool,
    /// The end of its block, for messages.
    http_end: String,
    depth: usize,
    tell: &'a dyn Fn(Level, &str),
}

/// One statement within a block, whose words the block takes in its own way.
type Take<'b> = &'b mut dyn FnMut(&mut Reader<'_>, &mut Source, &[Vec<u8>], End) -> Outcome;

impl Reader<'_> {
    /// Warn of something at the place that the reader is at.
    pub fn warn(&self, source: &Source, text: &str) {
        (self.tell)(Level::Warn, &(text.to_owned() + &source.place()));
    }
    pub fn said(&mut self) -> &mut Said {
        &mut self.nodes[self.at].said
    }
    pub fn path(&self, word: &[u8], is_configuration: bool) -> Vec<u8> {
        self.ways.whole(word, is_configuration)
    }
    /// The same for one with variables. One that begins with a variable stays as it is.
    pub fn path_value(&mut self, word: &[u8], is_configuration: bool) -> Result<Value, String> {
        let word = match word.starts_with(b"$") {
            true => word.to_vec(),
            false => self.path(word, is_configuration),
        };
        Value::parse(&word, &mut self.names)
    }

    fn read_file(&mut self, path: Vec<u8>, take: Take<'_>) -> Outcome {
        let shown = String::from_utf8_lossy(&path).into_owned();
        let place = Path::new(OsStr::from_bytes(&path));
        let bytes = match fs::File::open(place) {
            Err(error) => return Err(failure("open()", &path, &error).into()),
            Ok(mut file) => {
                let mut bytes = Vec::new();
                if let Err(error) = std::io::Read::read_to_end(&mut file, &mut bytes) {
                    return Err(Fault::Placed(
                        Level::Crit,
                        failure("pread()", &path, &error),
                    ));
                }
                bytes
            }
        };
        if !self.dump.iter().any(|(known, _)| *known == shown) {
            self.dump.push((shown.clone(), bytes.clone()));
        }
        self.read(&mut Source::new(Some(shown), bytes), false, take)
    }
    /// Read to the end of a source, or of a block of it.
    pub fn read(&mut self, source: &mut Source, is_block: bool, take: Take<'_>) -> Outcome {
        loop {
            match self.step(source, is_block, take) {
                Ok(true) => (),
                Ok(false) => return Ok(()),
                Err(Fault::Here(text)) => {
                    return Err(Fault::Placed(Level::Emerg, text + &source.place()))
                }
                Err(placed) => return Err(placed),
            }
        }
    }
    fn step(&mut self, source: &mut Source, is_block: bool, take: Take<'_>) -> Result<bool, Fault> {
        let statement = source.next()?;
        match statement.end {
            End::Close if is_block => return Ok(false),
            End::Close => return Err("unexpected \"}\"".into()),
            End::Over if is_block => return Err(source.early("\"}\"").into()),
            End::Over => return Ok(false),
            End::Open if source.path.is_none() => {
                return Err("block directives are not supported in -g option".into())
            }
            End::Simple | End::Open => (),
        }
        let words = &statement.words;
        if words[0] == b"include" && statement.end == End::Simple {
            if words.len() != 2 {
                return Err(wrong_count("include").into());
            }
            self.include(&words[1], take)?;
        } else {
            take(self, source, words, statement.end)?;
        }
        Ok(true)
    }
    fn include(&mut self, word: &[u8], take: Take<'_>) -> Outcome {
        // A file that includes itself would go on until the memory ends.
        const DEEPEST: usize = 64;
        if self.depth == DEEPEST {
            return Err("too many included files within each other".into());
        }
        let path = self.path(word, true);
        let paths = match path.iter().any(|byte| b"*?[".contains(byte)) {
            true => glob(&path),
            false => vec![path],
        };
        self.depth += 1;
        for path in paths {
            self.read_file(path, take)?;
        }
        self.depth -= 1;
        Ok(())
    }
    /// The directives of a block of settings, or of the top.
    pub fn directives(&mut self, source: &mut Source, is_block: bool) -> Outcome {
        self.read(source, is_block, &mut directive)
    }
    /// Read a block of directives as the block NODE at PLACE.
    pub fn enter(&mut self, source: &mut Source, node: usize, place: u16) -> Outcome {
        let before = (self.at, self.place);
        (self.at, self.place) = (node, place);
        self.directives(source, true)?;
        self.nodes[node].is_place = place & (place::LOCATION | place::SERVER) != 0;
        (self.at, self.place) = before;
        Ok(())
    }

    pub fn events(&mut self, source: &mut Source) -> Outcome {
        if std::mem::replace(&mut self.has_events, true) {
            return Err(duplicate("events").into());
        }
        self.enter(source, 0, place::EVENTS)
    }
    pub fn http(&mut self, source: &mut Source) -> Outcome {
        if std::mem::replace(&mut self.has_http, true) {
            return Err(duplicate("http").into());
        }
        self.enter(source, 0, place::HTTP)?;
        self.http_end = source.place();
        Ok(())
    }
    pub fn server(&mut self, source: &mut Source) -> Outcome {
        let (number, node) = (self.servers.len(), self.nodes.len());
        self.nodes.push(Node::new(Kind::Block, Some(0), number));
        self.servers.push(Server {
            node,
            names: Vec::new(),
            matches: ServerNames::default(),
            place: source.place(),
        });
        self.server_names.push(Vec::new());
        self.enter(source, node, place::SERVER)?;
        if !self.sites.iter().any(|site| site.servers.contains(&number)) {
            let port = if bu_sys::user_ids().1 == 0 { 80 } else { 8000 };
            self.listen(Listen {
                addresses: vec![Address::Net((Ipv4Addr::UNSPECIFIED, port).into())],
                options: Options::default(),
                is_default: false,
                has_tls: false,
                has_h2: false,
                is_quic: false,
                is_proxied: false,
            })?;
        }
        Ok(())
    }
    /// The last server listens here too.
    pub fn listen(&mut self, listen: Listen) -> Outcome {
        let server = self.servers.len() - 1;
        for address in listen.addresses {
            let Some(site) = self
                .sites
                .iter_mut()
                .find(|site| site.address == address && site.is_quic == listen.is_quic)
            else {
                self.sites.push(Site {
                    address,
                    options: listen.options.clone(),
                    servers: vec![server],
                    default: listen.is_default.then_some(server),
                    names: ServerNames::default(),
                    has_tls: listen.has_tls,
                    tls: None,
                    has_h2: listen.has_h2,
                    is_quic: listen.is_quic,
                    is_proxied: listen.is_proxied,
                });
                continue;
            };
            if site.servers.contains(&server) {
                return Err(format!("a duplicate listen {address}").into());
            }
            if listen.options.own {
                if site.options.own && site.options != listen.options {
                    return Err(format!("duplicate listen options for {address}").into());
                }
                site.options = listen.options.clone();
            }
            if listen.is_default && site.default.replace(server).is_some() {
                return Err(format!("a duplicate default server for {address}").into());
            }
            site.servers.push(server);
            site.has_tls |= listen.has_tls;
            site.has_h2 |= listen.has_h2;
            site.is_proxied |= listen.is_proxied;
        }
        Ok(())
    }

    /// Read what TLS needs.
    fn furnish(&mut self, before: Option<&Memory>) -> Result<Furnished, Fault> {
        let named = |server: &Server| tls::Named {
            settings: Rc::clone(&self.nodes[server.node].settings),
            names: server.names.clone(),
            place: server.place.clone(),
        };
        let servers: Vec<_> = self.servers.iter().map(named).collect();
        let is_used = |server: &tls::Named| !server.settings.ssl_certificate.is_empty();
        let has_keys = servers.iter().any(is_used);
        let life = has_keys.then(|| tls::longest(servers.iter().map(|server| &server.settings)));
        let has_early = servers.iter().any(|server| server.settings.ssl_early_data);
        let memory = Memory::new(
            &self.zones,
            self.caches.iter().map(|(plan, _)| plan),
            (life, has_early),
            before,
        );
        let memory = memory.map_err(|text| Fault::Placed(Level::Emerg, text))?;
        // The kinds of servers that speak TLS here, by the block that names them.
        let outward = |node: &Node| {
            let pass = node.pass.as_ref()?;
            let has_tls = pass.protocol.schemes().1.is_some();
            let is_used = has_tls && (pass.is_safe || matches!(pass.to, To::Open(_)));
            is_used.then_some(pass.protocol)
        };
        let has_keys = has_keys
            || self.nodes.iter().any(|node| {
                let settings = outward(node).map(|protocol| node.settings.onward(protocol));
                settings.is_some_and(|settings| settings.ssl_certificate.is_some())
            });
        if has_keys {
            if let Err(error) = tls::guard() {
                let text = format!("prctl(PR_SET_DUMPABLE) failed ({})", log::cause(&error));
                (self.tell)(Level::Warn, &text);
            }
            if self.main.core.take().is_some() {
                let text = "\"worker_rlimit_core\" ignored, the memory has private keys";
                (self.tell)(Level::Warn, text);
            }
        }
        let mut maker = tls::Maker {
            memory: &memory,
            ways: self.ways,
            known: Default::default(),
            callers: Default::default(),
            outward: Default::default(),
            staplers: Staplers::default(),
            tell: self.tell,
        };
        maker.furnish(&mut self.sites, &servers)?;
        for node in &mut self.nodes {
            let Some(protocol) = outward(node) else {
                continue;
            };
            let made = maker.outward(node.settings.onward(protocol), protocol)?;
            // Nothing but the block has the settings of a location yet.
            let settings = Rc::get_mut(&mut node.settings);
            if let Some(settings) = settings.and_then(|own| own.onward_mut(protocol)) {
                settings.tls = Some(made);
            }
        }
        let staplers = maker.staplers;
        Ok((memory, has_keys, staplers))
    }

    fn finish(&mut self, before: Option<&Memory>) -> Result<Finished, Fault> {
        let fail = |text: &str| Err(Fault::Placed(Level::Emerg, text.into()));
        self.settle();
        self.check_referers()?;
        directives::check_charsets(self).map_err(|text| Fault::Placed(Level::Emerg, text))?;
        let groups = self.gather_groups()?;
        if let Some(name) = self.names.unknown() {
            return fail(&format!("unknown \"{name}\" variable"));
        }
        for node in self.nodes.iter().filter(|node| node.is_place) {
            let settings = &node.settings;
            for protocol in Protocol::KEEPING {
                let own = settings.onward(protocol);
                proxy::check_buffers(own, protocol.prefix(), &self.http_end)?;
            }
        }
        let is_made = |name: &Vec<u8>| self.caches.iter().any(|(plan, _)| plan.name == *name);
        let missing = |zone: &&Declared| matches!(zone.kind, Use::Cache(_)) && !is_made(&zone.name);
        if let Some(zone) = self.zones.iter().find(missing) {
            let (name, place) = (crate::log::shown(&zone.name), &self.http_end);
            let own = match zone.kind {
                Use::Cache(protocol) => protocol.prefix(),
                _ => "proxy",
            };
            return fail(&format!(
                "\"{own}_cache\" zone \"{name}\" is unknown{place}"
            ));
        }
        for node in self.nodes.iter().filter(|node| node.is_place) {
            let programs = Protocol::KEEPING
                .into_iter()
                .filter(|own| *own != Protocol::Http);
            for protocol in programs {
                let onward = node.settings.onward(protocol);
                if onward.has_cache() && onward.cache_key.is_none() {
                    let own = protocol.prefix();
                    let text = format!("no \"{own}_cache_key\" for \"{own}_cache\"");
                    (self.tell)(Level::Warn, &(text + &self.http_end));
                }
            }
        }
        self.name_sites();
        let furnished = self.furnish(before)?;
        (self.tell)(Level::Notice, HOLDS);
        if !self.has_events {
            return fail("no \"events\" section in configuration");
        }
        if self.main.user.is_none() && bu_sys::user_ids().1 == 0 {
            self.main.user =
                Some(directives::nobody().map_err(|text| Fault::Placed(Level::Emerg, text))?);
        }
        directives::check_pools(self).map_err(|text| Fault::Placed(Level::Emerg, text))?;
        let opened = self.logs.open(None);
        opened.map_err(|text| Fault::Placed(Level::Emerg, text))?;
        if let Some(zone) = self.zones.iter().find(|zone| zone.size.is_none()) {
            let name = crate::log::shown(&zone.name);
            return fail(&format!("zero size shared memory zone \"{name}\""));
        }
        self.make_folders()?;
        Ok((furnished, groups))
    }
    /// Make the folders for the bodies that are too large for memory. Those that no directive
    /// names are only there where proxying can write to them.
    fn make_folders(&self) -> Outcome {
        let mut done: Vec<Rc<Vec<u8>>> = Vec::new();
        for node in self.nodes.iter() {
            let settings = &node.settings;
            let own = node.pass.as_ref().map(|pass| pass.protocol);
            let keeps_bodies = match own {
                Some(own) => settings.keeps_bodies(own),
                None => settings.dav_methods & crate::dav::methods::PUT != 0,
            };
            let bodies = (&settings.client_body_temp_path, keeps_bodies);
            let answers = Protocol::KEEPING.map(|protocol| {
                let onward = settings.onward(protocol);
                let is_used = own == Some(protocol) && onward.keeps_answers();
                (&onward.temp_path, is_used)
            });
            for (Folder(path, is_asked), is_used) in [bodies].into_iter().chain(answers) {
                if done.contains(path) || !is_asked && !is_used {
                    continue;
                }
                done.push(Rc::clone(path));
                self.make_folder(path)?;
            }
        }
        self.caches
            .iter()
            .try_for_each(|(plan, _)| self.make_folder(&plan.path))
    }
    fn make_folder(&self, path: &[u8]) -> Outcome {
        let place = Path::new(OsStr::from_bytes(path));
        let made = fs::DirBuilder::new().mode(0o700).create(place);
        let result = made.and_then(|()| match &self.main.user {
            Some(user) => std::os::unix::fs::chown(place, Some(user.uid), Some(user.gid)),
            None => Ok(()),
        });
        match result {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                let text = failure("mkdir()", path, &error);
                Err(Fault::Placed(Level::Emerg, text))
            }
            _ => Ok(()),
        }
    }
    /// Give each block what it takes from the one around it.
    fn settle(&mut self) {
        let error_log = self.main.error_log.clone().unwrap_or_else(|| {
            let file = match &self.ways.error_log {
                Some(path) if path != b"stderr" => self.logs.add(path),
                _ => STDERR,
            };
            Rc::new(vec![(file, Level::Error)])
        });
        self.main.error_log = Some(error_log.clone());
        let mut access_log = None;
        for number in 0..self.nodes.len() {
            let node = &self.nodes[number];
            let mut said = match node.outer {
                Some(outer) => node.said.under(&self.nodes[outer].said),
                None => node.said.clone(),
            };
            if node.outer.is_none() {
                said.error_log.get_or_insert_with(|| error_log.clone());
                said.root.get_or_insert_with(|| Root {
                    value: Value::text(&[&self.ways.prefix[..], b"html"].concat()),
                    strip: Strip::Nothing,
                });
            }
            let mut settings = said.clone();
            // Only what a request can reach writes to the log that needs no directive.
            if settings.access_log.is_none() && number != 0 {
                let log = access_log.get_or_insert_with(|| {
                    Rc::new(vec![AccessLog {
                        file: LogTarget::File(self.logs.add(crate::ACCESS_LOG.as_bytes())),
                        format: self.formats[0].clone(),
                        only: None,
                    }])
                });
                settings.access_log = Some(log.clone());
            }
            // An if block and limit_except go where their location goes.
            let node = &self.nodes[number];
            let around = node.outer.filter(|_| matches!(node.kind, Kind::Block));
            let pass = around.and_then(|outer| self.nodes[outer].pass.clone());
            let maker = around.and_then(|outer| self.nodes[outer].maker);
            let node = &mut self.nodes[number];
            node.maker = node.maker.or(maker.filter(|_| node.pass.is_none()));
            node.pass = node.pass.take().or(pass);
            node.said = said;
            node.settings = Rc::new(settings.settle());
            node.prefixes
                .sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        }
    }
    fn name_sites(&mut self) {
        for site in &mut self.sites {
            for &server in &site.servers {
                // A server without a name is there for requests without one.
                let nameless = [ServerName {
                    text: Vec::new(),
                    pattern: None,
                }];
                let names = match &self.server_names[server][..] {
                    [] => &nameless,
                    names => names,
                };
                for name in names {
                    let is_new = match &name.pattern {
                        Some(pattern) => {
                            site.names.add_pattern(pattern.clone(), server);
                            true
                        }
                        None => site.names.add(&name.text, server),
                    };
                    if !is_new {
                        let text = format!(
                            "conflicting server name \"{}\" on {}, ignored",
                            String::from_utf8_lossy(&name.text),
                            site.address
                        );
                        (self.tell)(Level::Warn, &text);
                    }
                }
            }
        }
        for (server, names) in self.servers.iter_mut().zip(&self.server_names) {
            // The name of a server for a whole domain is the domain.
            let plain = |name: &ServerName| match name.pattern {
                Some(_) => name.text.clone(),
                None => name.text.strip_prefix(b".").unwrap_or(&name.text).to_vec(),
            };
            server.names = names.iter().map(plain).collect();
            for name in names {
                match &name.pattern {
                    Some(pattern) => server.matches.add_pattern(pattern.clone(), ()),
                    None => drop(server.matches.add(&name.text, ())),
                }
            }
        }
    }
}

pub fn duplicate(name: &str) -> String {
    format!("\"{name}\" directive is duplicate")
}
pub fn wrong_count(name: &str) -> String {
    format!("invalid number of arguments in \"{name}\" directive")
}
pub fn invalid(name: &str) -> String {
    format!("\"{name}\" directive invalid value")
}

/// Carry out one directive of a block of settings.
fn directive(reader: &mut Reader<'_>, source: &mut Source, words: &[Vec<u8>], end: End) -> Outcome {
    let name = String::from_utf8_lossy(&words[0]).into_owned();
    if directives::named(&name).next().is_none() {
        return Err(match refused::DIRECTIVES.binary_search(&&*name) {
            Ok(_) => format!("\"{name}\" directive is not supported"),
            Err(_) => format!("unknown directive \"{name}\""),
        }
        .into());
    }
    // The same name can mean something else in another place.
    let is_here = |(known, _): &(&directives::Directive, _)| known.places & reader.place != 0;
    let Some((first, protocol)) = directives::named(&name).find(is_here) else {
        return Err(format!("\"{name}\" directive is not allowed here").into());
    };
    let is_block = matches!(first.does, Does::Block(_));
    if is_block && end != End::Open {
        return Err(format!("directive \"{name}\" has no opening \"{{\"").into());
    }
    if !is_block && end == End::Open {
        return Err(format!("directive \"{name}\" is not terminated by \";\"").into());
    }
    let words = &words[1..];
    if !(first.least..=first.most).contains(&words.len()) {
        return Err(wrong_count(&name).into());
    }
    let of = directives::Of {
        name: &name,
        protocol,
    };
    first.carry_out(reader, source, words, &of)
}

/// The paths that a pattern with *, ?, and [] matches, sorted as sort(1) has them.
fn glob(pattern: &[u8]) -> Vec<Vec<u8>> {
    let is_absolute = pattern.starts_with(b"/");
    let mut found = vec![PathBuf::from(if is_absolute { "/" } else { "" })];
    let parts = pattern
        .split(|byte| *byte == b'/')
        .filter(|part| !part.is_empty());
    for part in parts {
        let is_plain = !part.iter().any(|byte| b"*?[".contains(byte));
        let mut next = Vec::new();
        for folder in found {
            if is_plain {
                next.push(folder.join(OsStr::from_bytes(part)));
                continue;
            }
            let here = folder.as_os_str().is_empty();
            let entries = fs::read_dir(if here { Path::new(".") } else { &folder });
            let entries = entries.into_iter().flatten().flatten();
            for name in entries.map(|entry| entry.file_name()) {
                let is_hidden = name.as_bytes().starts_with(b".") && !part.starts_with(b".");
                if !is_hidden && fits(part, name.as_bytes()) {
                    next.push(folder.join(name));
                }
            }
        }
        found = next;
    }
    found.retain(|path| path.symlink_metadata().is_ok());
    found.sort();
    found
        .into_iter()
        .map(|path| OsString::from(path).into_vec())
        .collect()
}
/// Whether a name fits a pattern of glob(7).
fn fits(pattern: &[u8], name: &[u8]) -> bool {
    match pattern.split_first() {
        None => name.is_empty(),
        Some((b'*', rest)) => (0..=name.len()).any(|skip| fits(rest, &name[skip..])),
        Some((b'?', rest)) => !name.is_empty() && fits(rest, &name[1..]),
        Some((b'[', rest)) if rest.iter().skip(1).any(|byte| *byte == b']') => {
            let Some((&byte, after)) = name.split_first() else {
                return false;
            };
            let end = rest
                .iter()
                .skip(1)
                .position(|byte| *byte == b']')
                .unwrap_or(0)
                + 1;
            let (set, rest) = (&rest[..end], &rest[end + 1..]);
            let (is_not, set) = match set.split_first() {
                Some((b'!' | b'^', set)) => (true, set),
                _ => (false, set),
            };
            let mut set = set;
            let mut is_in = false;
            while let Some((&first, after)) = set.split_first() {
                set = after;
                let last = match set {
                    [b'-', last, after @ ..] => {
                        set = after;
                        *last
                    }
                    _ => first,
                };
                is_in |= (first..=last).contains(&byte);
            }
            is_in != is_not && fits(rest, after)
        }
        Some((b'\\', [byte, rest @ ..])) => name.first() == Some(byte) && fits(rest, &name[1..]),
        Some((byte, rest)) => name.first() == Some(byte) && fits(rest, &name[1..]),
    }
}

/// Read a configuration. What it says goes to TELL, where HOLDS stands for the first of the two
/// lines of -t. The files that were read come back too, for -T. BEFORE is what the servers
/// shared until now.
pub fn configuration(
    ways: &Ways,
    zone: Zone,
    before: Option<&Memory>,
    tell: &dyn Fn(Level, &str),
) -> Result<(Config, Vec<(String, Vec<u8>)>), Fault> {
    let mut names = Names::default();
    let combined = Rc::new(log::Format::combined(&mut names));
    let hostname = bu_sys::system_fields()
        .map(|[_, name, ..]| name.into_vec())
        .unwrap_or_default();
    let mut reader = Reader {
        main: Main::default(),
        nodes: vec![Node::new(Kind::Block, None, 0)],
        servers: Vec::new(),
        server_names: Vec::new(),
        maps: Vec::new(),
        charsets: Vec::new(),
        names,
        logs: Files::default(),
        formats: vec![combined],
        sites: Vec::new(),
        zones: Vec::new(),
        caches: Vec::new(),
        hostname: hostname.to_ascii_lowercase(),
        host: hostname.clone(),
        idle: Vec::new(),
        pools: Vec::new(),
        at: 0,
        place: place::MAIN,
        ways,
        dump: Vec::new(),
        groups: Vec::new(),
        draft: None,
        has_events: false,
        has_http: false,
        http_end: String::new(),
        depth: 0,
        tell,
    };
    reader.directives(&mut Source::new(None, ways.directives.clone()), false)?;
    let read = reader.read_file(ways.path.clone(), &mut directive);
    // There is no line to name yet if the file itself could not be read.
    read.map_err(|fault| match fault {
        Fault::Here(text) => Fault::Placed(Level::Emerg, text),
        placed => placed,
    })?;
    let ((memory, has_keys, staplers), groups) = reader.finish(before)?;
    let config = Config {
        main: reader.main,
        nodes: reader.nodes,
        servers: reader.servers,
        maps: reader.maps,
        charsets: Rc::new(reader.charsets),
        stands: reader.names.stands(),
        names: reader.names,
        listeners: listen::gather(reader.sites),
        groups,
        memory,
        staplers,
        has_keys,
        pid: RefCell::default(),
        logs: reader.logs,
        prefix: ways.prefix.clone(),
        zone,
        hostname,
    };
    Ok((config, reader.dump))
}
