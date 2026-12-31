//! Keys in a smart card with the application for OpenPGP. The agent of Debian has a program of its
//! own for cards, and hands the commands behind `SCD` to it; here the agent answers those itself.
//!
//! A card locks after a few wrong PINs, so each PIN goes there once, as its user typed it, and a
//! wrong one ends the command. A PIN stands in no message.
use crate::{
    ask::{Client, Question},
    keys::{failed, Wish},
    now,
    options::{card_options, Settings},
    session::{canonical, data, grip, inquire, status, text, time, Words},
    Agent, Result, LIKE,
};
use bu_assuan::{
    fault::{self, Fault, AGENT},
    wire::{escaped, word},
};
use bu_card::{
    openpgp::{Able, Kind, OpenPgp, Pin, Private as Numbers, Public, Slot},
    Watch,
};
use bu_cipher::fresh::Rsa;
use bu_pgp::{
    algorithm::{self, plain, Curve, Doing, Hash},
    key::PublicKey,
    private::{filled, Private},
    say::{hex, unhex},
    sexp::{atom, pair, Item},
    store::{self, Loose, Over, Shadow},
};
use bu_secret::Secret;
use std::{
    ops::{Deref, DerefMut},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

const SLOTS: [Slot; 3] = [Slot::Sign, Slot::Open, Slot::Login];
/// How long another program may have the reader first.
const TURN: Duration = Duration::from_secs(20);

/// What everyone may know of a card: its serial number, and its keys with their keygrips.
type Known = (Vec<u8>, Vec<(Slot, PublicKey, Vec<u8>)>);

/// The card that is in use, or where one will be.
#[derive(Default)]
pub struct Held {
    card: Option<OpenPgp>,
    /// Someone sent it commands of their own, and it may be in any state.
    is_odd: bool,
    used: Duration,
    /// How long it stays without use.
    life: Option<Duration>,
    /// The administrator's commands are off.
    is_plain: bool,
}
struct State {
    /// None while somebody has it.
    held: Option<Held>,
    /// What was there when somebody looked last.
    known: Option<Known>,
    /// Asks whether the card is there while somebody has it.
    watch: Option<Watch>,
    /// Whoever has the card lets go of it afterwards.
    forget: bool,
    /// As in what is held, for the time while somebody has it.
    life: Option<Duration>,
}
struct Room {
    state: Mutex<State>,
    /// Somebody gave the card back, or something is known of it now.
    news: Condvar,
}
impl Room {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
/// Whoever has this has the card alone, also while a question about it is open. Only others who want
/// the card itself wait for that.
pub struct Taken {
    room: Arc<Room>,
    held: Held,
}
impl Deref for Taken {
    type Target = Held;
    fn deref(&self) -> &Held {
        &self.held
    }
}
impl DerefMut for Taken {
    fn deref_mut(&mut self) -> &mut Held {
        &mut self.held
    }
}
impl Drop for Taken {
    fn drop(&mut self) {
        let mut own = std::mem::take(&mut self.held);
        own.used = now();
        loop {
            let mut state = self.room.state();
            if !std::mem::take(&mut state.forget) {
                state.life = own.life;
                state.held = Some(own);
                break;
            }
            state.watch = None;
            drop(state);
            own.leave();
        }
        self.room.news.notify_all();
    }
}
/// A word that a card refused.
struct Mark {
    /// The number of the card, and what the word was for.
    card: Vec<u8>,
    kind: &'static str,
    digest: Vec<u8>,
    /// How many tries the card had left then.
    left: u8,
}
pub struct Cards {
    room: Arc<Room>,
    /// Somebody has asked for one since the start.
    are_used: AtomicBool,
    /// What cards refused, and a random number that is in the digests.
    refused: Mutex<(Option<[u8; 16]>, Vec<Mark>)>,
}
impl Default for Cards {
    fn default() -> Self {
        let state = State {
            held: Some(Held::default()),
            known: None,
            watch: None,
            forget: false,
            life: None,
        };
        Self {
            room: Arc::new(Room {
                state: Mutex::new(state),
                news: Condvar::new(),
            }),
            are_used: AtomicBool::new(false),
            refused: Mutex::default(),
        }
    }
}
impl Cards {
    pub fn are_used(&self) -> bool {
        self.are_used.load(Ordering::Relaxed)
    }
    fn taken(&self, held: Held) -> Taken {
        let room = Arc::clone(&self.room);
        Taken { room, held }
    }
    /// The card, once whoever has it is done. That can be a while, as where a PIN is asked for.
    fn take(&self, client: &Client) -> Result<Taken> {
        const LOOK: Duration = Duration::from_millis(500);
        const TURN: Duration = Duration::from_secs(120);
        let start = Instant::now();
        let mut state = self.room.state();
        loop {
            if let Some(held) = state.held.take() {
                return Ok(self.taken(held));
            }
            if start.elapsed() >= TURN {
                return Err(not(fault::BUSY).with("another command has the card"));
            }
            if client.is_gone() {
                return Err(not(fault::CANCELLED));
            }
            let own = self.room.news.wait_timeout(state, LOOK);
            state = own.unwrap_or_else(PoisonError::into_inner).0;
        }
    }
    /// The card if nobody has it, or else what is known of it, if it is still in the reader. Only
    /// when nothing is known, whoever has it gets some time to find out.
    fn look(&self) -> std::result::Result<Taken, Option<Known>> {
        const PATIENCE: Duration = Duration::from_secs(10);
        let state = self.room.state();
        let own = self.room.news.wait_timeout_while(state, PATIENCE, |own| {
            own.held.is_none() && own.known.is_none() && own.watch.is_none()
        });
        let mut state = own.unwrap_or_else(PoisonError::into_inner).0;
        if let Some(held) = state.held.take() {
            return Ok(self.taken(held));
        }
        if let (Some(watch), Some(_)) = (state.watch.clone(), &state.known) {
            // A reader can take its time.
            drop(state);
            let is_there = watch.holds();
            state = self.room.state();
            if !is_there && state.watch == Some(watch) {
                state.known = None;
            }
        }
        Err(state.known.clone())
    }
    fn know(&self, card: Option<(Known, Watch)>) {
        let mut state = self.room.state();
        (state.known, state.watch) = card.unzip();
        drop(state);
        self.room.news.notify_all();
    }
    /// Whoever has the card lets go of it. What was known of one that is gone is over.
    fn leaves(&self, is_there: bool) {
        let mut state = self.room.state();
        state.watch = None;
        if !is_there {
            state.known = None;
        }
    }
    /// Let go of the card, or have whoever has it do so afterwards. Nobody waits for that.
    pub fn forget(&self) {
        let mut state = self.room.state();
        state.forget = true;
        let held = state.held.take();
        drop(state);
        let Some(taken) = held.map(|own| self.taken(own)) else {
            return;
        };
        if taken.card.is_some() {
            // A reader can take its time. Without a thread, it is done here.
            let _ = thread::Builder::new().spawn(move || drop(taken));
        }
    }
    /// Let go of a card that nobody used for long. This is the time until then.
    pub fn expire(&self) -> Option<Duration> {
        let state = self.room.state();
        let Some(held) = &state.held else {
            return state.life;
        };
        let life = held.life.filter(|_| held.card.is_some())?;
        let left = (held.used + life).saturating_sub(now());
        drop(state);
        if left.is_zero() {
            self.forget();
            return None;
        }
        Some(left)
    }
    /// What stands for a word of one kind for one card.
    fn digest(&self, serial: &[u8], kind: &str, word: &[u8]) -> Result<Vec<u8>> {
        let mut own = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        let salt = match own.0 {
            Some(salt) => salt,
            None => {
                let new = bu_cipher::random().map_err(|e| Fault::system(fault::CARD, &e))?;
                *own.0.insert(new)
            }
        };
        Ok(Hash::SHA256.of(&[&salt, serial, kind.as_bytes(), b":", word]))
    }
    fn is_refused(&self, digest: &[u8]) -> bool {
        let own = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        own.1.iter().any(|own| own.digest == digest)
    }
    fn refuse(&self, mark: Mark) {
        self.forgive(|own| own.digest == mark.digest);
        let mut own = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        own.1.push(mark);
    }
    /// These words may be right now.
    fn forgive(&self, which: impl Fn(&Mark) -> bool) {
        let mut own = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        own.1.retain(|own| !which(own));
    }
    pub fn forgive_all(&self) {
        self.forgive(|_| true);
    }
}
impl Held {
    fn leave(&mut self) {
        if let Some(mut own) = self.card.take() {
            own.card.stop();
        }
        self.is_odd = false;
    }
}

/// A fault of a card as other programs know it.
fn said(own: bu_card::Fault) -> Fault {
    use bu_card::Fault as Own;
    let more = |code: u32, own: &Own| Fault::new(fault::CARD, code).with(own.to_string());
    let code = match &own {
        Own::NoReader => fault::NO_DEVICE,
        Own::Empty => fault::NO_CARD,
        Own::Busy => return more(fault::BUSY, &own),
        Own::Gone => fault::CARD_REMOVED,
        Own::NoApplication => fault::NOT_SUPPORTED,
        Own::Broken(_) | Own::Io(_) => return more(fault::CARD_ERROR, &own),
        Own::Wrong(_) => return more(fault::BAD_PIN, &own),
        Own::Blocked => fault::PIN_BLOCKED,
        Own::Locked => fault::CONDITIONS,
        Own::Untouched => return more(fault::TIMEOUT, &own),
        Own::Missing => fault::MISSING_ITEM,
        Own::Unsupported => fault::NOT_SUPPORTED,
        Own::Status(_) => return more(fault::CARD_ERROR, &own),
    };
    Fault::new(fault::CARD, code)
}
fn not(code: u32) -> Fault {
    Fault::new(fault::CARD, code)
}
fn hexadecimal(own: &[u8]) -> Result<Vec<u8>> {
    let mut all = Secret::with_room(own.len());
    all.0.extend(own.iter().filter(|b| **b != b' '));
    unhex(&all).ok_or(not(fault::ARGUMENT).with("invalid hexstring"))
}
/// The serial number as people read it: the maker, and the number that it gave.
pub fn short(serial: &[u8]) -> Option<(String, String)> {
    let own = serial.get(..14)?;
    Some((hex(&own[8..10]), hex(&own[10..14])))
}
pub fn spaced(serial: &[u8], with: &str) -> String {
    match short(serial) {
        Some((maker, number)) => format!("{maker}{with}{number}"),
        None => hex(serial),
    }
}
/// The name of a holder, whose family name comes first in a card.
fn turned(name: &[u8]) -> String {
    let own = text(name);
    let own = match own.split_once("<<") {
        Some((family, given)) => format!("{given} {family}"),
        None => own,
    };
    own.replace('<', " ").trim().into()
}
/// Bytes of any kind in a line. What a card gives only to one who knows a PIN comes this way too.
fn plain_line(raw: &[u8]) -> Secret {
    let mut out = Secret::with_room(3 * raw.len());
    for b in raw {
        match b {
            b'+' | b'%' | 0..=31 | 127.. => out.0.extend(format!("%{b:02X}").bytes()),
            b' ' => out.0.push(b'+'),
            own => out.0.push(*own),
        }
    }
    out
}
/// Tell a value that such a line has.
fn tell(client: &mut Client, name: &str, own: &[u8]) -> Result<()> {
    status(client, name, std::str::from_utf8(own).unwrap_or_default())
}
/// What a file says about a key in a card.
pub fn shadow(serial: &[u8], slot: Slot) -> Shadow {
    Shadow {
        serial: serial.to_vec(),
        place: slot_name(slot),
    }
}
fn slot_name(own: Slot) -> String {
    format!("OPENPGP.{}", own.at() + 1)
}
const fn usage(own: Slot) -> &'static str {
    match own {
        Slot::Sign => "sc",
        Slot::Open => "e",
        Slot::Login => "sa",
    }
}
fn slot_of(own: &[u8]) -> Option<Slot> {
    let own = own.to_ascii_uppercase();
    let own = own.strip_prefix(b"OPENPGP.").unwrap_or(&own);
    match own {
        b"$SIGNKEYID" => Some(Slot::Sign),
        b"$ENCRKEYID" => Some(Slot::Open),
        b"$AUTHKEYID" => Some(Slot::Login),
        [digit @ b'1'..=b'3'] => Slot::of(usize::from(digit - b'0')),
        _ => None,
    }
}
/// The public key in a slot, as it is known outside.
fn told_key(kind: &Kind, public: &Public, created: u32, slot: Slot) -> Option<PublicKey> {
    let own = match (kind, public) {
        (_, Public::Rsa { n, e }) => vec![atom("rsa"), pair("n", n), pair("e", e)],
        (Kind::Curve { oid, .. }, Public::Point(point)) => {
            let curve = Curve::of(oid)?;
            vec![atom("ecc"), pair("curve", curve.name), pair("q", point)]
        }
        _ => return None,
    };
    let own = Item::List(vec![atom("public-key"), Item::List(own)]);
    store::dated(&own, created, slot == Slot::Open)
}
fn key(card: &mut OpenPgp, slot: Slot) -> Result<PublicKey> {
    let public = card.public(slot).map_err(said)?;
    let kind = card.facts.kind(slot);
    let kind = kind.ok_or(not(fault::NO_ALGORITHM))?;
    let created = card.facts.times[slot.at()];
    told_key(&kind, &public, created, slot).ok_or(not(fault::NO_ALGORITHM))
}
/// All keys of a card with their keygrips.
fn keys(card: &mut OpenPgp) -> Vec<(Slot, PublicKey, Vec<u8>)> {
    let one = |slot: Slot| {
        // A slot that has no key says so in one way or another.
        if card.facts.has.is_some_and(|own| own[slot.at()] == 0) {
            return None;
        }
        let key = key(card, slot).ok()?;
        let grip = key.keygrip()?;
        Some((slot, key, grip))
    };
    SLOTS.into_iter().filter_map(one).collect()
}
/// The kind of a key in the numbers of a card.
fn kind_of(key: &PublicKey, card: &OpenPgp, slot: Slot) -> Option<Kind> {
    let now = card.facts.kind(slot);
    Some(match key.curve() {
        None if [algorithm::RSA, algorithm::RSA_SIGNS, algorithm::RSA_ENCRYPTS]
            .contains(&key.algorithm) =>
        {
            // How the parts of a key come in is the card's choice.
            let (exponent, form) = match now {
                Some(Kind::Rsa { exponent, form, .. }) => (exponent, form),
                _ => (32, 0),
            };
            let bits = u16::try_from(key.size()).ok()?;
            Kind::Rsa {
                bits,
                exponent,
                form,
            }
        }
        None => return None,
        Some(curve) => curve_kind(curve, slot, now),
    })
}
fn curve_kind(curve: &Curve, slot: Slot, now: Option<Kind>) -> Kind {
    let algorithm = match (curve.does(), slot) {
        (Doing::Edwards(_), _) => algorithm::EDDSA,
        (Doing::X25519 | Doing::X448, _) | (_, Slot::Open) => algorithm::ECDH,
        _ => algorithm::ECDSA,
    };
    let public = matches!(now, Some(Kind::Curve { public: true, .. }));
    Kind::Curve {
        algorithm,
        oid: curve.oid().to_vec(),
        public,
    }
}
fn same_kind(a: &Kind, b: &Kind) -> bool {
    match (a, b) {
        (Kind::Rsa { bits: a, .. }, Kind::Rsa { bits: b, .. }) => a == b,
        (
            Kind::Curve {
                algorithm: a,
                oid: x,
                ..
            },
            Kind::Curve {
                algorithm: b,
                oid: y,
                ..
            },
        ) => (a, x) == (b, y),
        _ => false,
    }
}
/// What stands behind the padding of RSA: the digest with the name of its hash (RFC 8017, 9.2).
fn digest_info(hash: Hash, digest: &[u8]) -> Vec<u8> {
    let own = algorithm::encoded(hash, digest, hash.size() + 64);
    let zeros = own.iter().skip(2).position(|b| *b == 0);
    own[zeros.map_or(0, |own| own + 3)..].to_vec()
}
/// The value with which a card says how it learns about PINs (section 4.4.1, tags C4 to FA).
const VALUES: [(&str, u16); 18] = [
    ("DISP-NAME", 0x5b),
    ("LOGIN-DATA", 0x5e),
    ("DISP-LANG", 0x5f2d),
    ("DISP-SEX", 0x5f35),
    ("PUBKEY-URL", 0x5f50),
    ("PRIVATE-DO-1", 0x101),
    ("PRIVATE-DO-2", 0x102),
    ("PRIVATE-DO-3", 0x103),
    ("PRIVATE-DO-4", 0x104),
    ("CHV-STATUS-1", 0xc4),
    ("CA-FPR-1", 0xca),
    ("CA-FPR-2", 0xcb),
    ("CA-FPR-3", 0xcc),
    ("UIF-1", 0xd6),
    ("UIF-2", 0xd7),
    ("UIF-3", 0xd8),
    ("KDF", 0xf9),
    ("CERT-3", 0x7f21),
];
fn tag(name: &str) -> Option<u16> {
    let own = VALUES.iter().find(|own| own.0 == name);
    own.map(|own| own.1)
}
/// The values that have one name and a value for each key.
fn of_facts(card: &mut OpenPgp, name: &str) -> Result<Option<Vec<String>>> {
    let facts = &card.facts;
    let prints = |all: &[Option<[u8; 20]>; 3]| {
        let all = all.iter().enumerate();
        all.filter_map(|(at, own)| Some(format!("{} {}", at + 1, hex(&(*own)?))))
            .collect()
    };
    Ok(Some(match name {
        "SERIALNO" => vec![hex(&facts.name)],
        "$DISPSERIALNO" => vec![spaced(&facts.name, "+")],
        "$SIGNKEYID" => vec!["OPENPGP.1".into()],
        "$ENCRKEYID" => vec!["OPENPGP.2".into()],
        "$AUTHKEYID" => vec!["OPENPGP.3".into()],
        "APPTYPE" => vec!["openpgp".into()],
        "APPVERSION" => {
            let [major, minor] = facts.version();
            vec![format!("{major:X}{minor:02X}")]
        }
        "EXTCAP" => {
            let can = |what: Able| u8::from(facts.can(what));
            vec![format!(
                "gc={}+ki={}+fc={}+pd={}+mcl3={}+aac={}+sm={}+si={}+dec=1+bt={}+kdf={}",
                can(Able::Random),
                can(Able::Import),
                can(Able::Keeps),
                can(Able::Private),
                facts.most(4),
                can(Able::Kinds),
                can(Able::Secure),
                facts.state(),
                u8::from(facts.button),
                can(Able::Derives),
            )]
        }
        "MANUFACTURER" => {
            let own = facts.maker();
            let name = match own {
                own if bu_card::openpgp::is_unmanaged(own) => "unmanaged S/N range",
                0 | 0xffff => "test card",
                _ => "unknown",
            };
            vec![format!("{own} {name}")]
        }
        "KEY-FPR" => prints(&facts.prints),
        "CA-FPR" => prints(&facts.trusted),
        "KEY-TIME" => {
            let all = facts.times.iter().enumerate().filter(|own| *own.1 != 0);
            all.map(|(at, own)| format!("{} {own}", at + 1)).collect()
        }
        "KEY-ATTR" => {
            let one = |slot: Slot| {
                let at = slot.at() + 1;
                Some(match facts.kind(slot)? {
                    Kind::Rsa {
                        bits,
                        exponent,
                        form,
                    } => format!("{at} 1 rsa{bits} {exponent} {form}"),
                    Kind::Curve { algorithm, oid, .. } => {
                        let name = Curve::of(&oid).map_or("?", store::list_name);
                        format!("{at} {algorithm} {name}")
                    }
                })
            };
            SLOTS.into_iter().filter_map(one).collect()
        }
        "UIF" => {
            let all = facts.touch.iter().enumerate();
            all.filter_map(|(at, own)| Some(format!("{} {}", at + 1, text(&plain_line(&(*own)?)))))
                .collect()
        }
        "CHV-STATUS" => {
            card.count().map_err(said)?;
            let own = card.facts.pins.map(|own| format!("+{own}"));
            vec![own.concat()]
        }
        "SIG-COUNTER" => vec![card.signatures().map_err(said)?.to_string()],
        _ => return Ok(None),
    }))
}

/// What a PIN is asked for.
struct Asked<'a> {
    agent: &'a Agent,
    client: &'a mut Client,
}
impl Asked<'_> {
    fn word(&mut self, about: &str, prompt: &str) -> Result<Secret> {
        // A program that asks in the place of the agent has to know what it asks for.
        if self.client.mode == crate::Mode::Loopback {
            status(self.client, "SETPROMPT", &escaped(prompt.as_bytes(), true))?;
        }
        let question = Question {
            about,
            prompt,
            ..Question::default()
        };
        self.agent.word(self.client, &question)
    }
    /// Have the card take a PIN that somebody said. What it refused, it does not get again from a
    /// program that speaks for the user and would say the same each time, as long as the card has
    /// no more tries left than after that. With more of them, somebody gave the right PIN since
    /// then, or set another one.
    fn tried<T>(
        &self,
        card: &mut OpenPgp,
        kind: &'static str,
        word: &[u8],
        run: impl FnOnce(&mut OpenPgp) -> bu_card::Result<T>,
    ) -> Result<T> {
        let cards = &self.agent.cards;
        let at = match kind {
            "Reset Code" => 1,
            "Admin PIN" => 2,
            _ => 0,
        };
        let left = card.count().map_err(said)?[at];
        let name = card.facts.name.clone();
        cards.forgive(|own| own.card == name && own.kind == kind && own.left < left);
        let digest = cards.digest(&name, kind, word)?;
        if self.client.mode == crate::Mode::Loopback && cards.is_refused(&digest) {
            let why = "the card has refused it before. If it is right by now, this helps: gpgconf \
                       --reload gpg-agent";
            return Err(not(fault::BAD_PIN).with(why));
        }
        let done = run(card);
        match &done {
            Ok(_) => self.is_new(card, kind),
            Err(bu_card::Fault::Wrong(now)) => cards.refuse(Mark {
                card: name,
                kind,
                digest,
                left: now.unwrap_or(left.saturating_sub(1)),
            }),
            _ => {}
        }
        done.map_err(said)
    }
    /// The card has all its tries again, and may have another PIN, whatever was wrong before.
    fn is_new(&self, card: &OpenPgp, kind: &str) {
        let name = &card.facts.name;
        let cards = &self.agent.cards;
        cards.forgive(|own| own.card == *name && own.kind == kind);
    }
    fn about(card: &mut OpenPgp, pin: Pin) -> Result<String> {
        let first = match pin {
            Pin::Admin => "Please enter the Admin PIN",
            _ => "Please unlock the card",
        };
        let holder = card.holder().map(|own| turned(&own[0]));
        let mut about = format!(
            "{first}\n\nNumber: {}\nHolder: {}",
            spaced(&card.facts.name, " "),
            holder.unwrap_or_default()
        );
        if pin == Pin::Sign {
            about += &format!("\nCounter: {}", card.signatures().map_err(said)?);
        }
        let left = card.count().map_err(said)?;
        match left[if pin == Pin::Admin { 2 } else { 0 }] {
            0 => return Err(not(fault::PIN_BLOCKED)),
            own @ 1..=2 => about += &format!("\n\nRemaining attempts: {own}"),
            _ => {}
        }
        Ok(about)
    }
    /// Have the card take a PIN, unless it did so already.
    fn pin(&mut self, card: &mut OpenPgp, pin: Pin) -> Result<()> {
        if !card.wants(pin) {
            return Ok(());
        }
        let about = Self::about(card, pin)?;
        let prompt = if pin == Pin::Admin { "Admin PIN" } else { "PIN" };
        let word = self.word(&about, prompt)?;
        // A card counts one that is too short as well.
        if word.len() < pin.least() {
            return Err(not(fault::BAD_PIN).with("this PIN is too short"));
        }
        self.tried(card, prompt, &word, |card| card.verify(pin, &word))?;
        // It was right, and is the one for signatures too if they do not need it each time.
        let other = match pin {
            Pin::Other if card.facts.keeps() => Pin::Sign,
            _ => return Ok(()),
        };
        card.verify(other, &word).map_err(said)
    }
    /// A new PIN, which is typed twice.
    fn new(&mut self, card: &OpenPgp, prompt: &str, pin: Pin, least: usize) -> Result<Secret> {
        let first = self.word(&format!("New {prompt}"), prompt)?;
        if first.is_empty() && least == 0 {
            return Ok(first);
        }
        if first.len() < pin.least().max(least) || first.len() > card.longest(pin) {
            let code = match prompt {
                "Reset Code" => fault::BAD_RESET_CODE,
                _ => fault::BAD_PIN,
            };
            let own = format!(
                "it has from {} to {} characters",
                pin.least().max(least),
                card.longest(pin)
            );
            return Err(not(code).with(own));
        }
        let again = self.word(&format!("Repeat this {prompt}"), prompt)?;
        match again[..] == first[..] {
            true => Ok(first),
            false => Err(not(fault::BAD_PIN).with("the two are not the same")),
        }
    }
}

impl Agent {
    fn card_settings(&self) -> Settings {
        card_options(&self.home.path).unwrap_or_else(|why| {
            self.log(why);
            Settings::default()
        })
    }
    /// The card. One that is there still is the same as before, and knows the PIN.
    fn card(&self, client: &Client) -> Result<Taken> {
        let mut held = self.cards.take(client)?;
        self.ready(&mut held, TURN)?;
        Ok(held)
    }
    /// Look for the card. Another program can have the reader for so long.
    fn ready(&self, held: &mut Held, turn: Duration) -> Result<()> {
        if self.settings().has("disable-scdaemon") {
            return Err(Fault::new(AGENT, fault::NO_CARDS));
        }
        held.used = now();
        self.cards.are_used.store(true, Ordering::Relaxed);
        let is_there = held.card.as_mut().is_some_and(|own| own.card.holds());
        if is_there && !held.is_odd {
            return Ok(());
        }
        if held.card.is_some() {
            self.cards.leaves(is_there);
            held.leave();
            self.count_card();
        }
        let set = self.card_settings();
        let name = set.text("reader-port").map(|own| own.to_string_lossy());
        held.is_plain = set.has("deny-admin");
        let life = u64::from(set.number("card-timeout", 0));
        held.life = (life > 0).then(|| Duration::from_secs(life));
        self.cards.room.state().life = held.life;
        // An empty reader is passed over for one with a card.
        use bu_card::Fault as Own;
        let open = || {
            let mut why = Own::NoReader;
            for reader in bu_card::named(name.as_deref()) {
                match reader.open().and_then(|own| OpenPgp::choose(own).map_err(|own| own.1)) {
                    Ok(own) => return Ok(own),
                    Err(Own::Busy) => why = Own::Busy,
                    Err(own) if matches!(why, Own::NoReader | Own::Empty) => why = own,
                    Err(_) => {}
                }
            }
            Err(why)
        };
        match bu_card::patient(turn, open) {
            Ok(own) => {
                self.has(held.card.insert(own));
                self.wake();
                Ok(())
            }
            Err(why) => {
                if !matches!(why, Own::Busy) {
                    self.cards.know(None);
                }
                Err(said(why))
            }
        }
    }
    /// The card is another one now, or has other keys.
    fn has(&self, card: &mut OpenPgp) {
        let known = (card.facts.name.clone(), keys(card));
        self.cards.know(Some((known, card.card.watch())));
        self.count_card();
    }
    fn count_card(&self) {
        self.card.fetch_add(1, Ordering::Relaxed);
        self.any.fetch_add(1, Ordering::Relaxed);
    }
    /// The keys of a card that is there, and its serial number. While somebody else has it, as
    /// where its user is asked for the PIN, they are the ones that it had last.
    pub fn card_keys(&self) -> Option<Known> {
        let mut held = match self.cards.look() {
            Ok(own) => own,
            Err(known) => return known,
        };
        match self.ready(&mut held, Duration::ZERO) {
            Ok(()) => {
                let card = held.card.as_mut()?;
                Some((card.facts.name.clone(), keys(card)))
            }
            Err(e) if e.kind() == fault::BUSY => self.cards.room.state().known.clone(),
            Err(_) => None,
        }
    }
    pub fn has_card_with(&self, grip: &[u8]) -> bool {
        let all = self.card_keys().map(|own| own.1).unwrap_or_default();
        all.iter().any(|own| own.2 == grip)
    }
    /// The card with a key, for which its user may have to look.
    fn card_with(&self, client: &mut Client, serial: &[u8]) -> Result<Taken> {
        const TRIES: usize = 3;
        for turn in 0..=TRIES {
            let why = match self.card(client) {
                Ok(own) if own.card.as_ref().is_some_and(|own| own.facts.name == serial) => {
                    return Ok(own)
                }
                Ok(_) => not(fault::NO_CARD),
                // Without a reader there is no use in looking for the card.
                Err(e) if ![fault::NO_CARD, fault::CARD_REMOVED].contains(&e.kind()) => {
                    return Err(e)
                }
                Err(e) => e,
            };
            if turn == TRIES {
                return Err(why);
            }
            let about = format!(
                "Please insert the card with serial number:\n\n  {}",
                spaced(serial, " ")
            );
            let question = Question {
                about: &about,
                ..Question::default()
            };
            self.agrees(client, &question)?;
        }
        Err(not(fault::NO_CARD))
    }
    /// The numbers of a signature that a card makes.
    pub fn card_sign(
        &self,
        client: &mut Client,
        shadow: &Shadow,
        public: &PublicKey,
        hash: Hash,
        digest: &[u8],
    ) -> Result<Vec<Vec<u8>>> {
        let slot = slot_of(shadow.place.as_bytes()).ok_or(not(fault::INVALID_ID))?;
        let mut held = self.card_with(client, &shadow.serial)?;
        let card = held.card.as_mut().ok_or(not(fault::NO_CARD))?;
        // Another key may have its place now.
        if key(card, slot)?.keygrip() != public.keygrip() {
            return Err(not(fault::NO_SECRET));
        }
        let raw = match public.algorithm {
            algorithm::RSA | algorithm::RSA_SIGNS => digest_info(hash, digest),
            _ => digest.to_vec(),
        };
        let own = signed(self, client, card, slot, &raw)?;
        let own = match public.algorithm {
            algorithm::RSA | algorithm::RSA_SIGNS => vec![plain(&own).to_vec()],
            _ => {
                let halves = own.split_at(own.len() / 2);
                [halves.0, halves.1].map(|own| plain(own).to_vec()).into()
            }
        };
        match algorithm::holds(public.algorithm, &public.numbers, hash, digest, &own) {
            Ok(true) => Ok(own),
            _ => Err(not(fault::CARD_ERROR).with("the signature of the card is wrong")),
        }
    }
    /// What a card makes of the numbers of a message: a point, or what RSA has without its padding.
    pub fn card_open(&self, client: &mut Client, shadow: &Shadow, own: &Item) -> Result<Secret> {
        let slot = slot_of(shadow.place.as_bytes());
        if slot != Some(Slot::Open) {
            return Err(not(fault::INVALID_ID));
        }
        let mut held = self.card_with(client, &shadow.serial)?;
        let card = held.card.as_mut().ok_or(not(fault::NO_CARD))?;
        let name = if own.name() == b"ecdh" { "e" } else { "a" };
        let raw = own.value(name).ok_or(not(fault::INVALID_DATA))?;
        opened(self, client, card, raw)
    }
}
fn signed(
    agent: &Agent,
    client: &mut Client,
    card: &mut OpenPgp,
    slot: Slot,
    raw: &[u8],
) -> Result<Vec<u8>> {
    let mut asked = Asked { agent, client };
    match slot {
        Slot::Sign => {
            asked.pin(card, Pin::Sign)?;
            card.sign(raw).map_err(said)
        }
        Slot::Login => {
            asked.pin(card, Pin::Other)?;
            card.login(raw).map_err(said)
        }
        Slot::Open => Err(not(fault::INVALID_ID)),
    }
}
fn opened(agent: &Agent, client: &mut Client, card: &mut OpenPgp, raw: &[u8]) -> Result<Secret> {
    let kind = card.facts.kind(Slot::Open);
    let kind = kind.ok_or(not(fault::NO_ALGORITHM))?;
    Asked { agent, client }.pin(card, Pin::Other)?;
    match kind {
        Kind::Rsa { bits, .. } => {
            let size = usize::from(bits).div_ceil(8);
            let own = filled(raw, size).ok_or(not(fault::INVALID_DATA))?;
            card.open(&own).map_err(said)
        }
        Kind::Curve { oid, .. } => {
            let curve = Curve::of(&oid).ok_or(not(fault::NO_CURVE))?;
            // A curve with a form of its own has a sign in front of the point, but not in a card.
            let own_form = matches!(curve.does(), Doing::X25519 | Doing::X448);
            let point = match raw {
                [0x40, own @ ..] if own_form => own,
                own => own,
            };
            let own = card.share(point).map_err(said)?;
            let front: &[u8] = match own.len() == curve.size() {
                true if own_form => b"\x40",
                // The first coordinate alone.
                true => b"\x41",
                false => b"",
            };
            let mut all = Secret::with_room(own.len() + 1);
            all.add(front);
            all.add(&own);
            Ok(all)
        }
    }
}

/// The value of a key as one word of the user chose it: its number in the card, one of the names for
/// it, a keygrip, or a fingerprint.
fn chosen(card: &mut OpenPgp, own: &[u8]) -> Result<Slot> {
    if let Some(slot) = slot_of(own) {
        return Ok(slot);
    }
    let own = unhex(own).filter(|own| own.len() == 20);
    let own = own.ok_or(not(fault::INVALID_ID))?;
    let is_print = |slot: &Slot| card.facts.prints[slot.at()].is_some_and(|print| print == own[..]);
    if let Some(slot) = SLOTS.into_iter().find(is_print) {
        return Ok(slot);
    }
    let mut all = keys(card).into_iter();
    all.find(|one| one.2 == own)
        .map(|own| own.0)
        .ok_or(not(fault::NOT_FOUND))
}

/// What one program asks of the card.
#[derive(Default)]
pub struct Talk {
    /// The bytes for the next signature or decryption.
    data: Vec<u8>,
}
/// The commands, in the words of the manual.
const HELP: &[&str] = &[
    "SERIALNO [--demand=SERIAL] [--all] [openpgp]",
    "LEARN [--force] [--keypairinfo]",
    "READCERT KEY",
    "READKEY [--format=advanced|ssh] [--info | --info-only] KEY",
    "SETDATA [--append] DIGITS",
    "PKSIGN [--hash=NAME] KEY",
    "PKAUTH KEY",
    "PKDECRYPT KEY",
    "GETATTR NAME",
    "SETATTR NAME [VALUE]",
    "WRITECERT KEY",
    "WRITEKEY [--force] [--replaces=OLD] KEY",
    "GENKEY [--force] [--replaces=OLD] [--timestamp=TIME] KEY",
    "RANDOM COUNT",
    "PASSWD [--reset] [--clear] NUMBER",
    "CHECKPIN SERIAL",
    "APDU [--dump-atr] [--more] [DIGITS]",
    "KEYINFO [--list[=sign|encr|auth]] [--data] [GRIP]",
    "DEVINFO",
    "GETINFO WHAT",
    "SWITCHCARD [SERIAL]",
    "SWITCHAPP [NAME]",
    "LOCK [--wait]",
    "UNLOCK",
    "RESET [--keep-lock]",
    "RESTART",
    "DISCONNECT",
    "KILLSCD",
    "HELP",
];
/// What a program elsewhere may ask.
const FOR_ALL: [&str; 8] = [
    "SERIALNO", "LEARN", "READCERT", "READKEY", "GETATTR", "KEYINFO", "GETINFO", "HELP",
];

/// A private key in the numbers of a card.
fn put_in(card: &mut OpenPgp, slot: Slot, own: &Private) -> Result<()> {
    let broken = || not(fault::BAD_KEY);
    let raw = own.numbers();
    let Some(curve) = own.key.curve() else {
        let e = plain(&own.key.numbers[1]);
        let e = filled(e, 4).ok_or(not(fault::NOT_SUPPORTED))?;
        let e = u32::from_be_bytes(e[..].try_into().map_err(|_| broken())?);
        let [_, p, q, _] = raw else {
            return Err(broken());
        };
        let whole = Rsa::from_primes(e, p, q).ok_or_else(broken)?;
        bu_cipher::clear_stack();
        if plain(&whole.n) != plain(&own.key.numbers[0]) {
            return Err(broken());
        }
        let numbers = Numbers::Rsa {
            n: &whole.n,
            e: &whole.e,
            p: &whole.p,
            q: &whole.q,
            qi: &whole.qi,
            dp: &whole.dp,
            dq: &whole.dq,
        };
        return card.import(slot, &numbers).map_err(said);
    };
    let secret = filled(&raw[0], curve.size()).ok_or_else(broken)?;
    let point = &own.key.numbers[1];
    let public = match curve.does() {
        Doing::Ecdsa(_) | Doing::Koblitz => point,
        _ => point.strip_prefix(b"\x40").unwrap_or(point),
    };
    let numbers = Numbers::Curve {
        secret: &secret,
        public,
    };
    card.import(slot, &numbers).map_err(said)
}
/// What everyone may know of a key, and what a card does not know by itself.
fn note(card: &mut OpenPgp, slot: Slot, key: &PublicKey) -> Result<()> {
    let at = slot.at() as u16;
    card.put(0xc7 + at, &key.fingerprint).map_err(said)?;
    card.put(0xce + at, &key.created.to_be_bytes()).map_err(said)?;
    card.renew().map_err(said)
}
/// What a slot has: the fingerprint of its key, the keygrip of one without that, or nothing.
fn content(card: &mut OpenPgp, slot: Slot) -> String {
    if let Some(own) = card.facts.prints[slot.at()] {
        return hex(&own);
    }
    let own = keys(card).into_iter().find(|own| own.0 == slot);
    match own {
        Some(own) => hex(&own.2),
        None if card.facts.has.is_some_and(|own| own[slot.at()] != 0) => "unknown".into(),
        None => NOTHING.into(),
    }
}
const NOTHING: &str = "none";
/// Whether a new key may have a slot: a free one, or the one of exactly the key that `--replaces`
/// names. Its owner read that name in a question, and another card or key can be there since then.
fn makes_room(card: &mut OpenPgp, slot: Slot, words: &Words<'_>) -> Result<()> {
    card.renew().map_err(said)?;
    let there = content(card, slot);
    let named = match words.value("replaces") {
        "" => NOTHING,
        own => own,
    };
    if there.eq_ignore_ascii_case(named) {
        return Ok(());
    }
    let own = match &there[..] {
        NOTHING => format!("the card has no key in {}", slot_name(slot)),
        own => format!("the card has the key {own} in {}", slot_name(slot)),
    };
    Err(not(fault::EXISTS).with(own))
}
/// Have a slot take keys of a kind.
fn prepare(card: &mut OpenPgp, slot: Slot, kind: &Kind) -> Result<()> {
    if card.facts.kind(slot).is_some_and(|own| same_kind(&own, kind)) {
        return Ok(());
    }
    if !card.facts.can(Able::Kinds) {
        return Err(not(fault::NOT_SUPPORTED).with("the card has keys of another kind"));
    }
    card.set_kind(slot, &kind.raw()).map_err(said)
}

impl Talk {
    /// A command behind `SCD`.
    pub fn command(&mut self, agent: &Agent, client: &mut Client, line: &[u8]) -> Result<()> {
        let end = line.iter().position(|b| *b == b' ');
        let (name, rest) = line.split_at(end.unwrap_or(line.len()));
        let (name, rest) = (text(name).to_ascii_uppercase(), rest.trim_ascii_start());
        if client.far && !FOR_ALL.contains(&&name[..]) {
            return Err(not(fault::FORBIDDEN));
        }
        agent.cards.are_used.store(true, Ordering::Relaxed);
        if name == "SETATTR" {
            return self.set(agent, client, rest);
        }
        let mut words = Words::new(rest);
        // These need no card.
        match &name[..] {
            "GETINFO" => return self.info(agent, client, &text(rest)),
            "DEVINFO" => {
                status(client, "DEVINFO_START", "")?;
                let held = agent.card(client);
                if let Some(own) = held.ok().as_ref().and_then(|own| own.card.as_ref()) {
                    let line = format!("generic {} openpgp", hex(&own.facts.name));
                    status(client, "DEVICE", &line)?;
                }
                return status(client, "DEVINFO_END", "");
            }
            "SETDATA" => {
                let own = hexadecimal(words.next().unwrap_or_default())?;
                if !words.has("append") {
                    self.data.clear();
                }
                self.data.extend(own);
                return match self.data.len() {
                    0 => Err(not(fault::INVALID_VALUE)),
                    1..=4096 => Ok(()),
                    _ => {
                        self.data.clear();
                        Err(not(fault::TOO_LARGE))
                    }
                };
            }
            "HELP" => {
                let talk = client.talk.as_mut().ok_or(not(fault::INTERNAL))?;
                let mut all = HELP.iter();
                return all
                    .try_for_each(|own| talk.remark(own))
                    .map_err(|_| not(fault::WRITE));
            }
            "RESET" | "LOCK" | "UNLOCK" => {
                self.data.clear();
                return Ok(());
            }
            "KILLSCD" => {
                agent.cards.forget();
                agent.cards.forgive_all();
                agent.cards.are_used.store(false, Ordering::Relaxed);
                return Ok(());
            }
            "RESTART" | "DISCONNECT" => {
                agent.cards.forget();
                return Ok(());
            }
            _ => {}
        }
        if HELP.iter().all(|own| own.split(' ').next() != Some(&name[..])) {
            return Err(not(fault::UNKNOWN));
        }
        if name == "APDU" {
            return self.raw(agent, client, &words);
        }
        if let "PKSIGN" | "PKAUTH" | "PKDECRYPT" = &name[..] {
            return self.uses(agent, client, &name, words);
        }
        let mut held = agent.card(client)?;
        let is_plain = held.is_plain;
        let card = held.card.as_mut().ok_or(not(fault::NO_CARD))?;
        let first = words.next().unwrap_or_default();
        let admin = |agent: &Agent, client: &mut Client, card: &mut OpenPgp| {
            if is_plain {
                return Err(not(fault::NO_PERMISSION).with("deny-admin is set"));
            }
            Asked { agent, client }.pin(card, Pin::Admin)
        };
        match &name[..] {
            "SERIALNO" => {
                let wanted = unhex(words.value("demand").as_bytes());
                if words.has("demand") && wanted.as_ref() != Some(&card.facts.name) {
                    return Err(not(fault::NO_CARD));
                }
                if ![&b""[..], b"openpgp", b"undefined"].contains(&first) {
                    return Err(not(fault::NOT_SUPPORTED));
                }
                status(client, "SERIALNO", &hex(&card.facts.name))
            }
            "SWITCHCARD" => {
                if !first.is_empty() && unhex(first).as_ref() != Some(&card.facts.name) {
                    return Err(not(fault::NO_CARD));
                }
                status(client, "SERIALNO", &hex(&card.facts.name))
            }
            "SWITCHAPP" => {
                if !["", "openpgp"].contains(&&text(first).to_ascii_lowercase()[..]) {
                    return Err(not(fault::NOT_SUPPORTED));
                }
                let own = format!("{} openpgp", hex(&card.facts.name));
                status(client, "SERIALNO", &own)
            }
            "LEARN" => {
                let all = learned(card, words.has("keypairinfo"))?;
                all.iter()
                    .try_for_each(|(name, own)| tell(client, name, own))
            }
            "GETATTR" => {
                let name = text(first).to_ascii_uppercase();
                if let Some(all) = of_facts(card, &name)? {
                    return all.iter().try_for_each(|own| status(client, &name, own));
                }
                let tag = tag(&name).ok_or(not(fault::INVALID_NAME))?;
                if name.starts_with("CHV-") || name.starts_with("CERT-") {
                    return Err(not(fault::INVALID_NAME));
                }
                let pin = match tag {
                    0x103 => Some(Pin::Other),
                    0x104 => Some(Pin::Admin),
                    _ => None,
                };
                if let Some(pin) = pin.filter(|_| !client.far) {
                    Asked { agent, client }.pin(card, pin)?;
                }
                let own = value(card, tag)?;
                tell(client, &name, &plain_line(&own))
            }
            "READKEY" => {
                let slot = chosen(card, first)?;
                let key = key(card, slot)?;
                if words.has("info") || words.has("info-only") {
                    status(client, "KEYPAIRINFO", &pair_line(card, slot, &key))?;
                }
                if words.has("info-only") {
                    return Ok(());
                }
                let form = match words.value("format") {
                    "" if words.has("advanced") => "advanced",
                    own => own,
                };
                show(client, &key, form, spaced(&card.facts.name, "_"))
            }
            "READCERT" => {
                let slot = chosen(card, first)?;
                let own = card.certificate(slot).map_err(said)?;
                match own.is_empty() {
                    true => Err(not(fault::NOT_FOUND)),
                    false => data(client, &own),
                }
            }
            "WRITECERT" => {
                let slot = chosen(card, first)?;
                let own = inquire(client, "CERTDATA", 1 << 14, false)?;
                admin(agent, client, card)?;
                card.set_certificate(slot, &own).map_err(said)
            }
            "WRITEKEY" => {
                let slot = chosen(card, first)?;
                makes_room(card, slot, &words)?;
                let raw = inquire(client, "KEYDATA", 1 << 14, true)?;
                let list = Item::read(&raw).ok_or(not(fault::INVALID_LIST))?;
                let (mut key, Loose::Open(own)) = store::unpacked(&list).map_err(failed)? else {
                    return Err(not(fault::INVALID_LIST));
                };
                let inner = list.list().and_then(|own| own.get(1));
                let created = inner.and_then(|own| own.value("created-at"));
                let created = created.and_then(|own| text(own).parse().ok());
                key.created = created.unwrap_or(0);
                admin(agent, client, card)?;
                makes_room(card, slot, &words)?;
                store_key(card, slot, &own, key.created, None)?;
                agent.has(card);
                Ok(())
            }
            "GENKEY" => {
                let slot = chosen(card, first)?;
                let created = match words.value("timestamp") {
                    "" => bu_pgp::say::now() as u32,
                    own => time(own)?,
                };
                makes_room(card, slot, &words)?;
                admin(agent, client, card)?;
                makes_room(card, slot, &words)?;
                let public = card.make(slot).map_err(said)?;
                let kind = card.facts.kind(slot);
                let kind = kind.ok_or(not(fault::NO_ALGORITHM))?;
                let key = told_key(&kind, &public, created, slot);
                let key = key.ok_or(not(fault::NO_ALGORITHM))?;
                note(card, slot, &key)?;
                agent.has(card);
                status(client, "KEY-CREATED-AT", &created.to_string())?;
                match key.curve() {
                    None => {
                        for (name, own) in ["n", "e"].iter().zip(&key.numbers) {
                            status(client, "KEY-DATA", &format!("{name} {}", hex(plain(own))))?;
                        }
                    }
                    Some(own) => {
                        let point = hex(&key.numbers[1]);
                        status(client, "KEY-DATA", &format!("q {point}"))?;
                        let oid = own.oid();
                        let own_part = format!("curve {:02X}{}", oid.len(), hex(oid));
                        status(client, "KEY-DATA", &own_part)?;
                        if slot == Slot::Open {
                            let (hash, cipher) = own.wraps();
                            let own = hex(&[3, 1, hash.0, cipher.0]);
                            status(client, "KEY-DATA", &format!("kdf/kek {own}"))?;
                        }
                    }
                }
                status(client, "KEY-FPR", &key.hex())
            }
            "RANDOM" => {
                let size = text(first).parse::<usize>().ok();
                let size = size.filter(|own| (1..=4096).contains(own));
                let size = size.ok_or(not(fault::INVALID_VALUE))?;
                data(client, &card.random(size).map_err(said)?)
            }
            "PASSWD" => {
                if is_plain && first != b"1" && first != b"2" {
                    return Err(not(fault::NO_PERMISSION).with("deny-admin is set"));
                }
                password(&mut Asked { agent, client }, card, first, &words)
            }
            "CHECKPIN" => {
                let own = first.to_ascii_uppercase();
                let end = own.iter().position(|b| *b == b'[').unwrap_or(own.len());
                let (serial, which) = own.split_at(end);
                if unhex(serial).as_ref() != Some(&card.facts.name) {
                    return Err(not(fault::INVALID_ID));
                }
                match which {
                    b"" => {
                        // Whoever asks for this wants to see that the PIN is known.
                        card.forget();
                        Asked { agent, client }.pin(card, Pin::Other)
                    }
                    b"[CHV3]" => admin(agent, client, card),
                    _ => Err(not(fault::INVALID_ID)),
                }
            }
            _ => self.list(client, card, &words, first),
        }
    }
    /// A signature or a decryption with a key by its place in the card.
    fn uses(
        &mut self,
        agent: &Agent,
        client: &mut Client,
        name: &str,
        mut words: Words<'_>,
    ) -> Result<()> {
        let raw = std::mem::take(&mut self.data);
        let mut held = agent.card(client)?;
        let card = held.card.as_mut().ok_or(not(fault::NO_CARD))?;
        let slot = chosen(card, words.next().unwrap_or_default())?;
        let fits = (slot == Slot::Open) == (name == "PKDECRYPT");
        if raw.is_empty() || !fits || name == "PKAUTH" && slot != Slot::Login {
            return Err(not(fault::INVALID_VALUE));
        }
        let serial = card.facts.name.clone();
        let grip = key(card, slot)?.keygrip();
        let grip = grip.ok_or(not(fault::NO_ALGORITHM))?;
        // Others can have the card while its user thinks about the question.
        drop(held);
        let wish = Wish {
            uses: true,
            // It is for logins, as with ssh.
            ssh: (name == "PKAUTH").then_some(None),
            ..Wish::of(&grip)
        };
        let kept = match agent.found(&grip) {
            Ok((_, kept)) => Some(kept),
            Err(e) if e.kind() == fault::NO_SECRET => None,
            Err(e) => return Err(e),
        };
        agent.allowed(client, &wish, kept.as_ref())?;
        let mut held = agent.card(client)?;
        let card = held.card.as_mut().ok_or(not(fault::NO_CARD))?;
        if card.facts.name != serial || key(card, slot)?.keygrip() != Some(grip) {
            return Err(not(fault::CARD_REMOVED));
        }
        if name == "PKDECRYPT" {
            let own = opened(agent, client, card, &raw)?;
            status(client, "PADDING", "0")?;
            return data(client, &own);
        }
        let raw = named_digest(card, slot, words.value("hash"), &raw)?;
        let own = signed(agent, client, card, slot, &raw)?;
        data(client, &own)
    }
    fn list(
        &self,
        client: &mut Client,
        card: &mut OpenPgp,
        words: &Words<'_>,
        first: &[u8],
    ) -> Result<()> {
        let serial = hex(&card.facts.name);
        let all = keys(card).into_iter();
        let all = all.filter(|own| match (words.has("list"), words.value("list")) {
            (true, "sign") => own.0 == Slot::Sign,
            (true, "encr") => own.0 == Slot::Open,
            (true, "auth") => own.0 == Slot::Login,
            (true, _) => true,
            _ => unhex(first).as_ref() == Some(&own.2),
        });
        let mut is_there = words.has("list");
        for (slot, _, grip) in all {
            is_there = true;
            let own = format!("{} T {serial} {} {}", hex(&grip), slot_name(slot), usage(slot));
            match words.has("data") {
                true => data(client, format!("{own}\n").as_bytes())?,
                false => status(client, "KEYINFO", &own)?,
            }
        }
        match is_there {
            true => Ok(()),
            false => Err(not(fault::NOT_FOUND)),
        }
    }
    fn info(&self, agent: &Agent, client: &mut Client, what: &str) -> Result<()> {
        let mut words = what.split_ascii_whitespace();
        let own = match words.next().unwrap_or_default() {
            "version" => LIKE.into(),
            "pid" => std::process::id().to_string(),
            "socket_name" => return Err(not(fault::NO_DATA)),
            "connections" => agent.clients.load(Ordering::Relaxed).to_string(),
            // u is for a card that is used, and r for one that was taken out.
            "status" => String::from(if agent.card(client).is_ok() { "u" } else { "r" }),
            "app_list" => "openpgp:\n".into(),
            "card_list" => {
                let held = agent.card(client)?;
                let own = held.card.as_ref().ok_or(not(fault::NO_CARD))?;
                return status(client, "SERIALNO", &hex(&own.facts.name));
            }
            "reader_list" => {
                let all = bu_card::readers();
                if all.is_empty() {
                    return Err(not(fault::NO_DATA));
                }
                all.iter().map(|own| format!("{}\n", own.name)).collect()
            }
            "deny_admin" => {
                return match agent.card_settings().has("deny-admin") {
                    true => Ok(()),
                    false => Err(not(fault::GENERAL)),
                }
            }
            "cmd_has_option" => {
                let (name, own) = (words.next(), words.next().unwrap_or_default());
                let line = HELP.iter().find(|own| own.split(' ').next() == name);
                let is_known = line.is_some_and(|line| line.contains(&format!("[--{own}")));
                return match is_known && !own.is_empty() {
                    true => Ok(()),
                    false => Err(not(fault::FALSE)),
                };
            }
            _ => return Err(not(fault::ARGUMENT)),
        };
        data(client, own.as_bytes())
    }
    /// Commands for the card as somebody wrote them.
    fn raw(&self, agent: &Agent, client: &mut Client, words: &Words<'_>) -> Result<()> {
        let is_odd = |held: &Held| held.is_odd && held.card.is_some();
        let mut held = agent.cards.take(client)?;
        // The state in which the last one left it is the one for the next.
        if !is_odd(&held) {
            agent.ready(&mut held, TURN)?;
        }
        held.used = now();
        let is_plain = held.is_plain;
        let card = held.card.as_mut().ok_or(not(fault::NO_CARD))?;
        if words.has("dump-atr") || words.has("atr") {
            let own: Vec<String> = card.card.atr.iter().map(|b| format!("{b:02X}")).collect();
            return data(client, own.join(" ").as_bytes());
        }
        let raw = Secret(hexadecimal(words.rest)?);
        if raw.is_empty() {
            return Ok(());
        }
        // A command could change what only the administrator may.
        if is_plain {
            return Err(not(fault::NO_PERMISSION).with("deny-admin is set"));
        }
        let own = card.raw(&raw).map_err(said);
        // It can have changed or reset each PIN.
        let name = &card.facts.name;
        agent.cards.forgive(|own| own.card == *name);
        held.is_odd = true;
        data(client, &own?)
    }
    /// The name of the value, and all that is behind it.
    fn set(&self, agent: &Agent, client: &mut Client, rest: &[u8]) -> Result<()> {
        let end = rest.iter().position(|b| *b == b' ');
        let (name, rest) = rest.split_at(end.unwrap_or(rest.len()));
        let name = text(name).to_ascii_uppercase();
        let own = Secret(word(rest.trim_ascii_start()));
        let mut held = agent.card(client)?;
        let is_plain = held.is_plain;
        let card = held.card.as_mut().ok_or(not(fault::NO_CARD))?;
        let tag = match &name[..] {
            "KEY-ATTR" => 0xc1,
            own => tag(own).ok_or(not(fault::INVALID_NAME))?,
        };
        let pin = match tag {
            0x101 | 0x103 => Pin::Other,
            _ => Pin::Admin,
        };
        if is_plain && pin == Pin::Admin {
            return Err(not(fault::NO_PERMISSION).with("deny-admin is set"));
        }
        let options = Words::new(&own);
        let kind = match tag {
            0xc1 => Some(kind_named(card, &text(options.rest))?),
            _ => None,
        };
        // A card loses a key when its place is for another kind of key.
        let changes = kind.as_ref().filter(|(slot, kind)| {
            let now = card.facts.kind(*slot);
            !now.is_some_and(|own| same_kind(&own, kind))
        });
        let changes = changes.map(|own| own.0);
        if let Some(slot) = changes {
            makes_room(card, slot, &options)?;
        }
        let is_known = |own: &[u8]| own.len() == 2 && own[0] <= 2;
        if (0xd6..=0xd8).contains(&tag) && !is_known(&own)
            || tag == 0xc4 && !matches!(own[..], [0 | 1])
            || (0xca..=0xcc).contains(&tag) && ![0, 20].contains(&own.len())
        {
            return Err(not(fault::INVALID_VALUE));
        }
        Asked { agent, client }.pin(card, pin)?;
        match kind {
            Some((slot, kind)) => {
                if changes.is_some() {
                    makes_room(card, slot, &options)?;
                    card.set_kind(slot, &kind.raw()).map_err(said)?;
                    agent.has(card);
                }
                return Ok(());
            }
            None if tag == 0xf9 => {
                let done = card.derive_raw(&own);
                // The PINs are those of a new card then.
                let name = &card.facts.name;
                agent.cards.forgive(|own| own.card == *name);
                done.map_err(said)?;
            }
            None if tag == 0x7f21 => card.set_certificate(Slot::Login, &own).map_err(said)?,
            // The fingerprint of someone who signs for the holder may be none.
            None if own.is_empty() && (0xca..=0xcc).contains(&tag) => {
                card.put(tag, &[0; 20]).map_err(said)?
            }
            None => card.put(tag, &own).map_err(said)?,
        }
        card.renew().map_err(said)
    }
}
/// `N ALGORITHM NAME`, as a program asks for another kind of key.
fn kind_named(card: &OpenPgp, own: &str) -> Result<(Slot, Kind)> {
    let mut all = own.split_ascii_whitespace();
    let slot = all.next().and_then(|own| own.parse().ok());
    let slot = slot.and_then(Slot::of).ok_or(not(fault::INVALID_ID))?;
    let wrong = || not(fault::INVALID_DATA);
    let algorithm: u8 = all.next().and_then(|own| own.parse().ok()).ok_or_else(wrong)?;
    let name = all.collect::<Vec<_>>().join(" ");
    let now = card.facts.kind(slot);
    if algorithm == algorithm::RSA {
        let bits = name.strip_prefix("rsa").unwrap_or(&name).parse().ok();
        let bits = bits.filter(|own| (1024..=8192).contains(own) && own % 8 == 0);
        let (exponent, form) = match now {
            Some(Kind::Rsa { exponent, form, .. }) => (exponent, form),
            _ => (32, 0),
        };
        let bits = bits.ok_or_else(wrong)?;
        return Ok((
            slot,
            Kind::Rsa {
                bits,
                exponent,
                form,
            },
        ));
    }
    let curve = store::by_name(&name).ok_or_else(wrong)?;
    let kind = curve_kind(curve, slot, now);
    let fits = matches!(&kind, Kind::Curve { algorithm: own, .. } if *own == algorithm);
    // Nothing but a key for encryption belongs in the second place.
    let encrypts = algorithm == algorithm::ECDH;
    match fits && encrypts == (slot == Slot::Open) {
        true => Ok((slot, kind)),
        false => Err(wrong()),
    }
}
/// A digest with the name of its hash in front for RSA, or without one for the others.
fn named_digest(card: &OpenPgp, slot: Slot, name: &str, raw: &[u8]) -> Result<Vec<u8>> {
    let hash = match name {
        "" => None,
        own => Some(Hash::named(own.as_bytes()).ok_or(not(fault::NO_HASH))?),
    };
    let is_rsa = matches!(card.facts.kind(slot), Some(Kind::Rsa { .. }));
    let Some(hash) = hash.filter(|own| own.size() > 0) else {
        return Ok(raw.to_vec());
    };
    let front = digest_info(hash, &vec![0; hash.size()]);
    let front = &front[..front.len() - hash.size()];
    let bare = raw.strip_prefix(front).unwrap_or(raw);
    match (is_rsa, bare.len() == hash.size()) {
        (true, true) => Ok([front, bare].concat()),
        (false, true) => Ok(bare.to_vec()),
        // Ed25519 signs whole messages.
        (false, false) => Ok(raw.to_vec()),
        _ => Err(not(fault::INVALID_VALUE)),
    }
}
fn value(card: &mut OpenPgp, tag: u16) -> Result<Secret> {
    let holder = |card: &mut OpenPgp, at: usize| card.holder().map(|own| Secret(own[at].clone()));
    match tag {
        // These are in the hands of the one that has all of the holder.
        0x5b => holder(card, 0),
        0x5f2d => holder(card, 1),
        0x5f35 => holder(card, 2),
        0xca..=0xcc => {
            let own = card.facts.trusted[usize::from(tag - 0xca)];
            Ok(own.map(|own| Secret(own.to_vec())).unwrap_or_default())
        }
        0xd6..=0xd8 => {
            let own = card.facts.touch[usize::from(tag - 0xd6)];
            return own.map(|own| Secret(own.into())).ok_or(not(fault::NOT_SUPPORTED));
        }
        0xf9 => match card.get(tag) {
            Ok(own) => match bu_card::tlv::find(&own, 0xf9) {
                Some(inner) => Ok(Secret(inner.to_vec())),
                None => Ok(own),
            },
            own => own,
        },
        _ => card.get(tag),
    }
    .map_err(said)
}
fn pair_line(card: &OpenPgp, slot: Slot, key: &PublicKey) -> String {
    let time = match card.facts.times[slot.at()] {
        0 => "-".into(),
        own => own.to_string(),
    };
    let grip = hex(&key.keygrip().unwrap_or_default());
    format!("{grip} {} {} {time} {}", slot_name(slot), usage(slot), key.kind())
}
/// All that a card says about itself, in the order of the program of Debian.
fn learned(card: &mut OpenPgp, is_short: bool) -> Result<Vec<(String, Secret)>> {
    let mut all: Vec<(String, Secret)> = Vec::new();
    let mut names = Vec::new();
    if !is_short {
        let own = card.card.reader.clone();
        let own = escaped(own.as_bytes(), false);
        all.push(("READER".into(), Secret(own.into_bytes())));
        names.extend(["SERIALNO", "APPTYPE", "APPVERSION"]);
    }
    names.extend(["EXTCAP", "MANUFACTURER", "DISP-NAME", "DISP-LANG", "DISP-SEX"]);
    names.extend(["PUBKEY-URL", "LOGIN-DATA", "KEY-FPR", "CA-FPR", "KEY-TIME"]);
    names.extend(["CHV-STATUS", "SIG-COUNTER"]);
    if card.facts.can(Able::Derives) {
        names.push("KDF");
    }
    names.extend(["UIF-1", "UIF-2", "UIF-3"]);
    if card.facts.can(Able::Private) {
        names.extend(["PRIVATE-DO-1", "PRIVATE-DO-2"]);
        names.extend((!card.wants(Pin::Other)).then_some("PRIVATE-DO-3"));
        names.extend((!card.wants(Pin::Admin)).then_some("PRIVATE-DO-4"));
    }
    for name in names {
        if let Some(own) = of_facts(card, name)? {
            let own = own.into_iter().map(String::into_bytes);
            all.extend(own.map(|own| (name.to_owned(), Secret(own))));
            continue;
        }
        // A card without such a value has nothing to say about it.
        let own = tag(name).and_then(|tag| value(card, tag).ok());
        let own = own.unwrap_or_default();
        if !own.is_empty() || name.starts_with("DISP-") {
            all.push((name.into(), plain_line(&own)));
        }
    }
    for (slot, key, _) in keys(card) {
        let own = pair_line(card, slot, &key).into_bytes();
        all.push(("KEYPAIRINFO".into(), Secret(own)));
    }
    Ok(all)
}
/// A public key in the form that a program wants.
fn show(client: &mut Client, key: &PublicKey, form: &str, comment: String) -> Result<()> {
    let none = || not(fault::NO_ALGORITHM);
    if form == "ssh" {
        let own = crate::session::for_ssh(key, &format!("cardno:{comment}"));
        return data(client, own.ok_or_else(none)?.as_bytes());
    }
    let own = crate::session::public(key).ok_or_else(none)?;
    if form == "advanced" {
        return data(client, &store::form(&own));
    }
    data(client, &canonical(&own))
}
/// Another PIN for the holder (1), the same with the Reset Code (2), or for the administrator (3).
fn password(
    asked: &mut Asked<'_>,
    card: &mut OpenPgp,
    first: &[u8],
    words: &Words<'_>,
) -> Result<()> {
    let first = first.strip_prefix(b"OPENPGP.").unwrap_or(first);
    let resets = words.has("reset");
    if ![&b"1"[..], b"2", b"3"].contains(&first) || resets && first == b"3" {
        return Err(not(fault::INVALID_ID));
    }
    if words.has("clear") {
        card.forget();
        return Ok(());
    }
    let left = card.count().map_err(said)?;
    match (first, resets) {
        (b"1", false) | (b"3", _) => {
            let (pin, prompt) = match first {
                b"3" => (Pin::Admin, "Admin PIN"),
                _ => (Pin::Sign, "PIN"),
            };
            if left[if pin == Pin::Admin { 2 } else { 0 }] == 0 {
                return Err(not(fault::PIN_BLOCKED));
            }
            let about = match pin {
                Pin::Admin => Asked::about(card, pin)?,
                _ => "Please enter the PIN".into(),
            };
            let old = asked.word(&about, prompt)?;
            if old.len() < pin.least() {
                return Err(not(fault::BAD_PIN).with("this PIN is too short"));
            }
            let new = asked.new(card, prompt, pin, 1)?;
            asked.tried(card, prompt, &old, |card| card.change(pin, &old, &new))
        }
        (b"1", true) => {
            asked.pin(card, Pin::Admin)?;
            let new = asked.new(card, "PIN", Pin::Sign, 1)?;
            card.reset(None, &new).map_err(said)?;
            asked.is_new(card, "PIN");
            Ok(())
        }
        (_, true) => {
            asked.pin(card, Pin::Admin)?;
            let new = asked.new(card, "Reset Code", Pin::Admin, 0)?;
            card.set_code(&new).map_err(said)?;
            asked.is_new(card, "Reset Code");
            Ok(())
        }
        _ => {
            if left[1] == 0 {
                return Err(not(fault::PIN_BLOCKED).with("the card has no Reset Code"));
            }
            let code = asked.word("Please enter the Reset Code for the card", "Reset Code")?;
            if code.len() < Pin::Admin.least() {
                return Err(not(fault::BAD_RESET_CODE));
            }
            let new = asked.new(card, "PIN", Pin::Sign, 1)?;
            let run = |card: &mut OpenPgp| card.reset(Some(&code), &new);
            asked.tried(card, "Reset Code", &code, run).map_err(|e| match e.kind() {
                fault::BAD_PIN => not(fault::BAD_RESET_CODE),
                _ => e,
            })?;
            asked.is_new(card, "PIN");
            Ok(())
        }
    }
}
/// Put a key into a slot, with all that belongs to it. The administrator's PIN is known.
fn store_key(
    card: &mut OpenPgp,
    slot: Slot,
    own: &Private,
    created: u32,
    wraps: Option<&[u8]>,
) -> Result<()> {
    let encrypts = own.key.algorithm == algorithm::ECDH;
    let kind = kind_of(&own.key, card, slot).ok_or(not(fault::NO_ALGORITHM))?;
    let is_right = match (&kind, slot) {
        (Kind::Rsa { .. }, _) => true,
        (Kind::Curve { algorithm, .. }, Slot::Open) => *algorithm == algorithm::ECDH,
        _ => !encrypts,
    };
    if !is_right {
        return Err(not(fault::WRONG_KIND));
    }
    prepare(card, slot, &kind)?;
    put_in(card, slot, own)?;
    let public = Item::List(vec![
        atom("public-key"),
        Item::List(store::public(&own.key).ok_or(not(fault::NO_ALGORITHM))?),
    ]);
    let key = store::dated(&public, created, slot == Slot::Open);
    let mut key = key.ok_or(not(fault::NO_ALGORITHM))?;
    if let Some(own) = wraps.filter(|own| key.algorithm == algorithm::ECDH && own.len() == 4) {
        // The end of such a key says how the keys of messages are wrapped, and its name is a digest
        // of all of it.
        let mut body = key.body.clone();
        body.truncate(body.len() - 4);
        body.extend(own);
        key = PublicKey::read(&body).map_err(|_| not(fault::INVALID_VALUE))?.0;
    }
    note(card, slot, &key)
}

impl Agent {
    /// Put a key of this agent into the card:
    /// `[--force] [--replaces=OLD] GRIP SERIAL KEY [TIME [WRAPS]]`.
    pub fn to_card(&self, client: &mut Client, about: &str, mut words: Words<'_>) -> Result<()> {
        let missing = || Fault::new(AGENT, fault::MISSING_VALUE);
        let grip = grip(words.next().ok_or_else(missing)?)?;
        let serial = words.next().ok_or_else(missing)?;
        let place = words.next().ok_or_else(missing)?;
        let created = words.next().map(text).unwrap_or_default();
        let created = match &created[..] {
            "" => 0,
            own => time(own)?,
        };
        let wraps = words.next().map(hexadecimal).transpose()?;
        let slot = slot_of(place).ok_or(not(fault::INVALID_ID))?;
        let (_, kept) = self.found(&grip)?;
        if let store::Form::Card(_) = kept.form {
            return Err(Fault::new(AGENT, fault::UNUSABLE));
        }
        let own = self.open(
            client,
            &Wish {
                about,
                ..Wish::of(&grip)
            },
        )?;
        let mut held = self.card(client)?;
        if held.is_plain {
            return Err(not(fault::NO_PERMISSION).with("deny-admin is set"));
        }
        let card = held.card.as_mut().ok_or(not(fault::NO_CARD))?;
        if serial != b"-" && unhex(serial).as_ref() != Some(&card.facts.name) {
            return Err(not(fault::NO_CARD));
        }
        makes_room(card, slot, &words)?;
        Asked {
            agent: self,
            client,
        }
        .pin(card, Pin::Admin)?;
        makes_room(card, slot, &words)?;
        store_key(card, slot, &own.key, created, wraps.as_deref())?;
        self.has(card);
        Ok(())
    }
    /// Files that say which card has a key. Nothing takes the place of a private key.
    fn keep_place(&self, serial: &[u8], slot: Slot, key: &PublicKey) -> Result<()> {
        let shadow = shadow(serial, slot);
        let grip = key.keygrip().ok_or(not(fault::NO_ALGORITHM))?;
        let old = self.store.find(&grip).map_err(failed)?;
        let over = match old.as_ref().map(|own| &own.1) {
            None => Over::Nothing,
            Some(kept) => match &kept.form {
                store::Form::Card(own) if *own != shadow => Over::Same(&kept.print),
                _ => return Ok(()),
            },
        };
        let raw = shadow.told(key).map_err(failed)?;
        self.store.put(key, &raw, over).map_err(failed)?;
        let token = format!(
            "{} {} - {}",
            hex(serial),
            shadow.place,
            spaced(serial, "+")
        );
        let set = self.store.set(&grip, "Token", Some(token.as_bytes()));
        set.map_err(failed)?;
        self.count_key();
        Ok(())
    }
    /// The keys of the card become known to the agent, and the program may see what the card says.
    pub fn learn(&self, client: &mut Client, words: &Words<'_>) -> Result<()> {
        let mut held = self.card(client)?;
        let card = held.card.as_mut().ok_or(not(fault::NO_CARD))?;
        let serial = card.facts.name.clone();
        let all = learned(card, false)?;
        let found = keys(card);
        let certificates = match words.has("send") {
            true => SLOTS
                .into_iter()
                .filter_map(|slot| card.certificate(slot).ok())
                .filter(|own| !own.is_empty())
                .collect(),
            false => Vec::new(),
        };
        drop(held);
        for (slot, key, _) in &found {
            status(client, "PROGRESS", "learncard k 0 0")?;
            self.keep_place(&serial, *slot, key)?;
        }
        if words.has("sendinfo") {
            for (name, own) in all.iter().filter(|own| own.0 != "KEYPAIRINFO") {
                tell(client, name, own)?;
            }
            for (slot, _, grip) in &found {
                let own = format!("{} {}", hex(grip), slot_name(*slot));
                status(client, "KEYPAIRINFO", &own)?;
            }
        }
        certificates.iter().try_for_each(|own| data(client, own))
    }
    /// The public key of the card, which becomes known to the agent.
    pub fn card_key(&self, client: &mut Client, words: &mut Words<'_>) -> Result<()> {
        let first = words.next().unwrap_or_default();
        let mut held = self.card(client)?;
        let card = held.card.as_mut().ok_or(not(fault::NO_CARD))?;
        let slot = chosen(card, first)?;
        let key = key(card, slot)?;
        let serial = card.facts.name.clone();
        drop(held);
        self.keep_place(&serial, slot, &key)?;
        match words.has("no-data") {
            true => Ok(()),
            false => show(client, &key, words.value("format"), spaced(&serial, "_")),
        }
    }
}

#[test]
fn the_names_of_cards() {
    let serial = unhex(b"D276000124010304FFFE000004710000").unwrap();
    assert_eq!(spaced(&serial, "+"), "FFFE+00000471");
    assert_eq!(spaced(&[1, 2], "+"), "0102");
    assert_eq!(turned(b"Doe<<Jane<Mary"), "Jane Mary Doe");
    assert_eq!(turned(b"Jane"), "Jane");
    for (name, slot) in [
        (&b"OPENPGP.1"[..], Some(Slot::Sign)),
        (b"openpgp.3", Some(Slot::Login)),
        (b"2", Some(Slot::Open)),
        (b"$ENCRKEYID", Some(Slot::Open)),
        (b"OPENPGP.4", None),
        (b"", None),
    ] {
        assert_eq!(slot_of(name), slot);
    }
    let own = digest_info(Hash::SHA256, &[7; 32]);
    assert_eq!(own.len(), 19 + 32);
    assert!(own.starts_with(b"\x30\x31\x30\x0d") && own.ends_with(&[7; 32]));
}
