//! The agent, a program that remembers passphrases and uses private keys for others: how it is
//! found and started, and what it is asked. Its protocol is that of the manual of gpg-agent.
use crate::{pass::Mode, Desk, Gpg};
use bu_assuan::{
    client::{Client, Heard, Reply},
    fault,
    place::{self, Home, Step},
    wire::{escaped, plain as plain_text},
};
use bu_cipher::{aes::Aes, wrap};
use bu_pgp::{
    algorithm::{self, plain, Hash},
    key::PublicKey,
    keyblock::Keyblock,
    private::{first, unpadded, Holder, Make},
    say::{day, hex, shown, unhex, Failure, Result},
    sexp::{atom, pair, Item},
    store::{self, Loose},
};
use bu_secret::Secret;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    os::unix::net::UnixStream,
    path::PathBuf,
    rc::Rc,
};

/// What the options say about the agent.
#[derive(Default)]
pub struct Options {
    pub program: Option<PathBuf>,
    /// Only one that runs already is asked.
    pub no_start: bool,
    /// The passphrases of messages are not remembered.
    pub no_memory: bool,
    /// What the program that asks for a passphrase hears about its surroundings.
    pub around: Vec<(&'static str, String)>,
}

enum State {
    New,
    Open(Box<Client<UnixStream, UnixStream>>),
    /// There is none, and it was tried.
    Gone,
}
/// The private keys that an agent has.
enum Grips {
    All(Vec<Vec<u8>>),
    /// It tells no list to this program, and is asked for each.
    Each(HashMap<Vec<u8>, bool>),
}
pub struct Link {
    desk: Rc<Desk>,
    home: Home,
    state: RefCell<State>,
    grips: RefCell<Option<Grips>>,
    /// The agent has no program that asks, so this one does it.
    asks_here: Cell<bool>,
}
/// Commands of which the last one gives an answer, and what the agent gets when it asks back.
#[derive(Default)]
pub struct Call<'a> {
    pub lines: Vec<String>,
    pub data: Option<(&'a str, &'a [u8])>,
    /// How this program asks for a passphrase, where the agent wants that.
    pub prompt: String,
    /// That passphrase is a new one.
    pub is_new: bool,
}
/// What came of it.
pub struct Said {
    pub data: Secret,
    notes: Vec<(String, String)>,
}
impl Default for Said {
    fn default() -> Self {
        Self {
            data: Secret(Vec::new()),
            notes: Vec::new(),
        }
    }
}
impl Said {
    /// What stands behind a word that the agent said on the way.
    pub fn note(&self, name: &str) -> Option<&str> {
        let mut all = self.notes.iter().rev();
        all.find(|own| own.0 == name).map(|own| &own.1[..])
    }
    /// All that the agent said on the way.
    pub fn notes(&self) -> &[(String, String)] {
        &self.notes
    }
}
fn none() -> Failure {
    Failure::new(fault::text(fault::NO_AGENT), 2 << 24 | fault::NO_AGENT)
}
/// The user does not allow the use of a key.
pub fn refused() -> Failure {
    let code = fault::NOT_CONFIRMED;
    Failure::new(fault::text(code), fault::AGENT << 24 | code)
}
fn odd() -> Failure {
    let code = fault::INVALID_RESPONSE;
    Failure::new(fault::text(code), 2 << 24 | code)
}

impl Link {
    pub fn new(desk: Rc<Desk>) -> Self {
        let home = Home::find(Some(desk.set.home.as_os_str()));
        Self {
            desk,
            home,
            state: RefCell::new(State::New),
            grips: RefCell::new(None),
            asks_here: Cell::new(false),
        }
    }
    /// Whether an agent answers. One is started where none runs, if `starts` says so.
    pub fn is_there(&self, starts: bool) -> bool {
        match &*self.state.borrow() {
            State::Open(_) => return true,
            State::Gone => return false,
            State::New => {}
        }
        let (con, set) = (&self.desk.con, &self.desk.set.agent);
        let is_needed = starts;
        let starts = starts && !set.no_start;
        let tell = |own: Step<'_>| match own {
            Step::Starts(own) => {
                let own = shown(own.as_os_str().as_encoded_bytes());
                con.verbose(format_args!("no running gpg-agent - starting '{own}'"));
            }
            Step::Waits(left) => {
                con.info(format_args!(
                    "waiting for the agent to come up ... ({left}s)"
                ));
            }
            Step::Connected => con.verbose("connection to the agent established"),
        };
        con.flush();
        let made = place::agent(&self.home, starts.then_some(set.program.as_deref()), &tell);
        match made {
            Ok(own) => {
                self.state.replace(State::Open(Box::new(own)));
                self.greet();
                true
            }
            Err(e) => {
                if starts {
                    self.state.replace(State::Gone);
                    // Without the program there is nothing to tell: this one asks by itself.
                    if set.program.is_some() || place::program("gpg-agent").is_some() {
                        let why = e.text();
                        con.log(format_args!("can't connect to the gpg-agent: {why}"));
                    }
                } else if is_needed {
                    self.state.replace(State::Gone);
                    con.log(format_args!("no gpg-agent running in this session"));
                }
                false
            }
        }
    }
    /// Tell the agent where the user is. What it does not want to know is no fault.
    fn greet(&self) {
        let set = &self.desk.set;
        let mut all = place::surroundings(&|name| {
            let mut given = set.agent.around.iter().rev();
            given.find(|own| own.0 == name).map(|own| own.1.clone())
        });
        all.extend(match set.pinentry {
            Mode::Ask => None,
            Mode::Loopback => Some("pinentry-mode=loopback".into()),
            Mode::Cancel => Some("pinentry-mode=cancel".into()),
            Mode::Error => Some("pinentry-mode=error".into()),
        });
        for own in all {
            let _ = self.once(&format!("OPTION {own}"), &Call::default());
        }
    }
    fn once(&self, line: &str, call: &Call<'_>) -> Result<Said> {
        let desk = &self.desk;
        let mut client = match self.state.replace(State::Gone) {
            State::Open(own) => own,
            own => {
                self.state.replace(own);
                return Err(none());
            }
        };
        desk.con.flush();
        let mut notes = Vec::new();
        let mut why = None;
        let done = client.talk(line, &mut |own| {
            Ok(match own {
                // Without this, nobody would know why nothing happens.
                Heard::Status("PINENTRY_WAITS", rest) => {
                    let mut text = Vec::new();
                    plain_text(rest.as_bytes(), &mut text);
                    desk.con
                        .info(format_args!("the agent waits: {}", shown(&text)));
                    Reply::Nothing
                }
                Heard::Status(word, rest) => {
                    notes.push((word.to_owned(), rest.to_owned()));
                    Reply::Nothing
                }
                Heard::Inquire("PINENTRY_LAUNCHED", rest) => {
                    desk.con.status(format!("PINENTRY_LAUNCHED {rest}"));
                    Reply::Nothing
                }
                Heard::Inquire(word @ ("PASSPHRASE" | "NEW_PASSPHRASE"), _) => {
                    let is_new = call.is_new || word == "NEW_PASSPHRASE";
                    // The agent says so where it wants the PIN of a card.
                    let pin = notes.iter().position(|own| own.0 == "SETPROMPT");
                    let prompt = match pin.map(|at| notes.remove(at).1) {
                        Some(own) => {
                            let mut text = Vec::new();
                            plain_text(own.as_bytes(), &mut text);
                            shown(&text)
                        }
                        None if is_new => call.prompt.replacen("Passphrase", "New passphrase", 1),
                        None => call.prompt.clone(),
                    };
                    match desk.secret(&prompt, is_new, 1) {
                        Ok(Some(own)) => Reply::Data(own),
                        Ok(None) => Reply::Cancel,
                        Err(e) => {
                            why = Some(e);
                            Reply::Cancel
                        }
                    }
                }
                // The key wants its user to agree, and the agent has nobody who asks.
                Heard::Inquire("CONFIRM", _) => {
                    let mut text = Vec::new();
                    if let Some(own) = notes.iter().rev().find(|own| own.0 == "SETDESC") {
                        plain_text(own.1.as_bytes(), &mut text);
                    }
                    let lines = text.split(|b| *b == b'\n').map(shown);
                    let text = lines.collect::<Vec<_>>().join("\n");
                    match desk.allows(&text) {
                        Ok(true) => Reply::Data(Secret(Vec::new())),
                        Ok(false) => {
                            why = Some(refused());
                            Reply::Cancel
                        }
                        Err(e) => {
                            why = Some(e);
                            Reply::Cancel
                        }
                    }
                }
                Heard::Inquire(word, _) => match call.data {
                    Some((name, own)) if name == word => Reply::Data(Secret(own.to_vec())),
                    _ => Reply::Cancel,
                },
            })
        });
        let lost = done.as_ref().is_err_and(|e| {
            let lost = [
                fault::READ,
                fault::WRITE,
                fault::INVALID_RESPONSE,
                fault::TOO_MUCH,
            ];
            e.code >> 24 == fault::ASSUAN && lost.contains(&e.kind())
        });
        if !lost {
            self.state.replace(State::Open(client));
        }
        if let Some(own) = why {
            return Err(own);
        }
        let done = done.map_err(|e| {
            // Whoever gives no passphrase here takes the whole question back.
            let kind = match e.kind() {
                fault::CALL_CANCELLED => fault::CANCELLED,
                own => own,
            };
            Failure::new(fault::text(kind), e.code & !0xffff | kind)
        })?;
        Ok(Said {
            data: done.data,
            notes,
        })
    }
    /// Ask the agent. Where it has nobody who asks for a passphrase, this program does it.
    pub fn run(&self, call: &Call<'_>) -> Result<Said> {
        let mut left = 3;
        loop {
            let mut done = Ok(Said::default());
            for own in &call.lines {
                done = done.and_then(|_| self.once(own, call));
            }
            let Err(e) = done else {
                return done;
            };
            let asks = self.desk.set.pinentry == Mode::Ask;
            match e.code & 0xffff {
                fault::NO_PINENTRY if asks && !self.asks_here.get() => {
                    let own = self.once("OPTION pinentry-mode=loopback", &Call::default());
                    if own.is_err() {
                        return Err(e);
                    }
                    self.asks_here.set(true);
                }
                fault::BAD_WORD if self.asks_here.get() && left > 1 => {
                    left -= 1;
                    let text = "this is not the passphrase - try again";
                    self.desk.con.log(text);
                }
                _ => return Err(e),
            }
        }
    }
    pub fn ask(&self, line: String) -> Result<Said> {
        self.run(&Call {
            lines: vec![line],
            ..Call::default()
        })
    }
    /// Whether an agent that runs already has the private part of a key, which is for one whose
    /// file is on another machine.
    pub fn has(&self, key: &PublicKey) -> bool {
        let Some(grip) = key.keygrip().filter(|_| self.is_there(false)) else {
            return false;
        };
        let mut grips = self.grips.borrow_mut();
        let grips = grips.get_or_insert_with(|| match self.ask("HAVEKEY --list".into()) {
            Ok(own) => Grips::All(own.data.chunks_exact(20).map(<[u8]>::to_vec).collect()),
            Err(e) if e.code & 0xffff == fault::FORBIDDEN => Grips::Each(HashMap::new()),
            Err(_) => Grips::All(Vec::new()),
        });
        match grips {
            Grips::All(own) => own.contains(&grip),
            Grips::Each(own) => *own
                .entry(grip)
                .or_insert_with_key(|grip| self.ask(format!("HAVEKEY {}", hex(grip))).is_ok()),
        }
    }
    /// Whether the agent needs nobody to use a key.
    pub fn is_open(&self, key: &PublicKey) -> bool {
        let Some(grip) = key.keygrip() else {
            return false;
        };
        let own = self.facts(&hex(&grip));
        let is = |at: usize, what: &str| own.get(at).is_some_and(|own| own == what);
        is(4, "1") || is(5, "C")
    }
    /// Have the agent forget a key for good.
    pub fn delete(&self, key: &PublicKey) -> Result<()> {
        let grip = key.keygrip().unwrap_or_default();
        self.ask(format!("DELETE_KEY --force {}", hex(&grip)))
            .map(|_| ())
    }
    /// Which card has a key, by its serial number, as the agent says. None for another key.
    pub fn card_of(&self, key: &PublicKey) -> Option<Vec<u8>> {
        let own = self.facts(&hex(&key.keygrip()?));
        let is_card = own.get(1).is_some_and(|own| own == "T");
        unhex(own.get(2).filter(|_| is_card)?.as_bytes())
    }
    /// What the agent says about a key.
    fn facts(&self, grip: &str) -> Vec<String> {
        let own = self.ask(format!("KEYINFO {grip}")).unwrap_or_default();
        let own = own.note("KEYINFO").unwrap_or_default().split(' ');
        own.map(str::to_owned).collect()
    }
}

/// The text that the user reads before the passphrase, and how this program asks for it.
pub struct About {
    text: String,
    prompt: String,
}
impl About {
    /// `what` is what happens to the key.
    pub fn new(what: &str, name: &str, key: &PublicKey, main: &PublicKey) -> Self {
        // A line of the protocol has an end, and a name may have none.
        let name: String = name.chars().take(100).collect();
        let (id, day) = (key.long_id(), day(key.created.into()));
        let kind = algorithm::name(key.algorithm);
        let main = match main.long_id() {
            own if own == id => String::new(),
            own => format!(" (main key ID {own})"),
        };
        let text = format!(
            "Please enter the passphrase to {what} the OpenPGP secret key:\n\"{name}\"\n\
             {}-bit {kind} key, ID {id},\ncreated {day}{main}.\n",
            key.size()
        );
        Self {
            text: format!("SETKEYDESC {}", escaped(text.as_bytes(), true)),
            prompt: format!(
                "Passphrase for \"{name}\", {} key {id} of {day}",
                key.kind()
            ),
        }
    }
}

/// A private key that the agent uses.
pub struct Held {
    link: Rc<Link>,
    key: PublicKey,
    grip: String,
    about: About,
    /// The name of a passphrase that was typed for the command before this one.
    nonce: String,
}
impl Held {
    pub fn new(link: &Rc<Link>, key: &PublicKey, about: About) -> Result<Self> {
        let grip = key.keygrip();
        let grip = grip.ok_or_else(|| Failure::new("Unsupported algorithm", 2 << 24 | 84))?;
        Ok(Self {
            link: link.clone(),
            key: key.clone(),
            grip: hex(&grip),
            about,
            nonce: String::new(),
        })
    }
    fn run(&self, first: &str, last: [String; 2], data: Option<(&str, &[u8])>) -> Result<Said> {
        let [between, last] = last;
        let all = [
            format!("{first} {}", self.grip),
            self.about.text.clone(),
            between,
            last,
        ];
        self.command(
            all.into_iter().filter(|own| !own.is_empty()).collect(),
            data,
        )
    }
    /// A command that names the key itself.
    pub fn by_name(&self, line: String) -> Result<Said> {
        self.command(vec![self.about.text.clone(), line], None)
    }
    fn command(&self, lines: Vec<String>, data: Option<(&str, &[u8])>) -> Result<Said> {
        self.link.run(&Call {
            lines,
            data,
            prompt: self.about.prompt.clone(),
            is_new: false,
        })
    }
    fn decrypted(&self, name: &str, all: Vec<Item>) -> Result<Said> {
        let mut own = vec![atom(name)];
        own.extend(all);
        let own = Item::List(vec![atom("enc-val"), Item::List(own)]);
        let mut raw = Vec::new();
        own.canonical(&mut raw);
        let last = [String::new(), "PKDECRYPT".into()];
        let mut said = self.run("SETKEY", last, Some(("CIPHERTEXT", &raw)))?;
        let list = Item::read(&said.data).filter(|own| own.name() == b"value");
        let own = list.as_ref().and_then(|own| own.list()?.get(1)?.bytes());
        said.data = Secret(own.ok_or_else(odd)?.to_vec());
        Ok(said)
    }
}
impl Holder for Held {
    fn key(&self) -> &PublicKey {
        &self.key
    }
    fn sign(&self, hash: Hash, digest: &[u8]) -> Result<Vec<Vec<u8>>> {
        let nonce = match self.nonce.is_empty() {
            true => String::new(),
            false => format!(" -- {}", self.nonce),
        };
        let digest_line = format!("SETHASH {} {}", hash.0, hex(digest));
        let own = self.run("SIGKEY", [digest_line, format!("PKSIGN{nonce}")], None)?;
        let list = Item::read(&own.data).filter(|own| own.name() == b"sig-val");
        let list = list.as_ref().and_then(|own| own.list()?.get(1));
        let names: &[&str] = match self.key.algorithm {
            algorithm::RSA | algorithm::RSA_SIGNS => &["s"],
            _ => &["r", "s"],
        };
        let numbers = names
            .iter()
            .map(|name| Some(plain(list?.value(name)?).to_vec()));
        let numbers: Vec<_> = numbers.collect::<Option<_>>().ok_or_else(odd)?;
        // It may be another key than the one that everybody knows.
        match algorithm::holds(
            self.key.algorithm,
            &self.key.numbers,
            hash,
            digest,
            &numbers,
        ) {
            Ok(true) => Ok(numbers),
            _ => Err(Failure::new("Bad signature", 2 << 24 | 8)),
        }
    }
    fn shared(&self, point: &[u8], wrapped: &[u8]) -> Result<Option<Secret>> {
        let wrapped = [&[wrapped.len() as u8], wrapped].concat();
        let all = vec![pair("s", wrapped), pair("e", point)];
        let own = self.decrypted("ecdh", all)?;
        Ok(first(&own.data).map(|own| Secret(own.to_vec())))
    }
    fn opened(&self, numbers: &[Vec<u8>]) -> Result<Option<Secret>> {
        let name = if numbers.len() == 1 { "rsa" } else { "elg" };
        // A number whose first bit is set would be one below zero.
        let positive = |own: &Vec<u8>| [&[0][..], plain(own)].concat();
        let all = ["a", "b"].iter().zip(numbers);
        let all = all.map(|(name, own)| pair(name, positive(own))).collect();
        let own = self.decrypted(name, all)?;
        // A card takes the bytes away that fill the number up.
        if own.note("PADDING") == Some("0") {
            return Ok(Some(own.data));
        }
        Ok(unpadded(&own.data))
    }
}

/// Makes keys with one passphrase for all of them.
pub struct Maker {
    link: Rc<Link>,
    /// The names of the passphrase and of the one for new keys.
    nonces: [String; 2],
    prompt: String,
}
impl Maker {
    /// Make a key, which the agent keeps.
    pub fn make(
        &mut self,
        make: Make,
        created: u32,
        name: &str,
        main: Option<&PublicKey>,
    ) -> Result<Held> {
        let mut request = Vec::new();
        store::request(make).canonical(&mut request);
        let time = bu_pgp::say::stamp(created.into());
        let [cache, new] = &self.nonces;
        let option = match new.is_empty() {
            true => String::new(),
            false => format!(" --passwd-nonce={new}"),
        };
        let line = format!("GENKEY --timestamp={time}{option} {cache}");
        let own = self.link.run(&Call {
            lines: vec![line.trim_end().into()],
            data: Some(("KEYPARAM", &request)),
            prompt: self.prompt.clone(),
            is_new: true,
        })?;
        let encrypts = matches!(make, Make::Curve(_, true));
        let key = Item::read(&own.data).and_then(|own| store::dated(&own, created, encrypts));
        let key = key.ok_or_else(odd)?;
        if let Some(own) = own.note("CACHE_NONCE") {
            self.nonces[0] = own.into();
        }
        let about = About::new("unlock", name, &key, main.unwrap_or(&key));
        let mut held = Held::new(&self.link, &key, about)?;
        held.nonce.clone_from(&self.nonces[0]);
        Ok(held)
    }
    /// The same passphrase for a key that was there before.
    pub fn with(&self, own: &mut Held) {
        own.nonce.clone_from(&self.nonces[0]);
    }
}

impl Gpg {
    /// Whether the user gave the passphrase with the command, so that nobody has to ask.
    pub fn is_given(&self) -> bool {
        let loopback = self.set.pinentry == Mode::Loopback;
        self.set.passphrase.is_some() && (loopback || self.con.batch.get())
    }
    /// Whether the agent is the one that asks for passphrases.
    pub fn asks_agent(&self) -> bool {
        self.set.pinentry == Mode::Ask && !self.is_given() && self.link.is_there(true)
    }
    /// The same for a key, which it may have open already.
    pub fn agent_opens(&self, key: &PublicKey) -> bool {
        match self.set.pinentry {
            _ if self.is_given() => false,
            Mode::Ask => self.link.is_there(true),
            _ => self.link.is_there(false) && self.link.is_open(key),
        }
    }
    pub fn asked_as(&self, what: &str, block: &Keyblock, key: &PublicKey) -> About {
        let name = shown(&block.name(&self.state(block)));
        About::new(what, &name, key, &block.primary)
    }
    pub fn held(&self, block: &Keyblock, key: &PublicKey) -> Result<Held> {
        Held::new(&self.link, key, self.asked_as("unlock", block, key))
    }
    /// Whoever makes new keys in the agent, whose passphrase it asks for.
    pub fn key_maker(&self, prompt: String) -> Maker {
        Maker {
            link: self.link.clone(),
            nonces: Default::default(),
            prompt,
        }
    }
    /// The same for a new part of a key, which gets the passphrase that the key has.
    pub fn maker_like(&self, held: &Held) -> Result<Maker> {
        let own = held.by_name(format!("PASSWD --verify {}", held.grip))?;
        let note = |name: &str| own.note(name).unwrap_or_default().to_owned();
        Ok(Maker {
            link: self.link.clone(),
            nonces: [note("CACHE_NONCE"), note("PASSWD_NONCE")],
            prompt: held.about.prompt.clone(),
        })
    }
    /// The private part of a key as a packet has it, with its passphrase around it. The nonce is
    /// for the parts of the same key.
    pub fn exported(
        &self,
        block: &Keyblock,
        key: &PublicKey,
        nonce: &mut String,
    ) -> Result<Vec<u8>> {
        match self.given_away(block, key, nonce, false)? {
            Loose::Open(own) => {
                let mut own = own;
                own.key = key.clone();
                own.packet(None, store::COUNT)
            }
            Loose::Locked(own) => {
                let mut out = key.body.clone();
                own.write(&mut out);
                Ok(out)
            }
        }
    }
    /// The private part of a key as the agent gives it away: `open`, once its user has said the
    /// passphrase, or else with the passphrase around it.
    pub fn given_away(
        &self,
        block: &Keyblock,
        key: &PublicKey,
        nonce: &mut String,
        open: bool,
    ) -> Result<Loose> {
        let link = &self.link;
        let held = Held::new(link, key, self.asked_as("export", block, key))?;
        let wrap_key = link.ask("KEYWRAP_KEY --export".into())?.data;
        // The numbers of a key without a passphrase come as they are.
        let form = match link.facts(&held.grip).get(5).map(|own| &own[..]) {
            Some("C") => "",
            _ if open => "",
            _ => " --openpgp",
        };
        let cache = match nonce.is_empty() {
            true => String::new(),
            false => format!(" --cache-nonce={nonce}"),
        };
        let last = format!("EXPORT_KEY{cache}{form} {}", held.grip);
        let own = held.by_name(last)?;
        if let Some(own) = own.note("CACHE_NONCE") {
            *nonce = own.into();
        }
        let raw = wrap::unwrap(&Aes::new(&wrap_key), &own.data).map(Secret);
        let list = raw.and_then(|own| Item::read(&own)).ok_or_else(odd)?;
        let (own, part) = store::unpacked(&list)?;
        // On a NIST curve nothing says whether the key signs or encrypts, which has a number more.
        let mut numbers = own.numbers.iter().zip(&key.numbers);
        if own.numbers.is_empty() || !numbers.all(|(a, b)| a == b) {
            return Err(odd());
        }
        Ok(part)
    }
    /// Ask for a new passphrase of each of these keys. An error names the ones that have it.
    pub fn new_passphrases(&self, block: &Keyblock, keys: &[&PublicKey]) -> Result<()> {
        let mut nonces = [String::new(), String::new()];
        for (at, key) in keys.iter().enumerate() {
            let held = self.held(block, key)?;
            let options = ["cache-nonce", "passwd-nonce"].iter().zip(&nonces);
            let options = options.filter(|own| !own.1.is_empty());
            let options: String = options
                .map(|own| format!(" --{}={}", own.0, own.1))
                .collect();
            let last = format!("PASSWD{options} {}", held.grip);
            let own = held.by_name(last);
            let own = own.inspect_err(|_| {
                for (one, key) in keys.iter().enumerate().filter(|_| at > 0) {
                    let word = if one < at { "new" } else { "old" };
                    let id = key.long_id();
                    self.con
                        .error(format_args!("key {id} has the {word} passphrase"));
                }
            })?;
            for (to, name) in nonces.iter_mut().zip(["CACHE_NONCE", "PASSWD_NONCE"]) {
                if let Some(own) = own.note(name) {
                    *to = own.into();
                }
            }
        }
        Ok(())
    }
    /// A passphrase that the agent asks for, or knows by this name.
    pub fn from_agent(
        &self,
        name: &str,
        about: &str,
        prompt: &str,
        is_new: bool,
    ) -> Result<Secret> {
        let how = match is_new {
            true => format!("--repeat={} --check --newsymkey", self.set.repeat.min(1)),
            false => "--repeat=0".into(),
        };
        let about = escaped(about.as_bytes(), true);
        let name = if self.set.agent.no_memory { "X" } else { name };
        let own = self.link.run(&Call {
            lines: vec![format!("GET_PASSPHRASE --data {how} -- {name} X X {about}")],
            prompt: prompt.into(),
            is_new,
            ..Call::default()
        });
        match own {
            Ok(own) => Ok(own.data),
            // An agent on another machine asks its user for nothing but its keys.
            Err(e) if e.code & 0xffff == fault::FORBIDDEN => {
                let cancelled = || Failure::new("Operation cancelled", (2 << 24) + 99);
                self.secret(prompt, is_new, 1)?.ok_or_else(cancelled)
            }
            Err(e) => Err(e),
        }
    }
}
