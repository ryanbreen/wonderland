//! The commands of ssl_conf_command and its kin, which have their names and values from
//! SSL_CONF_cmd(3ssl). They come last, so each counts more than the directive that says the same.
use crate::{
    read::Fault,
    tls::{fail, text},
    units,
};
use bu_tls::{names, Version};
use std::rc::Rc;

/// The name and the value of each, in order.
pub type Commands = Rc<Vec<[Vec<u8>; 2]>>;
/// The one whose value is a file.
pub const FIELD: &[u8] = b"DHParameters";

/// What they change. The parts that no command names stay as the directives have them.
pub struct Tuned {
    /// The versions, as the directive has them, and the oldest and the newest to use.
    versions: Vec<Version>,
    bounds: [Option<u16>; 2],
    pub modern: Option<Vec<u16>>,
    /// The suites before TLS 1.3, and the level that comes with them.
    pub older: Option<(Vec<u16>, u8)>,
    pub groups: Option<Vec<u16>>,
    pub schemes: Vec<u16>,
    /// What clients of a server may sign with, if that is another list.
    pub client_schemes: Option<Vec<u16>>,
    /// How many sessions a new client gets.
    pub count: Option<u8>,
    /// The file with the modulus for DHE.
    pub field: Option<Vec<u8>>,
    pub prefers_own: Option<bool>,
    /// Whether ChaCha20 comes first for a client that has it first.
    pub yields: bool,
    pub tickets: Option<bool>,
}
/// Why one is not taken.
enum Why {
    Unknown,
    Bad,
    /// There is one like it, which this server does not have.
    Missing,
}

/// The versions with the numbers of the protocol. Those of datagrams are none of a server like
/// this one, and are left alone.
const VERSIONS: [(&[u8], Option<u16>); 8] = [
    (b"SSLv2", Some(0x200)),
    (b"SSLv3", Some(0x300)),
    (b"TLSv1", Some(0x301)),
    (b"TLSv1.1", Some(0x302)),
    (b"TLSv1.2", Some(0x303)),
    (b"TLSv1.3", Some(0x304)),
    (b"DTLSv1", None),
    (b"DTLSv1.2", None),
];
const HERE: [(u16, Version); 4] = [
    (0x301, Version::Tls10),
    (0x302, Version::Tls11),
    (0x303, Version::Tls12),
    (0x304, Version::Tls13),
];

/// What each option may be without a change to what this side does: on, and off. Those that a
/// server like this one acts on are not in it.
const OPTIONS: [(&[u8], [bool; 2]); 24] = [
    // This side never compresses, never renegotiates, and makes a new key for each handshake.
    // The system does not encrypt for it, which nobody but the processor notices.
    (b"Compression", [true, true]),
    (b"KTLS", [true, true]),
    (b"DHSingle", [true, true]),
    (b"ECDHSingle", [true, true]),
    (b"EmptyFragments", [true, true]),
    (b"NoRenegotiation", [true, false]),
    (b"NoResumptionOnRenegotiation", [true, true]),
    (b"UnsafeLegacyRenegotiation", [false, true]),
    (b"UnsafeLegacyServerConnect", [false, true]),
    // It takes and offers these wherever the other side can.
    (b"EncryptThenMac", [true, false]),
    (b"ExtendedMasterSecret", [true, false]),
    (b"MiddleboxCompat", [true, false]),
    (b"AntiReplay", [true, false]),
    // And it has none of these.
    (b"AllowNoDHEKEX", [false, true]),
    (b"PreferNoDHEKEX", [false, true]),
    (b"Bugs", [false, true]),
    (b"CANames", [false, true]),
    (b"StrictCertCheck", [false, true]),
    (b"TxCertificateCompression", [false, true]),
    (b"RxCertificateCompression", [false, true]),
    (b"KTLSTxZerocopySendfile", [false, true]),
    (b"SessionTicket", [true, false]),
    (b"ServerPreference", [true, true]),
    (b"PrioritizeChaCha", [true, true]),
];
/// Commands that exist, and that this side does not have.
const OTHERS: [&[u8]; 13] = [
    b"Certificate",
    b"ChainCAFile",
    b"ChainCAPath",
    b"ClientCAFile",
    b"ClientCAPath",
    b"ClientSignatureAlgorithms",
    b"PrivateKey",
    b"RecordPadding",
    b"RequestCAFile",
    b"RequestCAPath",
    b"ServerInfoFile",
    b"VerifyCAFile",
    b"VerifyMode",
];

impl Tuned {
    /// Take the commands in. IS_SERVER tells the side that this is.
    pub fn new(commands: &Commands, versions: &[Version], is_server: bool) -> Result<Self, Fault> {
        let mut own = Self {
            versions: versions.to_vec(),
            bounds: [None; 2],
            modern: None,
            older: None,
            groups: None,
            schemes: Vec::new(),
            client_schemes: None,
            count: None,
            field: None,
            prefers_own: None,
            yields: false,
            tickets: None,
        };
        for [name, value] in commands.iter() {
            let why = match own.take(name, value, is_server) {
                Ok(()) => continue,
                Err(Why::Unknown) => "unknown command",
                Err(Why::Bad) => "bad value",
                Err(Why::Missing) => "not supported",
            };
            let (name, value) = (text(name), text(value));
            return fail(format!(
                "SSL_CONF_cmd(\"{name}\", \"{value}\") failed ({why})"
            ));
        }
        Ok(own)
    }
    fn take(&mut self, name: &[u8], value: &[u8], is_server: bool) -> Result<(), Why> {
        let is = |own: &[u8]| name.eq_ignore_ascii_case(own);
        if is(b"Ciphersuites") {
            // An empty list is one, and leaves no suite for TLS 1.3.
            let suites = match value {
                b"" => Vec::new(),
                _ => names::modern_suites(value).ok_or(Why::Bad)?,
            };
            self.modern = Some(suites);
        } else if is(b"CipherString") {
            self.older = Some(names::older_suites(value).ok_or(Why::Bad)?);
        } else if is(b"Groups") || is(b"Curves") {
            self.groups = Some(names::groups(value).ok_or(Why::Bad)?.0);
        } else if is(b"ECDHParameters") {
            // One group, or the choice of this side, which it has anyway.
            let word = value.strip_prefix(b"+").unwrap_or(value);
            if !word.eq_ignore_ascii_case(b"Automatic") {
                let (groups, _) = names::groups(value).ok_or(Why::Bad)?;
                match groups[..] {
                    [_] => self.groups = Some(groups),
                    _ => return Err(Why::Bad),
                }
            }
        } else if is(b"SignatureAlgorithms") {
            self.schemes = names::schemes(value).ok_or(Why::Bad)?;
        } else if is(b"ClientSignatureAlgorithms") && is_server {
            self.client_schemes = Some(names::schemes(value).ok_or(Why::Bad)?);
        } else if is(FIELD) && is_server {
            self.field = Some(value.to_vec());
        } else if is(b"NumTickets") {
            // Each has a number of its own in one byte.
            let count = units::number(value).and_then(|count| u8::try_from(count).ok());
            self.count = Some(count.ok_or(Why::Bad)?);
        } else if is(b"MinProtocol") {
            self.bounds[0] = bound(value, self.bounds[0])?;
        } else if is(b"MaxProtocol") {
            self.bounds[1] = bound(value, self.bounds[1])?;
        } else if is(b"Protocol") {
            each(value, |word, is_on| self.protocol(word, is_on))?;
        } else if is(b"Options") {
            each(value, |word, is_on| self.option(word, is_on, is_server))?;
        } else if OTHERS.iter().any(|own| is(own)) {
            return Err(Why::Missing);
        } else {
            return Err(Why::Unknown);
        }
        Ok(())
    }
    fn protocol(&mut self, word: &[u8], is_on: bool) -> Result<(), Why> {
        let all = word.eq_ignore_ascii_case(b"ALL");
        let known = VERSIONS
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(word));
        let number = match known {
            Some((_, number)) => *number,
            None if all => None,
            None => return Err(Why::Bad),
        };
        for (own, version) in HERE {
            // Those before 1.2 come only by their own names.
            let all = all && (version >= Version::Tls12 || !is_on);
            if all || number == Some(own) {
                self.versions.retain(|other| *other != version);
                self.versions.extend(is_on.then_some(version));
            }
        }
        Ok(())
    }
    fn option(&mut self, word: &[u8], is_on: bool, is_server: bool) -> Result<(), Why> {
        let known = OPTIONS
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(word));
        let (name, can) = known.ok_or(Why::Bad)?;
        match *name {
            b"SessionTicket" if is_server => self.tickets = Some(is_on),
            b"ServerPreference" if is_server => self.prefers_own = Some(is_on),
            b"PrioritizeChaCha" if is_server => self.yields = is_on,
            _ if can[usize::from(!is_on)] => (),
            _ => return Err(Why::Missing),
        }
        Ok(())
    }
    /// The versions that are left, which can be none. LEVEL is that of the list of suites, unless a
    /// command has another one. Those before 1.2 need the lowest.
    pub fn versions(&self, level: u8) -> Vec<Version> {
        let level = self.older.as_ref().map_or(level, |(_, level)| *level);
        let fits = |version: &Version| {
            if *version < Version::Tls12 && level > 0 {
                return false;
            }
            let number = HERE.iter().find(|(_, own)| own == version);
            number.is_some_and(|(number, _)| {
                let [oldest, newest] = self.bounds;
                oldest.is_none_or(|own| own <= *number) && newest.is_none_or(|own| *number <= own)
            })
        };
        self.versions.iter().copied().filter(fits).collect()
    }
}
/// The bound that a value sets, where OLD is the one before it. The case counts here.
fn bound(value: &[u8], old: Option<u16>) -> Result<Option<u16>, Why> {
    match VERSIONS.iter().skip(1).find(|(name, _)| *name == value) {
        Some((_, None)) => Ok(old),
        Some((_, number)) => Ok(*number),
        None if value == b"None" => Ok(None),
        None => Err(Why::Bad),
    }
}
/// Each word of a list with commas. A minus turns it off.
fn each(value: &[u8], mut take: impl FnMut(&[u8], bool) -> Result<(), Why>) -> Result<(), Why> {
    value.split(|byte| *byte == b',').try_for_each(|word| {
        let word = word.trim_ascii();
        match word {
            [b'-', rest @ ..] => take(rest, false),
            [b'+', rest @ ..] => take(rest, true),
            word => take(word, true),
        }
    })
}
