//! `openssl genrsa` and `openssl genpkey`: new private keys.
use super::{
    args::{Any, Args, Asked, Flag, Form, Format, Missing, Rest, Row, SOURCES},
    fail, fault,
    files::{self, Out, Outs},
    keys::{self, Save},
    Result,
};
use bu_cipher::{ec, edwards, fresh, private::Private, random};
use bu_sys::accounts::session::Secret;
use std::ffi::OsString;

/// An RSA key of fewer bits is none that anyone could ask for.
const LEAST: usize = 512;
/// What kind of key to make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    Rsa { bits: usize, exponent: u32 },
    Curve(Option<ec::Name>),
    Edwards(edwards::Name),
    Exchange,
}
pub const RSA: Plan = Plan::Rsa {
    bits: 2048,
    exponent: 65537,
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
            "rsa-pss" | "dh" | "dhx" | "dsa" | "x448" | "sm2" => {
                return fail(format!("Keys of the kind {name} are not built"))
            }
            _ => return Ok(None),
        }))
    }
    /// An RSA key of as many bits as a text says.
    pub fn sized(text: &str) -> Result<Self> {
        match text.parse() {
            Ok(bits @ LEAST..) => Ok(Self::Rsa {
                bits,
                exponent: 65537,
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
            (Self::Curve(curve), "ec_paramgen_curve" | "group") => {
                *curve = keys::curve_named(value);
                return curve.is_some();
            }
            (Self::Curve(_), "ec_param_enc") => return value == "named_curve",
            _ => return false,
        }
        true
    }
    /// How messages call it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Rsa { .. } => "RSA",
            Self::Curve(_) => "EC",
            Self::Edwards(edwards::Name::Ed25519) => "ED25519",
            Self::Edwards(_) => "ED448",
            Self::Exchange => "X25519",
        }
    }
    /// Make the key.
    pub fn make(self) -> Result<Private> {
        let stuck = |_| fault("The system gives no random numbers");
        Ok(match self {
            Self::Rsa { bits, exponent } => {
                check_bits(bits)?;
                let raw = Secret(fresh::Rsa::with(bits, exponent).map_err(stuck)?.der());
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
    let key = Plan::Rsa { bits, exponent }.make()?;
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
        "make a key of this kind: RSA, EC, ED25519, ED448, or X25519",
    ),
    (
        "pkeyopt",
        Any("NAME:VALUE"),
        "set rsa_keygen_bits, rsa_keygen_pubexp, or ec_paramgen_curve",
    ),
    (
        "paramfile",
        Any("FILE"),
        "make a key on the curve in this file",
    ),
    (
        "genparam",
        Flag,
        "write the parameters of a curve, and make no key",
    ),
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
    ("quiet", Flag, "tell nothing, which is so anyway"),
    ("verbose", Flag, "tell what is made, which is nothing here"),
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
        (None, Some(path)) => Plan::Curve(Some(super::keytool::curve_of(Some(path))?)),
        _ => return Err(own.usage()),
    };
    for text in own.all("pkeyopt") {
        if !plan.option(&text) {
            if text.starts_with("ec_paramgen_curve:") && matches!(plan, Plan::Curve(_)) {
                return fail("genpkey: Error generating EC key");
            }
            return fail(format!("genpkey: Error setting {text} parameter:"));
        }
    }
    let [password, _] = files::passwords(own.text("pass").as_deref(), None)?;
    let cipher = keys::cipher(&own.others)?;
    let der = own.form("outform") == Format::Der;
    if own.has("genparam") {
        let Plan::Curve(Some(curve)) = plan else {
            return fail(format!("Error initializing {} context", plan.name()));
        };
        let mut out = Out::open("genpkey", own.value("out"))?;
        keys::put(
            &mut out,
            der,
            "EC PARAMETERS",
            &bu_cipher::der::value(6, curve.oid()),
        );
        if own.has("text") {
            out.add(super::keytool::parameters(curve));
        }
        return out.close();
    }
    if plan == Plan::Curve(None) {
        return fail("genpkey: Error generating EC key");
    }
    let mut outs = Outs::default();
    let first = outs.open("genpkey", own.value("out"))?;
    let public = own.value("outpubkey");
    let public = public.map(|path| outs.open("genpkey", Some(path)));
    let public = public.transpose()?;
    let key = plan.make()?;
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
    }
    outs[first].secret(&raw.0);
    if own.has("text") {
        outs[first].secret(&keys::text(&key, false)?.0);
    }
    outs.close()
}
