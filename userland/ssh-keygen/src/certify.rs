//! Certificates: a public key that an authority signs, for users or for hosts, and what is in one.
use crate::{
    fatal, hard, load, make::write_public, options::Options, print, show::carded, shown, wanted,
    why, Exit, Result, Secret,
};
use bu_ssh::{
    ask,
    card::{self, Knows},
    certificate::{self, Certificate, MARK},
    config, file,
    hard::{Person, Place},
    key::{self, title},
    log, patterns,
    wire::{Fields, Put},
    Agent, Key,
};
use std::{
    env, fs,
    io::{self, Read},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
};

/// What the user may do with a certificate that says nothing else.
const PERMITS: [&str; 5] = [
    "permit-X11-forwarding",
    "permit-agent-forwarding",
    "permit-port-forwarding",
    "permit-pty",
    "permit-user-rc",
];
const COMMAND: &str = "force-command";
const SOURCES: &str = "source-address";
/// The limit and the permission that are for security keys.
const VERIFY: &str = "verify-required";
const UNTOUCHED: &str = "no-touch-required";

/// What the command line says about a certificate.
#[derive(Default)]
pub struct Wish {
    /// The file of the authority's key, which is in the agent then, or in that file.
    pub authority: PathBuf,
    pub kept: bool,
    pub host: bool,
    pub id: Option<Vec<u8>>,
    pub names: Option<Vec<u8>>,
    pub serial: u64,
    /// Whether each certificate gets a number of its own.
    pub counts: bool,
    pub times: Option<(u64, u64)>,
    pub files: Vec<PathBuf>,
}

/// The limits and the permissions, each with its data.
type Settings = Vec<(Vec<u8>, Vec<u8>)>;
/// Those that -O asks for.
fn settings(options: &Options) -> Result<[Settings; 2]> {
    let mut limits = Settings::new();
    let mut extensions = Settings::new();
    if !options.wish.host {
        extensions.extend(PERMITS.map(|name| (name.as_bytes().to_vec(), Vec::new())));
    }
    for option in &options.extras {
        let (name, value) = match option.iter().position(|b| *b == b'=') {
            Some(at) => (&option[..at], Some(&option[at + 1..])),
            None => (&option[..], None),
        };
        let mut data = Vec::new();
        value.inspect(|value| data.string(value));
        let known = |name: &[u8]| {
            let name = std::str::from_utf8(name).ok()?;
            PERMITS.iter().find(|own| own.eq_ignore_ascii_case(name))
        };
        let lower = name.to_ascii_lowercase();
        let put = |all: &mut Settings, name: &[u8], data: Vec<u8>| {
            if all.iter().any(|(own, _)| own == name) {
                return Err(fatal(&format!("{} already specified", shown(name))));
            }
            all.push((name.to_vec(), data));
            Ok(())
        };
        match (&lower[..], value) {
            (b"clear", None) => extensions.clear(),
            (b"no-touch-required", None) => put(&mut extensions, name, data)?,
            (b"verify-required", None) => put(&mut limits, name, data)?,
            (b"force-command" | b"source-address", Some(b"")) => {
                let name = String::from_utf8_lossy(&lower);
                return Err(fatal(&format!("Empty {name} option")));
            }
            (b"force-command", Some(_)) => put(&mut limits, &lower, data)?,
            (b"source-address", Some(list)) => {
                if !patterns::are_networks(list) {
                    return Err(fatal("Invalid source-address list"));
                }
                put(&mut limits, &lower, data)?;
            }
            (lower, None) if known(lower).is_some() => {
                let name = known(lower).map_or("", |name| name).as_bytes();
                extensions.retain(|(own, _)| own != name);
                extensions.push((name.to_vec(), data));
            }
            (lower, None)
                if lower
                    .strip_prefix(b"no-")
                    .is_some_and(|what| known(&[b"permit-", what].concat()).is_some()) =>
            {
                let name = [b"permit", &lower[2..]].concat();
                extensions.retain(|(own, _)| !own.eq_ignore_ascii_case(&name));
            }
            _ => {
                let after = |kind: &str| name.strip_prefix(kind.as_bytes());
                match (after("critical:"), after("extension:")) {
                    (Some(name), _) => put(&mut limits, name, data)?,
                    (_, Some(name)) => put(&mut extensions, name, data)?,
                    _ => {
                        let text = shown(option);
                        let text = format!("Unsupported certificate option \"{text}\"");
                        return Err(fatal(&text));
                    }
                }
            }
        }
    }
    Ok([limits, extensions])
}

/// The two ends of -V, in seconds since 1970.
pub fn times(text: &[u8]) -> Result<(u64, u64)> {
    let shown = |text: &[u8]| config::shown(text);
    let now = bu_utmp::now();
    let Some(at) = text.iter().position(|b| *b == b':').filter(|at| *at > 0) else {
        let life = || format!("Invalid certificate life specification {}", shown(text));
        let relative = || format!("Invalid relative certificate life {}", shown(text));
        let ahead = text.strip_prefix(b"+").ok_or_else(|| fatal(&life()))?;
        if ahead.contains(&b':') {
            return Err(fatal(&life()));
        }
        let ahead = config::seconds(ahead).ok_or_else(|| fatal(&relative()))?;
        // The clock of a server can be a little behind this one.
        let from = (now - 59).div_euclid(60) * 60;
        return Ok((from.max(0) as u64, (now + i64::from(ahead)).max(0) as u64));
    };
    let (from, to) = (&text[..at], &text[at + 1..]);
    if to.is_empty() {
        let text = format!("Invalid certificate life specification {}", shown(text));
        return Err(fatal(&text));
    }
    let zone = bu_utmp::zone();
    let end = |text: &[u8], ever: (&[u8], u64), what: &str| {
        let found = if text == ever.0 {
            Some(ever.1)
        } else {
            time(text, now, &zone)
        };
        found.ok_or_else(|| fatal(&format!("Invalid {what} time \"{}\"", shown(text))))
    };
    let from = end(from, (b"always", 0), "from")?;
    let to = end(to, (b"forever", u64::MAX), "to")?;
    if to <= from {
        return Err(fatal("Empty certificate validity interval"));
    }
    Ok((from, to))
}
/// A date, or a date and a time, as a file of allowed signers has it.
pub fn moment(text: &[u8]) -> Option<u64> {
    let first = text.first().filter(|b| b.is_ascii_digit());
    first?;
    let plain = !text.starts_with(b"0x");
    plain.then(|| time(text, 0, &bu_utmp::zone())).flatten()
}
/// A time as an end of -V has it.
fn time(text: &[u8], now: i64, zone: &bu_time::Zone) -> Option<u64> {
    let text_of = |text| std::str::from_utf8(text).ok();
    if let Some(hex) = text.strip_prefix(b"0x") {
        let digits = hex.iter().all(u8::is_ascii_hexdigit);
        return u64::from_str_radix(text_of(hex)?, 16)
            .ok()
            .filter(|_| digits);
    }
    let time = match text {
        [b'+', length @ ..] => now.checked_add(config::seconds(length)?.into())?,
        [b'-', length @ ..] => now.checked_sub(config::seconds(length)?.into())?,
        _ => {
            let digits = text.strip_suffix(b"Z").or_else(|| text.strip_suffix(b"z"));
            let (digits, universal) = (digits.unwrap_or(text), digits.is_some());
            if !matches!(digits.len(), 8 | 12 | 14) || !digits.iter().all(u8::is_ascii_digit) {
                return None;
            }
            let part = |from: usize, size: usize| match digits.get(from..from + size) {
                Some(part) => text_of(part)?.parse::<i64>().ok(),
                None => Some(0),
            };
            let (day, hour) = (part(6, 2)?, part(8, 2)?);
            let (minute, second) = (part(10, 2)?, part(12, 2)?);
            if !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
                return None;
            }
            // A day that its month lacks counts into the next one, as in the original.
            let month = format!("{}010000", text_of(&digits[..6])?);
            let utc = bu_time::Zone::utc();
            let epoch = bu_time::Timestamp::new(0, 0).ok()?;
            let month = utc.parse_numeric(&month, epoch, true).ok()?.seconds();
            let wall = month + (((day - 1) * 24 + hour) * 60 + minute) * 60 + second;
            match universal {
                true => wall,
                // The original takes a time for one of the winter, also in the summer.
                false => zone.told(wall, Some(false), &mut 0).ok()?,
            }
        }
    };
    u64::try_from(time).ok()
}
/// A time in words.
pub fn told(time: u64) -> String {
    match i64::try_from(time) {
        Ok(time) if time < 1 << 40 => bu_utmp::date(&bu_utmp::zone(), time, "%Y-%m-%dT%H:%M:%S"),
        _ => format!("0x{time:x}"),
    }
}
/// When a certificate is good, in words.
fn valid(after: u64, before: u64) -> String {
    match (after, before) {
        (0, u64::MAX) => "forever".into(),
        (after, u64::MAX) => format!("after {}", told(after)),
        (0, before) => format!("before {}", told(before)),
        _ => format!("from {} to {}", told(after), told(before)),
    }
}

/// Who signs.
pub struct Authority {
    /// The key, without a certificate.
    pub public: Vec<u8>,
    pub by: By,
}
pub enum By {
    /// A key, and where to look for the security key if that has it.
    Key(Box<Key>, Option<Place>),
    /// A smart card, its name for the key, and the PIN once it is known.
    Card(Box<Key>, String, Option<Secret>),
    /// An agent, and the name that it has for the key: the key itself, or a certificate of it.
    Agent(Agent<UnixStream>, Vec<u8>),
}
/// The user's agent, if there is one.
pub fn agent() -> Option<io::Result<Agent<UnixStream>>> {
    let socket = env::var_os("SSH_AUTH_SOCK").filter(|path| !path.is_empty())?;
    Some(UnixStream::connect(socket).map(Agent))
}
impl Authority {
    pub fn with(options: &Options, key: Key) -> Result<Self> {
        let place = key.hard().map(|_| hard::place(options)).transpose();
        let place = place.map_err(|why| fatal(&why.to_string()))?;
        Ok(Self {
            public: key.public().to_vec(),
            by: By::Key(Box::new(key), place),
        })
    }
    fn new(options: &Options) -> Result<Self> {
        let path = &options.wish.authority;
        if let Some(reader) = &options.card {
            let name = path.display();
            let public = public(path, &format!("Cannot load CA public key {name}"))?.0;
            let mut all = carded(reader)?.into_iter();
            let own = all.find(|(key, _)| key.public() == public);
            let (key, title) =
                own.ok_or_else(|| fatal(&format!("CA key {name} is not in the smart card")))?;
            let by = By::Card(Box::new(key), title, None);
            return Ok(Self { public, by });
        }
        if !options.wish.kept {
            let name = path.display();
            let prompt = format!("Enter passphrase for \"{name}\": ");
            let failed = format!("Load key \"{name}\"");
            let (key, _) = load(path, options.old.as_deref(), &prompt, &failed)?;
            return Self::with(options, key);
        }
        let name = path.display();
        let public = public(path, &format!("Cannot load CA public key {name}"))?.0;
        let none = "Cannot use public key for CA signature";
        let mut agent = agent()
            .ok_or_else(|| fatal(&format!("{none}: agent not present")))?
            .map_err(|error| fatal(&format!("{none}: the agent: {}", why(&error))))?;
        let keys = agent.keys().map_err(|error| fatal(&error.to_string()))?;
        if keys.is_empty() {
            return Err(fatal(
                "Retrieve agent key list: agent contains no identities",
            ));
        }
        if !keys.iter().any(|(key, _)| *key == public) {
            return Err(fatal(&format!("CA key {name} not found in agent")));
        }
        Ok(Self {
            by: By::Agent(agent, public.clone()),
            public,
        })
    }
    /// The name of the signatures that this key is to make: the best one, or the one of -t.
    fn algorithm(&self, options: &Options) -> Result<&'static str> {
        let Some(kind) = bu_ssh::kind(&self.public) else {
            return Err(fatal("the key of the authority is of no kind that signs"));
        };
        let mut own = kind.signatures().iter().copied();
        let Some((wanted, name)) = &options.kind else {
            return own.next().ok_or(Exit(255));
        };
        if *wanted != kind {
            let own = Fields(&self.public).string().unwrap_or_default();
            let own = shown(own);
            let text = format!("CA key type {own} doesn't match specified {name}");
            return Err(fatal(&text));
        }
        let all = kind.signatures().join(",");
        own.find(|own| own == name)
            .ok_or_else(|| fatal(&format!("{name} is no name of a signature: {all}")))
    }
    pub fn sign(&mut self, algorithm: &str, message: &[u8]) -> bu_ssh::Result<Vec<u8>> {
        let signature = match &mut self.by {
            By::Key(key, Some(place)) => {
                let mut user = Person::signs(key, "");
                let made = bu_ssh::hard::sign(key, place, message, &mut user);
                made.map_err(|why| io::Error::other(why.to_string()))?
            }
            By::Key(key, None) => key.sign(algorithm, message)?,
            By::Card(key, title, pin) => {
                let mut asks = || {
                    if pin.is_none() {
                        *pin = ask::ask_or_read(&format!("Enter PIN for '{title}': ")).ok();
                    }
                    pin.as_ref().map(|own| Secret(own.to_vec()))
                };
                let made = card::sign(key, algorithm, message, Knows::Asked(&mut asks));
                made.map_err(|why| io::Error::other(why.to_string()))?
            }
            By::Agent(agent, name) => agent
                .sign(name, algorithm, message)?
                .ok_or_else(|| io::Error::other("agent refused operation"))?,
        };
        // An agent can do something else than what it was asked for.
        let good = Fields(&signature).string()? == algorithm.as_bytes()
            && bu_ssh::is_signed_by(&self.public, algorithm.as_bytes(), message, &signature);
        match good {
            true => Ok(signature),
            false => Err(io::Error::other("the signature is wrong").into()),
        }
    }
}
fn public(file: &Path, failed: &str) -> Result<file::Public> {
    let failed = |why: &str| fatal(&format!("{failed}: {why}"));
    file::public(file)
        .map_err(|error| failed(&why(&error)))?
        .ok_or_else(|| failed("it has no key"))
}

/// Sign each file, and put its certificate beside it.
pub fn sign(options: &Options) -> Result<()> {
    let wish = &options.wish;
    let Some(id) = &wish.id else {
        return Err(fatal("Must specify key id (-I) when certifying"));
    };
    let names: Vec<&[u8]> = match &wish.names {
        Some(names) => names.split(|b| *b == b',').collect(),
        None => Vec::new(),
    };
    if names.iter().any(|name| name.is_empty()) {
        return Err(fatal("Empty principal name"));
    }
    let [limits, extensions] = settings(options)?;
    let mut authority = Authority::new(options)?;
    let algorithm = authority.algorithm(options)?;
    let own = authority.public.clone();
    let mut serial = wish.serial;
    for file in &wish.files {
        let name = file.display().to_string();
        let (key, comment) = public(file, &format!("load pubkey \"{name}\""))?;
        if !key::plain(&key) {
            let kind = title(&key);
            let text = format!("key \"{name}\" type {kind} cannot be certified");
            return Err(fatal(&text));
        }
        let comment = comment.unwrap_or_default();
        if comment.contains(&b'\n') {
            // The rest of it would be a line of its own in the file, and could be a key.
            let text = format!("the comment of key \"{name}\" has more than one line");
            return Err(fatal(&text));
        }
        let mut new = Certificate::new(&key, &own);
        (new.host, new.user, new.serial) = (wish.host, !wish.host, serial);
        (new.id, new.principals) = (id, names.clone());
        (new.after, new.before) = wish.times.unwrap_or((0, u64::MAX));
        fn lent(own: &Settings) -> Vec<certificate::Setting<'_>> {
            own.iter()
                .map(|(name, data)| (&name[..], &data[..]))
                .collect()
        }
        (new.limits, new.extensions) = (lent(&limits), lent(&extensions));
        let nonce = bu_cipher::random::<32>().map_err(|error| fatal(&why(&error)))?;
        let made = new.write(&nonce, |message| authority.sign(algorithm, message));
        let made = made.map_err(|error| fatal(&format!("Couldn't certify key {name}: {error}")))?;
        let stem = name.strip_suffix(".pub").unwrap_or(&name);
        let stem = match name.len() - stem.len() {
            0 => file.clone(),
            _ => file.with_extension(""),
        };
        let beside = file::beside(&stem, "-cert.pub");
        write_public(&made, &comment, &beside, false).map_err(|_| Exit(255))?;
        if !options.quiet {
            let list: Vec<_> = names.iter().map(|name| shown(name)).collect();
            let list = match list.is_empty() {
                true => String::new(),
                false => format!(" for {}", list.join(",")),
            };
            let kind = if wish.host { "host" } else { "user" };
            log::info(&format!(
                "Signed {kind} key {}: id \"{}\" serial {serial}{list} valid {}",
                beside.display(),
                shown(id),
                valid(new.after, new.before)
            ));
        }
        if wish.counts {
            serial = serial.wrapping_add(1);
        }
    }
    Ok(())
}

/// Print what is in each certificate of a file.
pub fn show(options: &Options) -> Result<()> {
    let path = wanted(options)?;
    let mut text = Vec::new();
    let mut name = path.display().to_string();
    let input = path.as_os_str() == "-";
    let read = if input {
        name = "(stdin)".into();
        io::stdin().read_to_end(&mut text).map(|_| ())
    } else {
        fs::read(&path).map(|own| text = own)
    };
    read.map_err(|error| fatal(&format!("ssh-keygen: {name}: {}", why(&error))))?;
    let mut fine = false;
    // An empty line is no key either, as in the original.
    let lines = text.strip_suffix(b"\n").unwrap_or(&text);
    for (at, line) in lines.split(|b| *b == b'\n').enumerate() {
        let line = line.trim_ascii();
        if line.starts_with(b"#") || lines.is_empty() {
            continue;
        }
        let at = at + 1;
        let wrong = |why: &str| log::error(&format!("{name}:{at}: invalid key: {why}"));
        let Some((key, _)) = key::entry(line) else {
            wrong("invalid format");
            continue;
        };
        let kind = Fields(&key).string().unwrap_or_default();
        if !kind.ends_with(MARK.as_bytes()) {
            log::error(&format!("{name}:{at} is not a certificate"));
            continue;
        }
        if !Certificate::is(&key) {
            let kind = shown(kind);
            wrong(&format!("certificates of {kind} are not supported"));
            continue;
        }
        let Ok(own) = Certificate::read(&key) else {
            wrong("invalid format");
            continue;
        };
        let Some(algorithm) = own.algorithm() else {
            wrong("incorrect signature");
            continue;
        };
        let place = match at == 1 && !input {
            true => format!("{name}:\n"),
            false => format!("{name}:{at}:\n"),
        };
        print(&(place + &described(options, &key, kind, algorithm, &own)))?;
        fine = true;
    }
    bu_sys::wipe(&mut text);
    fine.then_some(()).ok_or(Exit(1))
}
fn described(
    options: &Options,
    key: &[u8],
    kind: &[u8],
    algorithm: &[u8],
    own: &Certificate,
) -> String {
    let role = match (own.host, own.user) {
        (true, _) => "host",
        (_, true) => "user",
        _ => "unknown",
    };
    let mut out = format!(
        "        Type: {} {role} certificate
        Public key: {} {}
        Signing CA: {} {} (using {})
        Key ID: \"{}\"
        Serial: {}
        Valid: {}
        Principals: ",
        shown(kind),
        title(key),
        options.print.text(&own.key),
        title(own.authority),
        options.print.text(own.authority),
        shown(algorithm),
        shown(own.id),
        own.serial,
        valid(own.after, own.before)
    );
    let names = own.principals.iter().map(|name| shown(name));
    list(&mut out, names.collect());
    out += "        Critical Options: ";
    let one = |(name, data): &certificate::Setting, plain: &[&str], valued: &[&str]| {
        let is = |own: &&str| own.as_bytes() == *name;
        let name = shown(name);
        match certificate::value(data) {
            _ if plain.iter().any(is) && data.is_empty() => name,
            Some(value) if valued.iter().any(is) => format!("{name} {}", shown(value)),
            _ if data.is_empty() => format!("{name} UNKNOWN FLAG OPTION"),
            _ => {
                let hex: String = data.iter().map(|byte| format!("{byte:02x}")).collect();
                format!("{name} UNKNOWN OPTION: {hex} (len {})", data.len())
            }
        }
    };
    let limits = own.limits.iter();
    let limits = limits.map(|own| one(own, &[VERIFY], &[COMMAND, SOURCES]));
    list(&mut out, limits.collect());
    out += "        Extensions: ";
    let known = [&PERMITS[..], &[UNTOUCHED]].concat();
    let extensions = own.extensions.iter();
    let extensions = extensions.map(|own| one(own, &known, &[]));
    list(&mut out, extensions.collect());
    out
}
/// The rest of a line, and one for each entry.
fn list(out: &mut String, all: Vec<String>) {
    if all.is_empty() {
        *out += "(none)\n";
        return;
    }
    out.push('\n');
    for one in all {
        *out += &format!("                {one}\n");
    }
}

#[test]
fn a_time_of_the_summer_is_read_as_one_of_the_winter() {
    // What OpenSSH 10.0 made of these in New York.
    let zone = bu_time::Zone::posix("EST5EDT,M3.2.0,M11.1.0").unwrap();
    let time = |text: &str| time(text.as_bytes(), 1000, &zone);
    assert_eq!(time("20260101"), Some(1_767_243_600));
    assert_eq!(time("20260701"), Some(1_782_882_000));
    assert_eq!(time("202603080230"), Some(1_772_955_000));
    assert_eq!(time("20260230Z"), time("20260302Z"));
    assert_eq!(time("0x10"), Some(16));
    assert_eq!(time("-10m"), Some(400));
    for wrong in [
        "",
        "2026",
        "20260100",
        "202601012460",
        "0x",
        "0x+1",
        "-1x",
        "-1h",
        "00010101",
    ] {
        assert_eq!(time(wrong), None, "{wrong}");
    }
}
