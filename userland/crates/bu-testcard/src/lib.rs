//! A smart card and its reader that are a program, for tests of gpg-agent(1), ssh(1), and their
//! kin, and of programs of others. The card has the OpenPGP application (version 3.4.1 of its
//! specification) and the one for PIV (NIST SP 800-73-5), and none of its secrets is one.
//!
//! It is written from the specifications, and shares no code with `bu_card`, which it tests: what
//! one of them misread, the other one does not repeat.
mod block;
mod openpgp;
mod piv;
mod reader;
mod tlv;

pub use openpgp::OpenPgp;
pub use piv::Piv;
pub use reader::{descriptor, remote, Level, Reader};

use bu_cipher::{ec, edwards, fresh, hmac, private::Private, rsa, x25519};
use std::io;

/// A command of ISO 7816-4, section 5.1.
struct Command {
    class: u8,
    code: u8,
    first: u8,
    second: u8,
    data: Vec<u8>,
    /// The most bytes of an answer.
    most: usize,
    /// Whether its lengths have two bytes.
    long: bool,
}
impl Command {
    fn read(raw: &[u8]) -> Option<Self> {
        let (head, body) = raw.split_first_chunk::<4>()?;
        let two = |own: &[u8]| usize::from(own[0]) << 8 | usize::from(own[1]);
        let all = |most, whole| if most == 0 { whole } else { most };
        let (data, most, long) = match body {
            [] => (&[][..], 0, false),
            [most] => (&[][..], all(usize::from(*most), 256), false),
            [0, a, b] => (&[][..], all(two(&[*a, *b]), 65536), true),
            [0, a, b, rest @ ..] => {
                let size = two(&[*a, *b]);
                match rest.split_at_checked(size)? {
                    _ if size == 0 => return None,
                    (data, []) => (data, 0, true),
                    (data, [a, b]) => (data, all(two(&[*a, *b]), 65536), true),
                    _ => return None,
                }
            }
            [size, rest @ ..] => match rest.split_at_checked(usize::from(*size))? {
                (data, []) => (data, 0, false),
                (data, [most]) => (data, all(usize::from(*most), 256), false),
                _ => return None,
            },
        };
        let [class, code, first, second] = *head;
        Some(Self {
            class,
            code,
            first,
            second,
            data: data.to_vec(),
            most,
            long,
        })
    }
    fn place(&self) -> u16 {
        u16::from_be_bytes([self.first, self.second])
    }
}
/// The data of an answer, or the two bytes of its status.
type Answer = Result<Vec<u8>, u16>;

const GOOD: u16 = 0x9000;
const TOUCH: u16 = 0x6600;
const LENGTH: u16 = 0x6700;
const STATE: u16 = 0x6982;
const BLOCKED: u16 = 0x6983;
const CONDITION: u16 = 0x6985;
const DATA: u16 = 0x6a80;
const NO_FILE: u16 = 0x6a82;
const PLACE: u16 = 0x6b00;
const REFERENCE: u16 = 0x6a88;
const CODE: u16 = 0x6d00;
const CLASS: u16 = 0x6e00;

/// A private key of the card.
enum Key {
    Rsa(rsa::Private),
    Curve(ec::Name, Box<dyn ec::Scalar>),
    Edwards(Vec<u8>),
    /// The number of a key of X25519, its lowest byte first.
    Exchange([u8; 32]),
}
impl Key {
    /// A new one: for RSA the bits of it, and otherwise the curve.
    fn rsa(bits: usize) -> io::Result<Self> {
        let own = fresh::Rsa::new(bits)?;
        let key = rsa::Private::new(&own.n, 65537, &own.d).ok_or(io::ErrorKind::InvalidData)?;
        Ok(Self::Rsa(key.with(&own.p, &own.q, &own.qi)))
    }
    fn curve(name: ec::Name) -> io::Result<Self> {
        let mut seed = [0; 80];
        seed[..].copy_from_slice(&bu_cipher::random::<80>()?);
        Ok(Self::Curve(name, name.secret(&seed)))
    }
    /// A key of a file.
    fn read(text: &[u8]) -> Option<Self> {
        let own = Private::read(text, &mut || None).ok()?;
        Some(match &own {
            Private::Rsa(key) => {
                let own = key.parts()?;
                let new = rsa::Private::new(own.n, own.e, own.d)?;
                Self::Rsa(new.with(own.p, own.q, own.inverse))
            }
            Private::Curve(name, key) => Self::Curve(*name, name.key(&key.secret().0)?),
            Private::Edwards(edwards::Name::Ed25519, seed) => Self::Edwards(seed.clone()),
            Private::Exchange(own) => Self::Exchange(*own),
            _ => return None,
        })
    }
    /// The data objects 81 and 82, or 86, of the public key.
    fn public(&self) -> Vec<u8> {
        match self {
            Self::Rsa(key) => {
                let (n, e) = key.public();
                [tlv::value(0x81, n), tlv::value(0x82, &e.to_be_bytes()[1..])].concat()
            }
            Self::Curve(_, key) => tlv::value(0x86, &key.public()),
            Self::Edwards(seed) => tlv::value(0x86, &edwards::Name::Ed25519.public(seed)),
            Self::Exchange(own) => tlv::value(0x86, &x25519::x25519_basepoint(own)),
        }
    }
    /// The numbers r and s of a digest, one behind the other.
    fn pair(name: ec::Name, key: &dyn ec::Scalar, digest: &[u8]) -> Option<[Vec<u8>; 2]> {
        let bits = match digest.len() {
            ..=32 => 256,
            48 => 384,
            _ => 512,
        };
        let mac = |key: &[u8], text: &[u8]| hmac(bits, key, text);
        let (r, s) = key.sign(digest, &mac)?;
        let filled = |own: Vec<u8>| [vec![0; name.size() - own.len()], own].concat();
        Some([filled(r), filled(s)])
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Chosen {
    None,
    OpenPgp,
    Piv,
}
/// What no one must see in a log stands there as this.
const HIDDEN: &str = "(hidden)";

/// The card.
pub struct Card {
    pub openpgp: Option<OpenPgp>,
    pub piv: Option<Piv>,
    /// Whether it knows commands with lengths of two bytes, and the most bytes of an answer. What
    /// is longer waits for GET RESPONSE.
    pub long: bool,
    /// Whether it is a card for the protocol T=0.
    pub plain: bool,
    /// Whether it writes each command to the standard error output, without secrets.
    pub loud: bool,
    /// Whether someone touches it when it waits for that.
    pub touched: bool,
    /// Whether somebody took it out of its reader.
    pub out: bool,
    chosen: Chosen,
    chain: Option<([u8; 3], Vec<u8>)>,
    rest: Vec<u8>,
}
impl Card {
    pub fn new() -> Self {
        Self {
            openpgp: Some(OpenPgp::new()),
            piv: None,
            long: true,
            plain: false,
            loud: false,
            touched: true,
            out: false,
            chosen: Chosen::None,
            chain: None,
            rest: Vec::new(),
        }
    }
    /// The historical bytes (section 6 of the OpenPGP specification): the application's services,
    /// what the card can do, and its state.
    fn history(&self) -> Vec<u8> {
        let more = if self.long { 0xe0 } else { 0x80 };
        let state = match &self.openpgp {
            Some(own) if own.ended => 3,
            _ => 5,
        };
        vec![0, 0x31, 0x84, 0x73, 0xc0, 0x01, more, state, 0x90, 0]
    }
    /// The answer to a reset (ISO 7816-3, section 8.2).
    fn hello(&self) -> Vec<u8> {
        let history = self.history();
        let mut out = vec![0x3b];
        if self.plain {
            // T=0 alone has no byte to check.
            out.push(history.len() as u8);
            out.extend(history);
            return out;
        }
        // The interface bytes say T=1 twice, 254 bytes for a block, and the waiting times.
        out.push(0x80 | history.len() as u8);
        out.extend([0x81, 0x31, 0xfe, 0x45]);
        out.extend(history);
        out.push(out[1..].iter().fold(0, |all, b| all ^ b));
        out
    }
    fn reset(&mut self) {
        self.chosen = Chosen::None;
        self.chain = None;
        self.rest.clear();
        if let Some(own) = &mut self.openpgp {
            own.forget();
        }
        if let Some(own) = &mut self.piv {
            own.forget();
        }
    }
    /// The answer to a command, with its status.
    fn answer(&mut self, raw: &[u8]) -> Vec<u8> {
        let command = Command::read(raw);
        let line = command.as_ref().map(line);
        let (mut data, status) = match command {
            Some(own) => self.serve(own),
            None => (Vec::new(), LENGTH),
        };
        if self.loud {
            let size = data.len();
            let line = line.unwrap_or_else(|| "no command".into());
            let text = format!("card: {line} -> {size} bytes, {status:04x}\n");
            let _ = std::io::Write::write_all(&mut std::io::stderr(), text.as_bytes());
        }
        data.extend(status.to_be_bytes());
        data
    }
    fn serve(&mut self, mut command: Command) -> (Vec<u8>, u16) {
        const AGAIN: u8 = 0xc0;
        const SELECT: u8 = 0xa4;
        if command.long && !self.long {
            return (Vec::new(), LENGTH);
        }
        let most = match command.most {
            0 => 256,
            own => own,
        };
        if command.code == AGAIN {
            return self.part(most);
        }
        self.rest.clear();
        // Class 10 says that more of the data follows.
        let place = [command.code, command.first, command.second];
        let before = match self.chain.take() {
            Some((own, data)) if own == place => data,
            _ => Vec::new(),
        };
        command.data.splice(..0, before);
        match command.class {
            0 => {}
            0x10 if command.data.len() <= 1 << 16 => {
                self.chain = Some((place, command.data));
                return (Vec::new(), GOOD);
            }
            _ => return (Vec::new(), CLASS),
        }
        let result = match (command.code, command.first) {
            (SELECT, 4) => self.choose(&command.data),
            _ => self.run(&command),
        };
        match result {
            Ok(data) => {
                self.rest = data;
                self.part(most)
            }
            Err(status) => (Vec::new(), status),
        }
    }
    /// As much of the answer as there is room for, and how much is left.
    fn part(&mut self, most: usize) -> (Vec<u8>, u16) {
        let end = self.rest.len().min(most);
        let rest = self.rest.split_off(end);
        let data = std::mem::replace(&mut self.rest, rest);
        let status = match self.rest.len() {
            0 => GOOD,
            own => 0x6100 | if own < 256 { own as u16 } else { 0 },
        };
        (data, status)
    }
    fn choose(&mut self, name: &[u8]) -> Answer {
        let long = self.long;
        if let Some(own) = self.openpgp.as_mut().filter(|own| own.is(name)) {
            self.chosen = Chosen::OpenPgp;
            own.forget();
            return if own.ended {
                Err(0x6285)
            } else {
                Ok(Vec::new())
            };
        }
        if let Some(own) = self.piv.as_mut().filter(|own| own.is(name)) {
            self.chosen = Chosen::Piv;
            return Ok(own.hello(long));
        }
        Err(NO_FILE)
    }
    fn run(&mut self, command: &Command) -> Answer {
        let history = self.history();
        match (self.chosen, &mut self.openpgp, &mut self.piv) {
            (Chosen::OpenPgp, Some(own), _) => own.serve(command, history, self.long, self.touched),
            (Chosen::Piv, _, Some(own)) => own.serve(command, self.touched),
            _ => Err(CODE),
        }
    }
}
impl Default for Card {
    fn default() -> Self {
        Self::new()
    }
}
/// A command as a line of a log. No PIN, no key, and nothing that was sealed for the card is in it.
fn line(command: &Command) -> String {
    const PINS: [u8; 3] = [0x20, 0x24, 0x2c];
    const CODE: u16 = 0xd3;
    const AES: u16 = 0xd5;
    let place = command.place();
    let secret = PINS.contains(&command.code)
        || command.code == 0xdb && place == 0x3fff
        || command.code == 0xda && [CODE, AES, 0xd1, 0xd2, 0xf4].contains(&place);
    let head = [command.class, command.code, command.first, command.second];
    let data = match command.data.len() {
        0 => String::new(),
        size if secret => format!(" {size} bytes {HIDDEN}"),
        _ => format!(" {}", hex(&command.data)),
    };
    format!("{}{data} most {}", hex(&head), command.most)
}
fn hex(raw: &[u8]) -> String {
    raw.iter().map(|b| format!("{b:02x}")).collect()
}

/// A PIN and how often someone may still be wrong about it.
struct Pin {
    word: Vec<u8>,
    left: u8,
    most: u8,
    right: bool,
}
impl Pin {
    fn new(word: &[u8], most: u8) -> Self {
        Self {
            word: word.to_vec(),
            left: most,
            most,
            right: false,
        }
    }
    /// Without a word this only asks.
    fn check(&mut self, word: &[u8]) -> Answer {
        let left = 0x63c0 | u16::from(self.left);
        if word.is_empty() {
            return if self.right {
                Ok(Vec::new())
            } else {
                Err(left)
            };
        }
        self.right = false;
        if self.left == 0 {
            return Err(BLOCKED);
        }
        if word != self.word {
            self.left -= 1;
            return Err(0x63c0 | u16::from(self.left));
        }
        self.left = self.most;
        self.right = true;
        Ok(Vec::new())
    }
    fn set(&mut self, word: &[u8]) {
        self.word = word.to_vec();
        self.left = self.most;
    }
}
