//! whois mkpasswd(1), for the methods that bu-crypt computes.
#![forbid(unsafe_code)]
use bu_opt::{Arg, Spec};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, IsTerminal, Read, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};
const HELP: &str = "Usage: mkpasswd [OPTIONS]... [PASSWORD [SALT]]
Print the hash of a password for use in a password file.

  -m, --method=TYPE      use this method; TYPE 'help' lists them. The method is
                         yescrypt on Linux and Breenix if none is named, and
                         sha512crypt elsewhere
  -5                     the same as --method=md5crypt
  -S, --salt=SALT        use this salt, or this whole setting, such as
                         '$6$rounds=9000$abcdefgh'
  -R, --rounds=NUMBER    use this many rounds, or this cost
  -P, --password-fd=NUM  read the password from the file descriptor NUM
  -s, --stdin            the same as --password-fd=0
  -h, --help             show this help
  -V, --version          show the version

Without PASSWORD, a prompt asks for it. Without SALT, a random one is used.
Options in the variable MKPASSWD_OPTIONS come before those of the command line.";

struct Method {
    /// The name, and another one of the same method.
    names: [&'static str; 2],
    shown: &'static str,
    prefix: &'static str,
    /// The length of a salt. A method with 0 takes a salt in a setting only.
    salt: (usize, usize),
}
const METHODS: [Method; 10] = [
    Method { names: ["yescrypt", ""], shown: "Yescrypt", prefix: YESCRYPT, salt: (0, 0) },
    Method { names: ["scrypt", ""], shown: "scrypt", prefix: "$7$", salt: (0, 0) },
    Method { names: ["bcrypt", ""], shown: "bcrypt", prefix: "$2b$", salt: (22, 22) },
    Method { names: ["bcrypt-a", ""], shown: "bcrypt (obsolete $2a$ version)", prefix: "$2a$", salt: (22, 22) },
    Method { names: ["sha512crypt", "sha-512"], shown: "SHA-512", prefix: "$6$", salt: (8, 16) },
    Method { names: ["sha256crypt", "sha-256"], shown: "SHA-256", prefix: "$5$", salt: (8, 16) },
    Method { names: ["md5crypt", "md5"], shown: "MD5", prefix: "$1$", salt: (8, 8) },
    Method { names: ["bsdicrypt", ""], shown: "BSDI extended DES-based crypt(3)", prefix: "_", salt: (0, 0) },
    Method { names: ["descrypt", "des"], shown: "standard 56 bit DES-based crypt(3)", prefix: "", salt: (2, 2) },
    Method { names: ["nt", ""], shown: "NT-Hash", prefix: "$3$", salt: (0, 0) },
];
const YESCRYPT: &str = "$y$";
/// The method when none is named.
fn usual() -> &'static Method {
    let debian = cfg!(any(target_os = "linux", target_os = "breenix"));
    let has = debian && bu_crypt::has_yescrypt();
    if debian && !has {
        bu_sys::eprintln!("mkpasswd: {}, using SHA512", bu_crypt::NO_PROGRAM);
    }
    let prefix = if has { YESCRYPT } else { "$6$" };
    METHODS.iter().find(|m| m.prefix == prefix).unwrap_or(&METHODS[0])
}
/// What the original has besides, by name and by the start of a setting.
const LACKING: [(&str, &str); 2] = [("gost-yescrypt", "$gy$"), ("sunmd5", "$md5")];

fn find(name: &OsStr) -> Result<&'static Method, Failure> {
    let bytes = name.as_bytes();
    let names = |known: &str| !known.is_empty() && bytes.eq_ignore_ascii_case(known.as_bytes());
    // Names that only this program has.
    let other = match bytes {
        b"sha512" => "$6$",
        b"sha256" => "$5$",
        bytes => std::str::from_utf8(bytes).unwrap_or_default(),
    };
    let found = METHODS.iter().find(|m| {
        m.names.into_iter().any(names) || other == m.prefix && matches!(other, "$5$" | "$6$")
    });
    if let Some((name, _)) = LACKING.iter().find(|(name, _)| names(name)) {
        return Err(lacks(name));
    }
    found.ok_or_else(|| Failure::Bare([&b"Invalid method '"[..], bytes, b"'.\n"].concat(), 1))
}
fn lacks(name: &str) -> Failure {
    Failure::Bare(format!("Method '{name}' is not supported by this mkpasswd.\n").into(), 1)
}
/// A library function of the original refused what it was given.
fn refused(function: &str) -> Failure {
    Failure::Bare(format!("{function}: Invalid argument\n").into(), 2)
}

/// The first line of the input, without the end of the line. An input that ends
/// before its first byte is an error, because a command that failed to give the
/// password would otherwise lead to the hash of an empty one.
fn read_line(input: &mut dyn Read) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    io::BufReader::new(input.take((bu_crypt::MAX_PASSWORD + 2) as u64))
        .read_until(b'\n', &mut bytes)?;
    if bytes.is_empty() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    if let Some(end) = bytes.iter().position(|b| matches!(b, b'\n' | b'\r')) {
        bytes.truncate(end);
    }
    Ok(bytes)
}
fn prompt() -> io::Result<Vec<u8>> {
    use bu_screen::{Event, InputMode, Terminal};
    if !io::stdin().is_terminal() {
        write!(bu_sys::messages(), "Password: ")?;
        return read_line(&mut io::stdin().lock());
    }
    let mut terminal = Terminal::open_input(InputMode::Prompt)?;
    write!(bu_sys::messages(), "Password: ")?;
    let mut bytes = Vec::new();
    loop {
        match terminal.wait(std::time::Duration::MAX)? {
            Event::Key(b'\n' | b'\r') => break,
            Event::Key(8 | 127) => {
                bytes.pop();
            }
            Event::Key(4) | Event::Eof | Event::Signal(_) | Event::Suspend => {
                return Err(io::ErrorKind::Interrupted.into())
            }
            Event::Key(b) if bytes.len() < bu_crypt::MAX_PASSWORD => bytes.push(b),
            Event::Key(_) => {
                terminal.discard_input()?;
                return Err(io::ErrorKind::InvalidInput.into());
            }
            Event::Resize | Event::Timeout => {}
        }
    }
    writeln!(bu_sys::messages())?;
    Ok(bytes)
}


enum Failure {
    /// After the name of the program.
    Prefixed(&'static str),
    /// As it stands, with the exit status.
    Bare(Vec<u8>, u8),
    /// Too many words.
    Usage,
}
impl From<&'static str> for Failure {
    fn from(message: &'static str) -> Self {
        Failure::Prefixed(message)
    }
}

/// A number in decimal digits.
fn number(value: &OsStr) -> Result<u32, Failure> {
    let parsed = value.to_str().and_then(|text| text.trim_start().parse().ok());
    parsed.ok_or_else(|| {
        Failure::Bare([&b"Invalid number '"[..], value.as_bytes(), b"'.\n"].concat(), 1)
    })
}

/// A salt of the right length and characters.
fn checked(method: &Method, salt: &OsStr) -> Result<String, Failure> {
    let (least, most) = method.salt;
    let have = salt.len();
    if !(least..=most).contains(&have) {
        let bytes = if have == 1 { "byte" } else { "bytes" };
        let want = if least == most {
            format!("{least}")
        } else {
            format!("{least} <= n <= {most}")
        };
        let text = format!("Wrong salt length: {have} {bytes} when {want} expected.\n");
        return Err(Failure::Bare(text.into(), 1));
    }
    let good = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'/');
    if let Some(bad) = salt.as_bytes().iter().find(|b| !good(b)) {
        return Err(Failure::Bare([b"Illegal salt character '", &[*bad][..], b"'.\n"].concat(), 1));
    }
    Ok(salt.to_string_lossy().into())
}
/// A number in four characters or five, the lowest six bits first.
fn low_first(mut value: u32, length: usize) -> String {
    let next = || {
        let digit = b"./0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz"[value as usize % 64];
        value /= 64;
        char::from(digit)
    };
    std::iter::repeat_with(next).take(length).collect()
}

/// The setting of crypt(5) for a method, a cost where 0 is the usual one, and
/// a salt or none. The limits, and what is refused, are those of the original.
fn setting(method: &Method, rounds: u32, salt: Option<&OsStr>) -> Result<String, Failure> {
    let given = salt.filter(|salt| !salt.is_empty()).map(|salt| checked(method, salt)).transpose()?;
    let random = given.is_none();
    let failed = || refused(if random { "crypt_gensalt" } else { "crypt" });
    let salt = given.map_or_else(|| Ok(bu_crypt::salt()? + &bu_crypt::salt()?), Ok::<_, &str>)?;
    let prefix = method.prefix;
    Ok(match prefix {
        YESCRYPT => {
            let cost = if rounds == 0 { 5 } else { rounds };
            return Some(cost).filter(|cost| *cost <= 11).map(bu_crypt::yescrypt_setting).ok_or_else(failed)?.map_err(Into::into);
        }
        "$5$" | "$6$" => {
            let rounds = match (rounds, random) {
                (0, _) => String::new(),
                (n, true) => format!("rounds={}$", n.clamp(1000, 999_999_999)),
                (n @ 1000..=999_999_999, false) => format!("rounds={n}$"),
                _ => return Err(failed()),
            };
            format!("{prefix}{rounds}{}", &salt[..salt.len().min(16)])
        }
        "$2a$" | "$2b$" => {
            let cost = Some(rounds.max(5)).filter(|cost| *cost <= 31).ok_or_else(failed)?;
            // Of the last character, only the two highest bits belong to the salt.
            let last = match salt.as_bytes()[21] {
                _ if !random => &salt[21..22],
                b'.'..=b'9' => ".",
                b'A'..=b'P' => "O",
                b'Q'..=b'f' => "e",
                _ => "u",
            };
            format!("{prefix}{cost:02}${}{last}", &salt[..21])
        }
        "$7$" => {
            // N is 2 to the power of the cost and 7, r is 32, and p is 1.
            let power = match rounds {
                0 => 14,
                6..=11 => rounds + 7,
                _ => return Err(failed()),
            };
            let [n, r, p] = [low_first(power, 1), low_first(32, 5), low_first(1, 5)];
            format!("{prefix}{n}{r}{p}{}", &salt[..22])
        }
        "_" => {
            // An even number of rounds would show that a key is a weak one.
            let rounds = if rounds == 0 { 725 } else { rounds.min(0xff_ffff) | 1 };
            format!("{prefix}{}{}", low_first(rounds, 4), &salt[..4])
        }
        _ if random && rounds != 0 => return Err(failed()),
        "$3$" => "$3$$".into(),
        _ => format!("{prefix}{}", &salt[..method.salt.0]),
    })
}

/// Check a whole setting. It cannot replace a method or a number of rounds
/// that is named besides, and SHA-crypt keeps its length of the salt. A setting
/// of SHA-crypt that names no rounds gets those.
fn whole(salt: &str, method: Option<&Method>, rounds: Option<u32>) -> Result<String, Failure> {
    if let Some((name, _)) = LACKING.iter().find(|(_, prefix)| salt.starts_with(prefix)) {
        return Err(lacks(name));
    }
    let end = salt[1..].find('$').ok_or("invalid salt")? + 2;
    let (prefix, tail) = salt.split_at(end);
    let known = METHODS.iter().any(|m| m.prefix == prefix) || prefix == "$2y$";
    if !known || method.is_some_and(|m| m.prefix != prefix) {
        return Err("invalid or conflicting method".into());
    }
    let cost = tail.strip_prefix("rounds=").unwrap_or(tail).split_once('$');
    let is_same = |n: u32| match prefix {
        // The cost stands for the rules in the setting: a word before the salt, or a digit.
        YESCRYPT => {
            let made = Some(n).filter(|n| *n <= 11).and_then(|n| bu_crypt::yescrypt_setting(n).ok());
            made.is_some_and(|made| made.split('$').nth(2) == salt.split('$').nth(2))
        }
        "$7$" => (6..=11).contains(&n) && tail.starts_with(&low_first(n + 7, 1)),
        _ => cost.and_then(|cost| cost.0.parse().ok()) == Some(n),
    };
    let open = matches!(prefix, "$5$" | "$6$") && !tail.starts_with("rounds=");
    // 0 stands for the usual number, as if there were no option.
    let rounds = rounds.filter(|n| *n != 0);
    if !open && rounds.is_some_and(|n| !is_same(n)) {
        return Err("conflicting rounds".into());
    }
    if let "$5$" | "$6$" = prefix {
        let raw = if tail.starts_with("rounds=") { cost.ok_or("missing salt")?.1 } else { tail };
        if !(8..=16).contains(&raw.len()) || raw.contains('$') {
            return Err("salt must have 8 to 16 characters".into());
        }
    }
    if let (true, Some(n)) = (open, rounds) {
        let n = Some(n).filter(|n| (1000..=999_999_999).contains(n));
        return Ok(format!("{prefix}rounds={}${tail}", n.ok_or_else(|| refused("crypt"))?));
    }
    Ok(salt.into())
}

fn run(args: &[OsString]) -> Result<String, Failure> {
    let opts = [
        Spec::new("method", Some('m'), Arg::Required),
        Spec::short_only("md5", '5'),
        Spec::new("rounds", Some('R'), Arg::Required),
        Spec::new("password-fd", Some('P'), Arg::Required),
        Spec::new("stdin", Some('s'), Arg::Flag),
        Spec::new("salt", Some('S'), Arg::Required),
        Spec::new("help", Some('h'), Arg::Flag),
        Spec::new("version", Some('V'), Arg::Flag),
    ];
    let parsed = bu_opt::getopt_native(&opts, args).map_err(|why| {
        let help = b"\nTry 'mkpasswd --help' for more information.\n";
        Failure::Bare([b"mkpasswd: ", why.as_bytes(), help].concat(), 1)
    })?;
    let (mut method, mut rounds, mut salt, mut descriptor) = (None, None, None, None);
    for o in parsed.options {
        let value = o.value.unwrap_or_default();
        match o.name {
            "method" if value.eq_ignore_ascii_case("help") => {
                let line = |m: &Method| format!("\n{:<15} {}", m.names[0], m.shown);
                return Ok(METHODS.iter().fold("Available methods:".into(), |all, m| all + &line(m)));
            }
            "method" => method = Some(find(value)?),
            "md5" => method = Some(find("md5".as_ref())?),
            "salt" => salt = Some(value),
            "rounds" => rounds = Some(number(value)?),
            "password-fd" => descriptor = Some(number(value)?),
            "stdin" => descriptor = Some(0),
            "help" => return Ok(HELP.into()),
            "version" => return Ok(bu_diag::version_line("mkpasswd", env!("CARGO_PKG_VERSION"))),
            _ => unreachable!(),
        }
    }
    if parsed.operands.len() > 2 || parsed.operands.len() == 2 && salt.is_some() {
        return Err(Failure::Usage);
    }
    let salt = parsed.operands.get(1).copied().or(salt);
    let setting = match salt.filter(|salt| salt.as_bytes().starts_with(b"$")) {
        Some(salt) => whole(salt.to_str().ok_or("invalid salt")?, method, rounds)?,
        None => setting(method.unwrap_or_else(usual), rounds.unwrap_or(0), salt)?,
    };
    let password = if let Some(arg) = parsed.operands.first() {
        arg.as_bytes().to_vec()
    } else if let Some(fd) = descriptor.filter(|fd| *fd != 0 || !io::stdin().is_terminal()) {
        // A copy, so that the descriptor of the caller stays open.
        let input = i32::try_from(fd).map_err(|_| io::Error::from_raw_os_error(9));
        let input = input.and_then(bu_sys::shell::duplicate_number);
        let mut input = input.map(File::from).map_err(|why| {
            Failure::Bare(format!("fdopen: {}\n", bu_diag::file_error(&why)).into(), 2)
        })?;
        read_line(&mut input).map_err(|_| "cannot read password")?
    } else {
        prompt().map_err(|_| "cannot read password")?
    };
    bu_crypt::hash(&password, &setting).map_err(|why| match why {
        "invalid setting" | "invalid salt" => refused("crypt"),
        why => why.into(),
    })
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let preset = std::env::var_os("MKPASSWD_OPTIONS").unwrap_or_default();
    let words = preset.as_bytes().split(u8::is_ascii_whitespace).filter(|word| !word.is_empty());
    let mut args: Vec<OsString> = words.map(|word| OsStr::from_bytes(word).into()).collect();
    args.extend(argv.skip(1));
    let (text, status) = match run(&args) {
        Ok(s) => {
            let Err(e) = writeln!(bu_sys::stdout(), "{s}") else { return ExitCode::SUCCESS };
            (format!("mkpasswd: write error: {}\n", bu_diag::file_error(&e)).into(), 1)
        }
        Err(Failure::Prefixed(e)) => (format!("mkpasswd: {e}\n").into(), 1),
        Err(Failure::Usage) => (format!("{HELP}\n").into(), 1),
        Err(Failure::Bare(e, status)) => (e, status),
    };
    let _ = io::stderr().lock().write_all(&text);
    ExitCode::from(status)
}
