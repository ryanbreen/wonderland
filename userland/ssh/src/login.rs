//! How the user logs in: with the keys of files and of an agent, with answers, and with a
//! password, in the order of PreferredAuthentications.
use crate::{
    ask::ask,
    config::tokens,
    log::{self, Level},
    options::{Exit, Plan},
    reach::Peer,
    ticket::Tickets,
    tokens::at_home,
    trust::{print, Trusted},
};
use bu_ssh::{
    agent::Limits,
    ask::{confirm, Secret},
    card::{self, Knows},
    certificate::Certificate,
    config::shown,
    file::{self, open_to_others, File, Stuck},
    hard::{self, Person, Place},
    key::{self, title},
    rsa_bits, Agent, Asked, Error, Key, Line, Login, Method,
};
use std::{
    fs,
    io::ErrorKind,
    os::unix::{ffi::OsStringExt, net::UnixStream},
    path::{Path, PathBuf},
    rc::Rc,
};

/// A key that the user can have.
struct Identity {
    /// What the server gets to see: a public key, or a certificate for one. A file in PEM with a
    /// passphrase and nothing beside it has none yet.
    shown: Option<Vec<u8>>,
    /// The file of the private key, or what the agent calls it.
    name: String,
    file: Option<PathBuf>,
    /// The agent has it.
    kept: bool,
    /// A smart card has it, and this is the card's name for it.
    card: Option<Rc<(Key, String)>>,
    explicit: bool,
}

/// The socket of the agent, by IdentityAgent or by the environment.
pub fn agent_path(plan: &Plan) -> Option<PathBuf> {
    let variable = |name: &[u8]| std::env::var_os(bu_sys::os_str(name));
    let own = plan.settings.word("identityagent");
    let path = match own {
        b"none" => return None,
        b"" | b"SSH_AUTH_SOCK" => variable(b"SSH_AUTH_SOCK"),
        [b'$', name @ ..] => variable(name),
        path => Some(bu_sys::os_str(path).to_owned()),
    };
    path.filter(|path| !path.is_empty()).map(PathBuf::from)
}

pub struct Entrance<'a> {
    plan: &'a Plan,
    login: Login<Line>,
    agent: Option<Agent<UnixStream>>,
    /// The smart card did not take the PIN, and does not hear another one.
    locked: bool,
    tickets: &'a Tickets,
    /// Whether the server is proven to be the one that the user means.
    proven: bool,
    /// Who logs in where, as prompts and messages have it.
    who: String,
}

/// Log in. What comes back is the connection, on which the user is.
pub fn enter(
    plan: &Plan,
    mut login: Login<Line>,
    peer: &Peer,
    trusted: &Trusted,
    tickets: &Tickets,
) -> Result<bu_ssh::Link<Line>, Exit> {
    let settings = &plan.settings;
    let who = format!(
        "{}@{}",
        shown(settings.word("user")),
        shown(settings.word("hostname"))
    );
    if log::shows(Level::Info) {
        login.on_banner(|text| log::raw(banner(text).as_bytes()));
    }
    let lost = |error: Error| lost(peer, &error);
    login.begin(settings.word("user")).map_err(lost)?;
    login.bind(settings.word("pubkeyauthentication") != b"unbound");
    let mut agent = agent_path(plan).and_then(|path| match UnixStream::connect(&path) {
        Ok(socket) => Some(Agent(socket)),
        Err(error) => {
            let why = bu_diag::file_error(&error);
            log::debug(&format!(
                "get_agent_identities: ssh_get_authentication_socket: {why}"
            ));
            None
        }
    });
    if let Some(own) = &mut agent {
        match login.bond().show(own, false) {
            Ok(true) => log::debug("get_agent_identities: bound agent to hostkey"),
            Ok(false) => log::debug("get_agent_identities: the agent takes no key of a server"),
            // It can have ended, but its keys are asked for all the same, and that says so.
            Err(why) => log::debug(&format!("get_agent_identities: {why}")),
        }
    }
    let mut this = Entrance {
        plan,
        login,
        agent,
        locked: false,
        tickets,
        proven: trusted.proven,
        who,
    };
    let method = this.go(trusted.sure).map_err(lost)?;
    let Some(method) = method else {
        let names = shown(this.login.names());
        log::fatal(&format!("{}: Permission denied ({names}).", this.who));
        return Err(Exit(255));
    };
    let way = match peer.address {
        Some(address) => format!("([{}]:{})", address.ip(), address.port()),
        None => "(via proxy)".into(),
    };
    let host = settings.text("hostname");
    log::at(
        Level::Verbose,
        &format!("Authenticated to {host} {way} using \"{method}\"."),
    );
    this.login.link().ok_or(Exit(255))
}
/// Say why the connection is gone.
pub fn lost(peer: &Peer, error: &Error) -> Exit {
    let name = peer.name();
    // A program that carries the data has ended, whatever came of the last write to it.
    let reset = |error: &std::io::Error| {
        matches!(
            error.kind(),
            ErrorKind::ConnectionReset | ErrorKind::BrokenPipe
        )
    };
    match error {
        Error::Io(error) if peer.address.is_none() && reset(error) => {
            log::error(&format!("Connection closed by {name}"));
        }
        Error::Cut => log::error(&format!("Connection closed by {name}")),
        Error::Io(error) => match error.kind() {
            ErrorKind::TimedOut => log::error(&format!("Connection to {name} timed out")),
            ErrorKind::ConnectionReset | ErrorKind::BrokenPipe => {
                log::error(&format!("Connection reset by {name}"));
            }
            _ => log::error(&format!(
                "Connection to {name}: {}",
                bu_diag::file_error(error)
            )),
        },
        Error::Left(code, why) => {
            log::error(&format!("Received disconnect from {name}:{code}: {why}"));
            log::error(&format!("Disconnected from {name}"));
        }
        Error::Apart(what, theirs) => {
            let what = match *what {
                "ciphers" => "cipher",
                "MACs" => "MAC",
                "key exchanges" => "key exchange method",
                "kinds of host keys" => "host key type",
                _ => "compression method",
            };
            log::error(&format!(
                "Unable to negotiate with {name}: no matching {what} found. Their offer: {theirs}"
            ));
        }
        error => log::error(&format!("Connection to {name}: {error}")),
    }
    Exit(255)
}
/// What a server says ahead of the login, without what a terminal would act on.
fn banner(text: &[u8]) -> String {
    let mut out = String::new();
    for byte in text {
        match byte {
            b'\r' => {}
            b'\n' | b'\t' | b' '..=b'~' => out.push(*byte as char),
            _ => out += &format!("\\{byte:03o}"),
        }
    }
    out
}

impl Entrance<'_> {
    /// Try each method, and name the one that did it.
    fn go(&mut self, sure: bool) -> Result<Option<&'static str>, Error> {
        if self.login.inside() {
            return Ok(Some("none"));
        }
        let settings = &self.plan.settings;
        let batch = settings.yes("batchmode");
        let mut methods = Vec::new();
        let known = [
            (
                "gssapi-keyex",
                Method::Exchanged,
                settings.yes("gssapikeyexchange"),
            ),
            (
                "gssapi-with-mic",
                Method::Ticket,
                settings.yes("gssapiauthentication"),
            ),
            (
                "publickey",
                Method::Key,
                settings.word("pubkeyauthentication") != b"false",
            ),
            (
                "keyboard-interactive",
                Method::Interactive,
                sure && !batch && settings.yes("kbdinteractiveauthentication"),
            ),
            (
                "password",
                Method::Password,
                sure && !batch && settings.yes("passwordauthentication"),
            ),
        ];
        match settings.some("preferredauthentications") {
            Some(list) => {
                for name in bu_ssh::wire::names(list) {
                    methods.extend(known.iter().filter(|(own, ..)| own.as_bytes() == name));
                }
            }
            None => methods.extend(&known),
        }
        // A method that is right but not enough begins the list again, without what is spent.
        let mut keys = None;
        let mut spent: Vec<Method> = Vec::new();
        loop {
            let names = shown(self.login.names());
            log::debug(&format!("Authentications that can continue: {names}"));
            let next = methods.iter().find(|(_, method, on)| {
                *on && !spent.contains(method) && self.login.offers(*method)
            });
            let Some((name, method, _)) = next else {
                return Ok(None);
            };
            log::debug(&format!("Next authentication method: {name}"));
            match method {
                Method::Key => {
                    let left = keys.get_or_insert_with(|| {
                        let mut all = self.identities();
                        all.reverse();
                        all
                    });
                    while let Some(one) = left.pop() {
                        self.key(&one)?;
                        if self.login.inside() || self.login.partial() {
                            break;
                        }
                    }
                    if left.is_empty() {
                        spent.push(*method);
                    }
                }
                Method::Exchanged => {
                    spent.push(*method);
                    self.login.exchanged()?;
                }
                Method::Ticket => {
                    spent.push(*method);
                    self.login.ticket(&mut || self.tickets.login(self.proven))?;
                }
                Method::Interactive => {
                    spent.push(*method);
                    self.interactive()?;
                }
                Method::Password => {
                    spent.push(*method);
                    self.password()?;
                }
            }
            if self.login.inside() {
                return Ok(Some(name));
            }
            if self.login.partial() {
                log::at(
                    Level::Verbose,
                    &format!("Authenticated using \"{name}\" with partial success."),
                );
                spent.retain(|method| *method == Method::Key);
            }
        }
    }

    /// The keys of a smart card, if the settings name one.
    fn cards(&self) -> Vec<Rc<(Key, String)>> {
        let settings = &self.plan.settings;
        let Some(name) = settings
            .some("pkcs11provider")
            .filter(|own| *own != b"none")
        else {
            return Vec::new();
        };
        let path = at_home(name, &self.plan.facts.who.home).unwrap_or_else(|_| name.to_vec());
        let all = card::Place::named(&path).and_then(|place| card::keys(&place));
        match all {
            Ok(all) => all.into_iter().map(Rc::new).collect(),
            Err(why) => {
                log::error(&format!("PKCS11Provider {}: {why}", shown(name)));
                Vec::new()
            }
        }
    }
    /// All keys of the user, in the order in which the server sees them: those that both the
    /// settings and the agent or a smart card have, the others of the agent and of the card, and the
    /// files that are left.
    fn identities(&mut self) -> Vec<Identity> {
        let plan = self.plan;
        let settings = &plan.settings;
        let explicit = settings.all("identityfile")
            != crate::keywords::IDENTITIES.map(|path| path.as_bytes().to_vec());
        let mut kept = match &mut self.agent {
            Some(agent) => agent.keys().unwrap_or_default(),
            None => Vec::new(),
        };
        let cards = self.cards();
        let own = |path: &[u8]| {
            let all = tokens(settings, &plan.facts);
            let path = at_home(path, &plan.facts.who.home).and_then(|path| all.expand(&path, true));
            path.map(|path| PathBuf::from(bu_sys::os_string(path)))
                .map_err(|why| log::error(&format!("IdentityFile: {why}")))
                .ok()
        };
        let read = |path: &Path| {
            // It can be the file of a private key.
            let mut text = fs::read(path).ok()?;
            let key = key::line(first_line(&text));
            bu_sys::wipe(&mut text);
            key
        };

        let certified = |path: &Path| read(path).filter(|key| Certificate::is(key));
        let mut files: Vec<Identity> = Vec::new();
        let certificates: Vec<Vec<u8>> = settings
            .all("certificatefile")
            .iter()
            .filter(|path| *path != b"none")
            .filter_map(|path| certified(&own(path)?))
            .collect();
        for path in settings.all("identityfile") {
            if path == b"none" {
                continue;
            }
            let Some(path) = own(path) else { continue };
            let name = path.display().to_string();
            // A file with only the public key stands for one that the agent has.
            let public = file::public(&path).ok().flatten();
            let public = public.map(|(key, _)| key).filter(|key| key::plain(key));
            if !path.exists() && public.is_none() {
                let line = format!("no such identity: {name}: No such file or directory");
                log::at(if explicit { Level::Error } else { Level::Debug }, &line);
                continue;
            }
            // The certificate comes ahead of its key.
            let own = certificates.iter().cloned();
            // CertificateFile takes the place of the file beside the key, also with none.
            let beside = settings.all("certificatefile").is_empty();
            let beside = beside
                .then(|| certified(&file::beside(&path, "-cert.pub")))
                .flatten();
            let own = own.chain(beside).filter(|one| {
                let key = Certificate::read(one).map(|one| one.key);
                public.is_none() || key.ok() == public
            });
            for shown in own.collect::<Vec<_>>() {
                files.push(Identity {
                    shown: Some(shown),
                    name: name.clone(),
                    file: Some(path.clone()),
                    kept: false,
                    card: None,
                    explicit,
                });
            }
            files.push(Identity {
                shown: public,
                name,
                file: Some(path),
                kept: false,
                card: None,
                explicit,
            });
        }
        let mut found = Vec::new();
        // A certificate can go with a key of the agent or of a card.
        for one in &mut files {
            let Some(shown) = &one.shown else { continue };
            let plain = Certificate::read(shown).map_or_else(|_| shown.clone(), |own| own.key);
            one.kept = kept.iter().any(|(key, _)| key == shown || *key == plain);
            let own = cards.iter().find(|own| own.0.public() == plain);
            one.card = own.filter(|_| !one.kept).cloned();
        }
        let (both, files): (Vec<_>, Vec<_>) = files
            .into_iter()
            .partition(|one| one.kept || one.card.is_some());
        let cards: Vec<_> = cards
            .into_iter()
            .filter(|own| {
                let same = |shown: &Vec<u8>| shown == own.0.public();
                !kept.iter().any(|(key, _)| same(key))
                    && !both.iter().any(|one| one.shown.as_ref().is_some_and(same))
            })
            .collect();
        kept.retain(|(key, _)| !both.iter().any(|one| one.shown.as_ref() == Some(key)));
        found.extend(both);
        if !settings.yes("identitiesonly") {
            found.extend(kept.into_iter().map(|(key, name)| Identity {
                shown: Some(key),
                name: shown(&name),
                file: None,
                kept: true,
                card: None,
                explicit: false,
            }));
            for own in cards {
                let fits = |one: &&Vec<u8>| {
                    Certificate::read(one).is_ok_and(|one| one.key == own.0.public())
                };
                let all = certificates.iter().filter(fits).cloned();
                for shown in all.chain([own.0.public().to_vec()]) {
                    found.push(Identity {
                        shown: Some(shown),
                        name: own.1.clone(),
                        file: None,
                        kept: false,
                        card: Some(own.clone()),
                        explicit: false,
                    });
                }
            }
        }
        found.extend(files);
        let least = settings.number("requiredrsasize") as usize;
        found.retain(|one| {
            let bits = one.shown.as_deref().and_then(plain_bits);
            bits.is_none_or(|bits| bits >= least)
        });
        for one in &found {
            log::debug(&format!("Will attempt key: {}", self.describe(one)));
        }
        found
    }
    fn describe(&self, one: &Identity) -> String {
        let mut text = one.name.clone();
        if let Some(shown) = &one.shown {
            text += &format!(" {} {}", title(shown), print(self.plan, shown));
        }
        if one.explicit {
            text += " explicit";
        }
        if one.kept {
            text += " agent";
        }
        if one.card.is_some() {
            text += " token";
        }
        text
    }

    /// Try one key. The passphrase of a file is asked for only once the server wants the key.
    fn key(&mut self, one: &Identity) -> Result<(), Error> {
        let accepted = self.plan.settings.list("pubkeyacceptedalgorithms");
        let mut ready = None;
        let shown = match &one.shown {
            Some(shown) => shown.clone(),
            None => {
                log::debug(&format!("Trying private key: {}", one.name));
                let Some(key) = self.open(one) else {
                    return Ok(());
                };
                self.lend(one, &key);
                let shown = key.public().to_vec();
                ready = Some(key);
                shown
            }
        };
        let Some(algorithm) = self.login.signature(&shown, &accepted) else {
            log::debug(&format!(
                "Skipping {} key {} - its signatures are not among those allowed",
                title(&shown),
                one.name
            ));
            return Ok(());
        };
        log::debug(&format!("Offering public key: {}", self.describe(one)));
        if !self.login.fits(&shown, algorithm)? {
            return Ok(());
        }
        log::debug(&format!("Server accepts key: {}", self.describe(one)));
        let told = self.login.told(&shown, algorithm);
        let simple =
            String::from_utf8_lossy(bu_ssh::certificate::plain(algorithm.as_bytes())).into_owned();
        if one.kept {
            if let Some(agent) = &mut self.agent {
                let plain = Certificate::read(&shown).map(|own| own.key);
                // The agent can have the certificate, or only its key.
                for key in [Some(shown.clone()), plain.ok()].into_iter().flatten() {
                    if let Ok(Some(signature)) = agent.sign(&key, &simple, &told) {
                        return self.login.prove(&shown, algorithm, &signature);
                    }
                }
                log::error(&format!(
                    "sign_and_send_pubkey: signing failed for {} \"{}\" from agent: agent refused \
                     operation",
                    title(&shown),
                    one.name
                ));
            }
        }
        let failed = |why: &dyn std::fmt::Display| {
            log::error(&format!(
                "sign_and_send_pubkey: signing failed for {} \"{}\": {why}",
                title(&shown),
                one.name
            ));
        };
        if let Some(own) = &one.card {
            return match self.carded(own, &simple, &told) {
                Ok(signature) => self.login.prove(&shown, algorithm, &signature),
                Err(why) => {
                    failed(&why);
                    Ok(())
                }
            };
        }
        if ready.is_none() && one.file.is_some() {
            ready = self.open(one);
            if let Some(key) = &ready {
                self.lend(one, key);
            }
        }
        let Some(key) = ready else { return Ok(()) };
        let signature = match key.hard() {
            None => key.sign(&simple, &told)?,
            Some(_) => match self.touched(one, &key, &told) {
                Ok(signature) => signature,
                Err(why) => {
                    failed(&why);
                    return Ok(());
                }
            },
        };
        self.login.prove(&shown, algorithm, &signature)
    }
    /// The signature of a smart card, for which the user says the PIN. A card that did not take it
    /// gets no other one from here, because a few wrong ones lock it.
    fn carded(
        &mut self,
        (key, name): &(Key, String),
        algorithm: &str,
        told: &[u8],
    ) -> Result<Vec<u8>, card::Problem> {
        let silent = self.locked || self.plan.settings.yes("batchmode");
        let mut asks = || {
            let prompt = format!("Enter PIN for '{name}': ");
            let own = (!silent).then(|| ask(&prompt, false)).flatten();
            own.map(Secret)
        };
        let made = card::sign(key, algorithm, told, Knows::Asked(&mut None, &mut asks));
        self.locked |= made.is_err();
        made
    }
    /// The provider of security keys, which a variable can have.
    fn provider(&self) -> Vec<u8> {
        match self.plan.settings.word("securitykeyprovider") {
            [b'$', name @ ..] => std::env::var_os(bu_sys::os_str(name))
                .map(OsStringExt::into_vec)
                .unwrap_or_default(),
            own => own.to_vec(),
        }
    }
    /// The signature that a security key makes, which can want a touch and a PIN.
    fn touched(&self, one: &Identity, key: &Key, told: &[u8]) -> Result<Vec<u8>, hard::Problem> {
        let place = Place::named(&self.provider())?;
        let mut person = Person::signs(key, &format!(" {}", one.name)).beside();
        hard::sign(key, &place, told, &mut person)
    }
    /// Give the agent the key of a file, if AddKeysToAgent wants that.
    fn lend(&mut self, one: &Identity, key: &Key) {
        let wish = self.plan.settings.text("addkeystoagent");
        let provider = key.hard().map(|_| self.provider());
        let Some(agent) = self.agent.as_mut().filter(|_| wish != "false") else {
            return;
        };
        let comment = key.comment().unwrap_or(one.name.as_bytes());
        if wish == "ask" {
            let prompt = format!("Add key {} ({}) to agent?", one.name, shown(comment));
            if !confirm(&prompt) {
                log::debug("user denied adding this key");
                return;
            }
        }
        let mut words = wish.split(' ').peekable();
        let limits = Limits {
            confirm: words.next_if_eq(&"confirm").is_some(),
            life: words.next().and_then(|life| life.parse().ok()),
            provider,
            ..Limits::default()
        };
        match agent.add(key, None, comment, &limits) {
            Ok(true) => log::debug(&format!("identity added to agent: {}", one.name)),
            Ok(false) => log::debug("could not add identity to agent: agent refused operation"),
            Err(why) => log::debug(&format!("could not add identity to agent: {why}")),
        }
    }
    /// The private key of a file.
    fn open(&self, one: &Identity) -> Option<Key> {
        let path = one.file.as_ref()?;
        let failed = |why: &str| log::error(&format!("Load key \"{}\": {why}", one.name));
        let found = fs::metadata(path).and_then(|status| Ok((status, fs::read(path)?)));
        let (status, text) = match found {
            Ok(found) => found,
            Err(error) => {
                failed(&bu_diag::file_error(&error).to_string());
                return None;
            }
        };
        // A file with the public key alone is one for the agent, and that did not sign.
        if key::line(first_line(&text)).is_some() {
            return None;
        }
        let mut file = File::new(text);
        if let Some(lines) = open_to_others(&status, &one.name) {
            lines.iter().for_each(|line| log::error(line));
            failed("bad permissions");
            return None;
        }
        match file.key() {
            Ok(key) => return Some(key),
            Err(Stuck::Passphrase) => {}
            Err(why) => {
                failed(&why.to_string());
                return None;
            }
        }
        if self.plan.settings.yes("batchmode") {
            return None;
        }
        if let Err(why) = file.ready() {
            failed(&why.to_string());
            return None;
        }
        let prompt = format!("Enter passphrase for key '{}': ", one.name);
        for _ in 0..self.plan.settings.number("numberofpasswordprompts") {
            let mut password = ask(&prompt, false).unwrap_or_default();
            if password.is_empty() {
                log::debug("no passphrase given, try next key");
                break;
            }
            let read = file.open(&password);
            bu_sys::wipe(&mut password);
            match read {
                Ok(key) => return Some(key),
                Err(Stuck::Never(why)) => {
                    failed(&why);
                    break;
                }
                Err(_) => log::debug("bad passphrase given, try again..."),
            }
        }
        None
    }

    fn password(&mut self) -> Result<(), Error> {
        let prompt = format!("{}'s password: ", self.who);
        for attempt in 0..self.plan.settings.number("numberofpasswordprompts") {
            if attempt > 0 {
                log::error("Permission denied, please try again.");
            }
            // Without anyone to ask, the empty password is tried, as in the original.
            let mut password = ask(&prompt, false).unwrap_or_default();
            let who = &self.who;
            let done = self
                .login
                .password_or(&password, &mut |why| renewed(who, why));
            bu_sys::wipe(&mut password);
            done?;
            if self.login.inside() || self.login.partial() || !self.login.offers(Method::Password) {
                break;
            }
        }
        Ok(())
    }
    fn interactive(&mut self) -> Result<(), Error> {
        let devices = self.plan.settings.word("kbdinteractivedevices").to_vec();
        for _ in 0..self.plan.settings.number("numberofpasswordprompts") {
            let mut heard = false;
            let who = &self.who;
            self.login.asked(&devices, &mut |asked: &Asked| {
                heard = true;
                for text in [asked.name, asked.instruction] {
                    if !text.is_empty() {
                        log::info(&shown(text));
                    }
                }
                let prompts = asked.prompts.iter();
                let answers = prompts.map(|(prompt, open)| {
                    let prompt = format!("({who}) {}", banner(prompt));
                    ask(&prompt, *open).unwrap_or_default()
                });
                answers.collect()
            })?;
            let on = self.login.offers(Method::Interactive);
            if self.login.inside() || self.login.partial() || !heard || !on {
                break;
            }
        }
        Ok(())
    }
}
/// The old password of a user and the new one, which the server wants, or None without an answer.
fn renewed(who: &str, why: &[u8]) -> Option<[Vec<u8>; 2]> {
    if !why.is_empty() {
        log::info(&banner(why));
    }
    let mut old = ask(&format!("Enter {who}'s old password: "), false).unwrap_or_default();
    loop {
        let Some(mut new) = ask(&format!("Enter {who}'s new password: "), false) else {
            bu_sys::wipe(&mut old);
            return None;
        };
        let mut again = ask(&format!("Retype {who}'s new password: "), false).unwrap_or_default();
        let same = new == again;
        bu_sys::wipe(&mut again);
        if same {
            return Some([old, new]);
        }
        bu_sys::wipe(&mut new);
        log::info("Mismatch; try again, EOF to quit.");
    }
}
fn first_line(text: &[u8]) -> &[u8] {
    key::lines(text).next().unwrap_or_default()
}
/// The size of an RSA key, also of one in a certificate.
fn plain_bits(shown: &[u8]) -> Option<usize> {
    match Certificate::read(shown) {
        Ok(own) => rsa_bits(&own.key),
        Err(_) => rsa_bits(shown),
    }
}
