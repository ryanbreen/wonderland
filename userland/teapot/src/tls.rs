//! What the configuration says of TLS: certificates, keys, and who gets which.
use crate::{
    callers::{self, Demand, Detail},
    commands::Tuned,
    conf::{Config, Level, Onward, Protocol, Settings, Upgrade, World},
    listen,
    log::{cause, report, Clock},
    names::Match,
    outward::{self, Named as Secret, Outward, Own, Trusted},
    serve::{as_path, Exchange, Link},
    sessions::{First, Given, Kept, Memory},
    status::{Checks, Names, Responder, Stapler, Staplers},
};
use bu_http3::server::PLAIN;
use bu_tls::{
    names,
    server::{self, Agreed, Asks, Early, Keys, Sessions, Staple, TicketKey},
    Authorities, Identity, IdentityError, Inquiry, Revocations, Version,
};
use std::{
    cell::Cell,
    collections::HashMap,
    fs, io,
    rc::Rc,
    time::{Duration, Instant},
};

pub use crate::read::Fault;

/// What ssl_session_cache says.
#[derive(Clone, PartialEq)]
pub enum Cache {
    /// No session has a number that the client could come back with.
    Off,
    /// It has one, but nothing keeps it.
    None,
    /// One of the server's own, with this many bytes.
    Own(usize),
    /// The zone with this name.
    Zone(Vec<u8>),
}

/// What a server says of TLS.
struct Secure {
    /// Nothing where it has no certificate.
    site: Option<server::Site>,
    files: Option<Rc<Files>>,
    rejects: bool,
    versions: Vec<Version>,
    groups: Vec<u16>,
    has_h2: bool,
    /// The protocols over QUIC.
    has_h3: bool,
    has_plain: bool,
}

/// Who answers at an address with TLS.
pub struct Table {
    default: Option<Rc<server::Site>>,
    /// Those of all servers there, by their numbers. One with nothing takes no client.
    sites: HashMap<usize, Option<Rc<server::Site>>>,
    /// The certificates of those that read them for each client.
    files: HashMap<usize, Rc<Files>>,
    /// How those that ask responders about their clients do so.
    checks: HashMap<usize, Rc<Checks>>,
}
/// A certificate and its key of a server.
enum Pair {
    Read(Rc<Identity>, Option<Rc<Staple>>),
    /// One whose files have variables in their names, and are read for each client.
    Named([Secret; 2]),
}
/// All of a server that has one with variables, and the file with the passwords.
struct Files {
    pairs: Vec<Pair>,
    passwords: Option<Vec<u8>>,
}
/// The servers at an address, for a client that names one.
pub struct Choice<'a> {
    pub site: &'a listen::Site,
    pub config: &'a Rc<Config>,
    pub clock: &'a Rc<Clock>,
    pub link: &'a Rc<Link>,
}
impl Choice<'_> {
    /// Read the certificates of a server for a client that sent this much of its handshake.
    fn read(
        &self,
        server: usize,
        files: &Files,
        agreed: &Agreed,
    ) -> Result<Vec<(Rc<Identity>, Option<Rc<Staple>>)>, Fault> {
        // No host has such a name, and it, or a part of it, could lead to another folder.
        let name = agreed.name.as_deref();
        if name.is_some_and(|name| !is_host(name)) {
            return fail("invalid server name for a certificate".into());
        }
        let link = Rc::new(Link {
            agreed: agreed.clone().into(),
            ..Link::clone(self.link)
        });
        let (config, clock) = (Rc::clone(self.config), Rc::clone(self.clock));
        let mut x = Exchange::new(config, clock, link, Rc::default(), server);
        if let Some((name, found)) = name.and_then(|name| Some((name, self.find(name)?))) {
            if let Some((pattern, groups)) = found.by {
                // As the variables of a request have it.
                x.matched(pattern, name.to_ascii_lowercase(), groups);
            }
        }
        let read = |pair: &Pair| match pair {
            Pair::Read(own, staple) => Ok((Rc::clone(own), staple.clone())),
            Pair::Named([certificate, key]) => {
                let paths = [certificate, key].map(|own| own.found(&mut x));
                let own = identity(&paths, files.passwords.as_deref())?;
                Ok((Rc::new(own), None))
            }
        };
        files.pairs.iter().map(read).collect()
    }
    pub fn find(&self, name: &[u8]) -> Option<Match<'_, usize>> {
        let small = name.strip_suffix(b".").unwrap_or(name).to_ascii_lowercase();
        self.site.names.find(&small, name)
    }
    /// The server with this name.
    pub fn server(&self, name: Option<&[u8]>) -> usize {
        match name.and_then(|name| self.find(name)) {
            Some(Match { value, .. }) => *value,
            None => self.site.default_server(),
        }
    }
    /// What the handshake of a client with another listener is for a server here, whose own word
    /// counts on its certificate. A listener without TLS has no authorities to go by. The error is
    /// for a server that takes no handshakes at all.
    pub fn take_over(&self, server: usize, agreed: &Agreed) -> Result<Agreed, &'static str> {
        let table = self.site.tls.as_ref();
        let site = table.and_then(|own| own.sites.get(&server));
        if matches!(site, Some(None)) {
            return Err("the server takes no handshake");
        }
        let mut own = agreed.clone();
        if self.config.settings(server).ssl_verify_client != Demand::Off {
            let site = site.and_then(Option::as_ref);
            let caller = own.caller.take().zip(site);
            let caller = caller.and_then(|(caller, site)| site.judge_again(&caller));
            own.caller = caller.map(Rc::new);
        }
        Ok(own)
    }
    /// Whether a server here takes this version. All of them have the same ones from TLS 1.2 on, but
    /// an older one is only for those that name it. A listener without TLS has no word in that.
    pub fn takes_version(&self, server: usize, version: Version) -> bool {
        let Some(table) = self.site.tls.as_ref().filter(|_| version < Version::Tls12) else {
            return true;
        };
        let site = table.sites.get(&server).unwrap_or(&table.default);
        site.as_ref()
            .is_some_and(|site| site.versions.contains(&version))
    }
    /// How a server asks about its clients, if it does.
    pub fn checks(&self, server: usize) -> Option<&Rc<Checks>> {
        self.site.tls.as_ref()?.checks.get(&server)
    }
}
impl server::Sites for Choice<'_> {
    fn site(&self, name: Option<&[u8]>) -> Option<Rc<server::Site>> {
        let table = self.site.tls.as_ref()?;
        match table.sites.get(&self.server(name)) {
            Some(site) => site.clone(),
            None => table.default.clone(),
        }
    }
    fn with_identities(
        &self,
        site: &Rc<server::Site>,
        agreed: &Agreed,
    ) -> Option<Rc<server::Site>> {
        let server = self.server(agreed.name.as_deref());
        let Some(files) = self.site.tls.as_ref()?.files.get(&server) else {
            return Some(Rc::clone(site));
        };
        match self.read(server, files, agreed) {
            Ok(own) => Some(Rc::new(site.with(own))),
            Err(Fault::Here(text) | Fault::Placed(_, text)) => {
                let settings = self.config.settings(server);
                let logs = &self.link.logs(&settings.error_log);
                let text = format!("{text} while SSL handshaking{}", self.link.whom());
                let number = Some(self.link.number);
                let own = &self.config.logs;
                report(own, self.clock, logs, Level::Error, number, &text);
                None
            }
        }
    }
}

/// A server of the configuration, by its settings, its names, and the place of its block.
pub struct Named {
    pub settings: Rc<Settings>,
    pub names: Vec<Vec<u8>>,
    pub place: String,
}

/// Where the servers of a configuration get their parts from.
pub struct Maker<'a> {
    pub memory: &'a Memory,
    /// The block that the servers are in.
    pub world: World,

    /// The certificates that were read, by the paths of both files.
    pub known: HashMap<[Vec<u8>; 2], Rc<Identity>>,
    pub callers: callers::Made,
    /// What the locations say of the servers behind this one, by all that it depends on.
    pub outward: HashMap<Vec<Vec<u8>>, Rc<Outward>>,
    pub staplers: Staplers,
    pub tell: &'a dyn Fn(Level, &str),
}
pub fn fail<T>(text: String) -> Result<T, Fault> {
    Err(Fault::Placed(Level::Emerg, text))
}
pub fn text(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    String::from_utf8_lossy(bytes)
}
/// Whether this is no file, but what would be in one.
pub fn is_data(word: &[u8]) -> bool {
    word.starts_with(b"data:")
}
/// The name of a file for a message. Data can have a key in them, also where they are behind a folder
/// by mistake, or came from a variable without a word of what they are.
fn name_of(path: &[u8]) -> std::borrow::Cow<'_, str> {
    let secret = [&b"data:"[..], b"-----BEGIN"]
        .iter()
        .filter_map(|mark| path.windows(mark.len()).position(|part| part == *mark))
        .min();
    match secret {
        Some(at) => format!("{}data:...", text(&path[..at])).into(),
        None => text(path),
    }
}
/// Whether a name can be that of a host, as far as folders go: it has no slash and no empty label.
fn is_host(name: &[u8]) -> bool {
    let name = name.strip_suffix(b".").unwrap_or(name);
    !name.contains(&b'/') && !name.split(|byte| *byte == b'.').any(<[u8]>::is_empty)
}
fn read(what: &str, path: &[u8]) -> Result<Vec<u8>, Fault> {
    if is_data(path) {
        return Ok(path[5..].to_vec());
    }
    fs::read(as_path(path)).or_else(|error| {
        let shown = name_of(path);
        fail(format!(
            "cannot load {what} \"{shown}\": open() failed ({})",
            cause(&error)
        ))
    })
}

/// Read a certificate and its key. No message has anything of what is in the key.
pub fn identity(paths: &[Vec<u8>; 2], passwords_file: Option<&[u8]>) -> Result<Identity, Fault> {
    let [certificate, key] = paths;
    let chain = read("certificate", certificate)?;
    let mut secret = read("certificate key", key)?;
    let mut passwords = Vec::new();
    if let Some(path) = passwords_file {
        passwords = read("passwords", path)?;
    }
    // Each line has one, and the first that fits counts. An editor may end lines with a
    // carriage return too.
    let mut lines = passwords
        .split_inclusive(|byte| *byte == b'\n')
        .map(|line| line.strip_suffix(b"\n").unwrap_or(line))
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let (name, key) = (name_of(certificate), name_of(key));
    let own = loop {
        let line = lines.next();
        let mut is_locked = false;
        let own = Identity::open(&chain, &secret, &mut || {
            is_locked = true;
            line.map(<[u8]>::to_vec)
        });
        match own {
            Err(IdentityError::Key) if is_locked => (),
            own => break own,
        }
    };
    bu_sys::wipe(&mut secret);
    let own = own.or_else(|why| match why {
        IdentityError::Certificate => fail(format!(
            "cannot load certificate \"{name}\": it has no usable certificate"
        )),
        IdentityError::Key => fail(format!(
            "cannot load certificate key \"{key}\": it has no usable private key"
        )),
        IdentityError::Encrypted => fail(format!(
            "cannot load certificate key \"{key}\": it needs a password, and no line of a \
             password file fits"
        )),
        IdentityError::Mismatch => fail(format!(
            "cannot load certificate key \"{key}\": it does not belong to the certificate \
             \"{name}\""
        )),
    });
    bu_sys::wipe(&mut passwords);
    let own = own?;
    if own.weak() {
        return fail(format!(
            "cannot load certificate \"{name}\": its key is too small"
        ));
    }
    Ok(own)
}

impl Maker<'_> {
    fn identity(
        &mut self,
        paths: [Vec<u8>; 2],
        passwords: Option<&[u8]>,
    ) -> Result<Rc<Identity>, Fault> {
        if let Some(own) = self.known.get(&paths) {
            return Ok(Rc::clone(own));
        }
        let own = Rc::new(identity(&paths, passwords)?);
        self.known.insert(paths, Rc::clone(&own));
        Ok(own)
    }
    /// What every client may have about the certificate of a file: the answer of a file for the
    /// first one, or what its responder says.
    fn staple(
        &mut self,
        settings: &Settings,
        (path, own): (&[u8], &Identity),
        is_first: bool,
    ) -> Result<Option<Rc<Staple>>, Fault> {
        if !settings.ssl_stapling {
            return Ok(None);
        }
        if let Some(path) = &settings.ssl_stapling_file {
            if !is_first {
                return Ok(None);
            }
            let file = read("OCSP response", path)?;
            return match bu_cipher::der::Der::sequence(&file) {
                Some(_) => Ok(Some(Rc::new(Staple::fixed(file)))),
                None => fail(format!(
                    "cannot load OCSP response \"{}\": it is none",
                    name_of(path)
                )),
            };
        }
        let others = match &settings.ssl_trusted_certificate {
            Some(path) => Authorities::read(&authorities("trusted certificates", path)?),
            None => None,
        };
        let shown = name_of(path);
        let made = match own.inquiry(others.as_ref()) {
            Some(inquiry) => self.stapler(settings, path, inquiry),
            None => Err(format!(
                "issuer certificate not found for certificate \"{shown}\""
            )),
        };
        match made {
            Ok(staple) => Ok(Some(staple)),
            Err(why) => {
                (self.tell)(Level::Warn, &format!("\"ssl_stapling\" ignored, {why}"));
                Ok(None)
            }
        }
    }
    /// The answer of a responder. Servers that ask the same share it.
    fn stapler(
        &mut self,
        settings: &Settings,
        path: &[u8],
        inquiry: Inquiry,
    ) -> Result<Rc<Staple>, String> {
        let shown = name_of(path);
        let url = settings.ssl_stapling_responder.as_deref();
        let Some(url) = url.or_else(|| inquiry.responder()) else {
            return Err(format!(
                "no OCSP responder URL in the certificate \"{shown}\""
            ));
        };
        let url = url.to_vec();
        let names = names_of(settings);
        let is_same = |known: &&Rc<Stapler>| {
            let resolvers = [&known.names, &names].map(|own| own.resolver.as_ref().map(Rc::as_ptr));
            known.inquiry == inquiry
                && known.url == url
                && known.is_checked == settings.ssl_stapling_verify
                && resolvers[0] == resolvers[1]
        };
        if let Some(known) = self.staplers.all.iter().find(is_same) {
            return Ok(Rc::clone(&known.staple));
        }
        let responder = Responder::new(&url, true)
            .map_err(|text| format!("{text} in the certificate \"{shown}\""))?;
        let staple = Rc::new(Staple::new(Rc::clone(&self.staplers.bell)));
        self.staplers.all.push(Rc::new(Stapler {
            staple: Rc::clone(&staple),
            inquiry,
            url,
            is_checked: settings.ssl_stapling_verify,
            responder: Rc::new(responder),
            names,
            path: shown.as_bytes().to_vec(),
            next: Cell::new(Some(Instant::now())),
        }));
        Ok(staple)
    }
    /// How a server asks about its clients, if it does.
    fn checks(&self, settings: &Settings) -> Result<Option<Rc<Checks>>, Fault> {
        if settings.ssl_ocsp == Asks::None || settings.ssl_verify_client == Demand::Off {
            return Ok(None);
        }
        let responder = match &settings.ssl_ocsp_responder {
            None => None,
            Some(url) => match Responder::new(url, true) {
                Ok(own) => Some(Rc::new(own)),
                Err(text) => return fail(format!("{text} in \"ssl_ocsp_responder\"")),
            },
        };
        let cache = settings.ssl_ocsp_cache.as_ref();
        Ok(Some(Rc::new(Checks {
            responder,
            names: names_of(settings),
            cache: cache.map(|name| self.zone(name)).transpose()?,
        })))
    }
    fn zone(&self, name: &[u8]) -> Result<Rc<Kept>, Fault> {
        let zone = self.memory.zones.iter().find(|zone| zone.0 == name);
        match zone {
            Some((.., zone)) => Ok(Rc::clone(zone)),
            None => fail(format!("unknown shared memory zone \"{}\"", text(name))),
        }
    }
    /// The parts that the settings of a server name, if they are about TLS at all.
    fn secure(&mut self, settings: &Settings, is_used: bool) -> Result<Secure, Fault> {
        let curves = &settings.ssl_ecdh_curve;
        let groups = names::groups(match &curves[..] {
            b"auto" => b"DEFAULT",
            list => list,
        });
        let Some((groups, _)) = groups else {
            let list = text(curves);
            return fail(format!(
                "SSL_CTX_set1_curves_list(\"{list}\") failed (no such curve)"
            ));
        };
        let tuned = Tuned::new(&settings.ssl_conf_command, &settings.ssl_protocols, true)?;
        let named = names::older_suites(&settings.ssl_ciphers);
        let level = named.as_ref().map_or(2, |(_, level)| *level);
        let mut secure = Secure {
            site: None,
            files: None,
            rejects: settings.ssl_reject_handshake,
            versions: tuned.versions(level),
            groups: tuned.groups.unwrap_or(groups),
            has_h2: settings.http2,
            has_h3: settings.http3,
            has_plain: settings.http3_hq,
        };
        let (certificates, keys) = (&settings.ssl_certificate, &settings.ssl_certificate_key);
        if certificates.is_empty() || !is_used {
            return Ok(secure);
        }
        if keys.len() < certificates.len() {
            let last = certificates
                .last()
                .map_or_else(Default::default, |own| name_of(&own.word));
            return fail(format!(
                "no \"ssl_certificate_key\" is defined for certificate \"{last}\""
            ));
        }
        let mut pairs = Vec::new();
        for (certificate, key) in certificates.iter().zip(keys.iter()) {
            let (Some(path), Some(secret)) = (certificate.value.plain(), key.value.plain()) else {
                pairs.push(Pair::Named([certificate.clone(), key.clone()]));
                continue;
            };
            let paths = [path, secret].map(<[u8]>::to_vec);
            let own = self.identity(paths, settings.ssl_password_file.as_deref())?;
            let staple = self.staple(settings, (path, &own), pairs.is_empty())?;
            pairs.push(Pair::Read(own, staple));
        }
        let known = |pair: &Pair| match pair {
            Pair::Read(own, staple) => Some((Rc::clone(own), staple.clone())),
            Pair::Named(_) => None,
        };
        let identities = match pairs.iter().map(known).collect::<Option<Vec<_>>>() {
            Some(all) => all,
            None => {
                let passwords = settings.ssl_password_file.clone();
                secure.files = Some(Rc::new(Files { pairs, passwords }));
                Vec::new()
            }
        };
        let mut site = server::Site::new(identities);
        let list = &settings.ssl_ciphers;
        let Some((suites, _)) = named else {
            let list = text(list);
            return fail(format!(
                "SSL_CTX_set_cipher_list(\"{list}\") failed (no cipher match)"
            ));
        };
        let modern = tuned.modern.unwrap_or_else(|| names::usual(Version::Tls13));
        let older = tuned.older.map_or(suites, |(suites, _)| suites);
        site.suites = [modern, older].concat();
        // Its files have to be right even if no address with TLS has this server.
        self.callers.find(settings)?;
        let prefers_own = settings.ssl_prefer_server_ciphers;
        site.prefers_own = tuned.prefers_own.unwrap_or(prefers_own);
        site.yields = tuned.yields;
        site.count = tuned.count.unwrap_or(site.count);
        site.client_schemes = tuned.client_schemes.unwrap_or(tuned.schemes.clone());
        site.schemes = tuned.schemes;
        for path in settings.ssl_dhparam.iter().chain(&tuned.field) {
            let field = server::field(&read("DH parameters", path)?);
            if field.is_none() {
                return fail(format!(
                    "cannot load DH parameters \"{}\": it has none with 2048 bits or more",
                    text(path)
                ));
            }
            site.field = field;
        }
        site.protocols = match self.world {
            World::Http => [&b"http/1.1"[..], b"http/1.0", b"http/0.9"]
                .map(<[u8]>::to_vec)
                .into(),
            World::Stream => settings.stream.ssl_alpn.to_vec(),
            World::Mail => Vec::new(),
        };
        site.life = settings.ssl_session_timeout;
        site.has_numbers = settings.ssl_session_cache != Cache::Off;
        site.sessions = self.sessions(&settings.ssl_session_cache)?;
        site.tickets = match tuned.tickets.unwrap_or(settings.ssl_session_tickets) {
            true => self.tickets(&settings.ssl_session_ticket_key)?,
            false => None,
        };
        secure.site = Some(site);
        Ok(secure)
    }
    /// What a location says of TLS to the servers behind it.
    pub fn outward(&mut self, settings: &Onward, protocol: Protocol) -> Result<Rc<Outward>, Fault> {
        let key = outward::key(settings, protocol);
        if let Some(own) = self.outward.get(&key) {
            return Ok(Rc::clone(own));
        }
        let list = &settings.ssl_ciphers;
        let Some((suites, level)) = outward::suites(list) else {
            let list = text(list);
            return fail(format!(
                "SSL_CTX_set_cipher_list(\"{list}\") failed (no cipher match)"
            ));
        };
        let own = match (&settings.ssl_certificate, &settings.ssl_certificate_key) {
            (None, _) => Own::None,
            (Some(certificate), None) => {
                return fail(format!(
                    "no \"{}_ssl_certificate_key\" is defined for certificate \"{}\"",
                    protocol.prefix(),
                    name_of(&certificate.word)
                ))
            }
            (Some(certificate), Some(key)) => {
                let passwords = settings.ssl_password_file.as_deref();
                match (certificate.value.plain(), key.value.plain()) {
                    (Some(certificate), Some(key)) => {
                        let paths = [certificate, key].map(<[u8]>::to_vec);
                        Own::Read(self.identity(paths, passwords)?)
                    }
                    _ => Own::Named(
                        Box::new([certificate.clone(), key.clone()]),
                        passwords.map(<[u8]>::to_vec),
                    ),
                }
            }
        };
        let tuned = Tuned::new(&settings.ssl_conf_command, &settings.ssl_protocols, false)?;
        let versions = tuned.versions(level);
        let is_short = level < 2;
        let (suites, is_short) = match (tuned.modern, tuned.older) {
            (None, None) => (suites, is_short),
            (modern, older) => outward::chosen(modern, older, (suites, is_short)),
        };
        let own = Rc::new(Outward {
            versions: versions
                .iter()
                .min()
                .zip(versions.iter().max())
                .map(|(a, b)| (*a, *b)),
            suites,
            groups: tuned.groups.unwrap_or_default(),
            schemes: tuned.schemes,
            is_short,
            trusted: match settings.ssl_verify {
                true => Some(trusted(settings, protocol)?),
                false => None,
            },
            own,
            says_name: settings.ssl_server_name,
            reuses: settings.ssl_session_reuse,
            protocol,
        });
        self.outward.insert(key, Rc::clone(&own));
        Ok(own)
    }
    fn sessions(&self, cache: &Cache) -> Result<Option<Rc<dyn Sessions>>, Fault> {
        Ok(match cache {
            Cache::Off | Cache::None => None,
            Cache::Own(size) => match Kept::new(*size) {
                Ok(own) => Some(Rc::new(own)),
                Err(error) => return fail(format!("mmap() failed ({})", cause(&error))),
            },
            Cache::Zone(name) => Some(self.zone(name)? as Rc<dyn Sessions>),
        })
    }
    fn tickets(&self, paths: &[Vec<u8>]) -> Result<Option<Rc<dyn Keys>>, Fault> {
        if paths.is_empty() {
            let keys = self.memory.keys.as_ref();
            return Ok(keys.map(|keys| Rc::clone(keys) as Rc<dyn Keys>));
        }
        let mut keys = Vec::new();
        for path in paths {
            let mut file = read("session ticket key", path)?;
            let key = TicketKey::new(&file);
            bu_sys::wipe(&mut file);
            match key {
                Some(key) => keys.push(key),
                None => return fail(format!("\"{}\" must be 48 or 80 bytes", text(path))),
            }
        }
        Ok(Some(Rc::new(Given(keys))))
    }

    /// Give each address with TLS its servers.
    pub fn furnish(&mut self, sites: &mut [listen::Site], servers: &[Named]) -> Result<(), Fault> {
        // A server of mail that never speaks TLS can name files that are not there.
        let is_used = |number: usize| {
            let mut sites = sites.iter().filter(|site| site.has_tls);
            self.world != World::Mail
                || servers[number].settings.mail.starttls != Upgrade::Never
                || sites.any(|site| site.servers.contains(&number))
        };
        let used: Vec<bool> = (0..servers.len()).map(is_used).collect();
        let all = servers.iter().zip(used);
        let all = all.map(|(server, is_used)| self.secure(&server.settings, is_used));
        let all = all.collect::<Result<Vec<_>, _>>()?;
        let upgrades = |site: &listen::Site| {
            let settings = &servers[site.default_server()].settings;
            site.world == World::Mail && settings.mail.starttls != Upgrade::Never
        };
        for site in sites
            .iter_mut()
            .filter(|site| site.has_tls || upgrades(site))
        {
            let number = site.default_server();
            let (has_h2, is_quic) = (site.has_h2, site.is_quic);
            let kind = if is_quic { "quic" } else { "ssl" };
            let first = &all[number];
            let mut choose = |number: usize| {
                let (secure, server) = (&all[number], &servers[number]);
                if secure.rejects {
                    return Ok(None);
                }
                // One without a certificate shows that of the default server, even where that one
                // rejects clients itself. The suites and the rest come with it, as in the original.
                let own = secure.site.as_ref().map(|site| (site, server));
                let borrowed = || Some((first.site.as_ref()?, &servers[site.default_server()]));
                let Some((site, owner)) = own.or_else(borrowed) else {
                    return fail(format!(
                        "no \"ssl_certificate\" is defined for the \"listen ... {kind}\" directive{}",
                        server.place
                    ));
                };
                let mut site = site.clone();
                // But whom it lets in is always its own affair: this is the one place that says so,
                // and nothing here comes from another server. So is a session, which goes on only
                // where it began, and what it answers ahead of the handshake.
                if let Some(callers) = self.callers.find(&server.settings)? {
                    site.ask(callers);
                }
                let names = server.names.join(&b' ');
                site.belong(&[&(number as u64).to_be_bytes()[..], &names].concat());
                let fresh = self.memory.fresh.as_ref();
                let fresh = fresh.filter(|_| server.settings.ssl_early_data);
                site.early = fresh.map(|fresh| {
                    let fresh = Rc::clone(fresh);
                    let is_late = !owner.settings.ssl_session_ticket_key.is_empty();
                    // The client goes by the limits of the time before (RFC 9114 section 7.2.4.2).
                    let (count, size) = server.settings.large_client_header_buffers;
                    Early {
                        once: Rc::new(First { fresh, is_late }),
                        terms: [count, size].map(usize::to_be_bytes).concat(),
                    }
                });
                if !is_quic && (has_h2 || secure.has_h2) {
                    site.protocols.insert(0, b"h2".to_vec());
                }
                // The versions and the groups are settled before the name of the client counts. But
                // an old version also needs the word and the suites of the server itself.
                let suits = |own: &Version| secure.versions.contains(own) && site.suits(*own);
                let versions = first.versions.iter().copied();
                let versions = versions.filter(|own| *own >= Version::Tls12 || suits(own));
                site.versions = versions.collect();
                if is_quic {
                    if !secure.versions.contains(&Version::Tls13) {
                        return fail(format!(
                            "\"ssl_protocols\" must enable TLSv1.3 for the \"listen ... quic\" \
                             directive{}",
                            server.place
                        ));
                    }
                    site.versions = vec![Version::Tls13];
                    let known = [(secure.has_h3, bu_http3::NAME), (secure.has_plain, PLAIN)];
                    let known = known.into_iter().filter(|(is_on, _)| *is_on);
                    site.protocols = known.map(|(_, name)| name.to_vec()).collect();
                }
                site.groups.clone_from(&first.groups);
                Ok(Some(Rc::new(site)))
            };
            let default = choose(number)?;
            let others = site
                .servers
                .iter()
                .map(|&number| Ok((number, choose(number)?)));
            let sites = others.collect::<Result<_, Fault>>()?;
            let (mut checks, mut files) = (HashMap::new(), HashMap::new());
            for &number in std::iter::once(&number).chain(&site.servers) {
                if let Some(own) = self.checks(&servers[number].settings)? {
                    checks.insert(number, own);
                }
                let own = Some(&all[number]).filter(|own| own.site.is_some());
                if let Some(own) = &own.unwrap_or(first).files {
                    files.insert(number, Rc::clone(own));
                }
            }
            site.tls = Some(Table {
                sites,
                default,
                files,
                checks,
            });
        }
        Ok(())
    }
}

fn names_of(settings: &Settings) -> Names {
    Names {
        resolver: settings.resolver.clone(),
        timeout: settings.resolver_timeout,
    }
}
/// Who may vouch for the servers of a location that checks them.
fn trusted(settings: &Onward, protocol: Protocol) -> Result<Trusted, Fault> {
    let Some(path) = &settings.ssl_trusted_certificate else {
        let prefix = protocol.prefix();
        return fail(format!(
            "no {prefix}_ssl_trusted_certificate for {prefix}_ssl_verify"
        ));
    };
    let file = authorities("trusted certificates", path)?;
    Ok(Trusted {
        authorities: Authorities::read(&file).unwrap_or_default(),
        revoked: match &settings.ssl_crl {
            Some(path) => Some(revoked(path)?.1),
            None => None,
        },
        depth: settings.ssl_verify_depth,
    })
}
/// A file with certificates, of which it has one at least.
pub fn authorities(what: &str, path: &[u8]) -> Result<Vec<u8>, Fault> {
    let file = read(what, path)?;
    match Authorities::read(&file) {
        Some(_) => Ok(file),
        None => {
            let path = text(path);
            fail(format!("cannot load {what} \"{path}\": it has none"))
        }
    }
}
/// A file with lists of revoked certificates, and those.
pub fn revoked(path: &[u8]) -> Result<(Vec<u8>, Revocations), Fault> {
    let file = read("revoked certificates", path)?;
    match Revocations::read(&file) {
        Some(lists) => Ok((file, lists)),
        None => fail(format!(
            "cannot load revoked certificates \"{}\": it has no list of them",
            text(path)
        )),
    }
}

/// How long the longest of these sessions can go on.
pub fn longest<'a>(all: impl Iterator<Item = &'a Rc<Settings>>) -> Duration {
    let life = all.map(|settings| settings.ssl_session_timeout).max();
    life.unwrap_or_default()
}

/// Keep what this process has in its memory out of core files, and from other processes of its
/// user: from now on there are private keys in it.
pub fn guard() -> io::Result<()> {
    bu_sys::shell::set_limit(bu_sys::shell::Limit::Core, [Some(0); 2])?;
    match bu_sys::privilege::set_dumpable(false) {
        // Only these have such a call.
        Err(error)
            if !cfg!(any(target_os = "linux", target_os = "breenix"))
                && error.kind() == io::ErrorKind::Unsupported =>
        {
            Ok(())
        }
        result => result,
    }
}

/// A variable about TLS.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fact {
    Protocol,
    Cipher,
    Ciphers,
    Curve,
    Curves,
    ServerName,
    Session,
    Reused,
    Chosen,
    Client(Detail),
}
impl Fact {
    pub fn of(self, agreed: &Agreed) -> Option<Vec<u8>> {
        let list = |list: &[u16], name: fn(u16) -> String| {
            let names: Vec<String> = list.iter().map(|id| name(*id)).collect();
            names.join(":")
        };
        let value = match self {
            Self::Protocol => match agreed.version? {
                Version::Tls13 => "TLSv1.3",
                Version::Tls12 => "TLSv1.2",
                Version::Tls11 => "TLSv1.1",
                Version::Tls10 => "TLSv1",
            }
            .into(),
            Self::Cipher => agreed.suite()?.into(),
            Self::Ciphers => list(&agreed.suites, suite),
            Self::Curve if agreed.group() == 0 => return None,
            Self::Curve => curve(agreed.group()),
            Self::Curves => list(&agreed.groups, curve),
            Self::ServerName => return agreed.name.clone(),
            Self::Session => agreed
                .session
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            Self::Reused => match agreed.is_resumed {
                true => "r",
                false => ".",
            }
            .into(),
            Self::Chosen => return agreed.protocol.clone(),
            Self::Client(detail) => return detail.of(agreed.caller.as_deref()),
        };
        Some(value.into_bytes()).filter(|value| !value.is_empty())
    }
}
fn suite(id: u16) -> String {
    names::suite(id).map_or_else(|| format!("0x{id:04x}"), str::to_owned)
}
/// The name of a group as openssl(1) has it. Those of later years have none there.
fn curve(id: u16) -> String {
    let known = [
        (29, "X25519"),
        (30, "X448"),
        (23, "prime256v1"),
        (24, "secp384r1"),
        (25, "secp521r1"),
        (0x100, "ffdhe2048"),
        (0x101, "ffdhe3072"),
        (0x102, "ffdhe4096"),
        (0x103, "ffdhe6144"),
        (0x104, "ffdhe8192"),
    ];
    let found = known.iter().find(|(known, _)| *known == id);
    found.map_or_else(|| format!("0x{id:04x}"), |(_, name)| (*name).into())
}
