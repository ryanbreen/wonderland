//! google-authenticator(1): makes the secret for one-time codes, shows it to the phone, and
//! writes the file that the module pam_google_authenticator reads. The options, the order of the
//! questions, and the file are those of Debian 13's program, seen from outside.
#![forbid(unsafe_code)]
mod qr;

use bu_opt::{Arg, Spec};
use bu_pam::{
    codes::{hotp, to_letters},
    modules::replace,
    Secret,
};
use bu_sys::accounts::database;
use std::{
    ffi::{OsStr, OsString},
    io::{self, BufRead, IsTerminal, Write},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    process::ExitCode,
};

const NAME: &str = "google-authenticator";
const HELP: &str = "Usage: google-authenticator [OPTION]...
Make a secret for one-time codes, show it for the app on a phone, and write it
to ~/.google_authenticator, where the PAM module of that name looks for it.
What no option says is asked.

Kind of codes:
  -t, --time-based            codes that change with the time (TOTP)
  -c, --counter-based         codes that are counted (HOTP)

What the module accepts:
  -w, --window-size=COUNT     COUNT codes around the expected one, from 1 to 21
  -W, --minimal-window        as few of them as possible
  -S, --step-size=SECONDS     a new code after SECONDS, from 1 to 60 (30)
  -d, --disallow-reuse        note in the file that a code is good once
  -D, --allow-reuse           do not note it; here a code is good once anyway
  -r, --rate-limit=COUNT      at most COUNT logins, from 1 to 10, ...
  -R, --rate-time=SECONDS     ... in SECONDS, from 15 to 600
  -u, --no-rate-limit         any number of logins
  -e, --emergency-codes=COUNT write COUNT codes for a lost phone, up to 10 (5)

What is shown and written:
  -C, --no-confirm            do not ask for a first code from the phone
  -f, --force                 write the file without a question
  -s, --secret=FILE           write FILE instead
  -l, --label=TEXT            the name that the phone shows (USER@HOST)
  -i, --issuer=TEXT           who the codes are for (HOST)
  -q, --quiet                 show nothing
  -Q, --qr-mode=MODE          a picture for the phone: none, ansi, or utf8
  -h, --help                  show this help
      --version               show the version
";
const SPECS: &[Spec] = &[
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
    Spec::new("counter-based", Some('c'), Arg::Flag),
    Spec::new("no-confirm", Some('C'), Arg::Flag),
    Spec::new("time-based", Some('t'), Arg::Flag),
    Spec::new("disallow-reuse", Some('d'), Arg::Flag),
    Spec::new("allow-reuse", Some('D'), Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("label", Some('l'), Arg::Required),
    Spec::new("issuer", Some('i'), Arg::Required),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("qr-mode", Some('Q'), Arg::Required),
    Spec::new("rate-limit", Some('r'), Arg::Required),
    Spec::new("rate-time", Some('R'), Arg::Required),
    Spec::new("no-rate-limit", Some('u'), Arg::Flag),
    Spec::new("secret", Some('s'), Arg::Required),
    Spec::new("step-size", Some('S'), Arg::Required),
    Spec::new("window-size", Some('w'), Arg::Required),
    Spec::new("minimal-window", Some('W'), Arg::Flag),
    Spec::new("emergency-codes", Some('e'), Arg::Required),
];
/// Options of which one is enough.
const GROUPS: &[(&[&str], &str)] = &[
    (&["counter-based", "time-based"], "-c and/or -t"),
    (&["disallow-reuse", "allow-reuse"], "-d and/or -D"),
    (&["window-size", "minimal-window"], "-w/-W"),
    (&["label"], "-l"),
    (&["issuer"], "-i"),
    (&["qr-mode"], "-Q"),
    (&["rate-limit"], "-r"),
    (&["rate-time"], "-R"),
    (&["secret"], "-s"),
    (&["step-size"], "-S"),
    (&["emergency-codes"], "-e"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Draw {
    Nothing,
    Ansi,
    Utf8,
}

/// What the options say.
#[derive(Default)]
struct Wanted {
    is_time: Option<bool>,
    once: Option<bool>,
    window: Option<u32>,
    is_smallest: bool,
    step: Option<u32>,
    /// Nothing for no answer yet, and then nothing for no limit.
    limit: Option<Option<(u32, u32)>>,
    spare: usize,
    is_sure: bool,
    is_checked: bool,
    is_quiet: bool,
    draw: Option<Draw>,
    file: Option<PathBuf>,
    label: Option<OsString>,
    issuer: Option<OsString>,
}
impl Wanted {
    fn read(parsed: &bu_opt::Parsed) -> Result<Self, String> {
        let has = |name: &str| parsed.options.iter().any(|option| option.name == name);
        let value = |name: &str| parsed.options.iter().find(|option| option.name == name).and_then(|option| option.value);
        for (names, shown) in GROUPS {
            if parsed.options.iter().filter(|option| names.contains(&option.name)).count() > 1 {
                return Err(format!("Duplicate {shown} option detected"));
            }
        }
        let number = |name: &str, letter: char, least: u32, most: u32| {
            let number = value(name).map(|text| text.to_str().and_then(|text| text.parse().ok()).filter(|number| (least..=most).contains(number)));
            number.map(|number| number.ok_or_else(|| format!("-{letter} requires an argument in the range {least}..{most}"))).transpose()
        };
        let (count, time) = (number("rate-limit", 'r', 1, 10)?, number("rate-time", 'R', 15, 600)?);
        let limit = match (count, time) {
            (Some(_), _) if has("no-rate-limit") => return Err("-u is mutually exclusive with -r".into()),
            (_, Some(_)) if has("no-rate-limit") => return Err("-u is mutually exclusive with -R".into()),
            (Some(count), Some(time)) => Some(Some((count, time))),
            (None, None) => has("no-rate-limit").then_some(None),
            _ => return Err("Must set -r when setting -R, and vice versa".into()),
        };
        let is_time = if has("counter-based") { Some(false) } else { has("time-based").then_some(true) };
        let once = if has("allow-reuse") { Some(false) } else { has("disallow-reuse").then_some(true) };
        if is_time == Some(false) && once.is_some() {
            return Err("Reuse of tokens is not a meaningful parameter in counter-based mode".into());
        }
        let draw = match value("qr-mode").map(|mode| mode.to_ascii_lowercase()) {
            None => None,
            Some(mode) => Some(match mode.to_str() {
                Some("none") => Draw::Nothing,
                Some("ansi") => Draw::Ansi,
                Some("utf8") => Draw::Utf8,
                _ => return Err(format!("Invalid qr-mode \"{}\"", mode.to_string_lossy())),
            }),
        };
        Ok(Self {
            is_time,
            once,
            window: number("window-size", 'w', 1, 21)?,
            is_smallest: has("minimal-window"),
            step: number("step-size", 'S', 1, 60)?,
            limit,
            spare: number("emergency-codes", 'e', 0, 10)?.unwrap_or(5) as usize,
            is_sure: has("force"),
            is_checked: has("no-confirm"),
            is_quiet: has("quiet"),
            draw,
            file: value("secret").map(PathBuf::from),
            label: value("label").map(OsStr::to_owned),
            issuer: value("issuer").map(OsStr::to_owned),
        })
    }
}

fn random(count: usize) -> Result<Secret, String> {
    let mut bytes = Secret(vec![0; count]);
    match bu_sys::random_bytes(&mut bytes.0) {
        Ok(got) if got == count => Ok(bytes),
        Ok(_) => Err("the system has no random numbers".into()),
        Err(error) => Err(format!("the system has no random numbers: {}", bu_diag::file_error(&error))),
    }
}
/// A code of eight digits that does not start with a zero, each as likely as the others.
fn spare_code() -> Result<u32, String> {
    const COUNT: u32 = 90_000_000;
    loop {
        let bytes = random(4)?;
        let number = bytes.0.iter().fold(0, |all, &byte| all << 8 | u32::from(byte));
        if number < u32::MAX - u32::MAX % COUNT {
            return Ok(10_000_000 + number % COUNT);
        }
    }
}

/// Text for a part of a link, in which only a few signs stand for themselves.
fn quoted(text: &[u8]) -> String {
    let mut out = String::new();
    for &byte in text {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'@' | b':' => out.push(byte.into()),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn say(text: &str) -> Result<(), String> {
    let mut out = io::stdout().lock();
    let written = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    written.map_err(|error| format!("write error: {}", bu_diag::file_error(&error)))
}
/// A line of the user, or an error at the end of the input.
fn line() -> Result<String, String> {
    let mut line = Secret(Vec::new());
    let read = io::Read::take(io::stdin().lock(), 4096).read_until(b'\n', &mut line.0);
    match read {
        Ok(0) => {
            say("\n")?;
            Err("there is no answer, and so nothing is written".into())
        }
        Ok(_) => Ok(String::from_utf8_lossy(line.0.trim_ascii()).into_owned()),
        Err(error) => Err(bu_diag::file_error(&error).to_string()),
    }
}
fn is_yes(question: &str) -> Result<bool, String> {
    loop {
        say(&format!("{question} (y/n) "))?;
        match line()?.bytes().next() {
            Some(b'y' | b'Y') => return Ok(true),
            Some(b'n' | b'N') => return Ok(false),
            _ => {}
        }
    }
}

fn is_utf8() -> bool {
    let set = ["LC_ALL", "LC_CTYPE", "LANG"].iter().filter_map(std::env::var_os).find(|value| !value.is_empty());
    set.is_some_and(|value| {
        let value = value.to_string_lossy().to_ascii_lowercase();
        value.contains("utf-8") || value.contains("utf8")
    })
}

fn run(args: &[OsString]) -> Result<(), String> {
    let parsed = bu_opt::getopt_long(SPECS, args)?;
    let has = |name: &str| parsed.options.iter().any(|option| option.name == name);
    if has("help") {
        return say(HELP);
    }
    if has("version") {
        return say(&format!("{NAME} (Wonderland) {}\n", env!("CARGO_PKG_VERSION")));
    }
    if let Some(extra) = parsed.operands.first() {
        return Err(format!("extra operand '{}'", extra.to_string_lossy()));
    }
    let mut own = Wanted::read(&parsed)?;
    let file = match own.file.take() {
        Some(file) => file,
        None => match std::env::var_os("HOME").filter(|home| !home.is_empty()) {
            Some(home) => PathBuf::from(home).join(".google_authenticator"),
            None => return Err("Cannot determine home directory".into()),
        },
    };
    let is_time = match own.is_time {
        Some(is_time) => is_time,
        None => is_yes("Should the codes change with the time? A no means codes that are counted.")?,
    };

    // As many bits as the hash has, which is what RFC 4226 advises.
    let key = random(20)?;
    let letters = to_letters(&key.0);
    let shown = String::from_utf8_lossy(&letters.0);
    let host = bu_sys::system_fields().map(|fields| fields[1].clone()).unwrap_or_default();
    let label = own.label.take().map_or_else(|| {
        let uid = bu_sys::user_ids().0;
        let user = database::user_by_id(uid).map_or_else(|| uid.to_string().into_bytes(), |user| user.name);
        [&user[..], b"@", host.as_bytes()].concat()
    }, |label| label.as_bytes().to_vec());
    let issuer = own.issuer.take().unwrap_or(host);
    let mut link = Secret(format!("otpauth://{}/{}?secret={shown}", if is_time { "totp" } else { "hotp" }, quoted(&label)).into_bytes());
    if !issuer.is_empty() {
        link.0.extend(format!("&issuer={}", quoted(issuer.as_bytes())).bytes());
    }
    if !is_time {
        link.0.extend(b"&counter=1");
    } else if let Some(step) = own.step.filter(|step| *step != 30) {
        link.0.extend(format!("&period={step}").bytes());
    }
    if !own.is_quiet {
        let is_terminal = io::stdout().is_terminal();
        let draw = own.draw.unwrap_or(match (is_terminal, is_utf8()) {
            (false, _) => Draw::Nothing,
            (_, true) => Draw::Utf8,
            _ => Draw::Ansi,
        });
        if draw != Draw::Nothing {
            match qr::Picture::new(&link.0) {
                Some(picture) => say(&picture.draw(draw == Draw::Utf8))?,
                None => bu_sys::eprintln!("{NAME}: the names are too long for a picture"),
            }
        }
        say(&format!("The link for the app, which nobody else must see:\n  {}\n", String::from_utf8_lossy(&link.0)))?;
        say(&format!("Your new secret key is: {shown}\n"))?;
        let step = own.step.unwrap_or(30);
        let code = || hotp(&key.0, if is_time { bu_utmp::now().max(0) as u64 / u64::from(step) } else { 1 }, 6);
        if own.is_checked || !is_time {
            say(&format!("Your verification code for code 1 is {}\n", code()))?;
        } else {
            // The clock of the phone can be a step away.
            loop {
                say("Enter code from app (-1 to skip): ")?;
                let typed = line()?;
                if typed == "-1" {
                    say("Code confirmation skipped\n")?;
                    break;
                }
                let now = bu_utmp::now().max(0) as u64 / u64::from(step);
                if (now.saturating_sub(1)..=now + 1).any(|step| hotp(&key.0, step, 6) == typed) {
                    say("Code confirmed\n")?;
                    break;
                }
                say(&format!("That is not the code, which is {} now. If the phone has another one, look at its clock.\n", code()))?;
            }
        }
    }
    let mut spare = Vec::new();
    while spare.len() < own.spare {
        let code = spare_code()?;
        if !spare.contains(&code) {
            spare.push(code);
        }
    }
    if !own.is_quiet {
        say("Your emergency scratch codes are:\n")?;
        for code in &spare {
            say(&format!("  {code}\n"))?;
        }
    }

    let old = if file.exists() { ", in the place of the old ones" } else { "" };
    if !own.is_sure && !is_yes(&format!("\nWrite them to {}{old}?", file.display()))? {
        return Ok(());
    }
    let once = is_time && match own.once {
        Some(once) => once,
        None => is_yes("\nShould the file say that a code is good only once? Here it is good only once in any\ncase, but the module of another system would go by the file.")?,
    };
    let window = match (own.window, own.is_smallest) {
        (Some(window), _) => Some(window),
        // With time, the codes before and after the one of now are as few as can be.
        (None, true) => Some(if is_time { 3 } else { 1 }),
        (None, false) => {
            let question = if is_time {
                "\nThe code before the one of now and the code after it are good too, for a clock that is\nhalf a minute wrong. Should it be 8 of each, for one that is four minutes wrong?"
            } else {
                "\nThe next 3 codes are good, for some that were shown and not used. Should it be 17?"
            };
            is_yes(question)?.then_some(17)
        }
    };
    let limit = match own.limit {
        Some(limit) => limit,
        None => is_yes("\nShould no more than 3 logins in 30 seconds be possible, so that nobody can try many codes?")?.then_some((3, 30)),
    };

    let mut text = Secret(Vec::with_capacity(512));
    text.0.extend(&letters.0);
    text.0.push(b'\n');
    let mut option = |line: String| text.0.extend(format!("\" {line}\n").bytes());
    if let Some((count, time)) = limit {
        option(format!("RATE_LIMIT {count} {time}"));
    }
    if let Some(window) = window {
        option(format!("WINDOW_SIZE {window}"));
    }
    if let Some(step) = own.step.filter(|_| is_time) {
        option(format!("STEP_SIZE {step}"));
    }
    if once {
        option("DISALLOW_REUSE".into());
    }
    option(if is_time { "TOTP_AUTH" } else { "HOTP_COUNTER 1" }.into());
    for code in &spare {
        text.0.extend(format!("{code}\n").bytes());
    }
    let owner = (bu_sys::user_ids().1, bu_sys::effective_gid());
    replace(&file, &text.0, 0o400, owner).map_err(|error| format!("cannot write {}: {}", file.display(), bu_diag::file_error(&error)))
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<OsString> = argv.skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            bu_sys::eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_lists_every_option() {
        assert!(bu_opt::unlisted(SPECS, HELP).is_empty());
    }
    #[test]
    fn spare_codes_have_eight_digits() {
        for _ in 0..1000 {
            assert!((10_000_000..100_000_000).contains(&spare_code().unwrap()));
        }
    }
}
