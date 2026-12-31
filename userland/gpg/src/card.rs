//! Smart cards, which the agent talks to: --card-status, --card-edit, --change-pin, and the keys
//! that are made in a card, or go into one. The fields are those of the specification of the
//! OpenPGP application, version 3.4.
use crate::{
    agent::{About, Held, Said},
    generate::{Plan, Source},
    Gpg, STOPPED,
};
use bu_assuan::{fault, wire};
use bu_pgp::{
    algorithm::{self, Curve},
    files,
    key::PublicKey,
    keyblock::{grouped, Keyblock, AUTHENTICATES, CERTIFIES, ENCRYPTS, SIGNS},
    packet::{tag, written},
    private::Holder,
    ring::Who,
    say::{between, day, hex, moment, shown, stamp, unhex, Failure, Result},
    sexp::Item,
    store,
};
use bu_secret::Secret;
use std::{ffi::OsString, io::Read, path::PathBuf, rc::Rc};

/// The places for keys, with what they are for.
const PLACES: [(&str, u8); 3] = [
    ("Signature key", SIGNS | CERTIFIES),
    ("Encryption key", ENCRYPTS),
    ("Authentication key", AUTHENTICATES),
];
/// How long a value of a card can be that somebody types or has in a file.
const LONGEST: u64 = 16 * 1024;

/// A serial number as people read it: whoever made the card, and the number of the card.
pub fn short(serial: &[u8]) -> String {
    match serial {
        [0xd2, 0x76, 0, 1, 0x24, 1, _, _, maker @ .., _, _] if maker.len() == 6 => {
            format!("{} {}", hex(&maker[..2]), hex(&maker[2..]))
        }
        own => hex(own),
    }
}
/// Bytes as one word of a line.
fn coded(raw: &[u8]) -> String {
    raw.iter()
        .map(|b| match b {
            b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'-' | b'.' | b'/' | b':' | b'@' => {
                char::from(*b).to_string()
            }
            b => format!("%{b:02X}"),
        })
        .collect()
}
/// The name of a key in a card.
fn place_name(place: u8) -> String {
    format!("OPENPGP.{place}")
}
/// A name as a card has it, the family in front, in the usual order.
fn turned(name: &str) -> String {
    let (family, given) = name.split_once("<<").unwrap_or((name, ""));
    let own = format!("{given} {family}").replace('<', " ");
    own.trim().into()
}
fn odd() -> Failure {
    let code = fault::INVALID_RESPONSE;
    Failure::new(fault::text(code), 2 << 24 | code)
}

/// A place for a new key, with the name of the key that is lost then. Somebody has read that name,
/// and the agent replaces no other key.
#[derive(Clone)]
pub struct Spot {
    pub place: u8,
    old: Option<String>,
}
impl Spot {
    fn there(&self) -> &str {
        self.old.as_deref().unwrap_or("empty")
    }
    fn options(&self) -> String {
        let old = self.old.as_deref().unwrap_or("none");
        format!("--force --replaces={old}")
    }
}

/// What a card says about itself.
struct Facts(Vec<(String, Vec<u8>)>);
impl Facts {
    fn new(said: &Said, more: &Said) -> Self {
        let all = said.notes().iter().chain(more.notes());
        let all = all.map(|(name, own)| (name.clone(), wire::word(own.as_bytes())));
        Self(all.collect())
    }
    fn raw(&self, name: &str) -> &[u8] {
        let own = self.0.iter().find(|own| own.0 == name);
        own.map_or(&[], |own| &own.1)
    }
    fn text(&self, name: &str) -> String {
        String::from_utf8_lossy(self.raw(name)).into_owned()
    }
    /// A value of which there is one for each number.
    fn of(&self, name: &str, number: u8) -> Option<String> {
        let all = self.0.iter().filter(|own| own.0 == name);
        let mut all = all.map(|own| String::from_utf8_lossy(&own.1));
        all.find_map(|own| {
            let (front, rest) = own.split_once(' ').unwrap_or((&own, ""));
            (front.parse() == Ok(number)).then(|| rest.to_owned())
        })
    }
    fn serial(&self) -> Vec<u8> {
        let own = self.text("SERIALNO");
        let own = own.split(' ').next().unwrap_or_default().as_bytes();
        unhex(own).unwrap_or_default()
    }
    fn print(&self, place: u8) -> Option<Vec<u8>> {
        let own = unhex(self.of("KEY-FPR", place)?.as_bytes())?;
        own.iter().any(|b| *b != 0).then_some(own)
    }
    /// The keygrip of a key that can be read.
    fn grip(&self, place: u8) -> Option<String> {
        let name = place_name(place);
        let mut all = self.0.iter().filter(|own| own.0 == "KEYPAIRINFO");
        all.find_map(|own| {
            let own = String::from_utf8_lossy(&own.1);
            let mut words = own.split(' ');
            let grip = words.next()?.to_owned();
            (words.next() == Some(&name)).then_some(grip)
        })
    }
    /// A place with the key that it has now. One without a fingerprint has its keygrip for a name.
    fn spot(&self, place: u8) -> Spot {
        let old = self.print(place).map(|own| hex(&own));
        let old = old.or_else(|| self.grip(place));
        Spot { place, old }
    }
    fn time(&self, place: u8) -> u64 {
        let own = self.of("KEY-TIME", place);
        own.and_then(|own| own.parse().ok()).unwrap_or(0)
    }
    /// Whether the PIN is asked for with each signature, the longest PINs, and how often each of
    /// them can be wrong still.
    fn counts(&self) -> Vec<u32> {
        let own = self.text("CHV-STATUS");
        let own = own.split_whitespace();
        own.map(|own| own.parse().unwrap_or(0)).collect()
    }
    fn is_forced(&self) -> bool {
        self.counts().first() == Some(&0)
    }
    fn can(&self, name: &str) -> Option<String> {
        let own = self.text("EXTCAP");
        let mut all = own.split_whitespace().filter_map(|own| own.split_once('='));
        all.find(|own| own.0 == name).map(|own| own.1.to_owned())
    }
    fn has(&self, name: &str) -> bool {
        self.can(name).is_some_and(|own| own != "0")
    }
    /// The number of the algorithm in a place, and the bits of the key or the name of its curve.
    fn kind(&self, place: u8) -> Option<(u8, String)> {
        let own = self.of("KEY-ATTR", place)?;
        let (number, name) = own.split_once(' ')?;
        let number = number.parse().ok()?;
        // Behind the bits of an RSA key are its exponent and its form. The name of a curve may have a space.
        let name = match number {
            algorithm::RSA => name.split(' ').next()?,
            _ => name,
        };
        // It may have the name that lists of keys use.
        let own = store::by_name(name).map_or(name, |own| own.name);
        let own = match (own, number) {
            ("cv25519", algorithm::EDDSA) => "ed25519",
            (own, _) => own,
        };
        Some((number, own.to_owned()))
    }
    /// How PINs reach the card: as they are, or by what is made of them with one salt or three.
    fn derives(&self) -> &'static str {
        let (mut mode, mut salts) = (0, Vec::new());
        let mut left = self.raw("KDF");
        while let [tag, size, rest @ ..] = left {
            let Some((own, rest)) = rest.split_at_checked(usize::from(*size)) else {
                break;
            };
            match tag {
                0x81 => mode = own.first().copied().unwrap_or(0),
                0x84..=0x86 => salts.push(own),
                _ => {}
            }
            left = rest;
        }
        let is_one = salts.iter().all(|own| Some(own) == salts.first());
        match mode {
            0 => "off",
            _ if is_one => "single",
            _ => "on",
        }
    }
    fn wants_touch(&self, place: u8) -> Option<u8> {
        self.raw(&format!("UIF-{place}")).first().copied()
    }
}

impl Gpg {
    fn no_card(&self) -> Failure {
        Failure::new(fault::text(fault::NO_AGENT), 2 << 24 | fault::NO_AGENT)
    }
    /// Ask the card something.
    fn card(&self, line: impl std::fmt::Display) -> Result<Said> {
        if !self.link.is_there(true) {
            return Err(self.no_card());
        }
        self.link.ask(format!("SCD {line}"))
    }
    /// Whether there is a card, whose serial number a script hears.
    fn card_there(&self) -> Result<String> {
        let own = self.card("SERIALNO").and_then(|own| {
            let own = own.note("SERIALNO").unwrap_or_default();
            let own = own.split(' ').next().unwrap_or_default();
            if own.is_empty() {
                return Err(odd());
            }
            Ok(own.to_owned())
        });
        match own {
            Ok(own) => {
                self.con.status(format!("CARDCTRL 3 {own}"));
                Ok(own)
            }
            Err(e) => {
                // Without an agent nobody has looked for a card.
                if e.code != self.no_card().code {
                    self.con.status("CARDCTRL 4");
                }
                Err(e)
            }
        }
    }
    fn facts(&self) -> Result<Facts> {
        // With this the agent knows as well which keys are in the card.
        let said = self.link.ask("LEARN --sendinfo".into())?;
        let more = self.card("GETATTR KEY-ATTR").unwrap_or_default();
        Ok(Facts::new(&said, &more))
    }
    /// The same, with a word about what is in the way.
    fn some_card(&self) -> Result<Facts> {
        let own = self.card_there().and_then(|_| self.facts());
        own.map_err(|e| {
            if e.code == STOPPED {
                return e;
            }
            let text = format!("OpenPGP card not available: {}", e.text);
            self.con.error(text);
            Failure::new("", e.code)
        })
    }

    pub fn card_status(&self) -> Result<()> {
        let facts = self.some_card()?;
        match self.set.colons {
            true => self.card_for_programs(&facts),
            false => self.card_for_people(&facts).lines().for_each(|own| {
                self.con.line(own);
            }),
        }
        Ok(())
    }
    /// The key of this program that a card has a part of.
    fn block_of(&self, facts: &Facts) -> Option<(&Keyblock, &PublicKey)> {
        let mut all = (1..=3).filter_map(|own| facts.print(own));
        all.find_map(|own| {
            let (block, at) = self.rings.find(&Who::Id(own))?;
            Some((block, block.keys().nth(at)?))
        })
    }
    fn card_for_people(&self, facts: &Facts) -> String {
        let mut out = String::new();
        let mut row = |name: &str, own: &str| {
            let end = if name.starts_with(' ') { "" } else { ":" };
            out.push_str(&format!("{name}{end} {}", shown(own.as_bytes())));
            // A field without a value keeps its place.
            out.push('\n');
        };
        let set = |own: String| match own.is_empty() {
            true => "[not set]".into(),
            false => own,
        };
        row("Reader ...........", &facts.text("READER"));
        row("Application ID ...", &hex(&facts.serial()));
        let kind = facts.text("APPTYPE");
        if kind != "openpgp" {
            row("Application type .", &kind);
            return out;
        }
        row("Application type .", "OpenPGP");
        let version = u32::from_str_radix(&facts.text("APPVERSION"), 16).unwrap_or(0);
        let version = format!("{}.{}", version >> 8, version & 255);
        row("Version ..........", &version);
        let maker = facts.text("MANUFACTURER");
        let maker = maker.split_once(' ').map_or("", |own| own.1);
        row("Manufacturer .....", maker);
        let serial = short(&facts.serial());
        let number = serial.rsplit(' ').next().unwrap_or_default();
        row("Serial number ....", number);
        let name = turned(&facts.text("DISP-NAME"));
        row("Name of cardholder", &set(name));
        row("Language prefs ...", &set(facts.text("DISP-LANG")));
        let title = match &facts.text("DISP-SEX")[..] {
            "1" => "Mr.",
            "2" => "Ms.",
            _ => "",
        };
        row("Salutation .......", title);
        row("URL of public key ", &set(facts.text("PUBKEY-URL")));
        row("Login data .......", &set(facts.text("LOGIN-DATA")));
        for number in 1..=4 {
            let own = facts.text(&format!("PRIVATE-DO-{number}"));
            if !own.is_empty() {
                row(&format!("Private DO {number} ....."), &own);
            }
        }
        for number in 1..=3 {
            let own = facts.of("CA-FPR", number);
            let own = own.and_then(|own| unhex(own.as_bytes()));
            if let Some(own) = own.filter(|own| own.iter().any(|b| *b != 0)) {
                row(&format!("CA fingerprint {number} ."), &grouped(&own));
            }
        }
        let forced = if facts.is_forced() { "" } else { "not " };
        row("Signature PIN ....", &format!("{forced}forced"));
        let kinds: Vec<_> = (1..=3).filter_map(|own| facts.kind(own)).collect();
        if !kinds.is_empty() {
            let kinds: Vec<_> = kinds.into_iter().map(|own| own.1).collect();
            row("Key attributes ...", &kinds.join(" "));
        }
        let counts = facts.counts();
        let three = |from: usize| {
            let own = counts.iter().skip(from).take(3).map(u32::to_string);
            own.collect::<Vec<_>>().join(" ")
        };
        row("Max. PIN lengths .", &three(1));
        row("PIN retry counter ", &three(4));
        row("Signature counter ", &facts.text("SIG-COUNTER"));
        if facts.has("kdf") {
            row("KDF setting ......", facts.derives());
        }
        if facts.has("bt") {
            let word = |place: u8| match facts.wants_touch(place) {
                Some(0) | None => "off",
                Some(2) => "permanent",
                _ => "on",
            };
            let all = [("Sign", 1), ("Decrypt", 2), ("Auth", 3)];
            let all = all.map(|(name, place)| format!("{name}={}", word(place)));
            row("UIF setting ......", &all.join(" "));
        }
        let names = ["Signature key ....", "Encryption key....", "Authentication key"];
        for (place, name) in (1..=3).zip(names) {
            match facts.print(place) {
                None => row(name, "[none]"),
                Some(own) => {
                    row(name, &grouped(&own));
                    if facts.time(place) != 0 {
                        row("      created ....:", &moment(facts.time(place)));
                    }
                }
            }
        }
        let Some((block, key)) = self.block_of(facts) else {
            row("General key info..", "[none]");
            return out;
        };
        let is_first = *key == block.primary;
        let state = self.state(block);
        let front = if is_first { "pub" } else { "sub" };
        let about = format!(
            "{front}  {}/{} {} {}",
            key.kind(),
            key.long_id(),
            day(key.created.into()),
            shown(&block.name(&state))
        );
        row("General key info..", &about);
        let states = std::iter::once(&state.primary).chain(&state.subkeys);
        for (at, (key, own)) in block.keys().zip(states).enumerate() {
            let card = self.card_of(key);
            let mark = match (&card, self.has(key)) {
                (Some(_), _) => '>',
                (_, true) => ' ',
                _ => '#',
            };
            let front = if at == 0 { "sec" } else { "ssb" };
            let (kind, id, made) = (key.kind(), key.long_id(), day(key.created.into()));
            let end = crate::edit::end_of(own, self.rules.now);
            out.push_str(&format!("{front}{mark}  {kind}/{id}  created: {made}  {end}\n"));
            if let Some(own) = card {
                out.push_str(&format!("{:32}card-no: {}\n", "", short(&own)));
            }
        }
        out
    }
    fn card_for_programs(&self, facts: &Facts) {
        let line = |own: String| self.con.line(own);
        let word = |own: &str| between(own.as_bytes());
        let own = |name: &str| word(&facts.text(name));
        let kind = facts.text("APPTYPE");
        let kind = match &kind[..] {
            "openpgp" => "openpgp-card",
            own => own,
        };
        let serial = facts.serial();
        line(format!("Reader:{}:AID:{}:{kind}:", own("READER"), hex(&serial)));
        if kind != "openpgp-card" {
            return;
        }
        let version = u32::from_str_radix(&facts.text("APPVERSION"), 16).unwrap_or(0);
        line(format!("version:{version:04x}:"));
        let maker = facts.text("MANUFACTURER");
        let (number, maker) = maker.split_once(' ').unwrap_or((&maker, ""));
        let number: u32 = number.parse().unwrap_or(0);
        line(format!("vendor:{number:04x}:{}:", word(maker)));
        let serial = short(&serial);
        let serial = serial.rsplit(' ').next().unwrap_or_default();
        line(format!("serial:{serial}:"));
        let name = facts.text("DISP-NAME");
        let (family, given) = name.split_once("<<").unwrap_or((&name, ""));
        let part = |own: &str| word(&own.replace('<', " "));
        line(format!("name:{}:{}:", part(given), part(family)));
        line(format!("lang:{}:", own("DISP-LANG")));
        let title = match &facts.text("DISP-SEX")[..] {
            "1" => "m",
            "2" => "f",
            _ => "u",
        };
        line(format!("sex:{title}:"));
        line(format!("url:{}:", own("PUBKEY-URL")));
        line(format!("login:{}:", own("LOGIN-DATA")));
        line(format!("forcepin:{}:::", u8::from(facts.is_forced())));
        for place in 1..=3 {
            let Some((number, kind)) = facts.kind(place) else {
                continue;
            };
            let kind = match (kind.strip_prefix("rsa"), Curve::named(&kind)) {
                (Some(own), _) => own.to_owned(),
                (_, Some(own)) => store::list_name(own).to_owned(),
                _ => word(&kind),
            };
            line(format!("keyattr:{place}:{number}:{kind}:"));
        }
        let counts = facts.counts();
        let three = |from: usize| {
            let own = counts.iter().skip(from).take(3).map(u32::to_string);
            own.collect::<Vec<_>>().join(":")
        };
        line(format!("maxpinlen:{}:", three(1)));
        line(format!("pinretry:{}:", three(4)));
        line(format!("sigcount:{}:::", facts.text("SIG-COUNTER")));
        if facts.has("kdf") {
            line(format!("kdf:{}:", facts.derives()));
        }
        if facts.has("bt") {
            let all = [1, 2, 3].map(|own| facts.wants_touch(own).unwrap_or(0).to_string());
            line(format!("uif:{}:", all.join(":")));
        }
        for number in 1..=4 {
            let own = own(&format!("PRIVATE-DO-{number}"));
            if !own.is_empty() {
                line(format!("private_do:{number}:{own}:"));
            }
        }
        let three = |own: &dyn Fn(u8) -> String| [1, 2, 3].map(own).join(":");
        let trusted = |own: u8| {
            let own = facts.of("CA-FPR", own).unwrap_or_default();
            let is_none = own.bytes().all(|b| b == b'0');
            if is_none { String::new() } else { own }
        };
        line(format!("cafpr:{}:", three(&trusted)));
        let print = |own: u8| facts.print(own).map(|own| hex(&own)).unwrap_or_default();
        line(format!("fpr:{}:", three(&print)));
        line(format!("fprtime:{}:", three(&|own| facts.time(own).to_string())));
        let grip = |place: u8| facts.grip(place).unwrap_or_else(|| "0".repeat(40));
        line(format!("grp:{}:", three(&grip)));
    }

    /// Whether something with the card went well, for a script and for a person.
    fn did(&self, what: &str, done: Result<Said>) -> Result<bool> {
        match done {
            Ok(_) => {
                self.con.status("SC_OP_SUCCESS");
                Ok(true)
            }
            Err(e) if e.code == STOPPED => Err(e),
            Err(e) => {
                self.con.log(format_args!("{what}: {}", e.text));
                self.con.status(match e.code & 0xffff {
                    fault::CANCELLED => "SC_OP_FAILURE 1",
                    fault::BAD_PIN | fault::BAD_WORD | fault::PIN_BLOCKED => "SC_OP_FAILURE 2",
                    _ => "SC_OP_FAILURE",
                });
                Ok(false)
            }
        }
    }
    fn set(&self, name: &str, value: &[u8]) -> Result<bool> {
        let own = coded(value);
        let done = self.card(format_args!("SETATTR {name} {own}"));
        self.did(&format!("'{name}' of the card stays as it is"), done)
    }

    pub fn change_pin(&self) -> Result<()> {
        if self.con.batch.get() && self.set.commands.is_none() {
            self.con.error("can't do this in batch mode");
            return Ok(());
        }
        let facts = self.some_card()?;
        let serial = hex(&facts.serial());
        self.con
            .info(format_args!("OpenPGP card no. {serial} detected"));
        self.pins()
    }
    /// The questions about PINs, until there are no more of them.
    fn pins(&self) -> Result<()> {
        loop {
            self.person(PINS);
            let own = self.line("cardutil.change_pin.menu", "Your choice? ")?;
            let Some(own) = own else { return Ok(()) };
            let (line, good, bad) = match &own[..] {
                "1" => ("PASSWD 1", "PIN changed.", "the PIN stays as it is"),
                "2" => (
                    "PASSWD --reset 1",
                    "PIN unblocked and new PIN set.",
                    "the PIN stays as it is",
                ),
                "3" => ("PASSWD 3", "PIN changed.", "the Admin PIN stays as it is"),
                "4" => (
                    "PASSWD --reset 2",
                    "Reset Code set.",
                    "the Reset Code stays as it is",
                ),
                "" | "q" | "Q" => return Ok(()),
                _ => {
                    self.person("There is no such choice.");
                    continue;
                }
            };
            if self.did(bad, self.card(line))? {
                self.person(good);
            }
        }
    }

    pub fn card_edit(&mut self, operands: &[OsString]) -> Result<()> {
        if self.con.batch.get() && self.set.commands.is_none() && operands.is_empty() {
            self.con.error("can't do this in batch mode");
            return Ok(());
        }
        let mut facts = self.some_card()?;
        self.person(self.card_for_people(&facts));
        let mut given = operands.iter();
        let mut is_admin = false;
        loop {
            let line = match given.next() {
                Some(own) => Some(own.to_string_lossy().trim().to_owned()),
                None if self.con.batch.get() && self.set.commands.is_none() => return Ok(()),
                None => self.line("cardedit.prompt", "gpg/card> ")?,
            };
            let Some(line) = line else { return Ok(()) };
            let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((&line, ""));
            let word = word.to_ascii_lowercase();
            let rest = rest.trim();
            let Some(own) = MENU.iter().find(|own| own.0 == word) else {
                if !word.is_empty() {
                    self.con.log("Invalid command  (try \"help\")");
                    continue;
                }
                facts = self.facts()?;
                self.person(self.card_for_people(&facts));
                continue;
            };
            if own.1 && !is_admin {
                self.con.log("this needs the command 'admin' first");
                continue;
            }
            match &word[..] {
                "quit" | "q" => return Ok(()),
                "help" | "?" => {
                    for (name, needs, text) in MENU {
                        if (is_admin || !needs) && !text.is_empty() {
                            self.person(format_args!("{name:<14} {text}"));
                        }
                    }
                }
                "admin" => {
                    is_admin = match rest {
                        "on" => true,
                        "off" => false,
                        _ => !is_admin,
                    };
                    self.person(match is_admin {
                        true => "Admin commands are allowed",
                        false => "Admin commands are not allowed",
                    });
                }
                "openpgp" => {
                    self.did("the card has no such part", self.card("SWITCHAPP openpgp"))?;
                }
                "passwd" if is_admin => self.pins()?,
                "passwd" => {
                    if self.did("the PIN stays as it is", self.card("PASSWD 1"))? {
                        self.person("PIN changed.");
                    }
                }
                "unblock" => {
                    if self.did("the PIN stays as it is", self.card("PASSWD 2"))? {
                        self.person("PIN changed.");
                    }
                }
                _ => {
                    self.card_word(&word, rest, &facts)?;
                    let shows = matches!(&word[..], "list" | "l" | "verify");
                    facts = self.facts()?;
                    if shows {
                        self.person(self.card_for_people(&facts));
                    }
                }
            }
        }
    }
    /// The commands that look at the card, or change something in it.
    fn card_word(&mut self, word: &str, rest: &str, facts: &Facts) -> Result<()> {
        let usage = |text: &str| {
            self.person(format_args!("usage: {text}"));
            Ok(())
        };
        match word {
            "verify" => {
                let serial = hex(&facts.serial());
                let done = self.card(format_args!("CHECKPIN {serial}"));
                self.did("the PIN was not taken", done)?;
            }
            "name" => {
                let Some(family) = self.field("keygen.smartcard.surname", "Family name: ")? else {
                    return Ok(());
                };
                let Some(given) = self.field("keygen.smartcard.givenname", "Given name: ")? else {
                    return Ok(());
                };
                let own = format!("{family}<<{given}").replace(' ', "<");
                if own.len() > 39 {
                    self.person("A card has room for 39 characters.");
                    return Ok(());
                }
                self.set("DISP-NAME", own.as_bytes())?;
            }
            "lang" => {
                let text = "Languages, such as de or ende: ";
                let own = self.line("cardedit.change_lang", text)?;
                let Some(own) = own else { return Ok(()) };
                let is_good = own.len() <= 8 && own.len() % 2 == 0;
                if !(is_good && own.bytes().all(|b| b.is_ascii_lowercase())) {
                    self.person("These are up to four languages with two small letters each.");
                    return Ok(());
                }
                self.set("DISP-LANG", own.as_bytes())?;
            }
            "salutation" | "sex" => {
                let text = "Salutation (M for Mr., F for Ms., or nothing): ";
                let own = self.line("cardedit.change_sex", text)?;
                let own = match own.map(|own| own.to_ascii_uppercase()).as_deref() {
                    None => return Ok(()),
                    Some("M") => "1",
                    Some("F") => "2",
                    Some("") => "9",
                    _ => {
                        self.person("There is no such choice.");
                        return Ok(());
                    }
                };
                self.set("DISP-SEX", own.as_bytes())?;
            }
            "url" => {
                let text = "Address of the public key: ";
                let own = self.value(rest, "cardedit.change_url", text, 254)?;
                own.map(|own| self.set("PUBKEY-URL", &own)).transpose()?;
            }
            "login" => {
                let text = "Login name: ";
                let own = self.value(rest, "cardedit.change_login", text, 254)?;
                own.map(|own| self.set("LOGIN-DATA", &own)).transpose()?;
            }
            "privatedo" => {
                let (number, rest) = rest.split_at_checked(1).unwrap_or_default();
                if !matches!(number, "1" | "2" | "3" | "4") {
                    return usage("privatedo N [< FILE], where N is from 1 to 4");
                }
                let own = self.value(rest.trim(), "cardedit.change_private_do", "Data: ", 254)?;
                let name = format!("PRIVATE-DO-{number}");
                own.map(|own| self.set(&name, &own)).transpose()?;
            }
            "cafpr" => {
                if !matches!(rest, "1" | "2" | "3") {
                    return usage("cafpr N, where N is from 1 to 3");
                }
                let own = self.line("cardedit.change_cafpr", "CA fingerprint: ")?;
                let Some(own) = own else { return Ok(()) };
                let own = own.replace([' ', ':'], "");
                let own = match own.is_empty() {
                    true => Some(vec![0; 20]),
                    false => unhex(own.as_bytes()).filter(|own| own.len() == 20),
                };
                match own {
                    Some(own) => drop(self.set(&format!("CA-FPR-{rest}"), &own)?),
                    None => self.person("A fingerprint has 40 digits here."),
                }
            }
            "readcert" => {
                let own = rest.strip_prefix('3').map(str::trim_start);
                let Some(name) = own.and_then(|own| own.strip_prefix('>')) else {
                    return usage("readcert 3 > FILE");
                };
                let own = self.card("READCERT OPENPGP.3");
                if let Ok(own) = &own {
                    let mut to = files::output(path(name).as_os_str(), false, &self.con)?;
                    to.write_all(&own.data)?;
                    to.finish()?;
                }
                self.did("the card has no certificate", own)?;
            }
            "writecert" => {
                let own = rest.strip_prefix('3').map(str::trim_start);
                let Some(own) = own.filter(|own| own.starts_with('<')) else {
                    return usage("writecert 3 < FILE");
                };
                let Some(raw) = self.value(own, "", "", LONGEST as usize)? else {
                    return Ok(());
                };
                let done = self.card_with("WRITECERT OPENPGP.3", "CERTDATA", &raw);
                self.did("the certificate stays as it is", done)?;
            }
            "forcesig" => {
                self.set("CHV-STATUS-1", &[u8::from(facts.is_forced())])?;
            }
            "uif" => {
                let mut words = rest.split_whitespace();
                let place = words.next().filter(|own| matches!(*own, "1" | "2" | "3"));
                let how = words.next().unwrap_or("on").to_ascii_lowercase();
                let how = ["off", "on", "permanent"].iter().position(|own| *own == how);
                let Some(place) = place else {
                    return usage("uif N [on|off|permanent], where N is from 1 to 3");
                };
                let Some(how) = how else {
                    self.con.error("a key waits for a touch or not: on, off, or permanent");
                    self.con.status("SC_OP_FAILURE");
                    return Ok(());
                };
                // Behind it stands what the user touches, which is a button.
                self.set(&format!("UIF-{place}"), &[how as u8, 0x20])?;
            }
            "kdf-setup" => {
                let salt = || -> Result<[u8; 8]> {
                    let own = crate::misc::random(8)?;
                    own.first_chunk().copied().ok_or_else(odd)
                };
                let how = match rest {
                    "" | "on" => Some([salt()?, salt()?, salt()?]),
                    "single" => Some([salt()?; 3]),
                    "off" => None,
                    _ => return usage("kdf-setup [on|single|off]"),
                };
                let own = bu_card::openpgp::OpenPgp::derivation(how);
                if self.set("KDF", &own)? {
                    self.person("The PINs are those of a new card again.");
                }
            }
            "fetch" => match facts.text("PUBKEY-URL") {
                own if !own.is_empty() => self.fetch(&[own.into()]).or_else(|e| self.told(e))?,
                _ => match facts.print(1) {
                    Some(own) => self
                        .receive(&[hex(&own).into()])
                        .or_else(|e| self.told(e))?,
                    None => self.con.log("the card says nothing about its public key"),
                },
            },
            "key-attr" => self.key_kinds(facts)?,
            "factory-reset" => self.like_new(facts)?,
            "generate" => self.keys_in_card(facts)?,
            _ => {}
        }
        Ok(())
    }
    /// A failure that ends what was asked for, and not the menu.
    fn told(&self, own: Failure) -> Result<()> {
        if own.code == STOPPED {
            return Err(own);
        }
        if !own.text.is_empty() {
            self.con.log(own.text);
        }
        Ok(())
    }
    /// A part of a name, in the characters of a card.
    fn field(&self, word: &str, text: &str) -> Result<Option<String>> {
        loop {
            let Some(own) = self.line(word, text)? else {
                return Ok(None);
            };
            let is_plain = own.bytes().all(|b| matches!(b, b' '..=b'~'));
            match is_plain && !own.contains(['<', '>']) {
                true => return Ok(Some(own)),
                false => self.person("A name has plain ASCII letters here, and no < or >."),
            }
        }
    }
    /// A value from a file, if there is a `<` with its name, or from whoever is asked.
    fn value(&self, rest: &str, word: &str, text: &str, most: usize) -> Result<Option<Vec<u8>>> {
        let own = match rest.strip_prefix('<') {
            Some(name) => {
                let name = path(name);
                let read = || -> Result<Vec<u8>> {
                    let mut raw = Vec::new();
                    let from = std::fs::File::open(&name)?;
                    from.take(LONGEST + 1).read_to_end(&mut raw)?;
                    Ok(raw)
                };
                match read() {
                    Ok(own) => Some(own),
                    Err(e) => {
                        let name = shown(name.as_os_str().as_encoded_bytes());
                        self.con
                            .log(format_args!("can't open '{name}': {}", e.text));
                        return Ok(None);
                    }
                }
            }
            None => self.line(word, text)?.map(String::into_bytes),
        };
        let own = own.filter(|own| {
            let fits = own.len() <= most;
            if !fits {
                self.person(format_args!("There is room for {most} bytes."));
            }
            fits
        });
        Ok(own)
    }
    fn card_with(&self, line: &str, name: &str, raw: &[u8]) -> Result<Said> {
        if !self.link.is_there(true) {
            return Err(self.no_card());
        }
        self.link.run(&crate::agent::Call {
            lines: vec![format!("SCD {line}")],
            data: Some((name, raw)),
            ..Default::default()
        })
    }
    /// Ask for the kind of key in each place, which loses the key that is there.
    fn key_kinds(&self, facts: &Facts) -> Result<()> {
        for (place, (name, usage)) in (1..=3).zip(PLACES) {
            let now = facts.kind(place).map(|own| own.1).unwrap_or_default();
            let spot = facts.spot(place);
            let lost = match &spot.old {
                Some(own) => format!(" (another kind replaces the key {own})"),
                None => String::new(),
            };
            self.person(format_args!("\n{name}, which is {now} now{lost}:"));
            self.person("   1  RSA\n   2  on an elliptic curve\n");
            let is_rsa = loop {
                let Some(own) = self.line("cardedit.genkeys.algo", "Your choice? ")? else {
                    return Ok(());
                };
                match &own[..] {
                    "1" => break true,
                    "2" => break false,
                    "" => break now.starts_with("rsa"),
                    "q" | "Q" => return Ok(()),
                    _ => self.person("There is no such choice."),
                }
            };
            let encrypts = usage == ENCRYPTS;
            let (number, kind) = if is_rsa {
                let usual = now.strip_prefix("rsa").and_then(|own| own.parse().ok());
                let usual = usual.unwrap_or(2048);
                let text = format!("How many bits, from 1024 to 4096? ({usual}) ");
                let bits: usize = loop {
                    let Some(own) = self.line("cardedit.genkeys.size", &text)? else {
                        return Ok(());
                    };
                    match own.parse() {
                        _ if own.is_empty() => break usual,
                        Ok(own @ 1024_usize..=4096) => break own.next_multiple_of(32),
                        _ => self.person("RSA keys have 1024 to 4096 bits here."),
                    }
                };
                (algorithm::RSA, format!("rsa{bits}"))
            } else {
                let Some(own) = self.ask_curve()? else {
                    return Ok(());
                };
                match (own, encrypts) {
                    ("curve25519", true) => (algorithm::ECDH, "cv25519".into()),
                    ("curve25519", false) => (algorithm::EDDSA, "ed25519".into()),
                    (own, true) => (algorithm::ECDH, own.into()),
                    (own, false) => (algorithm::ECDSA, own.into()),
                }
            };
            if kind == now {
                continue;
            }
            let options = spot.options();
            let done = self.card(format_args!(
                "SETATTR KEY-ATTR {options} {place} {number} {kind}"
            ));
            if !self.did(&format!("the card takes no {kind} there"), done)? {
                return Ok(());
            }
        }
        Ok(())
    }
    /// Make a card new again (section 7.2.17 of the specification).
    fn like_new(&self, facts: &Facts) -> Result<()> {
        if !matches!(facts.can("si").as_deref(), Some("3" | "5")) {
            self.con.log("this card cannot be made new again");
            return Ok(());
        }
        self.person(format_args!(
            "\nAll keys and all data of the card {} will be lost.\n",
            short(&facts.serial())
        ));
        let text = "Make the card new again?";
        if !self.agrees("cardedit.factory-reset.proceed", text)? {
            return Ok(());
        }
        let text = "Really? Then type \"yes\": ";
        let own = self.line("cardedit.factory-reset.really", text)?;
        if own.is_none_or(|own| own != "yes") {
            return Ok(());
        }
        let done = self.card("LOCK --wait").and_then(|_| {
            let own = self.reset_locked();
            // Whatever came of it, others may use the card again.
            let _ = self.card("RESET");
            let _ = self.card("SERIALNO");
            let _ = self.card("UNLOCK");
            own
        });
        self.did("the card is not new", done)?;
        Ok(())
    }
    fn reset_locked(&self) -> Result<Said> {
        self.card("RESET --keep-lock")?;
        self.card("SERIALNO undefined")?;
        let send = |own: &str| -> Result<[u8; 2]> {
            let said = self.card(format_args!("APDU {own}"))?;
            said.data.last_chunk().copied().ok_or_else(odd)
        };
        let good = |own: [u8; 2]| match own {
            [0x90, 0] => Ok(Said::default()),
            _ => Err(Failure::new("Card error", 2 << 24 | fault::CARD_ERROR)),
        };
        good(send("00A4040006D27600012401")?)?;
        // It can only end where nobody has a PIN any more.
        for pin in ["81", "83"] {
            for _ in 0..16 {
                let own = send(&format!("002000{pin}08{}", "40".repeat(8)))?;
                if matches!(own, [0x69, 0x83]) {
                    break;
                }
            }
        }
        good(send("00E60000")?)?;
        good(send("00440000")?)
    }

    /// Have the card make a key, and the agent know that it is there.
    pub fn key_of_card(&self, spot: &Spot, created: u32, encrypts: bool) -> Result<PublicKey> {
        let time = stamp(created.into());
        let (options, place) = (spot.options(), spot.place);
        self.card(format_args!("GENKEY --timestamp={time} {options} {place}"))?;
        self.known_in_card(place, created, encrypts)
    }
    /// The public part of a key in the card, which the agent uses for this program from now on.
    fn known_in_card(&self, place: u8, created: u32, encrypts: bool) -> Result<PublicKey> {
        let own = format!("READKEY --card -- {}", place_name(place));
        let own = self.link.ask(own)?;
        let key = Item::read(&own.data).and_then(|own| store::dated(&own, created, encrypts));
        key.ok_or_else(odd)
    }
    /// Move a new key of the agent into the card. A copy stays in a file, with its passphrase.
    pub fn into_card(&self, own: Held, spot: &Spot, name: &str) -> Result<Rc<Held>> {
        let key = own.key().clone();
        let done = self.copied(&key).and_then(|()| {
            self.put_in(&key, spot)?;
            self.link.delete(&key)?;
            self.known_in_card(spot.place, key.created, spot.place == 2)
        });
        // Without a card that has it, nobody wants the key.
        let kept = done.inspect_err(|_| drop(self.link.delete(&key)))?;
        let about = About::new("unlock", name, &kept, &kept);
        Ok(Rc::new(Held::new(&self.link, &kept, about)?))
    }
    fn copied(&self, key: &PublicKey) -> Result<()> {
        let block = Keyblock::new(key.clone());
        let body = self.exported(&block, key, &mut String::new())?;
        let mut raw = Secret::with_room(body.len() + 16);
        written(tag::SECRET_KEY, &body, &mut raw.0);
        let path = self.set.home.join(format!("sk_{}.gpg", key.long_id()));
        crate::generate::private_file(&path, &raw)?;
        let name = shown(path.as_os_str().as_encoded_bytes());
        self.con
            .info(format_args!("Note: backup of card key saved to '{name}'"));
        self.con
            .status(format!("BACKUP_KEY_CREATED {} {name}", key.hex()));
        Ok(())
    }
    /// Put a private key of the agent into the card.
    pub fn put_in(&self, key: &PublicKey, spot: &Spot) -> Result<Said> {
        let serial = self.card("SERIALNO")?;
        let serial = serial.note("SERIALNO").unwrap_or_default();
        let serial = serial.split(' ').next().unwrap_or_default().to_owned();
        let grip = hex(&key.keygrip().unwrap_or_default());
        let time = stamp(key.created.into());
        // The fingerprint of such a key has these in it as well.
        let wraps = match (key.algorithm, key.numbers.get(2)) {
            (algorithm::ECDH, Some(own)) => format!(" 03{}", hex(own)),
            _ => String::new(),
        };
        let (options, place) = (spot.options(), place_name(spot.place));
        let about = About::new("export", "", key, key);
        let line = format!("KEYTOCARD {options} {grip} {serial} {place} {time}{wraps}");
        Held::new(&self.link, key, about)?.by_name(line)
    }

    fn keys_in_card(&mut self, facts: &Facts) -> Result<()> {
        // A key that somebody needs for old messages is worth a copy.
        let text = "Keep a copy of the encryption key in a file? (Y/n) ";
        let own = self.line("cardedit.genkeys.backup_enc", text)?;
        let Some(own) = own else { return Ok(()) };
        let copies = !matches!(own.as_bytes().first(), Some(b'n' | b'N'));
        if (1..=3).any(|own| facts.spot(own).old.is_some()) {
            self.con.log("Note: keys are already stored on the card!");
            for (place, (name, _)) in (1..=3).zip(PLACES) {
                self.person(format_args!("   {name}: {}", facts.spot(place).there()));
            }
            let text = "Make new ones in their place?";
            if !self.agrees("cardedit.genkeys.replace_keys", text)? {
                return Ok(());
            }
        }
        self.person("A new card has the PIN 123456 and the Admin PIN 12345678. Change both with --change-pin.");
        // The card asks once for all signatures over the new keys.
        let was_forced = facts.is_forced();
        if was_forced && self.card("SETATTR CHV-STATUS-1 %01").is_err() {
            self.con.log("the PIN is asked for with each signature");
        }
        let done = self.keys_with(facts, copies);
        if was_forced {
            let _ = self.card("SETATTR CHV-STATUS-1 %00");
        }
        match done {
            Ok(None) => Ok(()),
            Ok(Some(block)) => {
                self.presented(&block);
                self.created(&block, "");
                Ok(())
            }
            Err(e) if e.code == STOPPED => Err(e),
            Err(e) => {
                self.con
                    .log(format_args!("key generation failed: {}", e.text));
                self.con.status(format!("ERROR key_generate {}", e.code));
                self.con.status("KEY_NOT_CREATED ");
                Ok(())
            }
        }
    }
    fn keys_with(&mut self, facts: &Facts, copies: bool) -> Result<Option<Keyblock>> {
        self.card(format_args!("CHECKPIN {}", hex(&facts.serial())))?;
        let mut plan = Plan::new(crate::generate::time());
        plan.make = Source::Card(facts.spot(1));
        plan.usage = SIGNS | CERTIFIES;
        let second = match copies {
            true => {
                let own = facts.kind(2).ok_or_else(odd)?.1;
                Source::Copied(crate::generate::kind(&own, Some(ENCRYPTS))?, facts.spot(2))
            }
            false => Source::Card(facts.spot(2)),
        };
        let third = Source::Card(facts.spot(3));
        plan.subs = vec![(third, AUTHENTICATES), (second, ENCRYPTS)];
        let Some(end) = self.ask_end(crate::generate::time())? else {
            return Ok(None);
        };
        (plan.expires, plan.sub_expires) = (end, end);
        let Some(name) = self.ask_name(true)? else {
            return Ok(None);
        };
        plan.name = name;
        plan.likes = self.likes()?;
        self.made(plan).map(Some)
    }

    /// A key that a card has already, for this use, or a card key that somebody chooses. With it
    /// comes what the card uses it for.
    pub fn from_card(&self, uses: &str) -> Result<(Source, u8)> {
        let usage = match uses {
            "" | "default" | "-" => ENCRYPTS,
            own => crate::generate::usage(own).ok_or_else(crate::generate::wrong_use)?,
        };
        let key = self.ready_in_card(usage)?;
        Ok((Source::There(Box::new(key)), usage))
    }
    fn ready_in_card(&self, usage: u8) -> Result<PublicKey> {
        let facts = self.some_card()?;
        let place = PLACES.iter().position(|own| own.1 & usage != 0);
        let place = place.map_or(1, |own| own as u8 + 1);
        let time = u32::try_from(facts.time(place)).unwrap_or(0);
        if facts.print(place).is_none() {
            return Err(crate::unlock::no_private());
        }
        self.known_in_card(place, time, place == 2)
    }
    pub fn ask_card_key(&self) -> Result<Option<(PublicKey, u8)>> {
        let facts = self.some_card()?;
        let all = (1..=3).filter(|own| facts.print(*own).is_some());
        let all: Vec<u8> = all.collect();
        if all.is_empty() {
            return Err(crate::unlock::no_private());
        }
        for own in &all {
            let kind = facts.kind(*own).map(|own| own.1).unwrap_or_default();
            let name = PLACES[usize::from(own - 1)].0;
            self.person(format_args!("   {own}  {} {kind}  {name}", place_name(*own)));
        }
        loop {
            let Some(own) = self.line("keygen.cardkey", "Your choice? ")? else {
                return Ok(None);
            };
            if matches!(&own[..], "q" | "Q") {
                return Ok(None);
            }
            let Some(own) = own.parse().ok().filter(|own| all.contains(own)) else {
                self.person("There is no such choice.");
                continue;
            };
            let time = u32::try_from(facts.time(own)).unwrap_or(0);
            let key = self.known_in_card(own, time, own == 2)?;
            return Ok(Some((key, PLACES[usize::from(own - 1)].1)));
        }
    }
    /// Which place of a card is for a key, with a question where others would do as well.
    pub fn ask_place(&self, key: &PublicKey, usage: u8) -> Result<Option<Spot>> {
        let facts = self.some_card()?;
        let can = algorithm::usage(key.algorithm);
        let fits = |own: &u8| {
            let one = PLACES[usize::from(own - 1)].1;
            // A key that signs others belongs where signatures are made.
            can & one != 0 && (usage & one != 0 || *own == 3 && usage & (SIGNS | CERTIFIES) != 0)
        };
        let all: Vec<u8> = (1..=3).filter(fits).collect();
        if all.is_empty() {
            self.con.log("no place of the card is for such a key");
            return Ok(None);
        }
        self.person("Which place of the card is for the key?\n");
        for own in &all {
            let name = PLACES[usize::from(own - 1)].0;
            let spot = facts.spot(*own);
            self.person(format_args!("   {own}  {name}: {}", spot.there()));
        }
        self.person("");
        let place = loop {
            let own = self.line("cardedit.genkeys.storekeytype", "Your choice? ")?;
            let Some(own) = own.filter(|own| !matches!(&own[..], "" | "q" | "Q")) else {
                return Ok(None);
            };
            match own.parse().ok().filter(|own| all.contains(own)) {
                Some(own) => break own,
                None => self.person("There is no such choice."),
            }
        };
        let spot = facts.spot(place);
        if let Some(own) = &spot.old {
            self.con
                .log("WARNING: such a key has already been stored on the card!");
            let text = format!("Put this key in the place of {own}?");
            if !self.agrees("cardedit.genkeys.replace_key", &text)? {
                return Ok(None);
            }
        }
        Ok(Some(spot))
    }
    /// Copy a private key of the agent into the card, where nothing has asked it to stay out.
    pub fn to_card(&self, key: &PublicKey, usage: u8) -> Result<Option<u8>> {
        if self.card_of(key).is_some() {
            self.con.log("the key is in a card already");
            return Ok(None);
        }
        let Some(spot) = self.ask_place(key, usage)? else {
            return Ok(None);
        };
        let done = self.put_in(key, &spot);
        let what = "the key did not go into the card";
        Ok(self.did(what, done)?.then_some(spot.place))
    }
    /// Take the private key away that is in the card now, so that the card is the only one with it.
    pub fn only_in_card(&self, key: &PublicKey, place: u8) -> Result<()> {
        let own = self.card(format_args!("READKEY -- {}", place_name(place)))?;
        let there = Item::read(&own.data).and_then(|own| store::known(&own));
        let is_it = there.is_some_and(|own| own.keygrip() == key.keygrip());
        if !is_it {
            return Err(Failure::new("the card has another key now", OWN_FAULT));
        }
        self.link.delete(key)?;
        self.known_in_card(place, key.created, place == 2).map(drop)
    }
    /// A new key of the card for one of its uses, with what it is for.
    pub fn new_card_key(&self) -> Result<Option<(Source, u8)>> {
        let facts = self.some_card()?;
        self.person("What is the new key of the card for?\n");
        for (own, (name, _)) in (1..=3).zip(PLACES) {
            let spot = facts.spot(own);
            self.person(format_args!("   {own}  {name}: {}", spot.there()));
        }
        self.person("");
        let place: u8 = loop {
            let own = self.line("cardedit.genkeys.subkeytype", "Your choice? ")?;
            let Some(own) = own.filter(|own| !matches!(&own[..], "" | "q" | "Q")) else {
                return Ok(None);
            };
            match own.parse().ok().filter(|own| (1..=3).contains(own)) {
                Some(own) => break own,
                None => self.person("There is no such choice."),
            }
        };
        let spot = facts.spot(place);
        if let Some(own) = &spot.old {
            self.con
                .log("WARNING: such a key has already been stored on the card!");
            let text = format!("Make a new one in the place of {own}?");
            if !self.agrees("cardedit.genkeys.replace_key", &text)? {
                return Ok(None);
            }
        }
        let usage = PLACES[usize::from(place - 1)].1 & !CERTIFIES;
        Ok(Some((Source::Card(spot), usage)))
    }
}
const OWN_FAULT: u32 = 2 << 24 | 1;
/// The name of a file that a menu gets, where no shell knows the folder of the user.
fn path(name: &str) -> PathBuf {
    let name = name.trim();
    let home = std::env::var_os("HOME");
    match (name.strip_prefix("~/"), home) {
        (Some(own), Some(home)) => PathBuf::from(home).join(own),
        _ => name.into(),
    }
}

/// The commands of the menu, whether they are for the administrator, and what they do.
const MENU: &[(&str, bool, &str)] = &[
    ("quit", false, "leave this menu"),
    ("q", false, ""),
    ("help", false, "show this help"),
    ("?", false, ""),
    ("list", false, "show the card again"),
    ("l", false, ""),
    ("admin", false, "allow the commands that need the Admin PIN, or no more"),
    ("name", true, "change the name of the holder"),
    ("lang", true, "change the languages of the holder"),
    ("salutation", true, "change how the holder is addressed"),
    ("sex", true, ""),
    ("url", true, "change where the public key is, which < FILE gives as well"),
    ("login", true, "change the login name, which < FILE gives as well"),
    ("fetch", false, "get the public key from there, or from a keyserver"),
    ("generate", true, "make new keys in the card"),
    ("key-attr", true, "change the kinds of the keys"),
    ("forcesig", true, "ask for the PIN with each signature, or no more"),
    ("cafpr", true, "change the fingerprint of a key that is trusted"),
    ("privatedo", true, "write data of your own into the card"),
    ("readcert", false, "write the certificate into a file"),
    ("writecert", true, "put a certificate into the card"),
    ("uif", true, "have a key wait for a touch"),
    ("kdf-setup", true, "send no PIN as it is: on, single, or off"),
    ("factory-reset", true, "make the card new again, without any key"),
    ("passwd", false, "change a PIN"),
    ("verify", false, "try the PIN, and show the card"),
    ("unblock", false, "set a new PIN with the Reset Code"),
    ("openpgp", false, "use the part of the card that is for OpenPGP"),
];
const PINS: &str = "
   1  change the PIN
   2  set a new PIN where the old one is blocked or forgotten
   3  change the Admin PIN
   4  set the Reset Code
   Q  no more
";

#[test]
fn a_card_has_a_short_number() {
    let own = unhex(b"D276000124010304FFFE000004710000").unwrap();
    assert_eq!(short(&own), "FFFE 00000471");
    assert_eq!(short(&own[1..]), "76000124010304FFFE000004710000");
    assert_eq!(turned("Doe<<Jane<Anna"), "Jane Anna Doe");
    assert_eq!(coded(b"a b+\x81"), "a%20b%2B%81");
}
