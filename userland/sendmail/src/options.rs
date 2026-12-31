//! The command line, as sendmail(8) describes it.
use crate::{message::addresses, queue, rules::Rules, said, usage};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
    time::Duration,
};

const HELP: &str = "Usage: sendmail [OPTION]... [RECIPIENT]...
       sendmail -q[TIME] [-qI ID] [-qR PART] [-qS PART]
       mailq
       newaliases
       smtpd
Send standard input as mail: to this host's mail server or another relay, or to
the mailboxes of this host. SMTPHOST and SMTPPORT name the relay (port 25 here),
or else /etc/mail/sendmail.cf does.
  -t             include recipients from To, Cc, and Bcc fields
  -f, -r ADDRESS  select the return address for the envelope
  -F NAME        give the sender's full name, for a message without a From field
  -i, -oi        read through EOF, even across a single-dot line
  -B TYPE        send the body as 8BITMIME (default) or cut it to 7BIT
  -bm            submit one message, as without it
  -bv            say where mail for the recipients would go
  -bp            list the messages that wait, as mailq does
  -bd, -bD       wait for mail from other hosts, in the background or not
  -bs            take mail with SMTP from standard input
  -bi            check the aliases and count them, as newaliases does
  -q[TIME]       try the waiting messages now, or every TIME in the background
  -qI, -qR, -qS  try only those with an ID, a recipient, or a sender like this;
                 with ! before the letter, only the others
  -qQ[PART]      take only the messages that a filter or -Q holds, for this reason
  -Q[REASON]     hold the messages that -q names, or without a reason let them go
  -qf            stay in the foreground
  -odb, -odi     deliver at once, as without them; -odq and -odd only queue
  -oeX           on a refusal, mail a report (m, p, or w), do so and end with
                 status 0 (e), or only set the status (q)
  -N WHEN        report never, or on success, failure, delay, or several of them
  -R full|hdrs   return the whole message with a report, or its header
  -V KEY         put a key of your own into the reports
  -n             leave the aliases out
  -h N           say that N mail servers had the message already
  -G             leave the addresses in the header as they are
  -L TAG         sign the lines in the system log with TAG
  -v             show the conversation with the relay
  -O NAME=VALUE, -oXVALUE  set AliasFile (A), DeliveryMode (d), ErrorMode (e),
                 IgnoreDots (i), MeToo (m), QueueDirectory (Q), Verbose (v),
                 or an option of the mail server, by its name alone
  --login NAME   give NAME a password for sending through the mail server
  -C FILE        read this file in place of /etc/mail/sendmail.cf
  -Ac, -Am       give the message to the mail server, or act as that server does:
                 use its queue, and send to other domains without a relay
Blind addresses are removed from the message.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Deliver,
    Verify,
    Queue,
    Aliases,
    /// Wait for clients, in the foreground or not.
    Server(bool),
    /// Talk SMTP over standard input and output.
    Talk,
    /// What the original keeps about other hosts is not kept here.
    Nothing,
}

/// What -q asks for.
#[derive(Default)]
pub struct Run {
    pub every: Option<Duration>,
    /// Stay in the foreground.
    pub here: bool,
    /// Take the messages that are held, and no others.
    pub held: bool,
    /// The letter, whether it is an exclusion, and the text to look for.
    only: Vec<(u8, bool, OsString)>,
}
impl Run {
    /// Whether it can take a message of which only the ID is known.
    pub fn may_take(&self, id: &str) -> bool {
        self.only.iter().all(|(letter, not, part)| *letter != b'I' || queue::has(id.as_bytes(), part) != *not)
    }
    pub fn takes(&self, envelope: &queue::Envelope) -> bool {
        envelope.held.is_some() == self.held && self.only.iter().all(|(letter, not, part)| {
            let found = match letter {
                b'I' => queue::has(envelope.id.as_bytes(), part),
                b'S' => queue::has(&envelope.sender, part),
                b'Q' => queue::has(envelope.held.as_deref().unwrap_or_default().as_bytes(), part),
                // Only a report is left then, and it is for the sender.
                _ if envelope.recipients.is_empty() => queue::has(&envelope.sender, part),
                _ => envelope
                    .recipients
                    .iter()
                    .any(|r| queue::has(&r.address, part)),
            };
            found != *not
        })
    }
}

pub struct Options {
    pub mode: Mode,
    /// --login: whom to give a password for mail.
    pub login: Option<String>,
    pub run: Option<Run>,
    /// -Q: why to hold the messages of the queue that -q names, or that they can go again.
    pub hold: Option<Option<String>>,
    pub extract: bool,
    pub ignore_dot: bool,
    pub seven: bool,
    pub verbose: bool,
    /// -n
    pub plain: bool,
    pub gateway: bool,
    /// -Am: act as the mail server does, and not as somebody who gives it a message.
    pub server: bool,
    /// Whether -A chose that.
    pub chosen: bool,
    /// The options of the mail server.
    pub rules: Vec<(Vec<u8>, Vec<u8>)>,
    /// Only queue the message.
    pub wait: bool,
    pub hops: usize,
    /// The letter of -oe.
    pub errors: u8,
    pub sender: Option<Vec<u8>>,
    pub name: Vec<u8>,
    pub notify: Option<String>,
    pub headers: Option<bool>,
    pub key: Vec<u8>,
    pub tag: String,
    pub queue: Option<PathBuf>,
    pub aliases: Option<PathBuf>,
    /// The configuration.
    pub settings: Option<PathBuf>,
    pub recipients: Vec<Vec<u8>>,
}

pub fn read(argv: &[OsString]) -> io::Result<Option<Options>> {
    let called = argv.first().and_then(|a| a.as_bytes().rsplit(|&b| b == b'/').next());
    let (called, mode) = match called {
        Some(b"mailq") => ("mailq", Mode::Queue),
        Some(b"newaliases") => ("newaliases", Mode::Aliases),
        Some(b"smtpd") => ("smtpd", Mode::Server(false)),
        _ => ("sendmail", Mode::Deliver),
    };
    let mut set = Options {
        mode,
        login: None,
        run: None,
        hold: None,
        extract: false,
        ignore_dot: false,
        seven: false,
        verbose: false,
        plain: false,
        gateway: false,
        server: false,
        chosen: false,
        rules: Vec::new(),
        wait: false,
        hops: 0,
        errors: b'p',
        sender: None,
        name: Vec::new(),
        notify: None,
        headers: None,
        key: Vec::new(),
        tag: "sendmail".into(),
        queue: None,
        aliases: None,
        settings: None,
        recipients: Vec::new(),
    };
    let mut args = argv.iter().skip(1);
    let mut options = true;
    while let Some(word) = args.next() {
        let bytes = word.as_bytes();
        if !options || !bytes.starts_with(b"-") {
            addresses(bytes, &mut set.recipients)?;
            continue;
        }
        match bytes {
            b"--version" => {
                let line = bu_diag::version_line(called, env!("CARGO_PKG_VERSION"));
                writeln!(bu_sys::stdout(), "{line}")?;
                return Ok(None);
            }
            b"--help" => {
                writeln!(bu_sys::stdout(), "{HELP}")?;
                return Ok(None);
            }
            b"--login" => {
                let name = args.next().and_then(|name| name.to_str());
                let name = name.ok_or_else(|| usage("--login needs a name".into()))?;
                set.login = Some(name.into());
                continue;
            }
            b"--" => {
                options = false;
                continue;
            }
            _ => {}
        }
        for (i, &flag) in bytes.iter().enumerate().skip(1) {
            let rest = &bytes[i + 1..];
            if b"ABCDFLNOPRVXbfhopr".contains(&flag) {
                let value = if rest.is_empty() {
                    let missing = || {
                        usage(format!(
                            "option requires an argument -- {}",
                            char::from(flag)
                        ))
                    };
                    args.next().ok_or_else(missing)?.as_bytes()
                } else {
                    rest
                };
                set.take(flag, value)?;
                break;
            }
            // Their values are optional, so they are never the next word.
            if matches!(flag, b'q' | b'd' | b'Q') {
                match flag {
                    b'q' => set.queue_run(rest)?,
                    b'Q' => {
                        let reason = String::from_utf8_lossy(rest).replace(char::is_control, " ");
                        set.hold = Some(Some(reason).filter(|reason| !reason.is_empty()));
                    }
                    _ => return Err(unsupported(flag, rest)),
                }
                break;
            }
            match flag {
                b't' => set.extract = true,
                b'i' => set.ignore_dot = true,
                b'v' => set.verbose = true,
                b'n' => set.plain = true,
                b'G' => set.gateway = true,
                b'm' => {}
                b's' | b'U' | b'M' | b'c' | b'T' | b'e' => return Err(unsupported(flag, b"")),
                _ => return Err(usage(format!("illegal option -- {}", char::from(flag)))),
            }
        }
    }
    Ok(Some(set))
}

fn unsupported(flag: u8, value: &[u8]) -> io::Error {
    let value = String::from_utf8_lossy(value);
    usage(format!(
        "option -{}{} is not supported",
        char::from(flag),
        value.escape_debug()
    ))
}

/// The seconds of a time such as 1h30m, where a number alone counts `unit` seconds. The error is
/// the letter that is no unit.
fn time(text: &[u8], unit: u64) -> Result<u64, u8> {
    let mut total = 0u64;
    let mut number: Option<u64> = None;
    for &b in text {
        if b.is_ascii_digit() {
            let next = number.unwrap_or(0).saturating_mul(10);
            number = Some(next.saturating_add(u64::from(b - b'0')));
            continue;
        }
        let letter = match b {
            b's' => 1,
            b'm' => 60,
            b'h' => 3600,
            b'd' => 86400,
            b'w' => 604_800,
            _ => 0,
        };
        let count = number.take().filter(|_| letter > 0).ok_or(b)?;
        total = total.saturating_add(count.saturating_mul(letter));
    }
    Ok(total.saturating_add(number.unwrap_or(0).saturating_mul(unit)))
}

/// The value of an option that is a time.
pub fn seconds(text: &[u8], unit: u64) -> Option<i64> {
    let known = time(text, unit).ok().filter(|_| !text.is_empty())?;
    Some(known.min(366 * 86400).cast_signed())
}

/// The time between two runs of the queue. A number alone counts minutes.
fn interval(text: &[u8]) -> io::Result<Duration> {
    let total = time(text, 60).map_err(|b| {
        said(format!("Invalid time unit \x60{}'", b.escape_ascii()), 64)
    })?;
    if total == 0 {
        return Err(said("The time between two queue runs must not be zero", 64));
    }
    Ok(Duration::from_secs(total.min(366 * 86400)))
}

impl Options {
    fn queue_run(&mut self, value: &[u8]) -> io::Result<()> {
        let run = self.run.get_or_insert_default();
        let (not, chosen) = match value.strip_prefix(b"!") {
            Some(rest) => (true, rest),
            None => (false, value),
        };
        match chosen {
            b"" if !not => {}
            b"f" if !not => run.here = true,
            [letter @ (b'I' | b'R' | b'S'), part @ ..] => {
                run.only
                    .push((*letter, not, OsStr::from_bytes(part).to_owned()));
            }
            // One process that runs the queue again and again is all that there is here.
            [b'p'] if !not => run.every = Some(Duration::from_secs(1)),
            [b'p', time @ ..] if !not => run.every = Some(interval(time)?),
            [b'Q', part @ ..] => {
                run.held = true;
                if !part.is_empty() {
                    run.only.push((b'Q', not, OsStr::from_bytes(part).to_owned()));
                }
            }
            [b'G', ..] => return Err(unsupported(b'q', value)),
            time => run.every = Some(interval(time)?),
        }
        Ok(())
    }

    fn take(&mut self, flag: u8, value: &[u8]) -> io::Result<()> {
        let text = || String::from_utf8_lossy(value).into_owned();
        match (flag, value) {
            (b'A', b"c" | b"m") => (self.server, self.chosen) = (value == b"m", true),
            (b'C', _) => self.settings = Some(OsStr::from_bytes(value).into()),
            (b'F', _) => self.name = value.to_vec(),
            (b'f' | b'r', _) => self.sender = Some(value.to_vec()),
            (b'B', kind) if kind.eq_ignore_ascii_case(b"8BITMIME") => self.seven = false,
            (b'B', kind) if kind.eq_ignore_ascii_case(b"7BIT") => self.seven = true,
            (b'B', _) => return Err(usage(format!("Illegal body type {}", text()))),
            (b'L', _) => self.tag = text().replace(char::is_control, "?"),
            (b'N', _) => self.notify = Some(notify(value)?),
            (b'R', kind) => {
                self.headers = match kind.to_ascii_lowercase().as_slice() {
                    b"full" => Some(false),
                    b"hdrs" => Some(true),
                    _ => return Err(said("Invalid -R value", 64)),
                }
            }
            (b'V', key) if xtext(key) => self.key = key.to_vec(),
            (b'V', _) => return Err(said("Invalid syntax in -V flag", 64)),
            (b'h', _) => {
                let hops = text().parse();
                self.hops = hops.map_err(|_| said(format!("Bad hop count ({})", text()), 64))?;
            }
            (b'b', b"m") => self.mode = Mode::Deliver,
            (b'b', b"v") => self.mode = Mode::Verify,
            (b'b', b"p") => self.mode = Mode::Queue,
            (b'b', b"i") => self.mode = Mode::Aliases,
            (b'b', b"d") => self.mode = Mode::Server(false),
            (b'b', b"D") => self.mode = Mode::Server(true),
            (b'b', b"s") => self.mode = Mode::Talk,
            (b'b', b"h" | b"H") => self.mode = Mode::Nothing,
            (b'b', [b'a' | b'P' | b't', ..]) => {
                return Err(unsupported(flag, value));
            }
            (b'b', _) => {
                let mode = text().chars().next().unwrap_or(' ');
                let what = format!("Invalid operation mode {}", mode.escape_debug());
                return Err(said(what, 64));
            }
            (b'o', [letter, value @ ..]) => self.set(*letter, value)?,
            (b'O', _) => {
                let (name, value) =
                    value.split_at(value.iter().position(|&b| b == b'=').unwrap_or(value.len()));
                let own = value.get(1..).unwrap_or_default().trim_ascii();
                match Rules::default().set(name.trim_ascii(), own) {
                    Ok(true) => {
                        self.rules.push((name.trim_ascii().to_vec(), own.to_vec()));
                        return Ok(());
                    }
                    Ok(false) => {}
                    Err(why) => return Err(said(why, 78)),
                }
                let letter = match name.trim_ascii().to_ascii_lowercase().as_slice() {
                    b"aliasfile" => b'A',
                    b"deliverymode" => b'd',
                    b"errormode" => b'e',
                    b"ignoredots" => b'i',
                    b"metoo" => b'm',
                    b"queuedirectory" => b'Q',
                    b"verbose" => b'v',
                    _ => return Err(unsupported(flag, name)),
                };
                self.set(letter, own)?;
            }
            _ => return Err(unsupported(flag, value)),
        }
        Ok(())
    }

    /// An option of the configuration, by its letter.
    fn set(&mut self, letter: u8, value: &[u8]) -> io::Result<()> {
        // A switch without a value is on.
        let on = || match value.first() {
            None | Some(b't' | b'T' | b'y' | b'Y') => Ok(true),
            Some(b'f' | b'F' | b'n' | b'N') => Ok(false),
            _ => Err(unsupported(b'o', &[&[letter], value].concat())),
        };
        let path = || Some(PathBuf::from(OsString::from_vec(value.to_vec())));
        match (letter, value) {
            (b'i', _) => self.ignore_dot = on()?,
            (b'v', _) => self.verbose = on()?,
            // The sender is never taken out of an alias that names the sender.
            (b'm', _) if on()? => {}
            (b'd', b"" | [b'b' | b'i', ..]) => self.wait = false,
            (b'd', [b'q' | b'd', ..]) => self.wait = true,
            (b'd', [mode, ..]) => {
                let mode = mode.escape_ascii();
                return Err(said(format!("Unknown delivery mode {mode}"), 64));
            }
            (b'e', [how @ (b'e' | b'm' | b'p' | b'q' | b'w'), ..]) => self.errors = *how,
            (b'A', [_, ..]) => self.aliases = path(),
            (b'Q', [_, ..]) => self.queue = path(),
            _ => return Err(unsupported(b'o', &[&[letter], value].concat())),
        }
        Ok(())
    }
}

/// The words of -N in the form that RFC 3461 gives them.
pub fn notify(value: &[u8]) -> io::Result<String> {
    let mut words = Vec::new();
    for word in value.split(|&b| b == b',') {
        words.push(match word.trim_ascii().to_ascii_lowercase().as_slice() {
            b"never" => "NEVER",
            b"success" => "SUCCESS",
            b"failure" => "FAILURE",
            b"delay" => "DELAY",
            _ => return Err(said("Invalid -N argument", 64)),
        });
    }
    if words.len() > 1 && words.contains(&"NEVER") {
        return Err(said("Invalid -N argument", 64));
    }
    Ok(words.join(","))
}

/// The value of ORCPT: a type, a semicolon, and the address (RFC 3461, section 4.2).
pub fn original(value: &[u8]) -> bool {
    let end = value.iter().position(|&b| b == b';').unwrap_or(0);
    let atom = |b: &u8| b.is_ascii_alphanumeric() || *b == b'-';
    end > 0 && value.len() <= 500 && value[..end].iter().all(atom) && xtext(&value[end + 1..])
}

/// RFC 3461, section 4: printable, and a plus sign only before two hexadecimal digits.
pub fn xtext(key: &[u8]) -> bool {
    let hex = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_digit() || (b'A'..=b'F').contains(b));
    key.iter().enumerate().all(|(i, &b)| {
        b.is_ascii_graphic()
            && b != b'='
            && (b != b'+' || hex(key.get(i + 1)) && hex(key.get(i + 2)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_keys() {
        assert_eq!(interval(b"1h30m").unwrap().as_secs(), 5400);
        assert_eq!(interval(b"15").unwrap().as_secs(), 900);
        assert!(interval(b"m").is_err() && interval(b"0s").is_err() && interval(b"3x").is_err());
        assert!(xtext(b"a+2Bb") && !xtext(b"a+1") && !xtext(b"a b"));
    }
}
