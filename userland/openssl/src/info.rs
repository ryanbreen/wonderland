//! The small commands: random bytes, prime numbers, and what there is.
use super::{
    args::{Any, Args, Asked, Count, Flag, Missing, Rest, Row, SOURCES},
    base64::Encoder,
    ciphers, digests, fail,
    files::Out,
    Result, COMMANDS,
};
use bu_num::Natural;
use bu_tls::names;
use std::ffi::OsString;

const RAND: &[Row] = &[
    ("hex", Flag, "hexadecimal digits"),
    ("base64", Flag, "Base64"),
    (
        "out",
        Any("FILE"),
        "write to this file, and not to standard output",
    ),
];
pub fn rand(args: &[OsString]) -> Result<()> {
    let tables = &[RAND, SOURCES];
    let own = match Args::read("rand", tables, Rest::None, 1, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about =
                "Write random bytes from the system. The number can end with K, M, G, or T, or \
                         be max.";
            return super::help("rand [OPTION]... NUMBER", about, tables);
        }
    };
    let Some(text) = own.rest.first().map(|own| own.to_string_lossy()) else {
        return Err(own.usage());
    };
    // The most is as good as no end.
    let text = if text == "max" {
        u64::MAX.to_string().into()
    } else {
        text
    };
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (digits, suffix) = text.split_at(end);
    let shift = match suffix {
        "" => 0,
        "K" => 10,
        "M" => 20,
        "G" => 30,
        "T" => 40,
        _ if digits.is_empty() && suffix.starts_with(['-', '+']) => {
            return Err(own.wrong(&format!("Can't parse \"{text}\" as a number")));
        }
        _ => {
            return fail(format!(
                "Invalid size suffix {suffix}\nrand: Use -help for summary."
            ))
        }
    };
    let bad = || own.wrong(&format!("Can't parse \"{text}\" as a number"));
    let count: u64 = digits.parse().map_err(|_| bad())?;
    let mut left = count.checked_mul(1 << shift).ok_or_else(bad)?;
    if left == 0 {
        return Err(own.usage());
    }
    let form = own.last(&["hex", "base64"]);
    let mut out = Out::open("", own.value("out"))?;
    let mut encoder = Encoder::new(true);
    let mut raw = vec![0; 1 << 16];
    while left > 0 {
        let size = left.min(raw.len() as u64) as usize;
        let piece = &mut raw[..size];
        let mut at = 0;
        while at < size {
            match bu_sys::random_bytes(&mut piece[at..]) {
                Ok(n) if n > 0 => at += n,
                _ => return Err(super::make::no_random()),
            }
        }
        match form {
            Some("hex") => {
                let mut text = String::with_capacity(2 * size);
                for byte in &*piece {
                    let digit = |n: u8| char::from(b"0123456789abcdef"[usize::from(n)]);
                    text.extend([digit(byte >> 4), digit(byte & 15)]);
                }
                out.direct(text.as_bytes())?;
            }
            Some(_) => {
                let mut text = Vec::new();
                encoder.add(piece, &mut text);
                out.direct(&text)?;
            }
            None => out.direct(piece)?,
        }
        left -= size as u64;
    }
    bu_sys::wipe(&mut raw);
    match form {
        Some("hex") => out.line(""),
        Some(_) => {
            let mut text = Vec::new();
            encoder.end(&mut text);
            out.add(text);
        }
        None => {}
    }
    out.close()
}

const PRIME: &[Row] = &[
    ("generate", Flag, "make a prime"),
    ("bits", Count, "the bits of that"),
    (
        "safe",
        Flag,
        "make one whose half, rounded down, is a prime too",
    ),
    ("hex", Flag, "the numbers are hexadecimal"),
    (
        "checks",
        Count,
        "taken, and without effect: the number of tests is fixed",
    ),
    ("in", Missing, ""),
];
fn capitals(own: &Natural) -> String {
    match own.is_zero() {
        true => "0".into(),
        false => own
            .to_based(4)
            .iter()
            .map(|b| char::from(*b).to_ascii_uppercase())
            .collect(),
    }
}
pub fn prime(args: &[OsString]) -> Result<()> {
    let tables = &[PRIME, SOURCES];
    let own = match Args::read("prime", tables, Rest::None, usize::MAX, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Tell whether numbers of up to 4096 bits are primes, or make a prime.";
            return super::help("prime [OPTION]... [NUMBER]...", about, tables);
        }
    };
    let mut out = Out::standard();
    if own.has("generate") {
        if let Some(extra) = own.rest.first() {
            let extra = extra.to_string_lossy();
            return Err(own.wrong(&format!("Extra option: \"{extra}\"")));
        }
        let Some(bits) = own.number("bits") else {
            return fail("Specify the number of bits.");
        };
        let made = bu_cipher::fresh::new_prime(bits as usize, own.has("safe"));
        let Ok(made) = made else {
            return fail("Failed to generate prime.");
        };
        let digits: String = made.iter().map(|b| format!("{b:02x}")).collect();
        let made = Natural::from_based(digits.as_bytes(), 4);
        out.line(match own.has("hex") {
            true => capitals(&made).into_bytes(),
            false => made.to_decimal(),
        });
        return out.close();
    }
    if own.rest.is_empty() {
        let usage = own.usage();
        return fail(format!("Missing number (s) to check\n{}", usage.text));
    }
    for text in &own.rest {
        let text = text.to_string_lossy();
        let digits = text.as_bytes();
        let hex = own.has("hex");
        let fits = |b: &u8| {
            if hex {
                b.is_ascii_hexdigit()
            } else {
                b.is_ascii_digit()
            }
        };
        // No number of 4096 bits has more digits.
        if digits.is_empty() || !digits.iter().all(fits) || digits.len() > 1 << 13 {
            return fail(format!("Failed to process value ({text})"));
        }
        let number = match hex {
            true => Natural::from_based(digits, 4),
            false => Natural::from_decimal(digits),
        };
        let raw: Vec<u8> = number
            .limbs()
            .iter()
            .rev()
            .flat_map(|n| n.to_be_bytes())
            .collect();
        let Some(good) = bu_cipher::fresh::is_prime(&raw) else {
            return fail(format!("The number has more than 4096 bits ({text})"));
        };
        let what = if good { "is" } else { "is not" };
        out.line(format!("{} ({text}) {what} prime", capitals(&number)));
    }
    out.close()
}

const VERSION: &[Row] = &[
    ("a", Flag, "all of these"),
    ("v", Flag, "the version, as it is shown without an option"),
    ("p", Flag, "the platform"),
    ("d", Flag, "the folder of the settings and the certificates"),
    ("r", Flag, "where random numbers come from"),
    ("b", Missing, ""),
    ("o", Missing, ""),
    ("f", Missing, ""),
    ("e", Missing, ""),
    ("m", Missing, ""),
    ("c", Missing, ""),
];
/// The version whose interface this is, since scripts take the number out of this line, and then
/// our own.
pub const INTERFACE: &str = "OpenSSL 3.5.0";
pub fn version(args: &[OsString]) -> Result<()> {
    let tables = &[VERSION];
    let own = match Args::read("version", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show the version of the command that this one stands in for, and its own.";
            return super::help("version [OPTION]...", about, tables);
        }
    };
    let shows = |name| own.has("a") || own.has(name);
    let mut out = Out::standard();
    if shows("v") || own.given.is_empty() {
        out.line(format!(
            "{INTERFACE} (Wonderland {})",
            env!("CARGO_PKG_VERSION")
        ));
    }
    if shows("p") {
        out.line(format!(
            "platform: {}-{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
    }
    if shows("d") {
        out.line("OPENSSLDIR: \"/etc/ssl\"");
    }
    if shows("r") {
        out.line("Seeding source: os-specific");
    }
    out.close()
}

const INFO: &[Row] = &[
    (
        "configdir",
        Flag,
        "the folder of the settings and the certificates",
    ),
    (
        "dirnamesep",
        Flag,
        "what stands between a folder and a name",
    ),
    ("listsep", Flag, "what stands between the folders of a list"),
    ("seeds", Flag, "where random numbers come from"),
    ("dsoext", Flag, "how the name of a shared library ends"),
    (
        "windowscontext",
        Flag,
        "a setting of Windows, which nothing has here",
    ),
    ("enginesdir", Missing, ""),
    ("modulesdir", Missing, ""),
    ("cpusettings", Missing, ""),
];
pub fn info(args: &[OsString]) -> Result<()> {
    let tables = &[INFO];
    let own = match Args::read("info", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "Show one thing that is built in, and nothing beside it.";
            return super::help("info OPTION", about, tables);
        }
    };
    let name = match own.given[..] {
        [(name, _)] => name,
        [] => return Err(own.wrong("No items chosen")),
        _ => return Err(own.wrong("Only one item allowed")),
    };
    let mut out = Out::standard();
    out.line(match name {
        "configdir" => "/etc/ssl",
        "dirnamesep" => "/",
        "listsep" => ":",
        "seeds" => "os-specific",
        "dsoext" if cfg!(target_os = "macos") => ".dylib",
        "dsoext" => ".so",
        _ => "Undefined",
    });
    out.close()
}

/// Names in four columns, and an empty line behind them.
fn columns(names: &[String]) -> String {
    let mut out = String::new();
    for row in names.chunks(4) {
        out.extend(row.iter().map(|own| format!("{own:<18}")));
        out += "\n";
    }
    out
}
fn commands() -> Vec<String> {
    COMMANDS.iter().map(|own| own.0.to_string()).collect()
}
fn digest_commands() -> Vec<String> {
    digests::ALL
        .iter()
        .filter(|own| own.name != "md5-sha1")
        .map(|own| match own.name {
            // The command of the original has this one alone.
            "ripemd160" => "rmd160".into(),
            own => own.to_string(),
        })
        .collect()
}
fn cipher_commands() -> Vec<String> {
    let own = ciphers::all().into_iter();
    own.filter(|own| own.contains('-') || own == "des3" || own == "chacha20")
        .collect()
}

pub fn help(args: &[OsString]) -> Result<()> {
    let bad = |text: String| {
        let own = "help: Use -help for summary.";
        fail(format!("help: {text}\n{own}"))
    };
    match args {
        [] => {}
        [_, extra, ..] => {
            return bad(format!("Extra option: \"{}\"", extra.to_string_lossy()));
        }
        // This command among them, which would ask itself without an end.
        [name] => {
            return match &name.to_string_lossy()[..] {
                "help" | "-help" | "--help" | "-h" => {
                    let about = "List the commands, or show the options of one.";
                    super::help("help [COMMAND]", about, &[])
                }
                name if name.starts_with('-') => bad(format!("Unknown option: {name}")),
                _ => super::run(&[name.clone(), "-help".into()]),
            };
        }
    }
    let mut out = Out::standard();
    out.line("Usage: openssl COMMAND [OPTION]...\nEach command tells its options with -help.\n");
    out.line("Commands");
    out.add(columns(&commands()));
    out.line("\nDigests, which are commands too (dgst has their options)");
    out.add(columns(&digest_commands()));
    out.line("\nCiphers, which are commands too, as base64 is (enc has their options)");
    out.add(columns(&cipher_commands()));
    out.line("");
    out.close()
}

const LIST: &[Row] = &[
    ("1", Flag, "one name on each line"),
    ("commands", Flag, "the commands"),
    ("digest-commands", Flag, "the digests that are commands"),
    ("cipher-commands", Flag, "the ciphers that are commands"),
    ("objects", Flag, "the object identifiers that have a name"),
    ("standard-commands", Flag, "the commands"),
    ("verbose", Missing, ""),
    ("select", Missing, ""),
    ("all-algorithms", Missing, ""),
    ("digest-algorithms", Missing, ""),
    ("kdf-algorithms", Missing, ""),
    ("random-instances", Missing, ""),
    ("random-generators", Missing, ""),
    ("mac-algorithms", Missing, ""),
    ("cipher-algorithms", Missing, ""),
    ("encoders", Missing, ""),
    ("decoders", Missing, ""),
    ("key-managers", Missing, ""),
    ("skey-managers", Missing, ""),
    ("key-exchange-algorithms", Missing, ""),
    ("kem-algorithms", Missing, ""),
    ("tls-groups", Missing, ""),
    ("all-tls-groups", Missing, ""),
    ("tls1_2", Missing, ""),
    ("tls1_3", Missing, ""),
    ("signature-algorithms", Missing, ""),
    ("tls-signature-algorithms", Missing, ""),
    ("asymcipher-algorithms", Missing, ""),
    ("public-key-algorithms", Missing, ""),
    ("public-key-methods", Missing, ""),
    ("store-loaders", Missing, ""),
    ("providers", Missing, ""),
    ("engines", Missing, ""),
    ("disabled", Missing, ""),
    ("options", Missing, ""),
];
pub fn list(args: &[OsString]) -> Result<()> {
    let tables = &[LIST, SOURCES];
    let own = match Args::read("list", tables, Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            return super::help("list [OPTION]...", "List what there is.", tables);
        }
    };
    let mut out = Out::standard();
    let mut listed = false;
    for (name, _) in &own.given {
        let names = match *name {
            "commands" | "standard-commands" => commands(),
            "digest-commands" => digest_commands(),
            "cipher-commands" => cipher_commands(),
            "objects" => {
                for (number, short, long) in bu_tls::x509::OBJECTS {
                    out.line(match short == long {
                        true => format!("{short} = {number}"),
                        false => format!("{short} = {long}, {number}"),
                    });
                }
                listed = true;
                continue;
            }
            _ => continue,
        };
        listed = true;
        if own.has("1") {
            names.iter().for_each(|own| out.line(own));
        } else {
            out.add(columns(&names));
            out.line("");
        }
    }
    if !listed {
        return Err(own.usage());
    }
    out.close()
}

const CIPHERS: &[Row] = &[
    ("v", Flag, "show what each suite is made of"),
    ("V", Flag, "the same, with its number"),
    (
        "stdname",
        Flag,
        "the same, with the name that its RFC gives it",
    ),
    ("s", Flag, "only those that a client offers"),
    ("tls1_3", Flag, "with -s, those of TLS 1.3"),
    ("tls1_2", Flag, "with -s, those of TLS 1.2"),
    ("tls1_1", Flag, "with -s, those of TLS 1.1"),
    ("tls1", Flag, "with -s, those of TLS 1.0"),
    (
        "srp",
        Flag,
        "with -s, those for a login with a password too",
    ),
    (
        "psk",
        Flag,
        "taken, and without effect: there are none with such a key",
    ),
    ("ciphersuites", Any("LIST"), "the suites of TLS 1.3"),
    (
        "convert",
        Any("NAME"),
        "show the short name of the one with this name",
    ),
    ("ssl3", Missing, ""),
];
pub fn ciphers(args: &[OsString]) -> Result<()> {
    let tables = &[CIPHERS, SOURCES];
    let own = match Args::read("ciphers", tables, Rest::None, 1, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            let about = "List the cipher suites of TLS that a list such as HIGH:!SHA1 names, in \
                         their order.";
            return super::help("ciphers [OPTION]... [LIST]", about, tables);
        }
    };
    let all = names::SUITES
        .iter()
        .filter_map(|(_, _, id)| Some((*id, names::about(*id)?)));
    let all: Vec<_> = all.collect();
    let mut out = Out::standard();
    if let Some(name) = own.text("convert") {
        let found = all.iter().find(|(_, own)| own.standard == name);
        let found = found.map_or("(NONE)", |(_, own)| own.name);
        out.line(format!("OpenSSL cipher name: {found}"));
        return out.close();
    }
    let modern = match own.text("ciphersuites") {
        None => names::usual(bu_tls::Version::Tls13),
        Some(list) if list.is_empty() => Vec::new(),
        Some(list) => match names::modern_suites(list.as_bytes()) {
            Some(own) => own,
            None => return fail("Error setting TLSv1.3 ciphersuites"),
        },
    };
    let list = own.rest.first().map(|own| own.to_string_lossy());
    let list = list.unwrap_or("DEFAULT".into());
    let Some((older, level)) = names::older_suites(list.as_bytes()) else {
        return fail("Error in cipher list");
    };
    let (offered, only) = (own.has("s"), |name: &str| own.has(name));
    let any = ["tls1_3", "tls1_2", "tls1_1", "tls1"]
        .iter()
        .any(|name| only(name));
    let before = only("tls1_1") || only("tls1");
    let shown = modern.into_iter().chain(older).filter_map(|id| {
        let suite = all.iter().find(|own| own.0 == id)?;
        let version = suite.1.version;
        let fits = match version {
            "TLSv1.3" => !any || only("tls1_3"),
            "TLSv1.2" => !any || only("tls1_2"),
            // Below 1.2 a client needs @SECLEVEL=0.
            _ => !any || only("tls1_2") || before && level == 0,
        };
        let known = suite.1.exchange != "SRP" || own.has("srp");
        (!offered || fits && known).then_some(suite)
    });
    let shown: Vec<_> = shown.collect();
    if !["v", "V", "stdname"].iter().any(|name| only(name)) {
        let names: Vec<_> = shown.iter().map(|own| own.1.name).collect();
        out.line(names.join(":"));
        return out.close();
    }
    for (id, suite) in shown {
        if own.has("V") {
            out.add(format!("          0x{:02X},0x{:02X} - ", id >> 8, id & 255));
        }
        if own.has("stdname") {
            out.add(format!("{:<45} - ", suite.standard));
        }
        out.line(format!(
            "{:<30} {:<7} Kx={:<8} Au={:<5} Enc={:<22} Mac={:<4}",
            suite.name, suite.version, suite.exchange, suite.signed, suite.cipher, suite.mac
        ));
    }
    out.close()
}
