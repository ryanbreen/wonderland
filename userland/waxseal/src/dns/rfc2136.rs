//! Updates (RFC 2136) with the signature of a shared key (RFC 8945), over TCP.
use super::{above, listed, Credentials, Plugin, Provider};
use crate::{Failure, Run};
use bu_dns::talk::{Clock, Stream, Timed};
use bu_dns::tsig::{self, Check, Key};
use bu_dns::wire::{self, Message, SOA};
use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

/// How long a server can take to answer.
const PATIENCE: Duration = Duration::from_secs(20);
/// How long others can keep a record that is there for a moment.
const LIFE: u32 = 120;
const TXT: u16 = 16;
const INTERNET: u16 = 1;
/// The class of a record that goes (RFC 2136 section 2.5.4).
const NONE: u16 = 254;

struct Server {
    place: SocketAddr,
    key: Key,
    /// Whether questions get a signature too, and not only updates.
    signs_all: bool,
    /// The zones that names are in.
    zones: BTreeMap<String, String>,
}
pub fn begin<'r>(run: &'r Run<'r>, plugin: &Plugin) -> Result<Box<dyn Provider + 'r>, Failure> {
    let own = Credentials::read(run, plugin)?;
    let [server, name, secret] = own.all([
        ("server", "The target DNS server"),
        ("name", "TSIG key name"),
        ("secret", "TSIG key secret"),
    ])?;
    let address: IpAddr = server.parse().map_err(|_| {
        Failure::Plain(format!(
            "The configured target DNS server ({server}) is not a valid IPv4 or IPv6 address. A \
             hostname is not allowed."
        ))
    })?;
    let port = match own.get("port") {
        None => 53,
        Some(port) => port
            .parse()
            .map_err(|_| own.wrong(&format!("dns_rfc2136_port has no port: {port}")))?,
    };
    let algorithm = own.get("algorithm").unwrap_or_else(|| "HMAC-MD5".into());
    let known = ["MD5", "SHA1", "SHA224", "SHA256", "SHA384", "SHA512"];
    let upper = algorithm.to_uppercase();
    if !known.iter().any(|own| upper == format!("HMAC-{own}")) {
        return Err(Failure::Plain(format!("Unknown algorithm: {algorithm}.")));
    }
    // The reason has nothing of the secret in it.
    let key = Key::new(&name, &algorithm, &secret).map_err(|why| own.wrong(why))?;
    let signs = own.get("sign_query");
    Ok(Box::new(Server {
        place: SocketAddr::new(address, port),
        key,
        signs_all: signs.is_some_and(|own| own.eq_ignore_ascii_case("true")),
        zones: BTreeMap::new(),
    }))
}

impl Server {
    /// Send a message and get the answer to it, which has to have a signature if the message
    /// gets one.
    fn ask(&self, mut message: Vec<u8>, signed: bool) -> Result<Message, Failure> {
        let mac = signed.then(|| self.key.sign(&mut message, bu_dns::now().as_secs()));
        let id = u16::from_be_bytes([message[0], message[1]]);
        let bytes = self.exchange(&message).map_err(|error| {
            let reason = match error.kind() {
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                    "the server does not answer".into()
                }
                io::ErrorKind::UnexpectedEof => "the server closed the connection".into(),
                _ => bu_sys::errno::reason(&error),
            };
            Failure::Plain(format!("{}: {reason}", self.place))
        })?;
        let answer = Message::read(&bytes);
        if answer.id != id || answer.flags & 0x8000 == 0 || answer.broken.is_some() {
            return Err(Failure::Plain(format!(
                "{}: the answer is no message of the DNS",
                self.place
            )));
        }
        let Some(mac) = mac else {
            return Ok(answer);
        };
        let complaint = match tsig::complaint(&answer) {
            0 => None,
            16 => Some("the server has another secret or algorithm for this key (BADSIG)"),
            17 => Some("the server does not know this key (BADKEY)"),
            18 => Some("the clock here and the server's are too far apart (BADTIME)"),
            _ => Some("the server does not take the signature"),
        };
        if let Some(why) = complaint {
            return Err(Failure::Plain(why.into()));
        }
        // One without a signature can be an error only.
        if answer.tsig.is_some() || answer.rcode() == 0 {
            Check::new(&self.key, mac)
                .reply(&bytes, &answer)
                .map_err(|why| Failure::Plain(format!("the signature of the server: {why}")))?;
        }
        Ok(answer)
    }
    fn exchange(&self, message: &[u8]) -> io::Result<Vec<u8>> {
        let line = bu_inet::race(&[self.place], Duration::ZERO, Some(PATIENCE))?;
        let clock = Clock::default();
        clock.start(Some(PATIENCE));
        let mut line = Stream(Timed(line, clock));
        line.send(message)?;
        line.message()
    }
    /// The zone that a name is in: the nearest name above it that has an SOA record.
    fn zone(&mut self, name: &str) -> Result<String, Failure> {
        if let Some(zone) = self.zones.get(name) {
            return Ok(zone.clone());
        }
        for zone in above(name) {
            let wrong = |_| Failure::Plain(format!("{zone} is no name of the DNS"));
            let question = bu_dns::query(number()?, zone.as_bytes(), SOA, false, false);
            let answer = self.ask(question.map_err(wrong)?, self.signs_all)?;
            let own = wire::name(zone.as_bytes(), &[0]).unwrap_or_default();
            let is = |record: &wire::Record| {
                record.ty == SOA && record.name.eq_ignore_ascii_case(&own)
            };
            if answer.rcode() == 0 && answer.sections[0].iter().any(is) {
                self.zones.insert(name.into(), zone.into());
                return Ok(zone.into());
            }
        }
        Err(Failure::Plain(format!(
            "Unable to determine base domain for {name} using names: {}.",
            listed(name)
        )))
    }
    fn update(&mut self, name: &str, text: &str, goes: bool) -> Result<(), Failure> {
        let zone = self.zone(name)?;
        let message = update(number()?, &zone, name, text, goes)
            .ok_or_else(|| Failure::Plain(format!("{name} is no name of the DNS")))?;
        let answer = self.ask(message, true).map_err(|failure| {
            let what = if goes { "deleting" } else { "adding" };
            let why = failure.text();
            Failure::Plain(format!("Encountered error {what} TXT record: {why}"))
        })?;
        match answer.rcode() {
            0 => Ok(()),
            code => Err(Failure::Plain(format!(
                "Received response from server: {}",
                bu_dns::text::rcode(code)
            ))),
        }
    }
}
impl Provider for Server {
    fn add(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        self.update(name, text, false)
    }
    fn remove(&mut self, name: &str, text: &str) -> Result<(), Failure> {
        self.update(name, text, true)
    }
}

fn number() -> Result<u16, Failure> {
    let own = bu_cipher::random::<2>().map_err(|error| Failure::io("random number", &error))?;
    Ok(u16::from_be_bytes(own))
}
/// An update of one zone that adds one TXT record, or that takes this one away.
fn update(id: u16, zone: &str, name: &str, text: &str, goes: bool) -> Option<Vec<u8>> {
    const SOA_QUESTION: [u8; 4] = [0, SOA as u8, 0, INTERNET as u8];
    let (zone, name) = (
        wire::name(zone.as_bytes(), &[0]).ok()?,
        wire::name(name.as_bytes(), &[0]).ok()?,
    );
    let length = u8::try_from(text.len()).ok()?;
    let (class, life) = if goes { (NONE, 0) } else { (INTERNET, LIFE) };
    // The opcode is 5. One zone, and one change.
    let mut out = [&id.to_be_bytes()[..], &[0x28, 0, 0, 1, 0, 0, 0, 1, 0, 0]].concat();
    out.extend(zone);
    out.extend(SOA_QUESTION);
    out.extend(name);
    out.extend(TXT.to_be_bytes());
    out.extend(class.to_be_bytes());
    out.extend(life.to_be_bytes());
    out.extend((u16::from(length) + 1).to_be_bytes());
    out.push(length);
    out.extend(text.as_bytes());
    Some(out)
}

#[test]
fn updates_as_the_standard_has_them() {
    let own = update(7, "z.test", "a.z.test", "text", false).unwrap();
    assert_eq!(
        own,
        b"\0\x07\x28\0\0\x01\0\0\0\x01\0\0\x01z\x04test\0\0\x06\0\x01\
          \x01a\x01z\x04test\0\0\x10\0\x01\0\0\0\x78\0\x05\x04text"
    );
    let gone = update(7, "z.test", "a.z.test", "text", true).unwrap();
    assert!(gone.ends_with(b"\0\x10\0\xfe\0\0\0\0\0\x05\x04text"));
}
