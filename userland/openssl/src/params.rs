//! `openssl dhparam`, `dsaparam`, `gendsa`, `dsa`, and `pkeyparam`: the numbers that keys for
//! Diffie-Hellman and DSA have in common, and keys for DSA.
use super::{
    args::{Any, Args, Asked, Flag, Form, Format, Missing, Rest, Row, SOURCES},
    fail, fault,
    files::{self, Out},
    keys::{self, Public, Save},
    keytool, Result,
};
use bu_cipher::{
    der::{self, Der},
    ec,
    field::{Flaw, Group, Kind, Making, Own},
    pem,
    private::Private,
};
use std::ffi::{OsStr, OsString};

/// The parameters of a key.
pub enum Parameters {
    Curve(ec::Name),
    Field(Group),
}
impl Parameters {
    /// Those of the first block of PEM that has some and holds.
    pub fn pem(raw: &[u8]) -> Option<Self> {
        let mut blocks = pem::blocks(raw).into_iter();
        blocks.find_map(|(label, raw)| Self::block(label, &raw?))
    }
    /// Those of one block.
    pub fn block(label: &[u8], raw: &[u8]) -> Option<Self> {
        if [&b"EC PARAMETERS"[..], b"SM2 PARAMETERS"].contains(&label) {
            let mut own = Der(raw);
            let name = ec::Name::of(own.oid()?)?;
            return own.end().map(|()| Self::Curve(name));
        }
        let mut kinds = [Kind::Dsa, Kind::Exchange, Kind::Ordered].into_iter();
        let kind = kinds.find(|own| own.label().as_bytes() == label)?;
        Group::read(kind, raw).map(Self::Field)
    }
    pub fn put(&self, out: &mut Out, der: bool) {
        match self {
            Self::Curve(own) => {
                keys::put(out, der, keys::curve_label(*own), &der::value(6, own.oid()));
            }
            Self::Field(own) => keys::put(out, der, own.kind.label(), &own.der()),
        }
    }
    pub fn text(&self) -> String {
        match self {
            Self::Curve(own) => keytool::parameters(*own),
            Self::Field(own) => text(own),
        }
    }
}
/// The parameters in a file that an option such as -paramfile names.
pub fn file(path: &OsStr) -> Result<Parameters> {
    let name = path.to_string_lossy();
    let raw = files::first(Some(path), false, |own| Parameters::pem(own).is_some());
    let raw = raw.or_else(|_| fail(format!("Can't open parameter file {name}")))?;
    match Parameters::pem(&raw) {
        Some(own) => Ok(own),
        None => fail(format!("Error reading parameter file {name}")),
    }
}
/// The group as text.
pub fn text(own: &Group) -> String {
    let title = match own.kind {
        Kind::Dsa => "DSA-Parameters",
        _ => "DH Parameters",
    };
    format!("{title}: ({} bit)\n", own.bits()) + &keys::group(own)
}
/// What hears of each number that is tried. It writes to standard error at once.
pub fn progress(quiet: bool) -> impl FnMut(char) {
    let mut waiting = String::new();
    move |own| {
        if quiet {
            return;
        }
        waiting.push(own);
        if own == '*' {
            waiting.push('\n');
        }
        if waiting.len() >= 8 || own != '.' {
            bu_sys::eprint!("{waiting}");
            waiting.clear();
        }
    }
}
/// The numbers of arguments that are sizes.
fn sizes(own: &Args) -> Result<[Option<usize>; 2]> {
    let mut all = [None; 2];
    for (text, at) in own.rest.iter().zip(&mut all) {
        let text = text.to_string_lossy();
        match text.parse::<i32>() {
            Ok(..0) => return Err(own.usage()),
            Ok(size) => *at = usize::try_from(size).ok(),
            Err(_) => return Err(own.wrong(&format!("Can't parse \"{text}\" as a number"))),
        }
    }
    Ok(all)
}
fn no_random(_: std::io::Error) -> super::Fault {
    super::make::no_random()
}
fn der_out(own: &Args) -> Result<bool> {
    match own.form("outform") {
        Format::Pem => Ok(false),
        Format::Der => Ok(true),
        _ => fail("bad output format specified for outfile"),
    }
}

const FILES: &[Row] = &[
    ("in", Any("FILE"), "read this file, and not standard input"),
    ("inform", Form, "the format of that: PEM or DER"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("outform", Form, "the format to write: PEM or DER"),
    ("noout", Flag, "do not write the parameters"),
    ("text", Flag, "show the numbers"),
    ("verbose", Flag, "tell what is made"),
    ("quiet", Flag, "tell nothing"),
];
const DHPARAM: &[Row] = &[
    ("check", Flag, "check that the numbers belong together"),
    ("2", Flag, "take 2 as the generator, which is the default"),
    ("3", Flag, "take 3 as the generator"),
    ("5", Flag, "take 5 as the generator"),
    (
        "dsaparam",
        Flag,
        "read or make parameters of DSA, and turn them into some of Diffie-Hellman",
    ),
];
pub fn dhparam(args: &[OsString]) -> Result<()> {
    let tables = &[FILES, DHPARAM, SOURCES];
    let own = match Args::read("dhparam", tables, Rest::None, 1, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Make parameters for Diffie-Hellman with a prime of so many bits, or \
                         read some from a\nfile, and show or check them.";
            return super::help("dhparam [OPTION]... [BITS]", about, tables);
        }
    };
    let [size, _] = sizes(&own)?;
    let size = match (size, own.last(&["2", "3", "5"])) {
        (Some(0), _) => return Err(own.usage()),
        (None, Some(_)) => Some(2048),
        (own, _) => own,
    };
    let generator = own.last(&["2", "3", "5"]);
    let from_dsa = own.has("dsaparam");
    if from_dsa && generator.is_some() {
        return fail("Error, generator may not be chosen for DSA parameters");
    }
    let path = own.value("in");
    let der = der_out(&own)?;
    let mut out = Out::open("", own.value("out"))?;
    let group = match size {
        Some(size) => {
            if let Some(path) = path {
                let name = path.to_string_lossy();
                bu_sys::eprintln!("Warning, input file {name} ignored");
            }
            let quiet = own.last(&["verbose", "quiet"]) == Some("quiet");
            let (name, what) = match from_dsa {
                true => ("DSA", "prime"),
                false => ("DH", "safe prime"),
            };
            if !quiet {
                bu_sys::eprintln!("Generating {name} parameters, {size} bit long {what}");
            }
            let mut tell = progress(quiet);
            let making = Making::default();
            let made = match from_dsa {
                true => {
                    let own = Group::ordered(Kind::Ordered, size, 224, &making, &mut tell);
                    // The old form of these parameters has no place for the seed.
                    let own = own.map_err(no_random)?;
                    own.map(|own| Group { proof: None, ..own })
                }
                false if (512..=bu_cipher::field::MOST).contains(&size) => {
                    let base = generator.map_or(2, |own| u32::from(own.as_bytes()[0] - b'0'));
                    Some(Group::safe(size, base, &mut tell).map_err(no_random)?)
                }
                false => None,
            };
            made.ok_or_else(|| fault(format!("dhparam: Generating {name} key parameters failed")))?
        }
        None => dh_of(path, own.form("inform"), from_dsa)?,
    };
    if own.has("text") {
        for line in text(&group).lines() {
            out.line(format!("    {line}"));
        }
    }
    if own.has("check") {
        if group.flaw().is_some() {
            out.close()?;
            return fail("Error, invalid parameters generated");
        }
        out.finished()?;
        bu_sys::eprintln!("DH parameters appear to be ok.");
    }
    if !own.has("noout") {
        Parameters::Field(group).put(&mut out, der);
    }
    out.close()
}
/// Parameters for Diffie-Hellman from a file, or from some of DSA.
fn dh_of(path: Option<&OsStr>, form: Format, from_dsa: bool) -> Result<Group> {
    let is_der = form == Format::Der;
    let raw = files::first(path, is_der, |own| Parameters::pem(own).is_some());
    let raw = raw.or_else(|e| {
        let (name, why) = (keys::shown(path), bu_diag::file_error(&e));
        fail(format!("Can't open \"{name}\" for reading, {why}"))
    })?;
    let kinds: &[Kind] = match from_dsa {
        true => &[Kind::Dsa],
        false => &[Kind::Exchange, Kind::Ordered],
    };
    let own = match is_der {
        true => kinds
            .iter()
            .find_map(|kind| Group::read(*kind, &raw))
            .map(Parameters::Field),
        false => Parameters::pem(&raw),
    };
    match own {
        Some(Parameters::Field(own)) if kinds.contains(&own.kind) => Ok(Group {
            kind: match own.kind {
                Kind::Exchange => Kind::Exchange,
                _ => Kind::Ordered,
            },
            ..own
        }),
        None if !from_dsa => fail("Error, unable to load parameters"),
        _ if from_dsa => fail("Error, unable to load DSA parameters"),
        _ => fail("Error, unable to load DH parameters"),
    }
}

const DSAPARAM: &[Row] = &[("genkey", Flag, "make a private key with them too")];
pub fn dsaparam(args: &[OsString]) -> Result<()> {
    let tables = &[FILES, DSAPARAM, SOURCES];
    let own = match Args::read("dsaparam", tables, Rest::None, 2, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Make parameters for DSA with a prime of so many bits, and an order of \
                         160, 224, or\n256 bits, which has 224 without a number. Or read some \
                         from a file, and show them.";
            return super::help("dsaparam [OPTION]... [BITS [BITS]]", about, tables);
        }
    };
    let [size, order] = sizes(&own)?;
    let der = der_out(&own)?;
    let mut out = Out::open("", own.value("out"))?;
    let group = match size {
        Some(size @ 1..) => {
            let quiet = own.last(&["verbose", "quiet"]) != Some("verbose");
            if !quiet {
                bu_sys::eprintln!("Generating DSA parameters, {size} bit long prime");
                bu_sys::eprintln!("This could take some time");
            }
            let making = Making::default();
            let order = order.unwrap_or(224);
            let made = Group::ordered(Kind::Dsa, size, order, &making, &mut progress(quiet));
            let made = made.map_err(no_random)?;
            made.ok_or_else(|| fault("dsaparam: Generating DSA key parameters failed"))?
        }
        _ => dsa_of(own.value("in"), own.told_form("inform"))?,
    };
    if own.has("text") {
        out.add(text(&group));
    }
    // A key in DER stands alone.
    if !(own.has("noout") || der && own.has("genkey")) {
        Parameters::Field(group.clone()).put(&mut out, der);
    }
    if own.has("genkey") {
        let key = new_key("dsaparam", &group)?;
        let mut save = Save {
            der,
            older: der,
            ..Save::default()
        };
        out.secret(&save.bytes(&key)?.0);
    }
    out.close()
}
/// Parameters for DSA from a file.
fn dsa_of(path: Option<&OsStr>, form: Option<Format>) -> Result<Group> {
    const WHAT: &str = "key parameters of DSA parameters";
    let raw = keys::load(path, WHAT)?;
    let own = match raw.0.first() {
        Some(48) if form != Some(Format::Pem) => {
            Group::read(Kind::Dsa, &raw.0).map(Parameters::Field)
        }
        _ if form == Some(Format::Der) => None,
        _ => Parameters::pem(&raw.0),
    };
    let name = keys::shown(path);
    match own {
        Some(Parameters::Field(own)) if own.kind == Kind::Dsa => Ok(own),
        Some(_) => fail(format!(
            "Unable to load DSA parameters from {name} (unexpected parameters type)"
        )),
        None => fail(format!("Could not find {WHAT} from {name}")),
    }
}
/// A new key for DSA in a group, for one of the commands.
fn new_key(who: &str, group: &Group) -> Result<Private> {
    match Own::new(group.clone(), None).map_err(no_random)? {
        Some(own) => Ok(Private::Field(own)),
        None => fail(format!("{who}: Error generating DSA key{}", unfit(group))),
    }
}
/// Why there is no key in a group, in a line of its own.
pub fn unfit(group: &Group) -> &'static str {
    match group.unfit() {
        None => "",
        Some(Flaw::Size) => "\nThe prime has less than 512 bits, or too many",
        Some(Flaw::Order) => "\nThe parameters have no order that fits",
        Some(Flaw::Generator) => "\nThe generator of the parameters does not fit them",
        Some(Flaw::Prime | Flaw::Safe) => "\nThe parameters have no prime",
    }
}
/// How messages call a kind.
pub fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Dsa => "DSA",
        Kind::Exchange => "DH",
        Kind::Ordered => "DHX",
    }
}

const GENDSA: &[Row] = &[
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
    ("verbose", Flag, "tell what is made"),
    ("quiet", Flag, "tell nothing"),
];
pub fn gendsa(args: &[OsString]) -> Result<()> {
    let tables = &[GENDSA, SOURCES];
    let own = match Args::read("gendsa", tables, Rest::Cipher, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Make a key for DSA with the parameters in a file. The name of a cipher, \
                         such as\n-aes256, locks the key with a password.";
            return super::help("gendsa [OPTION]... FILE", about, tables);
        }
    };
    let path = match &own.rest[..] {
        [] => return Err(own.wrong("Missing argument: params file")),
        [path] => path,
        [_, extra, ..] => {
            let extra = extra.to_string_lossy();
            let text = format!("Extra argument after params file: \"{extra}\"");
            return Err(own.wrong(&text));
        }
    };
    let cipher = keys::cipher(&own.others)?;
    let [password, _] = files::passwords(own.text("passout").as_deref(), None)?;
    let group = dsa_of(Some(path), None)
        .or_else(|own| fail(format!("{}\nunable to create PKEY context", own.text)))?;
    let mut out = Out::open("gendsa", own.value("out"))?;
    if own.last(&["verbose", "quiet"]) == Some("verbose") {
        bu_sys::eprintln!("Generating DSA key with {} bits", group.bits());
    }
    let key = new_key("gendsa", &group)?;
    let mut save = Save {
        cipher,
        password,
        ..Save::default()
    };
    out.secret(&save.bytes(&key)?.0);
    out.close()
}

const DSA: &[Row] = &[
    (
        "modulus",
        Flag,
        "show the public number in hexadecimal digits",
    ),
    ("pvk-strong", Missing, ""),
    ("pvk-weak", Missing, ""),
    ("pvk-none", Missing, ""),
];
pub fn dsa(args: &[OsString]) -> Result<()> {
    let tables = &[keytool::COMMON, DSA, SOURCES];
    let own = match Args::read("dsa", tables, Rest::Cipher, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show a key for DSA, or write it in another form. The name of a cipher, \
                         such as\n-aes256, locks the output with a password.";
            return super::help("dsa [OPTION]...", about, tables);
        }
    };
    let [first, second] = files::passwords(
        own.text("passin").as_deref(),
        own.text("passout").as_deref(),
    )?;
    let cipher = keys::cipher(&own.others)?;
    bu_sys::eprintln!("read DSA key");
    let (path, form) = (own.value("in"), own.told_form("inform"));
    let key = keytool::Key::read(own.has("pubin"), path, form, first.as_ref());
    let key = key.or_else(|e| fail(format!("{}\nunable to load Key", e.text)))?;
    let info = key.info(None);
    let y = match Public::read(&info) {
        Some(Public::Field(group, y)) if group.kind == Kind::Dsa => y,
        _ => return fail("Not a DSA key"),
    };
    let mut out = Out::open("", own.value("out"))?;
    if own.has("text") {
        key.show(&mut out, None)?;
    }
    if own.has("modulus") {
        out.line(format!("Public Key={}", super::text::capitals(&y, "")));
    }
    if own.has("noout") {
        return out.close();
    }
    out.finished()?;
    bu_sys::eprintln!("writing DSA key");
    let der = der_out(&own)?;
    match key {
        keytool::Key::Private(key) if !own.has("pubout") => {
            let mut save = Save {
                der,
                older: true,
                cipher,
                password: second,
            };
            out.secret(&save.bytes(&key)?.0);
        }
        _ => keys::put(&mut out, der, "PUBLIC KEY", &info),
    }
    out.close()
}

const PKEYPARAM: &[Row] = &[
    ("in", Any("FILE"), "read this file, and not standard input"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
    ("text", Flag, "show the numbers"),
    ("noout", Flag, "do not write the parameters"),
    ("check", Flag, "check that the numbers belong together"),
];
pub fn pkeyparam(args: &[OsString]) -> Result<()> {
    let tables = &[PKEYPARAM, SOURCES];
    let own = match Args::read("pkeyparam", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show or check the parameters of keys, in PEM.";
            return super::help("pkeyparam [OPTION]...", about, tables);
        }
    };
    let path = own.value("in");
    let raw = files::first(path, false, |own| Parameters::pem(own).is_some());
    let raw = raw.or_else(|e| {
        let (name, why) = (keys::shown(path), bu_diag::file_error(&e));
        fail(format!("Can't open \"{name}\" for reading, {why}"))
    })?;
    let mut out = Out::open("", own.value("out"))?;
    let Some(parameters) = Parameters::pem(&raw) else {
        return fail("Error reading parameters");
    };
    if own.has("check") {
        let bad = match &parameters {
            Parameters::Field(own) => own.flaw().is_some(),
            Parameters::Curve(_) => false,
        };
        if bad {
            return fail("Parameters are invalid");
        }
        out.line("Parameters are valid");
    }
    if !own.has("noout") {
        parameters.put(&mut out, false);
    }
    if own.has("text") {
        out.add(parameters.text());
    }
    out.close()
}
