//! `openssl genrsa` and `openssl genpkey`: new private keys.
use super::{
    args::{Any, Args, Asked, Flag, Form, Format, Missing, Rest, Row, SOURCES},
    fail, fault,
    files::{self, Out, Outs},
    keys::{self, Save},
    params::{self, Parameters},
    pss, Result,
};
use bu_cipher::{
    ec, edwards,
    field::{self, Group},
    fresh,
    private::{self, Private},
    pss::Terms,
    quantum::{self, Set},
    random,
};
use bu_sys::accounts::session::Secret;
use std::ffi::OsString;

/// An RSA key of fewer bits is none that anyone could ask for.
const LEAST: usize = 512;
/// What kind of key to make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    Rsa {
        bits: usize,
        exponent: u32,
        /// Whether it is for RSASSA-PSS alone, and what it may sign then.
        alone: Option<Option<Terms>>,
    },
    Curve(Option<ec::Name>),
    Edwards(edwards::Name),
    Exchange,
    /// The same for X448.
    Longer,
    /// For DSA or Diffie-Hellman.
    Field(Box<Wanted>),
    /// One against quantum computers, and what it is made from, if that is told.
    Quantum(Set, Option<Vec<u8>>),
}
/// The group of a key, or what is told about one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted {
    kind: field::Kind,
    group: Option<Group>,
    /// Whether to make a group, and no key in one.
    is_group: bool,
    /// The bits of the prime, and those of its order.
    bits: usize,
    order: usize,
    generator: u32,
    /// Whether the size stands for a group of RFC 7919.
    named: bool,
    how: field::Making,
    /// Whether the digest is none that makes one.
    bad: bool,
    /// The bits of the private number.
    length: Option<u32>,
}
impl Wanted {
    fn of(kind: field::Kind, group: Option<Group>) -> Self {
        Self {
            kind,
            group,
            is_group: false,
            bits: 2048,
            order: 224,
            generator: 2,
            named: false,
            how: field::Making::default(),
            bad: false,
            length: None,
        }
    }
    fn take(&mut self, name: &str, value: &str) -> Option<()> {
        use field::Kind::{Dsa, Exchange, Ordered};
        let size = || value.parse::<u32>().ok().map(|own| own as usize);
        let agrees = self.kind != Dsa;
        let types = match self.kind {
            Dsa => &["default", "fips186_4", "fips186_2"][..],
            Exchange => &["default", "generator", "group"],
            Ordered => &["default", "fips186_4", "fips186_2", "group"],
        };
        match name {
            "group" | "dh_param" if agrees => {
                self.group = Some(Group::named(self.kind, &value.to_ascii_lowercase())?);
            }
            "dh_rfc5114" if agrees => {
                let at = size().filter(|own| (1..=3).contains(own))?;
                self.group = Group::named(self.kind, field::NAMES[10 + at]);
            }
            "pbits" => self.bits = size()?,
            "type" if types.contains(&value) => self.named = value == "group",
            "priv_len" if agrees => self.length = Some(size()? as u32),
            "safeprime-generator" if self.kind == Exchange => self.generator = size()? as u32,
            // The others are for a group alone.
            _ if !self.is_group => return None,
            "dh_paramgen_prime_len" if agrees => self.bits = size()?,
            "dsa_paramgen_bits" if !agrees => self.bits = size()?,
            "dh_paramgen_generator" if self.kind == Exchange => self.generator = size()? as u32,
            "dh_paramgen_type" if agrees => {
                let names = ["generator", "fips186_2", "fips186_4", "group"];
                return self.take("type", names.get(size()?)?);
            }
            _ if self.kind == Exchange => return None,
            "qbits" => self.order = size()?,
            "dh_paramgen_subprime_len" if agrees => self.order = size()?,
            "dsa_paramgen_q_bits" if !agrees => self.order = size()?,
            "digest" | "dsa_paramgen_md" if name == "digest" || !agrees => {
                let own = super::digests::named(value).filter(|own| own.is_signed());
                self.bad = own.is_none();
                self.how.hash = own.map(|own| own.bits);
            }
            "gindex" => {
                let own = value.parse::<i32>().ok()?;
                self.how.index = (own != -1).then_some(own as u8);
            }
            // This is found from 2 on.
            "hindex" => _ = size()?,
            "hexseed" => self.how.seed = Some(super::generate::hex(value)?),
            _ => return None,
        }
        Some(())
    }
    /// The group that is named.
    fn known(&self) -> Option<Group> {
        match &self.group {
            Some(own) => Some(own.clone()),
            None if self.named => Group::named(self.kind, &format!("ffdhe{}", self.bits)),
            None => None,
        }
    }
    /// The same, or a new one.
    fn group(&self, quiet: bool) -> Result<Group> {
        let stuck = |_| super::make::no_random();
        let name = params::kind_name(self.kind);
        let failed = || fault(format!("genpkey: Generating {name} key parameters failed"));
        if self.named || self.group.is_some() {
            return self.known().ok_or_else(failed);
        }
        let mut tell = params::progress(quiet);
        if self.kind == field::Kind::Exchange {
            let sizes = 512..=field::MOST;
            if !sizes.contains(&self.bits) || self.generator < 2 {
                return Err(failed());
            }
            return Group::safe(self.bits, self.generator, &mut tell).map_err(stuck);
        }
        let own = match self.bad {
            true => None,
            false => Group::ordered(self.kind, self.bits, self.order, &self.how, &mut tell)
                .map_err(stuck)?,
        };
        own.ok_or_else(failed)
    }
}
pub const RSA: Plan = Plan::Rsa {
    bits: 2048,
    exponent: 65537,
    alone: None,
};
impl Plan {
    /// The kind that a name stands for, in any case. An error for one that is missing here, and
    /// None for no kind at all.
    pub fn named(name: &str) -> Result<Option<Self>> {
        Ok(Some(match &name.to_ascii_lowercase()[..] {
            "rsa" | "rsaencryption" => RSA,
            "ec" | "id-ecpublickey" => Self::Curve(None),
            "ed25519" => Self::Edwards(edwards::Name::Ed25519),
            "ed448" => Self::Edwards(edwards::Name::Ed448),
            "x25519" => Self::Exchange,
            "x448" => Self::Longer,
            "dh" | "dhkeyagreement" => Self::field(field::Kind::Exchange),
            "dhx" | "x9.42 dh" => Self::field(field::Kind::Ordered),
            "dsa" | "dsaencryption" => Self::field(field::Kind::Dsa),
            "rsa-pss" | "rsassapss" | "rsassa-pss" => Self::Rsa {
                bits: 2048,
                exponent: 65537,
                alone: Some(None),
            },
            "sm2" => Self::Curve(Some(ec::Name::Sm2)),
            _ => match Set::named(name) {
                Some(own) => Self::Quantum(own, None),
                None => return Ok(None),
            },
        }))
    }
    fn field(kind: field::Kind) -> Self {
        Self::Field(Box::new(Wanted::of(kind, None)))
    }
    /// A key with parameters that are there.
    pub fn of(own: Parameters) -> Self {
        match own {
            Parameters::Curve(own) => Self::Curve(Some(own)),
            Parameters::Field(own) => Self::Field(Box::new(Wanted::of(own.kind, Some(own)))),
        }
    }
    /// Whether nothing is missing for a key.
    pub fn is_whole(&self) -> bool {
        match self {
            Self::Curve(own) => own.is_some(),
            Self::Field(own) => own.known().is_some(),
            _ => true,
        }
    }
    /// An RSA key of as many bits as a text says.
    pub fn sized(text: &str, alone: bool) -> Result<Self> {
        match text.parse() {
            Ok(bits @ LEAST..) => Ok(Self::Rsa {
                bits,
                exponent: 65537,
                alone: alone.then_some(None),
            }),
            _ => fail("Error setting keysize"),
        }
    }
    /// Take an option such as rsa_keygen_bits:3072. False for one that this kind does not have.
    pub fn option(&mut self, text: &str) -> bool {
        let Some((name, value)) = text.split_once(':') else {
            return false;
        };
        match (self, name) {
            (Self::Rsa { bits, .. }, "rsa_keygen_bits") => match value.parse() {
                Ok(own @ LEAST..) => *bits = own,
                _ => return false,
            },
            (Self::Rsa { exponent, .. }, "rsa_keygen_pubexp") => {
                let own = match value.strip_prefix("0x") {
                    Some(own) => u32::from_str_radix(own, 16).ok(),
                    None => value.parse().ok(),
                };
                match own.filter(|own| *own > 2 && own % 2 == 1) {
                    Some(own) => *exponent = own,
                    None => return false,
                }
            }
            (Self::Rsa { .. }, "rsa_keygen_primes") => return value == "2",
            (Self::Rsa { alone, .. }, _) => {
                let limits = alone.as_mut();
                return limits.is_some_and(|own| pss::limit(own, name, value).is_some());
            }
            // A key for SM2 has its curve, whatever other one is named.
            (Self::Curve(Some(ec::Name::Sm2)), "ec_paramgen_curve" | "group") => {
                return keys::curve_named(value).is_some();
            }
            (Self::Curve(curve), "ec_paramgen_curve" | "group") => {
                *curve = keys::curve_named(value);
                return curve.is_some();
            }
            (Self::Curve(_), "ec_param_enc") => return value == "named_curve",
            (Self::Field(own), _) => return own.take(name, value).is_some(),
            (Self::Quantum(set, seed), "hexseed" | "seed") => {
                let own = match name {
                    "seed" => Some(value.as_bytes().to_vec()),
                    _ => super::generate::hex(value),
                };
                *seed = own.filter(|own| own.len() == set.seed());
                return seed.is_some();
            }
            _ => return false,
        }
        true
    }
    /// How messages call it.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Rsa { alone: None, .. } => "RSA",
            Self::Rsa { .. } => "RSA-PSS",
            Self::Curve(Some(ec::Name::Sm2)) => "SM2",
            Self::Curve(_) => "EC",
            Self::Edwards(edwards::Name::Ed25519) => "ED25519",
            Self::Edwards(_) => "ED448",
            Self::Exchange => "X25519",
            Self::Longer => "X448",
            Self::Field(own) => params::kind_name(own.kind),
            Self::Quantum(set, _) => set.name(),
        }
    }
    /// Make the key for a command.
    pub fn make(self, who: &str) -> Result<Private> {
        let stuck = |_| fault("The system gives no random numbers");
        Ok(match self {
            Self::Rsa {
                bits,
                exponent,
                alone,
            } => {
                check_bits(bits)?;
                let own = fresh::Rsa::with(bits, exponent).map_err(stuck)?;
                let raw = Secret(match alone {
                    None => own.der(),
                    Some(limits) => private::alone(&own, limits),
                });
                Private::der(&raw.0).ok_or_else(|| fault("Error generating RSA key"))?
            }
            Self::Curve(None) => return fail("There is no curve"),
            Self::Curve(Some(name)) => {
                let raw = Secret(fresh::curve(name).map_err(stuck)?);
                Private::der(&raw.0).ok_or_else(|| fault("unable to generate key"))?
            }
            Self::Edwards(name) => {
                let mut own = random::<64>().map_err(stuck)?;
                let key = Private::Edwards(name, own[..name.size()].to_vec());
                bu_sys::wipe(&mut own);
                key
            }
            Self::Exchange => {
                let mut own = random::<32>().map_err(stuck)?;
                let key = Private::Exchange(own);
                bu_sys::wipe(&mut own);
                key
            }
            Self::Longer => {
                let mut own = random::<56>().map_err(stuck)?;
                let key = Private::Longer(own);
                bu_sys::wipe(&mut own);
                key
            }
            Self::Field(own) => {
                let failed = |more: &str| {
                    let name = params::kind_name(own.kind);
                    fault(format!("{who}: Error generating {name} key{more}"))
                };
                let group = own.known().ok_or_else(|| failed(""))?;
                let key = field::Own::new(group.clone(), own.length).map_err(stuck)?;
                Private::Field(key.ok_or_else(|| failed(params::unfit(&group)))?)
            }
            Self::Quantum(set, None) => Private::Quantum(quantum::Own::new(set).map_err(stuck)?),
            Self::Quantum(set, Some(seed)) => {
                let own = quantum::Own::seeded(set, &Secret(seed).0);
                Private::Quantum(own.ok_or_else(|| fault("The seed has another size"))?)
            }
        })
    }
}
/// The sizes of keys that are made here.
fn check_bits(bits: usize) -> Result<()> {
    match bits {
        ..LEAST => fail("Error setting RSA length"),
        LEAST..1024 => fail("An RSA key needs at least 1024 bits here"),
        1024..=8192 => Ok(()),
        _ => fail("An RSA key can have at most 8192 bits here"),
    }
}

const GENRSA: &[Row] = &[
    (
        "out",
        Any("FILE"),
        "write the key to this file, and not to standard output",
    ),
    (
        "passout",
        Any("SOURCE"),
        "where the password of the file comes from",
    ),
    ("3", Flag, "take 3 as the public exponent"),
    (
        "F4",
        Flag,
        "take 65537 as the public exponent, which is the default",
    ),
    ("f4", Flag, "the same"),
    (
        "traditional",
        Flag,
        "write the form of RSA keys alone, and not PKCS #8",
    ),
    ("verbose", Flag, "tell what is made"),
    ("quiet", Flag, "tell nothing"),
    ("primes", Missing, ""),
];
pub fn genrsa(args: &[OsString]) -> Result<()> {
    let tables = &[GENRSA, SOURCES];
    let own = match Args::read("genrsa", tables, Rest::Cipher, 1, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Make an RSA key of 2048 bits, or of as many as asked for. The name of a \
                         cipher,\nsuch as -aes256, locks the file with a password.";
            return super::help("genrsa [OPTION]... [BITS]", about, tables);
        }
    };
    let bits = match own.rest.first() {
        None => 2048,
        Some(own) => match own.to_string_lossy() {
            own if own.parse::<i64>().is_ok() => own.parse::<usize>().unwrap_or(0),
            own => return fail(format!("genrsa: Can't parse \"{own}\" as a number")),
        },
    };
    let cipher = keys::cipher(&own.others)?;
    let [password, _] = files::passwords(own.text("passout").as_deref(), None)?;
    let mut out = Out::open("genrsa", own.value("out"))?;
    let exponent = match own.last(&["3", "F4", "f4"]) {
        Some("3") => 3,
        _ => 65537,
    };
    if own.has("verbose") {
        bu_sys::eprintln!("Generating RSA key with {bits} bits");
    }
    let plan = Plan::Rsa {
        bits,
        exponent,
        alone: None,
    };
    let key = plan.make("genrsa")?;
    if own.has("verbose") {
        bu_sys::eprintln!("e is {exponent} (0x{exponent:06x})");
    }
    let mut save = Save {
        older: own.has("traditional"),
        cipher,
        password,
        ..Save::default()
    };
    out.secret(&save.bytes(&key)?.0);
    out.close()
}

const GENPKEY: &[Row] = &[
    (
        "algorithm",
        Any("NAME"),
        "make a key of this kind: RSA, RSA-PSS, EC, ED25519, ED448, X25519, X448, DSA, DH, DHX, ML-DSA-65, ML-KEM-768, SLH-DSA-SHA2-128s, or another size of the last three",
    ),
    (
        "pkeyopt",
        Any("NAME:VALUE"),
        "set rsa_keygen_bits, ec_paramgen_curve, group, hexseed, or one of the others in openssl(1)",
    ),
    (
        "paramfile",
        Any("FILE"),
        "make a key with the parameters in this file",
    ),
    ("genparam", Flag, "write parameters, and make no key"),
    (
        "out",
        Any("FILE"),
        "write the key to this file, and not to standard output",
    ),
    (
        "outpubkey",
        Any("FILE"),
        "write the public key to this file too",
    ),
    ("outform", Form, "the format of the key: PEM or DER"),
    (
        "pass",
        Any("SOURCE"),
        "where the password of the file comes from",
    ),
    ("text", Flag, "show the key as text too"),
    ("quiet", Flag, "tell nothing while parameters are made"),
    ("verbose", Flag, "tell of each number that is tried"),
    ("config", Missing, ""),
];
pub fn genpkey(args: &[OsString]) -> Result<()> {
    let tables = &[GENPKEY, SOURCES];
    let own = match Args::read("genpkey", tables, Rest::Cipher, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about =
                "Make a private key. The name of a cipher, such as -aes256, locks the file \
                         with a\npassword.";
            return super::help("genpkey [OPTION]...", about, tables);
        }
    };
    let name = own.text("algorithm");
    let mut plan = match (&name, own.value("paramfile")) {
        (Some(name), None) => match Plan::named(name)? {
            Some(own) => own,
            None => return fail(format!("Error initializing {name} context")),
        },
        (None, Some(path)) => Plan::of(params::file(path)?),
        _ => return Err(own.usage()),
    };
    if let Plan::Field(wanted) = &mut plan {
        wanted.is_group = own.has("genparam");
    }
    for text in own.all("pkeyopt") {
        if !plan.option(&text) {
            if text.starts_with("ec_paramgen_curve:") && matches!(plan, Plan::Curve(_)) {
                return fail("genpkey: Error generating EC key");
            }
            // The seed of a key is the key, so a message does not show it.
            let shown = if text.starts_with("hexseed:") {
                "hexseed"
            } else {
                &text
            };
            return fail(format!("genpkey: Error setting {shown} parameter:"));
        }
    }
    let [password, _] = files::passwords(own.text("pass").as_deref(), None)?;
    let cipher = keys::cipher(&own.others)?;
    let der = own.form("outform") == Format::Der;
    if own.has("genparam") {
        let mut out = Out::open("genpkey", own.value("out"))?;
        let quiet = own.last(&["quiet", "verbose"]) == Some("quiet");
        let own_parameters = match plan {
            Plan::Curve(Some(curve)) => Parameters::Curve(curve),
            Plan::Field(wanted) => Parameters::Field(wanted.group(quiet)?),
            Plan::Rsa { .. } | Plan::Curve(None) => {
                return fail(format!("Error initializing {} context", plan.name()))
            }
            _ => return fail("Error writing key(s)"),
        };
        own_parameters.put(&mut out, der);
        if own.has("text") {
            out.add(own_parameters.text());
        }
        return out.close();
    }
    if !plan.is_whole() {
        return fail(format!("genpkey: Error generating {} key", plan.name()));
    }
    let mut outs = Outs::default();
    let first = outs.open("genpkey", own.value("out"))?;
    let public = own.value("outpubkey");
    let public = public.map(|path| outs.open("genpkey", Some(path)));
    let public = public.transpose()?;
    let key = plan.make("genpkey")?;
    let mut save = Save {
        der,
        // Bytes without a password have the form of the kind.
        older: der && cipher.is_none() && keys::has_older(&key),
        cipher,
        password,
    };
    let raw = save.bytes(&key)?;
    if let Some(at) = public {
        keys::put(&mut outs[at], der, "PUBLIC KEY", &key.public());
        // The original makes both files for their owner alone.
        outs[at].secret([]);
    }
    outs[first].secret(&raw.0);
    if own.has("text") {
        outs[first].secret(&keys::text(&key, false)?.0);
    }
    outs.close()
}
