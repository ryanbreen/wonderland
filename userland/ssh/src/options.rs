//! The command line, and all that it and the files come to.
use crate::{
    config::{host_is_plain, jumps, tokens, user_is_plain, Facts, Reader, Settings},
    keywords::{self, row_of, value},
    log::{self, Level},
    place::{target, Forward, Place, Target, Way},
    tokens::{at_home, Tokens},
};
use bu_ssh::config::shown;
use std::{
    ffi::OsString,
    fs::File,
    io,
    os::{
        fd::AsFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    path::{Path, PathBuf},
};

/// What to do.
pub enum Request {
    Help,
    Version,
    /// -Q, with the kind of the names.
    Names(Vec<u8>),
    /// -G.
    Show(Box<Plan>),
    Run(Box<Plan>),
}
pub struct Plan {
    pub settings: Settings,
    pub facts: Facts,
    /// The command for the other side, or nothing for a shell.
    pub command: Vec<u8>,
    /// Whether the session gets a terminal.
    pub terminal: bool,
    /// It would get one if there were one here.
    lost: bool,
    /// Where -W goes.
    pub straight: Option<(Vec<u8>, u16)>,
    /// What a further ssh for ProxyJump gets of the options: -F and the level.
    pub handed: Vec<OsString>,
    /// The hosts in between are from the command line.
    pub led: bool,
}
/// Why nothing runs: the status, after any text went to standard error.
pub struct Exit(pub u8);
/// An option with a value that is wrong. These lines end as lines of a file do.
fn wrong(text: &str) -> Exit {
    log::plain(text);
    Exit(255)
}
fn fail(text: &str) -> Exit {
    log::say(text);
    Exit(255)
}

pub const USAGE: &str = "\
usage: ssh [-46AaCfGgKkMNnqsTtVvXxYy] [-B bind_interface] [-b bind_address]
           [-c cipher_spec] [-D [bind_address:]port] [-E log_file]
           [-e escape_char] [-F configfile] [-I pkcs11] [-i identity_file]
           [-J destination] [-L address] [-l login_name] [-m mac_spec]
           [-O ctl_cmd] [-o option] [-P tag] [-p port] [-R address]
           [-S ctl_path] [-W host:port] [-w local_tun[:remote_tun]]
           destination [command [argument ...]]
       ssh [-Q query_option]
";
fn usage() -> Exit {
    log::raw(USAGE.as_bytes());
    Exit(255)
}
const VALUED: &[u8] = b"BDEFIJLOPQRSWbceilmopw";
const PLAIN: &[u8] = b"1246AaCfGgKkMNnqsTtVvXxYy";

/// The options as they come, before the files are read.
struct Line<'a> {
    reader: Reader<'a>,
    show: bool,
    query: Option<Vec<u8>>,
    config: Option<PathBuf>,
    log: Option<PathBuf>,
    level: u32,
    quiet: bool,
    masters: u32,
    straight: Option<(Vec<u8>, u16)>,
    /// Options that this ssh does not have.
    refused: Option<String>,
    terminals: u32,
}

pub fn read(argv: impl Iterator<Item = OsString>) -> Result<Request, Exit> {
    let words: Vec<Vec<u8>> = argv.map(OsStringExt::into_vec).collect();
    match words.first().map(|word| &word[..]) {
        Some(b"--help") => return Ok(Request::Help),
        Some(b"--version") => return Ok(Request::Version),
        _ => {}
    }
    let mut facts = facts();
    let split = split(&words)?;
    let Some(split) = split else {
        return Ok(Request::Version);
    };
    if let Some(target) = &split.target {
        facts.host = target.host.clone();
    }
    facts.command = split.command.join(&b" "[..]);
    let command = facts.command.clone();
    let mut line = Line {
        reader: Reader::new(&facts),
        show: false,
        query: None,
        config: None,
        log: None,
        level: 0,
        quiet: false,
        masters: 0,
        straight: None,
        refused: None,
        terminals: 0,
    };
    for (letter, text) in &split.options {
        // The host stands among the options, and its user and port count from there on.
        match *letter {
            0 => line.target(split.target.as_ref()),
            letter => line.option(letter, text)?,
        }
    }
    if let Some(query) = line.query {
        return Ok(Request::Names(query));
    }
    if split.target.is_none() {
        return Err(usage());
    }
    if !host_is_plain(&facts.host) {
        return Err(fail("hostname contains invalid characters"));
    }
    if let Some(user) = Some(line.reader.settings.word("user")).filter(|user| !user_is_plain(user))
    {
        if !user.is_empty() {
            return Err(fail("remote username contains invalid characters"));
        }
    }
    let settings = &mut line.reader.settings;
    match line.level {
        _ if line.quiet => settings.set("loglevel", "SILENT"),
        0 => {}
        1 => settings.set("loglevel", "DEBUG"),
        2 => settings.set("loglevel", "DEBUG2"),
        _ => settings.set("loglevel", "DEBUG3"),
    }
    if line.masters > 0 {
        settings.set(
            "controlmaster",
            if line.masters > 1 { "ask" } else { "true" },
        );
    }
    if line.terminals > 0 {
        settings.set(
            "requesttty",
            if line.terminals > 1 { "force" } else { "true" },
        );
    }
    if let Some(name) = &line.log {
        let file = File::options().append(true).create(true).open(name);
        let file = file.map_err(|error| {
            let why = bu_diag::file_error(&error);
            log::plain(&format!("Couldn't open logfile {}: {why}", name.display()));
            Exit(1)
        })?;
        log::to_file(file);
    }
    if command.is_empty() && settings.word("sessiontype") == b"subsystem" {
        log::plain("You must specify a subsystem to invoke.");
        return Err(usage());
    }
    let led = settings.has("proxyjump");
    log::set(Level::named(settings.word("loglevel")));
    log::debug(&format!("{}, {}", crate::VERSION, std::env::consts::OS));
    let (config, level) = (line.config.take(), line.level);
    line.reader
        .files(config.as_deref())
        .map_err(|why| match why.is_empty() {
            true => Exit(255),
            false => fail(&why),
        })?;
    log::set(Level::named(line.reader.settings.word("loglevel")));

    let mut handed: Vec<OsString> = Vec::new();
    if let Some(config) = config {
        handed.extend(["-F".into(), config.into()]);
    }
    if level > 0 {
        handed.push(format!("-{}", "v".repeat(level.min(3) as usize)).into());
    }
    let (show, refused, straight) = (line.show, line.refused.take(), line.straight.take());
    let settings = std::mem::take(&mut line.reader.settings);
    drop(line);
    let mut plan = Box::new(Plan {
        settings,
        facts,
        command,
        terminal: false,
        lost: false,
        straight,
        handed,
        led,
    });
    plan.settle()?;
    if let Some(what) = refused.filter(|_| !show) {
        return Err(fail(&format!("ssh: {what}")));
    }
    if plan.lost {
        log::info("Pseudo-terminal will not be allocated because stdin is not a terminal.");
    }
    if show {
        return Ok(Request::Show(plan));
    }
    Ok(Request::Run(plan))
}

fn facts() -> Facts {
    let own = bu_sys::user_ids().0;
    let user = bu_sys::listed_owner(own).map(OsStringExt::into_vec);
    let user = user.unwrap_or_else(|| own.to_string().into_bytes());
    let home = bu_sys::shell::home_directory(&user);
    let [_, machine, ..] = bu_sys::system_fields().unwrap_or_default();
    let home = home.or_else(|| std::env::var_os("HOME").map(OsStringExt::into_vec));
    Facts {
        host: Vec::new(),
        home: home.unwrap_or_else(|| b"/".to_vec()),
        user,
        machine: machine.into_vec(),
        command: Vec::new(),
    }
}

/// The words of the command line. A letter of 0 stands for the host, among the options.
struct Split {
    options: Vec<(u8, Vec<u8>)>,
    target: Option<Target>,
    command: Vec<Vec<u8>>,
}
/// Take the words apart: options can come after the host too, up to the command. None is for -V.
fn split(words: &[Vec<u8>]) -> Result<Option<Split>, Exit> {
    let mut split = Split {
        options: Vec::new(),
        target: None,
        command: Vec::new(),
    };
    let mut at = 0;
    let mut ended = false;
    while let Some(word) = words.get(at) {
        at += 1;
        if ended || !word.starts_with(b"-") || word.len() == 1 {
            if split.target.is_some() {
                split.command = words[at - 1..].to_vec();
                break;
            }
            let target = Target::read(word, false).ok_or_else(usage)?;
            split.target = Some(target);
            split.options.push((0, Vec::new()));
            if ended {
                split.command = words[at..].to_vec();
                break;
            }
            continue;
        }
        if word == b"--" {
            ended = true;
            if split.target.is_some() {
                split.command = words[at..].to_vec();
                break;
            }
            continue;
        }
        let mut letters = &word[1..];
        while let [letter, rest @ ..] = letters {
            letters = rest;
            if *letter == b'V' {
                return Ok(None);
            }
            if PLAIN.contains(letter) {
                split.options.push((*letter, Vec::new()));
                continue;
            }
            if !VALUED.contains(letter) {
                log::say(&format!("unknown option -- {}", letter.escape_ascii()));
                return Err(usage());
            }
            let text = match rest.is_empty() {
                false => rest.to_vec(),
                true => {
                    let next = words.get(at).cloned();
                    at += 1;
                    next.ok_or_else(|| {
                        log::say(&format!(
                            "option requires an argument -- {}",
                            *letter as char
                        ));
                        usage()
                    })?
                }
            };
            split.options.push((*letter, text));
            break;
        }
    }
    Ok(Some(split))
}

impl Line<'_> {
    fn target(&mut self, target: Option<&Target>) {
        let Some(target) = target else { return };
        let settings = &mut self.reader.settings;
        if let Some(user) = &target.user {
            settings.fill("user", &user[..]);
        }
        if let Some(port) = target.port {
            settings.fill("port", port.to_string());
        }
    }
    fn option(&mut self, letter: u8, text: &[u8]) -> Result<(), Exit> {
        let shown = shown(text);
        let settings = &mut self.reader.settings;
        // The value of a keyword, checked as in a file.
        let checked = |name: &str| value(row_of(name), text);
        let refuse = |what: &str| Some(format!("-{} is not supported: {what}", letter as char));
        match letter {
            b'1' => return Err(fail("SSH protocol v.1 is no longer supported")),
            b'2' => {}
            b'4' => settings.set("addressfamily", "inet"),
            b'6' => settings.set("addressfamily", "inet6"),
            b'A' => settings.set("forwardagent", "yes"),
            b'a' => settings.set("forwardagent", "no"),
            b'C' => settings.set("compression", "yes"),
            b'f' => {
                settings.set("forkafterauthentication", "yes");
                settings.set("stdinnull", "yes");
            }
            b'G' => self.show = true,
            b'g' => settings.set("gatewayports", "yes"),
            b'K' => {
                settings.set("gssapiauthentication", "yes");
                settings.set("gssapidelegatecredentials", "yes");
                self.refused = refuse("there are no logins with GSSAPI");
            }
            b'k' => settings.set("gssapidelegatecredentials", "no"),
            b'M' => self.masters += 1,
            b'N' => {
                self.terminals = 0;
                settings.set("sessiontype", "none");
                settings.set("requesttty", "false");
            }
            b'n' => settings.set("stdinnull", "yes"),
            b'q' => self.quiet = true,
            b's' => settings.set("sessiontype", "subsystem"),
            b'T' => {
                self.terminals = 0;
                settings.set("requesttty", "false");
            }
            b't' => self.terminals += 1,
            b'v' => {
                self.quiet = false;
                self.level += 1;
            }
            b'X' | b'Y' => {
                settings.set("forwardx11", "yes");
                if letter == b'Y' {
                    settings.set("forwardx11trusted", "yes");
                }
            }
            b'x' => settings.set("forwardx11", "no"),
            b'y' => self.refused = refuse("the log goes to standard error, or to the file of -E"),
            b'B' => settings.set("bindinterface", text),
            b'b' => settings.set("bindaddress", text),
            b'c' => {
                let list = checked("ciphers");
                let list = list.map_err(|_| wrong(&format!("Unknown cipher type '{shown}'")))?;
                settings.set("ciphers", list);
            }
            b'm' => {
                let list = checked("macs");
                let list = list.map_err(|_| wrong(&format!("Unknown mac type '{shown}'")))?;
                settings.set("macs", list);
            }
            b'D' | b'L' | b'R' => {
                let (way, what) = match letter {
                    b'D' => (Way::Dynamic, "dynamic"),
                    b'L' => (Way::Local, "local"),
                    _ => (Way::Remote, "remote"),
                };
                let forward = Forward::read(way, text).ok_or_else(|| {
                    wrong(&format!("Bad {what} forwarding specification '{shown}'"))
                })?;
                settings.add_forward(forward);
            }
            b'E' => self.log = Some(PathBuf::from(bu_sys::os_str(text))),
            b'e' => {
                let key = keywords::escape(text)
                    .ok_or_else(|| wrong(&format!("Bad escape character '{shown}'.")))?;
                settings.set("escapechar", key);
            }
            b'F' => self.config = Some(PathBuf::from(bu_sys::os_str(text))),
            b'I' => {
                settings.set("pkcs11provider", text);
            }
            b'i' => {
                let home = self.reader.facts.home.clone();
                let path = at_home(text, &home).unwrap_or_else(|_| text.to_vec());
                if let Err(error) = Path::new(bu_sys::os_str(&path)).metadata() {
                    let why = bu_diag::file_error(&error);
                    let line = format!("Warning: Identity file {shown} not accessible: {why}.\n");
                    log::raw(line.as_bytes());
                    return Ok(());
                }
                self.reader.add("identityfile", text);
            }
            b'J' => {
                if settings.has("proxyjump") {
                    return Err(fail("Only a single -J option is permitted (use commas to separate multiple jump hops)"));
                }
                if settings.has("proxycommand") {
                    return Err(fail("Cannot specify -J with ProxyCommand"));
                }
                match jumps(text) {
                    Ok(Some(jumps)) => settings.set("proxyjump", jumps),
                    Ok(None) => settings.set("proxycommand", "none"),
                    Err(_) => return Err(fail("Invalid -J argument")),
                }
            }
            b'l' => settings.fill("user", text),
            b'O' => {
                let known = [
                    "check", "forward", "cancel", "proxy", "stop", "exit", "conninfo", "channels",
                ];
                if !known.contains(&&*shown) {
                    return Err(fail("Invalid multiplex command."));
                }
                self.refused = refuse("connections are not shared");
            }
            b'o' => {
                if !self.reader.option(text) {
                    return Err(Exit(255));
                }
            }
            b'P' => settings.fill("tag", text),
            b'p' => {
                let port = checked("port").map_err(|why| wrong(why.trim_end_matches('.')))?;
                settings.fill("port", port);
            }
            b'Q' => {
                self.query.get_or_insert(text.to_vec());
            }
            b'S' => settings.set("controlpath", text),
            b'W' => {
                let to = target(text).ok_or_else(|| {
                    wrong(&format!("Bad stdio forwarding specification '{shown}'"))
                })?;
                if self.straight.replace(to).is_some() {
                    return Err(fail("stdio forward already specified"));
                }
                settings.set("requesttty", "false");
                settings.set("sessiontype", "none");
                settings.fill("exitonforwardfailure", "yes");
                settings.fill("clearallforwardings", "yes");
            }
            _ => {
                let device = keywords::tunnel(&shown)
                    .ok_or_else(|| wrong(&format!("Bad tun device '{shown}'")))?;
                settings.fill("tunnel", "point-to-point");
                settings.set("tunneldevice", device);
            }
        }
        Ok(())
    }
}

fn all_of(host: &[u8]) -> Tokens {
    let mut tokens = Tokens::default();
    tokens.set(b'h', host);
    tokens
}
impl Plan {
    /// Bring the values into the form in which they are used.
    fn settle(&mut self) -> Result<(), Exit> {
        let (settings, facts) = (&mut self.settings, &self.facts);
        let kind = settings.word("sessiontype").to_vec();
        let nothing = self.command.is_empty() && !settings.has("remotecommand");
        if settings.some("remotecommand").is_some() && !self.command.is_empty() {
            return Err(fail("Cannot execute command-line and remote command."));
        }
        if settings.yes("forkafterauthentication") {
            if nothing && kind != b"none" {
                return Err(fail(
                    "Cannot fork into background without a command to execute.",
                ));
            }
            settings.set("stdinnull", "yes");
        }
        // A terminal is for a shell, and for whoever asks for one. Only `force` gives one to a
        // session whose input is none.
        let here = bu_sys::terminal_attributes(io::stdin().as_fd()).is_ok();
        let wish = settings.word("requesttty").to_vec();
        self.terminal = match &wish[..] {
            b"force" => true,
            b"true" => true,
            b"false" => false,
            _ => nothing && kind == b"default",
        } && kind != b"none";
        if self.terminal && wish != b"force" && (!here || settings.yes("stdinnull")) {
            self.lost = !here;
            self.terminal = false;
        }

        if let [own] = settings.all("hostname") {
            let host = all_of(&facts.host).expand(own, false);
            host.map_err(|why| fail(&format!("Hostname: {why}")))?;
        }
        let host = settings.host(facts).to_ascii_lowercase();
        // An address has one form, whatever the user writes.
        let text = std::str::from_utf8(&host).unwrap_or_default();
        let number = bu_inet::inet_aton(text.as_bytes()).map(|ip| ip.to_string());
        let number = number.or_else(|| bu_inet::parse_ip(&host).map(|ip| ip.to_string()));
        settings.set("hostname", number.map_or(host, String::into_bytes));
        let all = tokens(settings, facts);
        let user = all.only(b"Ldhijklnpu").expand(&settings.user(facts), true);
        let user = user.map_err(|why| fail(&format!("User: {why}")))?;
        if !user.is_empty() && !user_is_plain(&user) {
            return Err(fail("remote username contains invalid characters"));
        }
        settings.set("user", user);
        if settings.yes("clearallforwardings") {
            settings.forwards.clear();
        }
        if settings.number("connectionattempts") == 0 {
            return Err(fail("Invalid number of ConnectionAttempts"));
        }
        if settings.yes("batchmode") {
            settings.fill("serveraliveinterval", "300");
        }
        if !settings.has("identityfile") {
            let usual = keywords::IDENTITIES.map(|path| path.as_bytes().to_vec());
            settings.put("identityfile", usual.to_vec());
        }
        if settings.has("userknownhostsfile") || settings.word("verifyhostkeydns") != b"false" {
            settings.fill("updatehostkeys", "false");
        }
        if !settings.has("userknownhostsfile") {
            let usual = row_of("userknownhostsfile").usual.split(' ');
            let usual = usual.map(|path| path.as_bytes().to_vec()).collect();
            settings.put("userknownhostsfile", usual);
        }
        for name in [
            "ciphers",
            "macs",
            "kexalgorithms",
            "hostkeyalgorithms",
            "hostbasedacceptedalgorithms",
            "casignaturealgorithms",
            "pubkeyacceptedalgorithms",
        ] {
            if !settings.has(name) {
                let keywords::Form::List(family, _) = row_of(name).form else {
                    continue;
                };
                settings.set(name, keywords::usual_list(family));
            }
        }

        // What the values stand for.
        let all = tokens(settings, facts);
        for forward in &mut settings.forwards {
            for place in [Some(&mut forward.from), forward.to.as_mut()] {
                if let Some(Place::Path(path)) = place {
                    let whole = all.expand(path, true);
                    *path = whole.map_err(|why| fail(&format!("forwarding: {why}")))?;
                }
            }
        }
        if settings.word("versionaddendum") == b"none" {
            settings.set("versionaddendum", "");
        }
        for name in [
            "controlpath",
            "identityagent",
            "revokedhostkeys",
            "userknownhostsfile",
            "versionaddendum",
        ] {
            if !settings.has(name) {
                continue;
            }
            let mut values = Vec::new();
            for text in settings.all(name) {
                let variable = text.starts_with(b"$") && !text.starts_with(b"${");
                if name == "identityagent" && variable {
                    values.push(text.clone());
                    continue;
                }
                let whole = match name {
                    "versionaddendum" => Ok(text.clone()),
                    _ => at_home(text, &facts.home),
                };
                let text = whole
                    .and_then(|text| all.expand(&text, true))
                    .map_err(|why| fail(&format!("{name}: {why}")))?;
                values.push(text);
            }
            let row = keywords::row_of(name).name;
            settings.put(row, values);
        }
        if let Some(path) = settings
            .some("forwardagent")
            .filter(|own| !matches!(*own, b"yes" | b"no"))
        {
            // $NAME is a variable that has the path.
            let path = match path
                .strip_prefix(b"$")
                .filter(|name| !name.starts_with(b"{"))
            {
                Some(_) => path.to_vec(),
                None => at_home(path, &facts.home)
                    .and_then(|path| all.expand(&path, true))
                    .map_err(|why| fail(&format!("ForwardAgent: {why}")))?,
            };
            // Without a socket there is nothing to forward.
            let socket = match path
                .strip_prefix(b"$")
                .filter(|name| !name.starts_with(b"{"))
            {
                Some(name) => std::env::var_os(bu_sys::os_str(name)).map(OsStringExt::into_vec),
                None => Some(path.clone()),
            };
            let there = socket.map(|path| Path::new(bu_sys::os_str(&path)).metadata());
            if let Some(Err(error)) = there {
                let path = shown(&path);
                let why = bu_diag::file_error(&error);
                log::error(&format!(
                    "Cannot forward agent socket path \"{path}\": {why}"
                ));
            }
            settings.set("forwardagent", path);
        }
        if let Some(command) = settings.some("remotecommand") {
            let command = all.expand(command, false);
            let command = command.map_err(|why| fail(&format!("RemoteCommand: {why}")))?;
            self.command = command.clone();
            settings.set("remotecommand", command);
        }
        Ok(())
    }

    /// Say what this ssh does not have of all that is asked for. Nothing is left out in silence.
    pub fn refused(&self) -> Option<String> {
        if self.settings.word("sessiontype") == b"subsystem" && self.command.is_empty() {
            return Some("You must specify a subsystem to invoke.".into());
        }
        let settings = &self.settings;
        let no = |what: &str, why: &str| Some(format!("ssh: {what} is not supported: {why}"));
        for (name, shown, why) in [
            (
                "canonicalizehostname",
                "CanonicalizeHostname",
                "write the whole name of the host",
            ),
            (
                "checkhostip",
                "CheckHostIP",
                "only names of hosts are looked up",
            ),
            (
                "gssapikeyexchange",
                "GSSAPIKeyExchange",
                "there is no GSSAPI",
            ),
            (
                "hostbasedauthentication",
                "HostbasedAuthentication",
                "use a key",
            ),
            (
                "proxyusefdpass",
                "ProxyUseFdpass",
                "ProxyCommand has to carry the data",
            ),
            (
                "verifyhostkeydns",
                "VerifyHostKeyDNS",
                "keys of hosts are not looked up in DNS",
            ),
            (
                "visualhostkey",
                "VisualHostKey",
                "keys are shown by their fingerprints",
            ),
            (
                "obscurekeystroketiming",
                "ObscureKeystrokeTiming",
                "keys go out as they come",
            ),
            ("tunnel", "Tunnel", "use -L, -R, or -D"),
            ("addkeystoagent", "AddKeysToAgent", "use ssh-add"),
        ] {
            if !matches!(settings.word(name), b"no" | b"false") {
                return no(shown, why);
            }
        }
        if settings.word("pubkeyauthentication") == b"host-bound" {
            // The original logs in all the same where the server has no such logins. Here none has.
            return no(
                "PubkeyAuthentication host-bound",
                "logins do not name the key of the host",
            );
        }
        if settings.word("controlmaster") != b"false" {
            return no("ControlMaster", "connections are not shared");
        }
        if let Some(path) = settings.some("controlpath") {
            // Without anyone who listens there, the original makes a connection of its own too.
            if Path::new(bu_sys::os_str(path)).exists() {
                return no(
                    "ControlPath",
                    "connections are not shared, and there is one",
                );
            }
        }
        for (name, shown, why) in [
            (
                "pkcs11provider",
                "PKCS11Provider",
                "use an agent for the keys of a token",
            ),
            (
                "knownhostscommand",
                "KnownHostsCommand",
                "use a file of known hosts",
            ),
            ("logverbose", "LogVerbose", "use -vvv"),
        ] {
            if settings.some(name).is_some() {
                return no(shown, why);
            }
        }
        if settings.word("securitykeyprovider") != b"internal" {
            return no(
                "SecurityKeyProvider",
                "use an agent for the keys of a token",
            );
        }
        let display = std::env::var_os("DISPLAY").is_some_and(|name| !name.as_bytes().is_empty());
        if settings.yes("forwardx11") && display {
            return no("ForwardX11", "programs of X cannot reach your display");
        }
        None
    }
}
