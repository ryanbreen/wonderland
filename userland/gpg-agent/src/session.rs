//! One program that talks to the agent, and the commands that it can give (the manual of GnuPG,
//! "Agent's Assuan Protocol", and what the agent of Debian says to HELP).
use crate::{
    ask::{Client, Mode, Question, Use},
    cache::{Kind, Typed},
    keys::{failed, Wish},
    list, Agent, Result, LIKE,
};
use bu_assuan::{
    fault::{self, Fault, AGENT},
    talk::{options, split},
    wire::{plain, word},
};
use bu_cipher::{aes::Aes, wrap};
use bu_pgp::{
    algorithm::{self, Hash},
    key::PublicKey,
    private::Make,
    say::{hex, seconds, unhex},
    sexp::{atom, pair, Item},
    store::{self, Form, Kept, Loose, Over},
};
use bu_secret::Secret;
use std::sync::{atomic::Ordering, PoisonError};

/// The commands in the words of the manual.
const HELP: &[&str] = &[
    "NOP",
    "CANCEL",
    "OPTION NAME[=VALUE]",
    "BYE",
    "AUTH",
    "RESET",
    "END",
    "HELP [COMMAND]",
    "GETEVENTCOUNTER",
    "ISTRUSTED FINGERPRINT",
    "HAVEKEY GRIP... | --list[=N] | --info GRIP",
    "KEYINFO [--list | --ssh-list] [--data] [--ssh-fpr[=HASH]] [--with-ssh] [--need-attr=NAME] [GRIP]",
    "SIGKEY GRIP",
    "SETKEY GRIP",
    "SETKEYDESC TEXT",
    "SETHASH NUMBER|--hash=NAME DIGEST",
    "PKSIGN [NONCE]",
    "PKDECRYPT",
    "GENKEY [--no-protection] [--preset] [--inq-passwd] [--passwd-nonce=N] [--timestamp=TIME] [NONCE]",
    "READKEY [--no-data] [--format=ssh] GRIP | --card KEY",
    "GET_PASSPHRASE [--data] [--check] [--no-ask] [--repeat[=N]] [--newsymkey] ID [ERROR PROMPT TEXT]",
    "PRESET_PASSPHRASE [--inquire] [--restricted] GRIP SECONDS [PASSPHRASE]",
    "CLEAR_PASSPHRASE [--mode=normal|ssh] ID",
    "GET_CONFIRMATION TEXT",
    "LISTTRUSTED",
    "MARKTRUSTED FINGERPRINT S|P NAME",
    "LEARN [--send] [--sendinfo] [--force]",
    "PASSWD [--cache-nonce=N] [--passwd-nonce=N] [--preset] [--verify] GRIP",
    "INPUT",
    "OUTPUT",
    "SCD COMMAND",
    "KEYTOCARD [--force] [--replaces=OLD] GRIP SERIAL KEY [TIME [WRAPS]]",
    "KEYWRAP_KEY [--clear] --import|--export",
    "IMPORT_KEY [--unattended] [--force] [--timestamp=TIME] [NONCE]",
    "EXPORT_KEY [--cache-nonce=N] [--openpgp | --mode1003] GRIP",
    "DELETE_KEY [--force | --stub-only] GRIP",
    "GET_SECRET NAME",
    "PUT_SECRET [--clear] NAME SECONDS [SECRET]",
    "GETVAL NAME",
    "PUTVAL NAME [VALUE]",
    "UPDATESTARTUPTTY",
    "KILLAGENT",
    "RELOADAGENT",
    "GETINFO WHAT",
    "KEYATTR [--delete] GRIP NAME: [VALUE]",
];
/// What a program elsewhere may do: use the keys that it can name. Nothing here shows the user a text
/// that it chose, or gives it what the user types.
const FOR_ALL: [&str; 15] = [
    "GETINFO",
    "HAVEKEY",
    "KEYINFO",
    "SIGKEY",
    "SETKEY",
    "SETKEYDESC",
    "SETHASH",
    "PKSIGN",
    "PKDECRYPT",
    "ISTRUSTED",
    "SCD",
    "RESET",
    "NOP",
    "BYE",
    "HELP",
];

fn bad(extra: &'static str) -> Fault {
    Fault::new(AGENT, fault::ARGUMENT).with(extra)
}
fn gone(_: std::io::Error) -> Fault {
    Fault::new(AGENT, fault::WRITE)
}
pub fn text(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).into_owned()
}
/// A keygrip, or the digits of a fingerprint.
fn digits(raw: &[u8], sizes: &[usize], extra: &'static str) -> Result<Vec<u8>> {
    let own = raw.trim_ascii();
    if own.iter().any(|b| !b.is_ascii_hexdigit()) {
        return Err(bad("invalid hexstring"));
    }
    let own = unhex(own).filter(|own| sizes.contains(&own.len()));
    own.ok_or_else(|| bad(extra))
}
pub fn grip(raw: &[u8]) -> Result<Vec<u8>> {
    digits(raw, &[20], "invalid length of keygrip")
}
fn number(raw: &[u8]) -> Option<i64> {
    std::str::from_utf8(raw).ok()?.trim().parse().ok()
}
/// A number that no program can take for one below zero.
fn signed(raw: &[u8]) -> Vec<u8> {
    let own = algorithm::plain(raw);
    let zero = own.first().is_none_or(|b| b & 128 != 0);
    [&[0][..usize::from(zero)], own].concat()
}
fn filled(raw: &[u8], size: usize) -> Vec<u8> {
    let mut own = vec![0; size.saturating_sub(raw.len())];
    own.extend(raw);
    own
}
pub fn canonical(own: &Item) -> Secret {
    let mut out = Secret(Vec::with_capacity(own.size()));
    own.canonical(&mut out.0);
    out
}

#[derive(Default)]
pub struct Session {
    grip: Option<Vec<u8>>,
    about: String,
    hash: Option<(Hash, Vec<u8>)>,
    /// The keys around keys that come in, and that go out.
    wraps: [Option<Secret>; 2],
    /// For what GENKEY and PASSWD put into the cache.
    preset: Option<u32>,
    skips_cache: bool,
    ephemeral: bool,
    card: crate::card::Talk,
}
/// What becomes of the talk after a command.
enum Next {
    Goes(String),
    Ends,
}
impl From<()> for Next {
    fn from(_: ()) -> Self {
        Self::Goes(String::new())
    }
}

/// The words of a command, once its options are taken.
pub struct Words<'a> {
    given: Vec<(String, Option<String>)>,
    pub rest: &'a [u8],
}
impl<'a> Words<'a> {
    pub fn new(line: &'a [u8]) -> Self {
        let (given, rest) = options(line);
        Self { given, rest }
    }
    pub fn has(&self, name: &str) -> bool {
        self.given.iter().any(|own| own.0 == name)
    }
    pub fn value(&self, name: &str) -> &str {
        let own = self.given.iter().rev().find(|own| own.0 == name);
        own.and_then(|own| own.1.as_deref()).unwrap_or_default()
    }
    /// The keygrip that is all there is.
    pub fn grip(&self) -> Result<Vec<u8>> {
        grip(self.rest)
    }
    pub fn next(&mut self) -> Option<&'a [u8]> {
        let end = self.rest.iter().position(|b| *b == b' ');
        let (own, rest) = self.rest.split_at(end.unwrap_or(self.rest.len()));
        self.rest = rest.trim_ascii_start();
        (!own.is_empty()).then_some(own)
    }
}

/// Answer a program until it goes. This is whether the agent is to end.
pub fn serve(agent: &Agent, client: &mut Client) -> std::io::Result<()> {
    let mut own = Session::default();
    let hello = format!("Pleased to meet you, process {}", std::process::id());
    let Some(talk) = &mut client.talk else {
        return Ok(());
    };
    talk.ok(&hello)?;
    loop {
        let Some(talk) = &mut client.talk else {
            return Ok(());
        };
        let line = match talk.command() {
            Ok(Some(own)) => own,
            Ok(None) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                return talk.error(&Fault::new(AGENT, fault::LINE_TOO_LONG));
            }
            Err(e) => return Err(e),
        };
        let _busy = agent.busy();
        let (name, rest) = split(&line);
        let done = own.command(agent, client, &name, rest);
        bu_cipher::clear_stack();
        let Some(talk) = &mut client.talk else {
            return Ok(());
        };
        match done {
            Ok(Next::Goes(text)) => talk.ok(&text)?,
            Ok(Next::Ends) => return talk.ok("closing connection"),
            Err(e) => {
                if e.kind() != fault::NOT_FOUND {
                    agent.verbose(format_args!("command '{name}' failed: {}", e.text()));
                }
                talk.error(&e)?;
            }
        }
    }
}

impl Session {
    fn command(
        &mut self,
        agent: &Agent,
        client: &mut Client,
        name: &str,
        rest: &[u8],
    ) -> Result<Next> {
        let is_known = HELP.iter().any(|own| own.split(' ').next() == Some(name));
        if client.far && is_known && !FOR_ALL.contains(&name) {
            return Err(Fault::new(AGENT, fault::FORBIDDEN));
        }
        Ok(match name {
            "NOP" | "INPUT" | "OUTPUT" => ().into(),
            "BYE" => Next::Ends,
            "RESET" => {
                *self = Self::default();
                ().into()
            }
            "END" | "CANCEL" | "AUTH" => return Err(Fault::new(AGENT, fault::NOT_IMPLEMENTED)),
            "HELP" => self.help(client, rest)?.into(),
            "OPTION" => self.option(agent, client, rest)?.into(),
            "GETINFO" => self.info(agent, client, rest)?.into(),
            "GETEVENTCOUNTER" => {
                let all = [&agent.any, &agent.key, &agent.card];
                let [any, key, card] = all.map(|own| own.load(Ordering::Relaxed));
                status(client, "EVENTCOUNTER", &format!("{any} {key} {card}"))?.into()
            }
            "ISTRUSTED" => {
                let own = agent.trusts(&digits(rest, &[20, 32], "invalid fingerprint")?)?;
                flags(client, &own.flags)?.into()
            }
            "LISTTRUSTED" => {
                let all = agent.trusted(&agent.settings());
                let all = all.iter().filter(|own| own.is_trusted);
                let all: String = all.map(|own| format!("{own}\n")).collect();
                data(client, all.as_bytes())?.into()
            }
            "MARKTRUSTED" => self.trust(agent, client, rest)?.into(),
            "HAVEKEY" => self.have(agent, client, rest)?.into(),
            "KEYINFO" => list::info(agent, client, &Words::new(rest))?.into(),
            "SIGKEY" | "SETKEY" => {
                self.grip = None;
                self.grip = Some(grip(rest)?);
                ().into()
            }
            "SETKEYDESC" => {
                // An older form has more words, which are for nobody.
                let own = rest.split(|b| *b == b' ').next().unwrap_or_default();
                if own.is_empty() {
                    return Err(bad("no description given"));
                }
                self.about = text(&word(own));
                ().into()
            }
            "SETHASH" => self.set_hash(rest)?.into(),
            "PKSIGN" => self.sign(agent, client, rest)?.into(),
            "PKDECRYPT" => self.decrypt(agent, client)?.into(),
            "GENKEY" => self.generate(agent, client, rest)?.into(),
            "READKEY" => self.read(agent, client, rest)?.into(),
            "GET_PASSPHRASE" => Next::Goes(self.passphrase(agent, client, rest)?),
            "PRESET_PASSPHRASE" => self.preset(agent, client, rest)?.into(),
            "CLEAR_PASSPHRASE" => {
                let mut own = Words::new(rest);
                let (kind, letter) = match own.value("mode") {
                    "normal" => (Kind::Key, 'n'),
                    "ssh" => (Kind::Ssh, 's'),
                    _ => (Kind::User, 'u'),
                };
                let id = name_of(own.next())?;
                agent.forget(kind, client.far, &id);
                agent.forgets(client, (letter, &id));
                ().into()
            }
            "GET_CONFIRMATION" => {
                let own = text(&word(rest.split(|b| *b == b' ').next().unwrap_or_default()));
                if own.is_empty() || own == "X" {
                    return Err(bad("no description given"));
                }
                let question = Question {
                    about: &own,
                    ..Question::default()
                };
                agent.agrees(client, &question)?.into()
            }
            "PASSWD" => self.change(agent, client, rest)?.into(),
            "KEYWRAP_KEY" => self.wrap(client, rest)?.into(),
            "IMPORT_KEY" => self.import(agent, client, rest)?.into(),
            "EXPORT_KEY" => self.export(agent, client, rest)?.into(),
            "DELETE_KEY" => self.delete(agent, client, rest)?.into(),
            "GET_SECRET" => {
                let own = agent.cached(Kind::Value, false, &text(rest));
                let own = own.ok_or(Fault::new(AGENT, fault::NO_DATA))?;
                data(client, &own)?.into()
            }
            "PUT_SECRET" => self.put_secret(agent, client, rest)?.into(),
            "GETVAL" | "PUTVAL" => values(agent, client, name == "PUTVAL", rest)?.into(),
            "UPDATESTARTUPTTY" => {
                let mut own = agent.front.lock().unwrap_or_else(PoisonError::into_inner);
                *own = client.front.clone();
                ().into()
            }
            "KILLAGENT" => {
                if !agent.is_daemon {
                    return Err(Fault::new(AGENT, fault::NOT_SUPPORTED));
                }
                agent.end();
                Next::Ends
            }
            "RELOADAGENT" => agent.reload().into(),
            "KEYATTR" => self.attribute(agent, client, rest)?.into(),
            "SCD" => self.card.command(agent, client, rest)?.into(),
            "LEARN" => agent.learn(client, &Words::new(rest))?.into(),
            "KEYTOCARD" => {
                let about = std::mem::take(&mut self.about);
                agent.to_card(client, &about, Words::new(rest))?.into()
            }
            _ => return Err(Fault::new(AGENT, fault::UNKNOWN)),
        })
    }
    fn help(&self, client: &mut Client, rest: &[u8]) -> Result<()> {
        let name = text(rest.trim_ascii()).to_ascii_uppercase();
        let is_it = |own: &&&str| name.is_empty() || own.split(' ').next() == Some(&name);
        let all: Vec<_> = HELP.iter().filter(is_it).collect();
        if all.is_empty() {
            return Err(Fault::new(AGENT, fault::UNKNOWN_COMMAND));
        }
        let talk = client
            .talk
            .as_mut()
            .ok_or(Fault::new(AGENT, fault::INTERNAL))?;
        all.iter()
            .try_for_each(|own| talk.remark(own))
            .map_err(gone)
    }
    fn option(&mut self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let syntax = |extra| Err(Fault::new(AGENT, fault::SYNTAX).with(extra));
        if rest.is_empty() {
            return syntax("argument required");
        }
        let own = text(rest);
        let (name, value) = match own.split_once('=') {
            Some((name, value)) => (name.trim(), value.trim_start()),
            None => match own.split_once(' ') {
                Some((name, value)) => (name, value.trim_start()),
                None => (own.trim(), ""),
            },
        };
        let name = name.strip_prefix("--").unwrap_or(name);
        if name.is_empty() {
            return syntax("no option name given");
        }
        let invalid = Err(Fault::new(AGENT, fault::INVALID_VALUE));
        let some = || (!value.is_empty()).then(|| value.to_owned());
        let front = &mut client.front;
        let seconds = || number(value.as_bytes()).map(|own| own.clamp(0, 1 << 31) as u32);
        match name {
            "ttyname" => drop(front.set("GPG_TTY", some())),
            "ttytype" => drop(front.set("TERM", some())),
            "display" => drop(front.set("DISPLAY", some())),
            "xauthority" => drop(front.set("XAUTHORITY", some())),
            "pinentry-user-data" => drop(front.set("PINENTRY_USER_DATA", some())),
            "lc-ctype" => front.ctype = value.into(),
            "lc-messages" => front.messages = value.into(),
            "putenv" => match value.split_once('=') {
                _ if value.is_empty() => return invalid,
                Some((name, own)) => drop(front.set(name, Some(own.into()))),
                None => drop(front.set(value, None)),
            },
            "allow-pinentry-notify" => client.notify = true,
            "use-cache-for-signing" => self.skips_cache = value == "0",
            "cache-ttl-opt-preset" => self.preset = seconds(),
            "agent-awareness" | "s2k-count" => {}
            "ephemeral" => self.ephemeral = seconds().is_some_and(|own| own > 0),
            "pinentry-mode" => {
                let set = agent.settings();
                let loops = set.switch(
                    "allow-loopback-pinentry",
                    "no-allow-loopback-pinentry",
                    true,
                );
                client.mode = match value {
                    "ask" | "default" => Mode::Ask,
                    "cancel" => Mode::Cancel,
                    "error" => Mode::Error,
                    "loopback" if !loops => {
                        return Err(Fault::new(AGENT, fault::NOT_SUPPORTED));
                    }
                    "loopback" => Mode::Loopback,
                    _ => return invalid,
                };
            }
            "pretend-request-origin" => match value {
                "none" | "local" => {}
                "remote" | "browser" => client.far = true,
                _ => {
                    // It is not one of ours, whatever it is.
                    client.far = true;
                    return invalid;
                }
            },
            _ => return Err(Fault::new(AGENT, fault::UNKNOWN_OPTION)),
        }
        Ok(())
    }
    fn info(&self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let what = text(rest);
        let yes = |own: bool| match own {
            true => Ok(()),
            false => Err(Fault::new(AGENT, fault::FALSE)),
        };
        let mut words = what.split_ascii_whitespace();
        let first = words.next().unwrap_or_default();
        let socket = |name: &str| match agent.is_daemon {
            true => Ok(text(
                agent.sockets.path(name).as_os_str().as_encoded_bytes(),
            )),
            false => Err(Fault::new(AGENT, fault::NO_DATA)),
        };
        let own = match first {
            "version" => LIKE.into(),
            "restricted" => return yes(client.far),
            _ if client.far => return Err(Fault::new(AGENT, fault::FORBIDDEN)),
            "pid" => std::process::id().to_string(),
            "socket_name" => socket(bu_assuan::place::AGENT)?,
            "ssh_socket_name" => socket(bu_assuan::place::SSH)?,
            "scd_running" => return yes(agent.cards.are_used()),
            "s2k_count" => store::effort().to_string(),
            "s2k_count_cal" => store::measured().to_string(),
            "s2k_time" => {
                let start = std::time::Instant::now();
                store::spend();
                start.elapsed().as_millis().to_string()
            }
            "std_env_names" => crate::ask::NAMES.map(|own| format!("{own}\0")).concat(),
            "std_session_env" | "std_startup_env" => {
                let start = agent.front.lock().unwrap_or_else(PoisonError::into_inner);
                let own = match first {
                    "std_session_env" => &client.front,
                    _ => &*start,
                };
                own.names
                    .iter()
                    .map(|own| format!("{}={}\0", own.0, own.1))
                    .collect()
            }
            "getenv" => {
                let own = words.next().and_then(|own| client.front.names.get(own));
                own.cloned()
                    .ok_or(Fault::new(AGENT, fault::NOT_FOUND).with("No such envvar"))?
            }
            "connections" => agent.clients.load(Ordering::Relaxed).to_string(),
            "jent_active" => return yes(false),
            "ephemeral" => return yes(self.ephemeral),
            "cmd_has_option" => {
                let own = (
                    words.next().unwrap_or_default(),
                    words.next().unwrap_or_default(),
                );
                let is_new = ["repeat", "newsymkey"].contains(&own.1);
                return yes(own.0 == "GET_PASSPHRASE" && is_new);
            }
            _ => return Err(bad("unknown value for WHAT")),
        };
        data(client, own.as_bytes())
    }
    fn trust(&self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let set = agent.settings();
        let allowed = set.switch("allow-mark-trusted", "no-allow-mark-trusted", true);
        if !allowed || set.has("no-user-trustlist") {
            return Err(Fault::new(AGENT, fault::NOT_SUPPORTED));
        }
        let mut words = Words::new(rest);
        let print = words.next().unwrap_or_default();
        let print = digits(print, &[20, 32], "invalid fingerprint")?;
        let (letter, name) = match (words.next(), text(&word(words.rest))) {
            (Some(own @ (b"S" | b"P")), name) if !name.is_empty() => (char::from(own[0]), name),
            _ => return Err(bad("invalid flag - must be P or S")),
        };
        if agent.trusts(&print).is_err() {
            agent.trust(client, &print, letter, &name)?;
            return Ok(());
        }
        flags(client, &agent.trusts(&print)?.flags)
    }
    fn have(&self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let mut words = Words::new(rest);
        if words.has("list") {
            if client.far {
                return Err(Fault::new(AGENT, fault::FORBIDDEN));
            }
            let mut all = agent.store.grips();
            for (_, _, own) in agent.card_keys().map(|own| own.1).unwrap_or_default() {
                if !all.contains(&own) {
                    all.push(own);
                }
            }
            let most = number(words.value("list").as_bytes()).filter(|own| *own > 0);
            let most = most.unwrap_or(i64::MAX) as usize;
            let is_short = all.len() > most;
            all.truncate(most);
            data(client, &all.concat())?;
            return match is_short {
                true => Err(Fault::new(AGENT, fault::TRUNCATED)),
                false => Ok(()),
            };
        }
        let none = || Err(Fault::new(AGENT, fault::NO_SECRET));
        if words.has("info") {
            let own = grip(words.rest)?;
            let Ok((_, kept)) = agent.found(&own) else {
                return none();
            };
            let own = match kept.form {
                Form::Open(_) => "clear",
                Form::Card(_) => "shadowed",
                _ => "protected",
            };
            return status(client, "KEYFILEINFO", own);
        }
        let mut is_there = false;
        let first = grip(words.next().unwrap_or_default())?;
        let mut next = Some(first);
        while let Some(own) = next {
            is_there |= agent.store.path(&own).exists();
            next = words.next().map(grip).transpose()?;
        }
        let all = [text(rest)];
        if !is_there {
            // The card in the reader may have what no file knows of.
            let all = all[0].split_ascii_whitespace().filter_map(|own| unhex(own.as_bytes()));
            let known = agent.card_keys().map(|own| own.1).unwrap_or_default();
            let mut all = all.filter(|own| known.iter().any(|key| key.2 == *own));
            is_there = all.next().is_some();
        }
        if is_there {
            Ok(())
        } else {
            none()
        }
    }
    fn set_hash(&mut self, rest: &[u8]) -> Result<()> {
        let mut words = Words::new(rest);
        let not = || Fault::new(AGENT, fault::NO_ALGORITHM);
        if words.has("inquire") || words.has("pss") {
            return Err(Fault::new(AGENT, fault::NOT_IMPLEMENTED));
        }
        let hash = match words.value("hash") {
            "" => {
                let own = number(words.next().unwrap_or_default()).ok_or_else(not)?;
                let own = u8::try_from(own).ok().map(Hash);
                own.filter(|own| own.size() > 0).ok_or_else(not)?
            }
            name => {
                let own = Hash::named(name.as_bytes()).filter(|_| !name.starts_with(['h', 'H']));
                own.ok_or_else(|| bad("invalid hash algorithm"))?
            }
        };
        self.hash = None;
        let own = digits(words.rest, &[hash.size()], "unsupported length of hash")?;
        self.hash = Some((hash, own));
        Ok(())
    }
    fn sign(&mut self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let none = Fault::new(AGENT, fault::NO_SECRET);
        let grip = self.grip.clone().ok_or(none)?;
        let about = std::mem::take(&mut self.about);
        // A key that is not there says more than a digest that is not.
        if agent.found(&grip).is_err() && !agent.has_card_with(&grip) {
            return Err(Fault::new(AGENT, fault::NO_SECRET));
        }
        let Some((hash, digest)) = &self.hash else {
            return Err(Fault::new(1, fault::NO_HASH));
        };
        let mut words = Words::new(rest);
        let nonce = text(words.next().unwrap_or_default());
        let wish = Wish {
            nonce: &nonce,
            about: &about,
            uses: true,
            signs: true,
            skips_cache: self.skips_cache,
            ..Wish::of(&grip)
        };
        let (key, made) = agent.signature(client, &wish, *hash, digest)?;
        let modulus = algorithm::plain(key.numbers.first().map_or(&[][..], |own| own)).len();
        let (name, all) = match (key.algorithm, &made[..]) {
            (algorithm::EDDSA, [r, s]) => {
                let size = key
                    .curve()
                    .map_or(32, |own| if own.bits == 448 { 57 } else { 32 });
                (
                    "eddsa",
                    vec![("r", filled(r, size)), ("s", filled(s, size))],
                )
            }
            (algorithm::ECDSA, [r, s]) => ("ecdsa", vec![("r", signed(r)), ("s", signed(s))]),
            (algorithm::DSA, [r, s]) => ("dsa", vec![("r", signed(r)), ("s", signed(s))]),
            (_, [s]) => ("rsa", vec![("s", filled(s, modulus))]),
            _ => return Err(Fault::new(AGENT, fault::INTERNAL)),
        };
        let mut list = vec![atom(name)];
        list.extend(all.iter().map(|(name, own)| pair(name, own)));
        let own = Item::List(vec![atom("sig-val"), Item::List(list)]);
        data(client, &canonical(&own))
    }
    fn decrypt(&mut self, agent: &Agent, client: &mut Client) -> Result<()> {
        let raw = inquire(client, "CIPHERTEXT", 4096, true)?;
        let about = std::mem::take(&mut self.about);
        let none = Fault::new(AGENT, fault::NO_SECRET);
        let grip = self.grip.clone().ok_or(none)?;
        let wrong = || Fault::new(AGENT, fault::INVALID_DATA);
        let list = Item::read(&raw).filter(|own| own.name() == b"enc-val");
        let list = list.ok_or(Fault::new(1, fault::INVALID_OBJECT))?;
        let mut inner = list.list().unwrap_or_default().iter().skip(1);
        let inner = inner.find(|own| own.name() != b"flags").ok_or_else(wrong)?;
        let wish = Wish {
            about: &about,
            uses: true,
            ..Wish::of(&grip)
        };
        if let Some((_, shadow)) = agent.in_card(client, &wish)? {
            let made = agent.card_open(client, &shadow, inner)?;
            // The card took the padding away.
            status(client, "PADDING", "0")?;
            return value(client, &made);
        }
        let own = agent.open(client, &wish)?;
        let of = |name: &str| inner.value(name).map(<[u8]>::to_vec).ok_or_else(wrong);
        let not = || Fault::new(AGENT, fault::BAD_KEY);
        let made = match (inner.name(), own.key.key.algorithm) {
            (b"rsa", _) => own.key.opened(&[of("a")?]).ok_or_else(not)?,
            (b"elg", _) => own.key.opened(&[of("a")?, of("b")?]).ok_or_else(not)?,
            (b"ecdh", algorithm::ECDH | algorithm::ECDSA) => {
                let mut own = own.key.shared(&of("e")?).ok_or_else(not)?;
                // A point of its own form is told from others by a sign in front.
                if own.len() % 2 == 0 {
                    let mut all = Secret(Vec::with_capacity(own.len() + 1));
                    all.0.push(0x40);
                    all.0.extend(&own[..]);
                    own = all;
                }
                own
            }
            _ => return Err(wrong()),
        };
        let made = match inner.name() {
            b"ecdh" => made,
            _ => Secret(signed(&made)),
        };
        value(client, &made)
    }
    /// The passphrase for a new key, and whether it came from somewhere else than its user.
    fn fresh(agent: &Agent, client: &mut Client, words: &Words<'_>, nonce: &str) -> Result<Typed> {
        for name in [words.value("passwd-nonce"), nonce] {
            if name.is_empty() {
                continue;
            }
            if let Some(own) = agent.cached(Kind::Nonce, false, name) {
                return Ok(own);
            }
        }
        let question = Question {
            about: "Please enter the passphrase to\nprotect your new key",
            ..Question::default()
        };
        let own = agent.new_word(client, &question, Use::Key)?;
        Ok(Typed::now(own))
    }
    /// Tell the name under which the passphrase is for the next commands.
    fn tell_nonce(agent: &Agent, client: &mut Client, old: &str, word: &Typed) -> Result<()> {
        if word.is_empty() {
            return Ok(());
        }
        let own = match old {
            "" => agent.nonce(word)?,
            // The program can have a name of its own for it.
            own => {
                agent.remember(Kind::Nonce, false, own, word, None);
                own.into()
            }
        };
        status(client, "CACHE_NONCE", &own)
    }
    fn generate(&self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let mut words = Words::new(rest);
        let nonce = text(words.next().unwrap_or_default());
        let created = time(words.value("timestamp"))?;
        let raw = inquire(client, "KEYPARAM", 1024, true)?;
        let word = match (words.has("no-protection"), words.has("inq-passwd")) {
            (true, _) => Typed::now(Secret(Vec::new())),
            (_, true) => Typed::now(inquire(client, "NEWPASSWD", 255, false)?),
            _ => Self::fresh(agent, client, &words, &nonce)?,
        };
        let make = made_of(&raw)?;
        let key = make.key(0).map_err(failed)?;
        let grip = key
            .key
            .keygrip()
            .ok_or(Fault::new(AGENT, fault::INTERNAL))?;
        let mut key = key;
        key.key.created = created;
        if !self.ephemeral {
            agent.save(&key, &word, None, Over::Nothing)?;
        }
        let name = hex(&grip);
        if words.has("preset") {
            agent.remember(Kind::Key, false, &name, &word, self.preset);
        }
        status(client, "KEYGRIP", &name)?;
        Self::tell_nonce(agent, client, &nonce, &word)?;
        let own = public(&key.key).ok_or(Fault::new(AGENT, fault::INTERNAL))?;
        data(client, &canonical(&own))
    }
    fn read(&self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let mut words = Words::new(rest);
        if words.has("card") {
            return agent.card_key(client, &mut words);
        }
        let grip = grip(words.rest)?;
        let Ok((key, _)) = agent.found(&grip) else {
            return Err(Fault::new(AGENT, fault::NO_FILE));
        };
        if words.has("no-data") {
            return Ok(());
        }
        let not = || Fault::new(AGENT, fault::NO_ALGORITHM);
        if words.value("format") == "ssh" {
            let own = for_ssh(&key, "(none)").ok_or_else(not)?;
            return data(client, own.as_bytes());
        }
        let own = public(&key).ok_or_else(not)?;
        data(client, &canonical(&own))
    }
    fn passphrase(&self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<String> {
        let mut words = Words::new(rest);
        let id = name_of(words.next())?;
        // An X stands for nothing.
        let mut next = || {
            let own = text(&word(words.next()?));
            Some(if own == "X" { String::new() } else { own })
        };
        let (error, prompt) = (next(), next());
        let about = next().ok_or_else(|| bad("no description given"))?;
        let known = (id != "X").then(|| agent.cached(Kind::User, client.far, &id));
        let own = match known.flatten() {
            Some(own) => own,
            None if words.has("no-ask") => return Err(Fault::new(AGENT, fault::NO_DATA)),
            None => {
                let twice = words.has("repeat") && words.value("repeat") != "0";
                let question = Question {
                    about: &about,
                    prompt: prompt.as_deref().unwrap_or_default(),
                    error: error.as_deref().unwrap_or_default(),
                    item: (id != "X").then_some(('u', &id)),
                    twice,
                    ..Question::default()
                };
                let own = match (words.has("check"), words.has("newsymkey")) {
                    (_, true) => agent.new_word(client, &question, Use::Message)?,
                    (true, _) => agent.new_word(client, &question, Use::Other)?,
                    _ => agent.word(client, &question)?,
                };
                let own = Typed::now(own);
                // A program that answered itself has it, and needs no other memory.
                if id != "X" && client.mode != Mode::Loopback {
                    agent.remember(Kind::User, client.far, &id, &own, None);
                }
                own
            }
        };
        if words.has("data") {
            data(client, &own)?;
            return Ok(String::new());
        }
        Ok(hex(&own))
    }
    fn preset(&self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        if !agent.settings().has("allow-preset-passphrase") {
            let own = Fault::new(AGENT, fault::NOT_SUPPORTED);
            return Err(own.with("no --allow-preset-passphrase"));
        }
        let mut words = Words::new(rest);
        let id = text(words.next().unwrap_or_default());
        let time = words
            .next()
            .ok_or(Fault::new(AGENT, fault::MISSING_VALUE))?;
        if number(time) != Some(-1) {
            return Err(Fault::new(AGENT, fault::NOT_IMPLEMENTED));
        }
        let own = match words.next() {
            _ if words.has("inquire") => inquire(client, "PASSPHRASE", 480, true)?,
            Some(own) => {
                if own.len() % 2 == 1 && own.iter().all(u8::is_ascii_hexdigit) {
                    return Err(bad("odd number of digits"));
                }
                let own = unhex(own).map(Secret);
                own.ok_or_else(|| bad("invalid hexstring"))?
            }
            None => {
                let own = Fault::new(AGENT, fault::NOT_IMPLEMENTED);
                return Err(own.with("passphrase is required"));
            }
        };
        let own = Typed::now(own);
        let far = words.has("restricted");
        // It stays until the longest time for all is over.
        agent.remember(Kind::Key, far, &id, &own, Some(u32::MAX));
        if let Some(grip) = unhex(id.as_bytes()).filter(|own| own.len() == 20) {
            if agent.entries().iter().any(|own| own.grip == grip) {
                agent.remember(Kind::Ssh, far, &id, &own, Some(u32::MAX));
            }
        }
        Ok(())
    }
    fn change(&self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let words = Words::new(rest);
        let grip = grip(words.rest)?;
        let name = hex(&grip);
        let own = agent.open(
            client,
            &Wish {
                nonce: words.value("cache-nonce"),
                about: &self.about,
                anew: true,
                ..Wish::of(&grip)
            },
        )?;
        if words.has("verify") {
            if own.word.is_empty() {
                return Ok(());
            }
            let nonce = agent.nonce(&own.word)?;
            return status(client, "PASSWD_NONCE", &nonce);
        }
        let known = Some(words.value("passwd-nonce")).filter(|own| !own.is_empty());
        let known = known.and_then(|own| agent.cached(Kind::Nonce, false, own));
        let new = match known {
            Some(own) => own,
            None => {
                let question = Question {
                    about: "Please enter the new passphrase",
                    ..Question::default()
                };
                Typed::now(agent.new_word(client, &question, Use::Key)?)
            }
        };
        let remark = own.kept.remark.as_deref();
        // Somebody else may have changed it while its user was asked.
        if !agent.save(&own.key, &new, remark, Over::Same(&own.kept.print))? {
            return Err(Fault::new(AGENT, fault::NO_SECRET));
        }
        // The old one opens nothing any more.
        for kind in [Kind::Key, Kind::Ssh] {
            for far in [false, true] {
                agent.forget(kind, far, &name);
            }
        }
        if words.has("preset") {
            agent.remember(Kind::Key, false, &name, &new, self.preset);
        }
        status(client, "KEYGRIP", &name)?;
        if !own.word.is_empty() {
            Self::tell_nonce(agent, client, words.value("cache-nonce"), &own.word)?;
        }
        if !new.is_empty() {
            let given = words.value("passwd-nonce");
            let is_there = !given.is_empty() && agent.cached(Kind::Nonce, false, given).is_some();
            let nonce = match is_there {
                true => given.to_owned(),
                false => agent.nonce(&new)?,
            };
            status(client, "PASSWD_NONCE", &nonce)?;
        }
        Ok(())
    }
    fn wrap(&mut self, client: &mut Client, rest: &[u8]) -> Result<()> {
        let words = Words::new(rest);
        let at = match (words.has("import"), words.has("export")) {
            (true, _) => 0,
            (_, true) => 1,
            _ => return Err(bad("unknown value for MODE")),
        };
        self.wraps[at] = None;
        if words.has("clear") {
            return Ok(());
        }
        let own = bu_cipher::random::<16>().map_err(|e| Fault::system(AGENT, &e))?;
        data(client, &own)?;
        self.wraps[at] = Some(Secret(own.into()));
        Ok(())
    }
    fn wrapping(&self, at: usize) -> Result<Aes> {
        let none = || Fault::new(AGENT, fault::MISSING_KEY).with("did you run KEYWRAP_KEY ?");
        Ok(Aes::new(self.wraps[at].as_ref().ok_or_else(none)?))
    }
    fn import(&mut self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let mut words = Words::new(rest);
        let with = self.wrapping(0)?;
        let created = time(words.value("timestamp"))?;
        let nonce = text(words.next().unwrap_or_default());
        let about = std::mem::take(&mut self.about);
        let raw = inquire(client, "KEYDATA", 1 << 14, false)?;
        if raw.len() < 24 || raw.len() % 8 != 0 {
            return Err(Fault::new(AGENT, fault::INVALID_LENGTH));
        }
        let wrong = Fault::new(1, fault::CHECKSUM);
        let raw = Secret(wrap::unwrap(&with, &raw).ok_or(wrong)?);
        let list = Item::read(&raw).ok_or(Fault::new(1, fault::NOT_CANONICAL))?;
        let force = words.has("force");
        let over = if force { Over::Any } else { Over::Nothing };
        let (mut key, part) = store::unpacked(&list).map_err(failed)?;
        key.created = created;
        let grip = key
            .keygrip()
            .ok_or(Fault::new(AGENT, fault::NO_ALGORITHM))?;
        let taken = || Err(Fault::new(AGENT, fault::EXISTS));
        if !force && agent.store.path(&grip).exists() {
            return taken();
        }
        let (own, word) = match part {
            Loose::Open(own) => (own, Typed::now(Secret(Vec::new()))),
            Loose::Locked(own) if words.has("unattended") => {
                let raw = store::kept(&key, &own).map_err(failed)?;
                let done = agent.store.put(&key, &raw, over).map_err(failed)?;
                agent.count_key();
                return if done { Ok(()) } else { taken() };
            }
            Loose::Locked(own) => {
                let opens = |word: &[u8]| own.open(&key, word).map_err(failed);
                agent.opened_by(client, &about, &nonce, &opens)?
            }
        };
        let mut own = own;
        own.key.created = created;
        if !agent.save(&own, &word, None, over)? {
            return taken();
        }
        Self::tell_nonce(agent, client, &nonce, &word)
    }
    fn export(&mut self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let words = Words::new(rest);
        let with = self.wrapping(1)?;
        let grip = grip(words.rest)?;
        let about = std::mem::take(&mut self.about);
        let raw = if words.has("mode1003") {
            agent.found(&grip)?;
            let raw = agent.store.raw(&grip).map_err(failed)?;
            let raw = raw.ok_or(Fault::new(AGENT, fault::NO_SECRET))?;
            canonical(&Kept::split(&raw).map_err(failed)?.1)
        } else {
            let own = agent.open(
                client,
                &Wish {
                    nonce: words.value("cache-nonce"),
                    about: &about,
                    anew: true,
                    ..Wish::of(&grip)
                },
            )?;
            let mut word = own.word;
            let list = match words.has("openpgp") {
                false => store::opened(&own.key),
                true => {
                    if word.is_empty() {
                        let question = Question {
                            about: "This key (or subkey) is not protected with a passphrase.  \
                                    Please enter a new passphrase to export it.",
                            ..Question::default()
                        };
                        word = Typed::now(agent.new_word(client, &question, Use::Message)?);
                    }
                    store::packed(&own.key, &word)
                }
            };
            let list = list.map_err(failed)?;
            Self::tell_nonce(agent, client, words.value("cache-nonce"), &word)?;
            canonical(&list)
        };
        let mut raw = raw;
        // The wrap takes whole blocks, and what is behind the list means nothing.
        let mut whole = Secret(Vec::with_capacity(raw.len() + 16));
        whole.0.extend(&raw[..]);
        whole.0.resize(raw.len().next_multiple_of(8).max(16), 0);
        bu_sys::wipe(&mut raw.0);
        data(client, &wrap::wrap(&with, &whole))
    }
    fn delete(&mut self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let words = Words::new(rest);
        let grip = grip(words.rest)?;
        let about = std::mem::take(&mut self.about);
        let (_, kept) = agent.found(&grip)?;
        let is_card = matches!(kept.form, Form::Card(_));
        if words.has("stub-only") && !is_card {
            return Err(Fault::new(AGENT, fault::FORBIDDEN));
        }
        let set = agent.settings();
        let loops = set.switch(
            "allow-loopback-pinentry",
            "no-allow-loopback-pinentry",
            true,
        );
        if !(words.has("force") && loops || is_card) {
            let own = match about.is_empty() {
                false => about,
                true => {
                    let remark = text(kept.remark.as_deref().unwrap_or_default());
                    format!(
                        "Do you really want to delete the key identified by keygrip\n  {}\n  \
                         {remark}\n?",
                        hex(&grip)
                    )
                }
            };
            let question = Question {
                about: &own,
                ok: "Delete key",
                cancel: "No",
                ..Question::default()
            };
            agent.agrees(client, &question)?;
        }
        agent.store.remove_file(&grip).map_err(failed)?;
        for kind in [Kind::Key, Kind::Ssh] {
            agent.forget(kind, false, &hex(&grip));
            agent.forget(kind, true, &hex(&grip));
        }
        agent.count_key();
        Ok(())
    }
    fn put_secret(&self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let mut words = Words::new(rest);
        let name = words.next().ok_or_else(|| bad("no key given"))?;
        let name = text(name);
        let time = words.next().and_then(number).filter(|own| *own >= 0);
        if words.has("clear") {
            agent.forget(Kind::Value, false, &name);
            return Ok(());
        }
        let time = time.ok_or_else(|| bad("no or invalid TTL given"))?;
        let own = match words.rest {
            b"" => inquire(client, "SECRET", 1024, true)?,
            own => {
                let mut out = Secret(Vec::with_capacity(own.len()));
                plain(own, &mut out.0);
                out
            }
        };
        let own = Typed::now(own);
        let time = Some(time.min(1 << 31) as u32).filter(|own| *own > 0);
        agent.remember(Kind::Value, false, &name, &own, time);
        Ok(())
    }
    /// Read or change a line of a key file that is not the key.
    fn attribute(&self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let mut words = Words::new(rest);
        let missing = || Fault::new(AGENT, fault::MISSING_VALUE);
        let grip = grip(words.next().ok_or_else(missing)?)?;
        let name = words.next().ok_or_else(missing)?;
        let name = text(name);
        let bare = name.strip_suffix(':').filter(|own| {
            let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
            own.bytes().all(plain) && own.starts_with(|own: char| own.is_ascii_alphabetic())
        });
        let bare = bare.filter(|own| !own.eq_ignore_ascii_case("key"));
        let bare = bare.ok_or(Fault::new(AGENT, fault::PARAMETER))?;
        let (_, kept) = agent.found(&grip)?;
        let value = words.next();
        if value.is_none() && !words.has("delete") {
            return match kept.attribute(bare) {
                Some(own) => data(client, own),
                None => Ok(()),
            };
        }
        let value = value.filter(|_| !words.has("delete"));
        match agent.store.set(&grip, bare, value).map_err(failed)? {
            true => Ok(()),
            false => Err(Fault::new(AGENT, fault::NO_SECRET)),
        }
    }
}

/// The line of a public key for ssh.
pub fn for_ssh(key: &PublicKey, comment: &str) -> Option<String> {
    let own = key.ssh()?;
    let name = bu_ssh::wire::Fields(&own).string().ok()?;
    let own = text(&bu_ssh::key::encode(&own));
    Some(format!("{} {own} {comment}", text(name)))
}
/// What came out of a message, as a program gets it.
fn value(client: &mut Client, own: &[u8]) -> Result<()> {
    let mut all = Secret(Vec::with_capacity(own.len() + 32));
    all.0.extend(format!("(5:value{}:", own.len()).bytes());
    all.0.extend(own);
    all.0.push(b')');
    data(client, &all)
}
/// A public key as other programs get it.
pub fn public(key: &PublicKey) -> Option<Item> {
    let own = vec![atom("public-key"), Item::List(store::public(key)?)];
    Some(Item::List(own))
}
/// What a new key is to be, from the list that asks for it.
fn made_of(raw: &[u8]) -> Result<Make> {
    let not = |code: u32| Fault::new(1, code);
    let list = Item::read(raw).filter(|own| own.name() == b"genkey");
    let list = list.ok_or_else(|| not(fault::INVALID_OBJECT))?;
    let inner = list.list().and_then(|own| own.get(1));
    let inner = inner.ok_or_else(|| not(fault::INVALID_OBJECT))?;
    match inner.name() {
        b"rsa" | b"openpgp-rsa" => {
            let bits = inner.value("nbits").and_then(number);
            let bits = bits.filter(|own| (1024..=8192).contains(own));
            let bits = bits.ok_or(Fault::new(AGENT, fault::INVALID_VALUE))?;
            Ok(Make::Rsa(bits as usize))
        }
        b"ecc" | b"ecdsa" | b"ecdh" => {
            let name = inner.value("curve").map(text).unwrap_or_default();
            let own = store::by_name(&name).ok_or_else(|| not(fault::NO_CURVE))?;
            let encrypts = matches!(
                own.does(),
                algorithm::Doing::X25519 | algorithm::Doing::X448
            );
            Ok(Make::Curve(own, encrypts))
        }
        b"dsa" | b"elg" | b"openpgp-dsa" | b"openpgp-elg" => {
            Err(Fault::new(AGENT, fault::NO_ALGORITHM))
        }
        _ => Err(not(fault::NO_PUBLIC_ALGORITHM)),
    }
}
/// The time of a new key, in the form 20260101T000000.
pub fn time(own: &str) -> Result<u32> {
    let own = match own.split_once('T') {
        Some((day, clock)) => seconds(day, clock).ok_or_else(|| bad("invalid time value"))?,
        None if own.is_empty() => bu_pgp::say::now(),
        None => return Err(bad("invalid time value")),
    };
    // The packets of a key have no later one.
    u32::try_from(own).map_err(|_| bad("invalid time value"))
}
/// The name of something in the cache.
fn name_of(own: Option<&[u8]>) -> Result<String> {
    let own = own.filter(|own| own.len() <= 50);
    own.map(text)
        .ok_or_else(|| bad("invalid length of cacheID"))
}
fn values(agent: &Agent, client: &mut Client, puts: bool, rest: &[u8]) -> Result<()> {
    let mut words = Words {
        given: Vec::new(),
        rest,
    };
    let name = text(words.next().ok_or_else(|| bad("no key given"))?);
    let mut all = agent.values.lock().unwrap_or_else(PoisonError::into_inner);
    if !puts {
        let own = all.get(&name).ok_or(Fault::new(AGENT, fault::NO_DATA))?;
        let own = own.clone();
        drop(all);
        return data(client, &own);
    }
    match words.rest {
        b"" => drop(all.remove(&name)),
        // Nobody needs so many.
        _ if all.len() >= 1024 => return Err(Fault::new(AGENT, fault::TOO_LARGE)),
        own => {
            all.insert(name, word(own));
        }
    }
    Ok(())
}
pub fn data(client: &mut Client, raw: &[u8]) -> Result<()> {
    let talk = client
        .talk
        .as_mut()
        .ok_or(Fault::new(AGENT, fault::INTERNAL))?;
    talk.data(raw).map_err(gone)
}
pub fn status(client: &mut Client, name: &str, rest: &str) -> Result<()> {
    let talk = client
        .talk
        .as_mut()
        .ok_or(Fault::new(AGENT, fault::INTERNAL))?;
    talk.status(name, rest).map_err(gone)
}
fn flags(client: &mut Client, all: &[String]) -> Result<()> {
    all.iter()
        .try_for_each(|own| status(client, "TRUSTLISTFLAG", own))
}
/// Ask the program for something, and say how much of it there can be.
pub fn inquire(client: &mut Client, what: &str, most: usize, says: bool) -> Result<Secret> {
    if says {
        status(client, "INQUIRE_MAXLEN", &most.to_string())?;
    }
    let talk = client
        .talk
        .as_mut()
        .ok_or(Fault::new(AGENT, fault::INTERNAL))?;
    talk.inquire(what, most)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ask::Front, options::Start};
    use bu_assuan::{place::Sockets, talk::Talk};
    use std::{
        io::{self, Write},
        path::Path,
        sync::{Arc, Mutex},
    };

    #[derive(Clone, Default)]
    struct Out(Arc<Mutex<Vec<u8>>>);
    impl Write for Out {
        fn write(&mut self, raw: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(raw)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    fn agent(home: &Path) -> Agent {
        std::fs::create_dir(home).unwrap();
        // Nobody is asked here, and guesses are cheap.
        let words = ["--batch", "--s2k-count=65536", "--quiet", "--homedir"];
        let words = words.into_iter().map(Into::into);
        let start = Start::read(words.chain([home.as_os_str().to_owned()])).unwrap();
        let (set, sockets) = (start.settings().unwrap(), Sockets::of(&start.home, false));
        Agent::new(start, set, sockets, true)
    }
    /// What the agent answers to one who says all of this.
    fn told(agent: &Agent, raw: &[u8]) -> Vec<u8> {
        told_to(agent, raw, false)
    }
    fn told_to(agent: &Agent, raw: &[u8], far: bool) -> Vec<u8> {
        let out = Out::default();
        let from = io::Cursor::new(raw.to_vec());
        let mut client = Client {
            talk: Some(Talk::new(Box::new(from), Box::new(out.clone()), AGENT)),
            socket: None,
            front: Front::default(),
            mode: Mode::Ask,
            notify: false,
            far,
        };
        let _ = serve(agent, &mut client);
        let own = out.0.lock().unwrap().clone();
        own
    }
    fn ssh_client() -> Client {
        Client {
            talk: None,
            socket: None,
            front: Front::default(),
            mode: Mode::Ask,
            notify: false,
            far: false,
        }
    }
    const MAKE: &[u8] =
        b"GENKEY --inq-passwd --preset\nD (genkey(ecc(curve 7:Ed25519)(flags eddsa)))\n\
        END\nD some word\nEND\n";

    #[test]
    fn a_key_is_made_and_signs() {
        let home = std::env::temp_dir().join(format!("gpg-agent-{}", std::process::id()));
        let own = agent(&home);
        let answer = told(&own, MAKE);
        let answer = String::from_utf8_lossy(&answer).into_owned();
        let grip = answer.split("KEYGRIP ").nth(1).unwrap()[..40].to_owned();
        let asks = format!("SIGKEY {grip}\nSETHASH 8 {}\nPKSIGN\n", "00".repeat(32));
        let made = told(&own, asks.as_bytes());
        assert!(made
            .windows(12)
            .any(|own| own == b"\nD (7:sig-val"[..12].as_ref()));
        // Without the passphrase, nothing is signed, and nobody can be asked.
        own.reload();
        let made = String::from_utf8_lossy(&told(&own, asks.as_bytes())).into_owned();
        assert!(
            made.ends_with("ERR 67108949 No pinentry <GPG Agent>\n"),
            "{made}"
        );
        std::fs::remove_dir_all(&home).unwrap();
    }
    #[test]
    fn a_key_is_used_when_its_user_agrees() {
        let home = std::env::temp_dir().join(format!("gpg-agent-yes-{}", std::process::id()));
        let own = agent(&home);
        let say = |raw: &str| String::from_utf8_lossy(&told(&own, raw.as_bytes())).into_owned();
        // It has no passphrase, so nothing else would ask.
        let made =
            say("GENKEY --no-protection\nD (genkey(ecc(curve 7:Ed25519)(flags eddsa)))\nEND\n");
        let grip = made.split("KEYGRIP ").nth(1).unwrap()[..40].to_owned();
        let sign = format!("SIGKEY {grip}\nSETHASH 8 {}\nPKSIGN\n", "00".repeat(32));
        let loopback = format!("OPTION pinentry-mode=loopback\n{sign}");
        let signs = |raw: &str| say(raw).contains("sig-val");
        let far = |raw: &str| told_to(&own, raw.as_bytes(), true);
        let far = |raw: &str| String::from_utf8_lossy(&far(raw)).into_owned();
        let has = |value: &str| {
            let done = say(&format!("KEYATTR {grip} Confirm: {value}\n"));
            assert!(!done.contains("ERR"), "{done}");
        };
        assert!(signs(&sign) && far(&sign).contains("sig-val"));
        has("restricted");
        assert!(signs(&sign) && far(&sign).contains("No pinentry"));
        has("yes");
        for _ in 0..2 {
            assert!(!signs(&sign) && !signs(&format!("{loopback}CAN\n")));
            assert!(signs(&format!("{loopback}END\n")));
        }
        has("no");
        assert!(signs(&sign));
        let list = home.join("sshcontrol");
        for own in ["0 confirm", "confirm", "0 comfirm", "0confirm"] {
            std::fs::write(&list, format!("{grip} 0\n")).unwrap();
            assert!(signs(&sign));
            std::fs::write(&list, format!("{grip} {own}\n")).unwrap();
            assert!(!signs(&sign), "{own}");
        }
        // Nobody can read it, and that is no reason to sign.
        std::fs::remove_file(&list).unwrap();
        std::fs::create_dir(&list).unwrap();
        assert!(!signs(&sign));
        let asked = say(&loopback);
        assert!(asked.contains("sshcontrol cannot be read"), "{asked}");

        // One on another machine gets no answer of the user for a text of its own.
        let ask = "GET_PASSPHRASE --data X X X Your+word?\n";
        assert!(far(ask).contains("Forbidden") && say(ask).contains("No pinentry"));
        std::fs::remove_dir_all(&home).unwrap();
    }
    #[test]
    fn whatever_is_said_gets_an_answer() {
        let home = std::env::temp_dir().join(format!("gpg-agent-damage-{}", std::process::id()));
        let own = agent(&home);
        let answer = String::from_utf8_lossy(&told(&own, MAKE)).into_owned();
        let grip = answer.split("KEYGRIP ").nth(1).unwrap()[..40].to_owned();
        let all = [
            "OPTION pinentry-mode=loopback\nOPTION ttyname=/x\nOPTION putenv=TERM=y\nHELP PASSWD\n\
             GETINFO std_session_env\nGETINFO cmd_has_option GET_PASSPHRASE repeat\n"
                .to_owned(),
            format!(
                "SIGKEY {grip}\nSETKEYDESC a+b%0Ac\nSETHASH --hash=sha256 {}\nPKSIGN -- ABCD\n\
                 PKDECRYPT\nD (7:enc-val(4:ecdh(1:s3:abc)(1:e3:@bc)))\nEND\n",
                "17".repeat(32)
            ),
            format!(
                "KEYWRAP_KEY --import\nIMPORT_KEY --unattended --timestamp=20261231T000000\n\
                 D {}\nEND\nKEYWRAP_KEY --export\nEXPORT_KEY --openpgp {grip}\n",
                "abcdefgh".repeat(9)
            ),
            format!(
                "KEYINFO --list --with-ssh --ssh-fpr\nKEYATTR {grip} Label: x\nHAVEKEY --list=1\n\
                 READKEY --format=ssh {grip}\nPUT_SECRET a 5 b%25c\nGET_SECRET a\nPUTVAL x y\n\
                 GET_PASSPHRASE --data --repeat=1 --check X a+b X c\nCLEAR_PASSPHRASE --mode=ssh x\n"
            ),
        ];
        let all: Vec<_> = all.map(String::into_bytes).into();
        bu_damage::run("commands of the agent", 4000, 1 << 20, &all, |raw| {
            let answer = told(&own, raw);
            assert!(answer.starts_with(b"OK "));
            assert!(answer
                .split_inclusive(|b| *b == b'\n')
                .all(|own| own.len() <= 1000));
        });
        std::fs::remove_dir_all(&home).unwrap();
    }
    /// An agent with a card that is a program.
    fn with_card(home: &Path) -> Agent {
        use bu_testcard::{Card, Level, Reader};
        let own = agent(home);
        let place = home.join("card");
        let door = std::os::unix::net::UnixListener::bind(&place).unwrap();
        std::thread::spawn(move || {
            let card = Mutex::new(Card::new());
            for host in door.incoming().flatten() {
                let _ = Reader::new(Level::Long, 3072).serve(host, &card);
            }
        });
        let set = format!("reader-port {}\n", place.display());
        std::fs::write(home.join("scdaemon.conf"), set).unwrap();
        own
    }
    /// What comes back up to the end of the last command. An answer that it did not want is a
    /// command of its own, and no part of this.
    fn of_card(own: &Agent, raw: &str) -> String {
        let count = raw.matches("SCD ").count() + raw.matches("LEARN --f").count();
        let raw = format!("OPTION pinentry-mode=loopback\n{raw}");
        let all = String::from_utf8_lossy(&told(own, raw.as_bytes())).into_owned();
        let mut left = 2 + count - raw.matches("SCD LEARN").count();
        let mut out = String::new();
        for own in all.lines() {
            out = format!("{out}{own}\n");
            left -= usize::from(own.starts_with("OK") || own.starts_with("ERR"));
            if left == 0 {
                break;
            }
        }
        out
    }
    #[test]
    fn a_refused_pin_counts_again() {
        use bu_card::openpgp::{OpenPgp, Pin};
        let home = std::env::temp_dir().join(format!("gpg-agent-again-{}", std::process::id()));
        let own = with_card(&home);
        let say = |raw: &str| of_card(&own, raw);
        let good = |raw: &str| {
            let all = say(raw);
            assert!(!all.contains("ERR"), "{raw}: {all}");
        };
        // The place of the counter, the end of the name for CHECKPIN, the number for PASSWD, the
        // PIN of a new card, and another one.
        let holder = (5, "", 1, "123456", "234567");
        let admin = (7, "[CHV3]", 3, "12345678", "23456789");
        for (at, end, number, new, other) in [holder, admin] {
            let left = || {
                let all = say("SCD GETATTR CHV-STATUS\n");
                let own = all.split("CHV-STATUS ").nth(1).unwrap().lines().next();
                own.unwrap().split('+').nth(at).unwrap().to_owned()
            };
            let check = |word: &str| {
                let name = "D276000124010304FFFE000004710000";
                let line = format!("SCD CHECKPIN {name}{end}\nD {word}\nEND\n");
                say(&format!("SCD PASSWD --clear {number}\n{line}"))
            };
            // It goes to the card once, and the answer to the second time says what helps.
            let is_refused = |tries: &str| {
                assert!(check(new).contains("Bad PIN") && left() == tries);
                assert!(check(new).contains("gpgconf --reload gpg-agent") && left() == tries);
            };
            let change = |old: &str, new: &str| {
                let all = format!("D {old}\nEND\nD {new}\nEND\nD {new}\nEND\n");
                good(&format!("SCD PASSWD {number}\n{all}"));
            };
            change(new, other);
            is_refused("2");
            // Every PIN is as in a new card after this.
            for line in ["00A4040006D27600012401", "00200081", "00200083", "00E60000", "00440000"] {
                let is_pin = line.starts_with("0020");
                let more = if is_pin { "084040404040404040" } else { "" };
                for _ in 0..if is_pin { 3 } else { 1 } {
                    good(&format!("SCD APDU {line}{more}\n"));
                }
            }
            assert!(!check(new).contains("ERR"));

            // Another program sets the PIN.
            change(new, other);
            is_refused("2");
            good("SCD DISCONNECT\n");
            let place = home.join("card");
            let card = bu_card::named(place.to_str())[0].open().unwrap();
            let mut card = OpenPgp::choose(card).map_err(|own| own.1).unwrap();
            let pin = if at == 5 { Pin::Sign } else { Pin::Admin };
            card.change(pin, other.as_bytes(), new.as_bytes()).unwrap();
            drop(card);
            assert!(!check(new).contains("ERR"));

            // A person can say so as well.
            change(new, other);
            is_refused("2");
            good("SCD DISCONNECT\n");
            assert!(check(new).contains("refused it before") && left() == "2");
            match at {
                5 => good("SCD KILLSCD\n"),
                _ => own.reload(),
            }
            is_refused("1");
            assert!(!check(other).contains("ERR") && left() == "3");
        }
        std::fs::remove_dir_all(&home).unwrap();
    }
    #[test]
    fn a_card_loses_no_key_and_no_pin() {
        let home = std::env::temp_dir().join(format!("gpg-agent-card-{}", std::process::id()));
        let own = with_card(&home);
        let say = |raw: &str| of_card(&own, raw);
        let admin = "D 12345678\nEND\n";
        let has = |place: u8| {
            let all = say("SCD GETATTR KEY-FPR\n");
            let own = all.split(&format!("S KEY-FPR {place} ")).nth(1);
            own.map(|own| own[..40].to_owned())
        };
        let make = |options: &str| {
            let line = format!("SCD GENKEY {options} --timestamp=20260105T000000 OPENPGP.3\n");
            say(&format!("{line}{admin}"))
        };
        let kind = |options: &str, kind: &str| {
            say(&format!("SCD SETATTR KEY-ATTR {options} 3 {kind}\n{admin}"))
        };
        assert!(!kind("--force", "22 ed25519").contains("ERR"));

        // A key goes only for one that its owner has named.
        assert!(!make("--force").contains("ERR"));
        let first = has(3).unwrap();
        let other = "0123456789ABCDEF0123456789ABCDEF01234567";
        let wrong = format!("--force --replaces={other}");
        for own in ["", "--force", "--force --replaces=none", &wrong] {
            assert!(make(own).contains("File exists"), "{own}");
            assert!(kind(own, "19 nistp256").contains("File exists"), "{own}");
        }
        assert_eq!(has(3), Some(first.clone()));
        assert!(!make(&format!("--replaces={first}")).contains("ERR"));
        assert_ne!(has(3), Some(first.clone()));
        assert!(make(&format!("--replaces={first}")).contains("File exists"));
        // Neither does a new key come where another one was expected.
        let place = format!("SCD GENKEY --force --replaces={other} OPENPGP.1\n{admin}");
        assert!(say(&place).contains("File exists") && has(1).is_none());

        // The same wrong PIN comes to the card once, for each kind of PIN.
        let left = |at: usize| {
            let all = say("SCD GETATTR CHV-STATUS\n");
            let own = all.split("CHV-STATUS ").nth(1).unwrap().lines().next();
            own.unwrap().split('+').nth(at).unwrap().to_owned()
        };
        let sign = |word: &str| {
            let raw = "00".repeat(32);
            say(&format!("SCD SETDATA {raw}\nSCD PKAUTH OPENPGP.3\nD {word}\nEND\n"))
        };
        say("SCD DISCONNECT\n");
        for _ in 0..4 {
            assert!(sign("a wrong word").contains("Bad PIN"));
            let name = "SCD SETATTR DISP-NAME Doe<<Jane\nD a wrong word\nEND\n";
            assert!(say(name).contains("Bad PIN"));
        }
        assert_eq!((left(5), left(7)), ("2".into(), "2".into()));
        assert!(!sign("123456").contains("ERR"));
        assert_eq!(left(5), "3");

        // The list for ssh counts for a key that is in the card alone.
        let all = say("SCD LEARN --force\n");
        let grip = all.split("KEYPAIRINFO ").nth(1).unwrap()[..40].to_owned();
        let file = home.join(format!("private-keys-v1.d/{grip}.key"));
        for has_file in [false, true] {
            if has_file {
                assert!(say("LEARN --force\n").contains("OK"));
            }
            assert_eq!(file.exists(), has_file);
            let list = |own: &str| std::fs::write(home.join("sshcontrol"), own).unwrap();
            list(&format!("{grip} 0 confirm\n"));
            assert!(sign("123456").contains("INQUIRE CONFIRM"));
            list(&format!("!{grip} 0\n"));
            assert!(sign("123456").contains("No secret key"));
            assert!(own.answer(&mut ssh_client(), &[11])[..] == [12, 0, 0, 0, 0]);
            list(&format!("{grip} 0\n"));
            assert!(!sign("123456").contains("ERR"));
            assert!(own.answer(&mut ssh_client(), &[11])[..5] == [12, 0, 0, 0, 1]);
        }
        std::fs::remove_dir_all(&home).unwrap();
    }
    #[test]
    fn whatever_is_said_to_a_card_gets_an_answer() {
        let home = std::env::temp_dir().join(format!("gpg-agent-scd-{}", std::process::id()));
        let own = with_card(&home);
        let answer = "D 12345678\nEND\nD 123456\nEND\n";
        let (word, data) = ("OPTION pinentry-mode=loopback\n", "00".repeat(32));
        let serial = "D276000124010304FFFE000004710000";
        let all = [
            format!(
                "{word}SCD SETATTR KEY-ATTR --force 1 22 ed25519\n{answer}\
                 SCD GENKEY --force --timestamp=20260105T000000 OPENPGP.1\n{answer}\
                 SCD SETDATA {data}\nSCD PKSIGN --hash=sha256 OPENPGP.1\n{answer}"
            ),
            "SCD SERIALNO openpgp\nSCD LEARN --force\nSCD GETATTR KEY-ATTR\nSCD GETATTR LOGIN-DATA\n\
             SCD KEYINFO --list --data\nSCD READKEY --info --format=ssh OPENPGP.1\n\
             LEARN --sendinfo\nSCD GETINFO card_list\nSCD DEVINFO\n"
                .into(),
            format!(
                "{word}SCD SETATTR DISP-NAME Doe<<Jane\n{answer}SCD RANDOM 16\n\
                 SCD APDU --more 00 CA 006E 00\nSCD CHECKPIN {serial}\n{answer}\
                 SCD WRITECERT OPENPGP.3\nD abc\nEND\n{answer}SCD READCERT OPENPGP.3\n"
            ),
        ];
        let all: Vec<_> = all.map(String::into_bytes).into();
        let good = String::from_utf8_lossy(&told(&own, &all[0])).into_owned();
        assert!(good.contains("KEY-FPR"), "{good}");
        let good = String::from_utf8_lossy(&told(&own, &all[1])).into_owned();
        assert!(good.contains(serial) && !good.contains("ERR"), "{good}");
        bu_damage::run("commands for a card", 600, 1 << 20, &all, |raw| {
            let answer = told(&own, raw);
            assert!(answer.starts_with(b"OK "));
        });
        std::fs::remove_dir_all(&home).unwrap();
    }
    #[test]
    fn whatever_ssh_says_gets_an_answer() {
        let home = std::env::temp_dir().join(format!("gpg-agent-ssh-{}", std::process::id()));
        let own = agent(&home);
        let make = b"GENKEY --no-protection\nD (genkey(ecc(curve 7:Ed25519)(flags eddsa)))\nEND\n";
        let made = String::from_utf8_lossy(&told(&own, make)).into_owned();
        let grip = made.split("KEYGRIP ").nth(1).unwrap()[..40].to_owned();
        std::fs::write(home.join("sshcontrol"), format!("{grip} 0\n")).unwrap();
        let mut client = ssh_client();
        let mut say = |raw: &[u8]| own.answer(&mut client, raw);
        let long = |own: &[u8]| [&(own.len() as u32).to_be_bytes()[..], own].concat();
        // The list has the one key, which signs, and another one cannot come in without a question.
        let list = say(&[11]);
        assert_eq!(list[..5], [12, 0, 0, 0, 1]);
        let size = u32::from_be_bytes(list[5..9].try_into().unwrap()) as usize;
        let blob = &list[9..9 + size];
        let sign = [&[13][..], &long(blob), &long(b"a message"), &[0; 4]].concat();
        assert_eq!(say(&sign)[0], 14);
        // The first key of RFC 8032, 7.1.
        let digits = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60\
                      d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
        let key: Vec<u8> = (0..64)
            .map(|at| u8::from_str_radix(&digits[2 * at..2 * at + 2], 16).unwrap())
            .collect();
        let half = long(&key[32..]);
        let fields = [&long(b"ssh-ed25519")[..], &half, &long(&key), &long(b"me")].concat();
        let add = [&[17][..], &fields].concat();
        assert_eq!(say(&add), [5]);
        let limited = [&[25][..], &fields, &[1, 0, 0, 0, 9, 2]].concat();
        let remove = [&[18][..], &long(blob)].concat();
        let all = [
            vec![11],
            sign,
            add,
            limited,
            remove,
            vec![27, 0, 0, 0, 1, b'x'],
        ];
        bu_damage::run("messages of ssh", 4000, 1 << 20, &all, |raw| {
            // Locked, it would answer nothing else.
            if raw.first().is_some_and(|own| !matches!(own, 22 | 23)) {
                assert!(!say(raw).is_empty());
            }
        });
        std::fs::remove_dir_all(&home).unwrap();
    }
}
