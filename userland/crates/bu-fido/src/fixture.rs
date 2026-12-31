//! A security key that is a program, for tests. It has no secrets: whoever knows the seed has all of
//! its keys. It does what sections 6 and 11.2 of CTAP ask of a device, as far as `Token` and the
//! programs of others need it, and it is always touched at once unless a test says else.
use super::{
    cbor::Value,
    hid::{command::*, reports, Part, Report, EVERYONE, REPORT},
    pin::{digest, point, stamp, uncompressed, Shared, Way},
    token::{order, permission, status, Public, EDDSA, ES256, HAS_KEY, HAS_MORE},
};
use bu_cipher::{der, ec, edwards, hash, hmac, random};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
};

/// The descriptor of section 11.2.8.2 in the form of HID 1.11, section 6.2.2.
pub const DESCRIPTOR: &[u8] = &[
    0x06, 0xd0, 0xf1, 0x09, 0x01, 0xa1, 0x01, 0x09, 0x20, 0x15, 0x00, 0x26, 0xff, 0x00, 0x75, 0x08,
    0x95, 0x40, 0x81, 0x02, 0x09, 0x21, 0x15, 0x00, 0x26, 0xff, 0x00, 0x75, 0x08, 0x95, 0x40, 0x91,
    0x02, 0xc0,
];
const PRESENT: u8 = 1;
const VERIFIED: u8 = 4;
const PARAMETER: u8 = 2;
const MISSING: u8 = 0x14;
const FORM: u8 = 0x12;

type Answer = Result<Value, u8>;

struct Resident {
    application: String,
    user: Value,
    handle: Vec<u8>,
}
/// What a ticket is good for.
struct Rights {
    secret: [u8; 32],
    all: u8,
    application: Option<String>,
}
/// How the key acts.
pub struct StandIn {
    pub seed: [u8; 32],
    pub pin: Option<Vec<u8>>,
    /// It has no commands of CTAP 2.1, such as tickets for some rights alone.
    pub old: bool,
    /// Whether the user is there.
    pub touched: bool,
    /// A certificate of its maker, which is any bytes here.
    pub certificate: Vec<u8>,
    /// The same commands get the same handles each time.
    pub fixed: bool,
    /// Tell each command on the standard error.
    pub loud: bool,
    kept: Vec<Resident>,
    count: u32,
    /// Wrong PINs that it still takes, and those in a row.
    left: u8,
    wrong: u8,
    channels: u32,
    part: Option<([u8; 4], Part)>,
    exchange: Box<dyn ec::Scalar>,
    rights: Option<Rights>,
    /// What is still to be told of a list.
    rest: Vec<Value>,
}
impl StandIn {
    pub fn new(seed: [u8; 32]) -> Self {
        Self {
            seed,
            pin: None,
            old: false,
            touched: true,
            certificate: Vec::new(),
            fixed: false,
            loud: false,
            kept: Vec::new(),
            count: 0,
            left: 8,
            wrong: 0,
            channels: 0,
            part: None,
            exchange: ec::Name::P256.secret(&random().expect("random bytes")),
            rights: None,
            rest: Vec::new(),
        }
    }
    /// Answer whoever is at the other end of a socket, until they leave.
    pub fn answer(&mut self, mut socket: UnixStream) {
        let mut report = [0; REPORT];
        while socket.read_exact(&mut report).is_ok() {
            if self
                .take(&report)
                .iter()
                .any(|own| socket.write_all(own).is_err())
            {
                return;
            }
        }
    }
    /// What the key says to a report.
    pub fn take(&mut self, report: &Report) -> Vec<Report> {
        let channel: [u8; 4] = report[..4].try_into().expect("four bytes");
        let fail = |why: u8| reports(channel, ERROR, &[why]);
        let part = match (Part::first(report), self.part.take()) {
            (Some(first), _) => first,
            (None, Some((own, mut part))) if own == channel => match part.add(report) {
                true => part,
                false => return fail(4),
            },
            (None, before) => {
                self.part = before;
                return Vec::new();
            }
        };
        if !part.is_whole() {
            self.part = Some((channel, part));
            return Vec::new();
        }
        match part.command {
            INIT if part.message.len() == 8 => {
                let number = match channel == EVERYONE {
                    true => {
                        self.channels += 1;
                        self.channels.to_be_bytes()
                    }
                    false => channel,
                };
                // The version of the protocol, three numbers of the device, and what it can do: CBOR, and no
                // messages of U2F.
                let own = [&part.message[..], &number, &[2, 1, 0, 0, 4 | 8]].concat();
                reports(channel, INIT, &own)
            }
            PING => reports(channel, PING, &part.message),
            CANCEL => Vec::new(),
            CBOR => {
                let (answer, waited) = self.obey(&part.message);
                let mut all = Vec::new();
                if waited {
                    all.extend(reports(channel, KEEPALIVE, &[2]));
                }
                all.extend(reports(channel, CBOR, &answer));
                all
            }
            _ => fail(1),
        }
    }
    /// The answer to a command, and whether a touch was needed for it.
    fn obey(&mut self, message: &[u8]) -> (Vec<u8>, bool) {
        let Some((number, about)) = message.split_first() else {
            return (vec![3], false);
        };
        let about = match about {
            [] => Some(Value::Nothing),
            _ => Value::read(about)
                .filter(|(_, rest)| rest.is_empty())
                .map(|(own, _)| own),
        };
        // All that comes is in the one form of section 8.
        let about = about.filter(|own| *own == Value::Nothing || own.write() == message[1..]);
        if self.loud {
            bu_sys::eprintln!("command {number:#x}: {about:02x?}");
        }
        let waits = match (number, &about) {
            (&order::MAKE, _) => true,
            (&order::SIGN, Some(own)) => wants(own, 5, "up").unwrap_or(true),
            _ => false,
        };
        let answer = match (*number, &about) {
            (_, None) => Err(FORM),
            (order::INFO, _) => Ok(self.info()),
            (order::PIN, Some(own)) => self.pin(own),
            (order::MAKE, Some(own)) => self.make(own),
            (order::SIGN, Some(own)) => self.sign(own),
            (order::KEPT, Some(own)) if !self.old => self.list(own),
            (order::KEPT_BEFORE, Some(own)) if self.old => self.list(own),
            _ => Err(1),
        };
        if self.loud {
            bu_sys::eprintln!("answer: {answer:02x?}");
        }
        let answer = match answer {
            Ok(Value::Nothing) => vec![0],
            Ok(own) => [&[0][..], &own.write()].concat(),
            Err(why) => vec![why],
        };
        (answer, waits)
    }
    fn info(&self) -> Value {
        let texts = |all: &[&str]| Value::List(all.iter().map(|own| (*own).into()).collect());
        let mut options = vec![
            ("rk", true.into()),
            ("up", true.into()),
            ("clientPin", self.pin.is_some().into()),
        ];
        match self.old {
            true => options.push(("credentialMgmtPreview", true.into())),
            false => options.extend([("credMgmt", true.into()), ("pinUvAuthToken", true.into())]),
        }
        let versions: &[&str] = match self.old {
            true => &["FIDO_2_0", "FIDO_2_1_PRE"],
            false => &["FIDO_2_0", "FIDO_2_1"],
        };
        let ways = if self.old {
            vec![1.into()]
        } else {
            vec![2.into(), 1.into()]
        };
        Value::numbered(vec![
            (1, texts(versions)),
            (2, texts(&["credProtect"])),
            (3, Value::Bytes(vec![0; 16])),
            (4, Value::named(options)),
            (5, 1200.into()),
            (6, Value::List(ways)),
        ])
    }
    fn way(&self, own: Option<&Value>) -> Result<Way, u8> {
        match own.and_then(Value::number) {
            None => Err(MISSING),
            Some(1) => Ok(Way::One),
            Some(2) if !self.old => Ok(Way::Two),
            _ => Err(PARAMETER),
        }
    }
    fn pin(&mut self, about: &Value) -> Answer {
        let part = |at: i64| about.at(at).ok_or(MISSING);
        let order = part(2)?.number();
        if order == Some(1) {
            return Ok(Value::numbered(vec![(3, i64::from(self.left).into())]));
        }
        let way = self.way(about.at(1))?;
        if order == Some(2) {
            return Ok(Value::numbered(vec![(
                1,
                point(&self.exchange.public(), -25),
            )]));
        }
        let peer = uncompressed(part(3)?).ok_or(PARAMETER)?;
        let shared = Shared::new(way, &*self.exchange, &peer).ok_or(PARAMETER)?;
        let bytes = |at: i64| part(at)?.bytes().ok_or(FORM);
        match order {
            // A new PIN, which zeros follow up to 64 bytes.
            Some(3) if self.pin.is_none() => {
                if shared.stamp(bytes(5)?) != bytes(4)? {
                    return Err(status::PIN_REFUSED);
                }
                let own = shared.open(bytes(5)?).ok_or(PARAMETER)?;
                let own = own.split(|b| *b == 0).next().unwrap_or_default();
                if own.len() < 4 {
                    return Err(0x37);
                }
                self.pin = Some(own.to_vec());
                Ok(Value::Nothing)
            }
            Some(5 | 9) => {
                let new = order == Some(9);
                if new == self.old {
                    return Err(0x3e);
                }
                let own = self.pin.as_ref().ok_or(status::PIN_MISSING)?;
                if self.left == 0 {
                    return Err(status::PIN_BLOCKED);
                }
                if self.wrong == 3 {
                    return Err(status::PIN_PAUSED);
                }
                if shared.open(bytes(6)?) != Some(digest(own)) {
                    self.left -= 1;
                    self.wrong += 1;
                    self.exchange = ec::Name::P256.secret(&random().map_err(|_| 0x7f)?);
                    return Err(match (self.left, self.wrong) {
                        (0, _) => status::PIN_BLOCKED,
                        (_, 3) => status::PIN_PAUSED,
                        _ => status::PIN_WRONG,
                    });
                }
                (self.left, self.wrong) = (8, 0);
                let all = match new {
                    true => part(9)?.number().and_then(|own| own.try_into().ok()),
                    // An older one gives all rights.
                    false => Some(7),
                };
                let rights = Rights {
                    secret: random().map_err(|_| 0x7f)?,
                    all: all.filter(|own| *own != 0).ok_or(PARAMETER)?,
                    application: about.at(10).and_then(Value::text).map(str::to_string),
                };
                let sealed = shared.seal(&rights.secret).map_err(|_| 0x7f)?;
                self.rights = Some(rights);
                Ok(Value::numbered(vec![(2, Value::Bytes(sealed))]))
            }
            _ => Err(0x3e),
        }
    }
    /// Whether the command came with a ticket, which has to be good then.
    fn verified(
        &self,
        about: &Value,
        at: i64,
        text: &[u8],
        right: u8,
        name: Option<&str>,
    ) -> Result<bool, u8> {
        let Some(stamped) = about.at(at) else {
            return Ok(false);
        };
        let way = self.way(about.at(at + if at == 4 { -1 } else { 1 }))?;
        let rights = self.rights.as_ref().ok_or(status::PIN_REFUSED)?;
        let fits = stamped.bytes() == Some(&stamp(way, &rights.secret, text));
        let bound = rights.application.as_deref();
        let own = bound.is_none() || name.is_none() || bound == name;
        let good = fits && own && rights.all & right != 0;
        good.then_some(true).ok_or(status::PIN_REFUSED)
    }
    /// The private key of a handle, which the seed gives again, and the level of its protection.
    fn key(&self, application: &str, handle: &[u8]) -> Option<(bool, u8, [u8; 32])> {
        let (own, mac) = handle.split_at_checked(18)?;
        let text = [own, application.as_bytes()].concat();
        let name = [b"name", &text[..]].concat();
        let fits = hmac(256, &self.seed, &name) == mac;
        let key = hmac(256, &self.seed, &[b"key!", &text[..]].concat());
        fits.then(|| (own[16] == 1, own[17], key.try_into().expect("32 bytes")))
    }
    fn public(edwards: bool, secret: &[u8; 32]) -> Option<Public> {
        Some(match edwards {
            true => Public::Ed25519(edwards::Name::Ed25519.public(secret)),
            false => Public::P256(ec::Name::P256.key(secret)?.public()),
        })
    }
    fn signature(edwards: bool, secret: &[u8; 32], text: &[u8]) -> Result<Vec<u8>, u8> {
        if edwards {
            return Ok(edwards::Name::Ed25519.sign(secret, text));
        }
        let mac = |key: &[u8], text: &[u8]| hmac(256, key, text);
        let key = ec::Name::P256.key(secret).ok_or(0x7f)?;
        let (r, s) = key.sign(&hash(256, text), &mac).ok_or(0x7f)?;
        Ok(der::sequence(&[&der::integer(&r), &der::integer(&s)]))
    }
    /// The name of the application, the flags, and the count.
    fn head(&mut self, application: &str, flags: u8) -> Vec<u8> {
        self.count += 1;
        let name = hash(256, application.as_bytes());
        [&name[..], &[flags], &self.count.to_be_bytes()].concat()
    }
    fn make(&mut self, about: &Value) -> Answer {
        let part = |at: i64| about.at(at).ok_or(MISSING);
        let challenge = part(1)?.bytes().ok_or(FORM)?;
        let name = part(2)?.get("id").and_then(Value::text).ok_or(FORM)?;
        let user = part(3)?;
        let known = part(4)?
            .list()
            .iter()
            .find_map(|own| own.get("alg")?.number());
        let edwards = match known {
            Some(EDDSA) => true,
            Some(ES256) => false,
            _ => return Err(status::NO_ALGORITHM),
        };
        let verified = self.verified(about, 8, challenge, permission::MAKE, Some(name))?;
        let kept = wants(about, 7, "rk").unwrap_or(false);
        if self.pin.is_some() && !verified {
            return Err(status::PIN_NEEDED);
        }
        for own in about.at(5).map_or(&[][..], Value::list) {
            let handle = own.get("id").and_then(Value::bytes).ok_or(FORM)?;
            if self.key(name, handle).is_some() {
                return Err(status::EXCLUDED);
            }
        }
        if !self.touched {
            return Err(status::NOT_TOUCHED);
        }
        let level = about
            .at(6)
            .and_then(|own| own.get("credProtect"))
            .and_then(Value::number);
        let mut nonce: [u8; 16] = random().map_err(|_| 0x7f)?;
        if self.fixed {
            nonce = [self.count as u8; 16];
        }
        let own = [&nonce[..], &[u8::from(edwards), level.unwrap_or(1) as u8]].concat();
        let text = [b"name", &own[..], name.as_bytes()].concat();
        let handle = [&own[..], &hmac(256, &self.seed, &text)].concat();
        let (_, _, secret) = self.key(name, &handle).ok_or(0x7f)?;
        let public = Self::public(edwards, &secret).ok_or(0x7f)?;
        let more = if level.is_some() { HAS_MORE } else { 0 };
        let user_flag = if verified { VERIFIED } else { 0 };
        let mut data = self.head(name, PRESENT | HAS_KEY | user_flag | more);
        data.extend([0; 16]);
        data.extend((handle.len() as u16).to_be_bytes());
        data.extend(&handle);
        data.extend(public.write().write());
        if let Some(level) = level {
            data.extend(Value::named(vec![("credProtect", level.into())]).write());
        }
        let signature = Self::signature(edwards, &secret, &[&data[..], challenge].concat())?;
        let mut statement = vec![
            ("alg", if edwards { EDDSA } else { ES256 }.into()),
            ("sig", Value::Bytes(signature)),
        ];
        if !self.certificate.is_empty() {
            statement.push(("x5c", Value::List(vec![self.certificate[..].into()])));
        }
        if kept {
            self.kept
                .retain(|own| own.application != name || own.user.get("id") != user.get("id"));
            self.kept.push(Resident {
                application: name.into(),
                user: user.clone(),
                handle,
            });
        }
        Ok(Value::numbered(vec![
            (1, "packed".into()),
            (2, Value::Bytes(data)),
            (3, Value::named(statement)),
        ]))
    }
    fn sign(&mut self, about: &Value) -> Answer {
        let part = |at: i64| about.at(at).ok_or(MISSING);
        let name = part(1)?.text().ok_or(FORM)?;
        let challenge = part(2)?.bytes().ok_or(FORM)?;
        let verified = self.verified(about, 6, challenge, permission::SIGN, Some(name))?;
        let handles: Vec<Vec<u8>> = match about.at(3) {
            Some(own) => {
                let all = own.list().iter();
                all.filter_map(|own| Some(own.get("id")?.bytes()?.to_vec()))
                    .collect()
            }
            None => {
                let all = self.kept.iter().filter(|own| own.application == name);
                all.map(|own| own.handle.clone()).collect()
            }
        };
        let mut found = handles
            .iter()
            .filter_map(|own| Some((own, self.key(name, own)?)));
        let found = found.find(|(_, (_, level, _))| *level < 3 || verified);
        let (handle, (edwards, _, secret)) = found.ok_or(status::NO_CREDENTIALS)?;
        let up = wants(about, 5, "up").unwrap_or(true);
        if up && !self.touched {
            return Err(status::NOT_TOUCHED);
        }
        let flags = u8::from(up) * PRESENT | u8::from(verified) * VERIFIED;
        let data = self.head(name, flags);
        let signature = Self::signature(edwards, &secret, &[&data[..], challenge].concat())?;
        let own = vec![("id", handle[..].into()), ("type", "public-key".into())];
        Ok(Value::numbered(vec![
            (1, Value::named(own)),
            (2, Value::Bytes(data)),
            (3, Value::Bytes(signature)),
        ]))
    }
    fn list(&mut self, about: &Value) -> Answer {
        let order = about.at(1).and_then(Value::number).ok_or(MISSING)?;
        let more = about.at(2);
        let text = [
            &[order as u8][..],
            &more.map(Value::write).unwrap_or_default(),
        ]
        .concat();
        let next = |all: &mut Vec<Value>| match all.is_empty() {
            true => Err(0x30),
            false => Ok(all.remove(0)),
        };
        if matches!(order, 3 | 5) {
            return next(&mut self.rest);
        }
        if !self.verified(about, 4, &text, permission::LIST, None)? {
            return Err(status::PIN_NEEDED);
        }
        let digest = |own: &str| hash(256, own.as_bytes());
        let mut all = Vec::new();
        match order {
            1 => {
                let own = vec![(1, (self.kept.len() as i64).into()), (2, 20.into())];
                return Ok(Value::numbered(own));
            }
            2 => {
                let mut names: Vec<_> = self.kept.iter().map(|own| &own.application).collect();
                names.sort();
                names.dedup();
                for name in &names {
                    all.push(vec![
                        (3, Value::named(vec![("id", name.as_str().into())])),
                        (4, Value::Bytes(digest(name))),
                    ]);
                }
            }
            4 => {
                let wanted = more
                    .and_then(|own| own.at(1))
                    .and_then(Value::bytes)
                    .ok_or(MISSING)?;
                for own in self
                    .kept
                    .iter()
                    .filter(|own| digest(&own.application) == wanted)
                {
                    let (edwards, level, secret) =
                        self.key(&own.application, &own.handle).ok_or(0x7f)?;
                    let public = Self::public(edwards, &secret).ok_or(0x7f)?;
                    let handle = vec![("id", own.handle[..].into()), ("type", "public-key".into())];
                    all.push(vec![
                        (6, own.user.clone()),
                        (7, Value::named(handle)),
                        (8, public.write()),
                        (10, i64::from(level).into()),
                    ]);
                }
            }
            6 => {
                let handle = more
                    .and_then(|own| own.at(2)?.get("id")?.bytes())
                    .ok_or(MISSING)?;
                let before = self.kept.len();
                self.kept.retain(|own| own.handle != handle);
                return match self.kept.len() < before {
                    true => Ok(Value::Nothing),
                    false => Err(status::NO_CREDENTIALS),
                };
            }
            _ => return Err(0x3e),
        }
        let count = all.len() as i64;
        all.first_mut()
            .ok_or(status::NO_CREDENTIALS)?
            .push((order / 2 * 4 + 1, count.into()));
        self.rest = all.into_iter().map(Value::numbered).collect();
        next(&mut self.rest)
    }
}
/// An option of a command.
fn wants(about: &Value, at: i64, name: &str) -> Option<bool> {
    about.at(at)?.get(name)?.flag()
}
