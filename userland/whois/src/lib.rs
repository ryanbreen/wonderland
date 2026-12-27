//! Ask the directory services of registries (RFC 3912).
#![forbid(unsafe_code)]
mod answer;
mod servers;
#[rustfmt::skip]
mod tables;
#[cfg(test)]
mod tests;

use bu_opt::{Arg::*, Spec};
use bu_regex::{Options as Syntax, Regex};
use servers::{Choice, Refers, IANA};
use std::{
    env,
    ffi::OsString,
    io::{self, BufReader, IsTerminal, Read, Write},
    net::TcpStream,
    os::unix::ffi::{OsStrExt, OsStringExt},
    process::ExitCode,
    time::{Duration, Instant},
};

const HELP: &str = "\
Usage: whois [OPTION]... OBJECT...
Ask the registry of a domain, an address, a network number, or a handle about it.

  -h, --host HOST[:PORT]  ask this server
  -p, --port PORT         connect to this port or service (default 43)
  -I                      start at whois.iana.org, and go where it points
  -H                      leave out legal notices
      --verbose           name each server, and show the question it gets
      --no-recursion      do not go on to the server that an answer names
      --help              show this help
      --version           show the version

For whois.ripe.net, which these options choose, and for servers like it:
  -l, -L                  the next larger network, or every larger one
  -m, -M                  the next smaller networks, or every smaller one
  -x                      only an exact match
  -c                      the smallest match that names an incident team
  -b                      only the range and the address for abuse
  -B                      all attributes, with email addresses
  -d                      also the domains for looking up names backwards
  -G                      do not group what belongs together
  -K                      only the primary keys
  -r                      do not look up contacts
  -R                      the domain here, even if it points elsewhere
  -a                      also search every mirrored database
  -s SOURCE[,SOURCE]...   search these databases
  -i ATTR[,ATTR]...       objects in which these attributes have the value
  -T TYPE[,TYPE]...       only objects of these types
  -g SOURCE:FIRST-LAST    the changes of a database between two serial numbers
  -t TYPE, -v TYPE        a short, or a long, template of objects of a type
  -q version|sources|types  what the server says of itself
";

/// The options for the RIPE Database. The second list takes an argument.
const FLAGS: [&str; 14] = [
    "a", "b", "B", "c", "d", "G", "K", "l", "L", "m", "M", "r", "R", "x",
];
const VALUES: [&str; 7] = ["g", "i", "q", "s", "t", "T", "v"];

/// How long one server may take, from the connection to the end of its answer.
const PATIENCE: Duration = Duration::from_secs(60);

/// An answer that has to end in time. A limit on each read alone would let a
/// server that sends a little at a time go on for as long as it likes.
struct Limited(TcpStream, Instant);
impl Read for Limited {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.set_read_timeout(Some(left(self.1)?))?;
        self.0.read(out)
    }
}
fn left(end: Instant) -> io::Result<Duration> {
    match end.saturating_duration_since(Instant::now()) {
        Duration::ZERO => Err(io::ErrorKind::TimedOut.into()),
        left => Ok(left),
    }
}

#[derive(Default)]
struct Settings {
    host: Option<String>,
    port: Option<String>,
    iana: bool,
    hide: bool,
    verbose: bool,
    stay: bool,
    flags: Vec<String>,
    /// A question that needs no object.
    alone: bool,
}

/// Why the program ends early: a message, and the exit status.
enum Stop {
    Say(String, u8),
    Output(io::Error),
}
impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Output(error)
    }
}
type Outcome<T> = Result<T, Stop>;
fn say<T>(text: impl Into<String>, status: u8) -> Outcome<T> {
    Err(Stop::Say(text.into(), status))
}

enum Request {
    Help,
    Version,
    Ask(Settings, Vec<Vec<u8>>),
}

fn parse(args: &[OsString]) -> Result<Request, OsString> {
    let mut specs = vec![
        Spec::new("host", Some('h'), Required),
        Spec::new("port", Some('p'), Required),
        Spec::short_only("iana", 'I'),
        Spec::short_only("hide", 'H'),
        Spec::new("verbose", None, Flag),
        Spec::new("no-recursion", None, Flag),
        Spec::new("help", None, Flag),
        Spec::new("version", None, Flag),
    ];
    let letter = |name: &str| name.chars().next();
    specs.extend(
        FLAGS
            .iter()
            .filter_map(|name| Some(Spec::short_only(name, letter(name)?))),
    );
    specs.extend(
        VALUES
            .iter()
            .filter_map(|name| Some(Spec::short_value(name, letter(name)?))),
    );
    let parsed = bu_opt::getopt_native(&specs, args)?;
    let mut settings = Settings::default();
    for option in parsed.options {
        let value = option
            .value
            .map(|value| value.to_string_lossy().into_owned());
        match (option.name, value) {
            ("help", _) => return Ok(Request::Help),
            ("version", _) => return Ok(Request::Version),
            ("host", value) => settings.host = value,
            ("port", value) => settings.port = value,
            ("iana", _) => settings.iana = true,
            ("hide", _) => settings.hide = true,
            ("verbose", _) => settings.verbose = true,
            ("no-recursion", _) => settings.stay = true,
            (name, None) => settings.flags.push(format!("-{name}")),
            (name, Some(value)) => {
                settings.alone |= matches!(name, "q" | "t" | "v");
                settings.flags.push(format!("-{name} {value}"));
            }
        }
    }
    let operands = parsed.operands.iter().map(|word| word.as_bytes().to_vec());
    Ok(Request::Ask(settings, operands.collect()))
}

/// The object: its words, the last one in small letters and as DNS spells it,
/// without spaces around it and dots at its end.
fn object(words: &[Vec<u8>], utf8: bool) -> String {
    let all = words.join(&b' ');
    let all = all.trim_ascii_start();
    let end = all.iter().rposition(|b| !matches!(b, b'.' | b' '));
    let all = &all[..end.map_or(0, |at| at + 1)];
    let start = all.iter().rposition(|b| *b == b' ').map_or(0, |at| at + 1);
    let (before, last) = all.split_at(start);
    let spelled = if utf8 {
        bu_http::idn::ascii(last)
    } else {
        None
    };
    let last = spelled
        .unwrap_or_else(|| last.to_vec())
        .to_ascii_lowercase();
    String::from_utf8_lossy(&[before, &last].concat()).into_owned()
}

/// The server that /etc/whois.conf names for the object.
fn configured(text: &[u8], object: &str) -> Outcome<Option<String>> {
    for line in String::from_utf8_lossy(text).lines() {
        let mut words = line.split_ascii_whitespace();
        let Some(pattern) = words.next().filter(|word| !word.starts_with('#')) else {
            continue;
        };
        let (Some(server), None) = (words.next(), words.next()) else {
            return say(format!("Cannot parse this line: {line}"), 2);
        };
        let syntax = Syntax {
            icase: true,
            ..Default::default()
        };
        let found = Regex::new(pattern, syntax).and_then(|regex| regex.is_match(object));
        match found {
            Ok(true) => return Ok(Some(server.into())),
            Ok(false) => {}
            Err(error) => {
                let reason = error.regcomp(pattern.as_bytes());
                return say(
                    format!("Invalid regular expression '{pattern}': {reason}"),
                    2,
                );
            }
        }
    }
    Ok(None)
}

/// HOST, HOST:PORT, or [ADDRESS]:PORT.
fn split(server: &str) -> (&str, Option<&str>) {
    if let Some((address, rest)) = server.strip_prefix('[').and_then(|s| s.split_once(']')) {
        return (address, rest.strip_prefix(':'));
    }
    match server.split_once(':') {
        Some((host, port)) if !port.contains(':') => (host, Some(port)),
        _ => (server, None),
    }
}

/// One run of the program.
struct Session<'a> {
    settings: &'a Settings,
    object: String,
    utf8: bool,
    japanese: bool,
    /// Whether the answers go to a terminal.
    terminal: bool,
    out: &'a mut dyn Write,
}
impl Session<'_> {
    /// Ask a server, with the port in its name or else the one of the options.
    /// Returns the other server that the answer names. The failure of a host
    /// without an address is `None`.
    fn ask(&mut self, server: &str, how: How) -> Outcome<Option<Option<String>>> {
        // With a port of its own, the option leaves no place for one in the name.
        let given = self.settings.port.as_deref();
        let (host, port) = match how {
            How::Named if given.is_some() => (server, given),
            _ => {
                let (host, port) = split(server);
                // IANA is asked at its own port, and the option is for the next one.
                let mine = match how {
                    How::Start | How::Top(_) => false,
                    How::Referred => self.settings.iana,
                    _ => true,
                };
                (host, port.or(given.filter(|_| mine)))
            }
        };
        let host = host.to_ascii_lowercase();
        let chosen = matches!(how, How::Chosen | How::Guessed);
        let (question, refers) = match how {
            How::Top(domain) => (domain.to_string(), Refers::Top),
            How::Start => (self.object.to_string(), Refers::Iana),
            _ => {
                let flags = &self.settings.flags;
                if !flags.is_empty() && !servers::takes_flags(&host) {
                    writeln!(
                        self.out,
                        "Warning: RIPE flags used with a traditional server."
                    )?;
                }
                let question = servers::question(&host, &self.object, flags, chosen, self.japanese);
                // An answer names another server, and that one's names no third.
                let refers = match how {
                    How::Referred => Refers::No,
                    _ => servers::refers(&host, &self.object, chosen),
                };
                (question, refers)
            }
        };
        // The question is shown before a failure, but no server that there is not.
        let number = port.map_or(Ok(43), |port| bu_inet::service(port.as_bytes(), b"tcp"));
        let addresses = number.map(|number| bu_inet::endpoints(host.as_bytes(), number));
        if matches!(addresses, Ok(Err(_))) && how == How::Guessed {
            return Ok(None);
        }
        if self.settings.verbose {
            match how {
                How::Top(domain) => {
                    writeln!(self.out, "Asking {server} for the server of .{domain}.")?;
                }
                _ => {
                    writeln!(self.out, "Using server {host}.")?;
                    if !matches!(refers, Refers::Registrar | Refers::Iana) {
                        writeln!(self.out, "Query string: \"{question}\"\n")?;
                    }
                }
            }
        }
        self.out.flush()?;
        let reason = match addresses {
            Ok(Ok(addresses)) => Ok(addresses),
            Ok(Err(error)) => Err(unresolved(&error)),
            Err(_) => Err("Servname not supported for ai_socktype"),
        };
        let addresses =
            reason.or_else(|reason| say(format!("getaddrinfo({host}): {reason}"), 2))?;
        let end = Instant::now() + PATIENCE;
        let connected = bu_inet::try_addresses(&addresses, |address| {
            bu_inet::connect(address, Some(left(end)?))
        });
        let failed = |call: &str, error: io::Error| {
            let timeout = matches!(
                error.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            );
            let text = match timeout {
                true => "Timeout.".into(),
                false => format!("{call}: {}", bu_diag::file_error(&error)),
            };
            Stop::Say(text, 2)
        };
        let mut stream = connected.map_err(|error| failed("connect", error))?;
        let line = [question.as_bytes(), b"\r\n"].concat();
        stream
            .write_all(&line)
            .map_err(|error| failed("write", error))?;
        let shown = answer::Shown {
            hide: self.settings.hide,
            utf8: self.utf8,
            japanese: matches!(&*host, "whois.nic.ad.jp" | "whois.jprs.jp"),
            terminal: self.terminal,
        };
        let mut nowhere = io::sink();
        let out = match how {
            How::Top(_) => &mut nowhere,
            _ => &mut *self.out,
        };
        let answer = BufReader::new(Limited(stream, end));
        let found = answer::copy(answer, &shown, refers, out)?;
        self.out.flush()?;
        found.map(Some).map_err(|error| failed("read", error))
    }

    /// Ask the server for the object, and the next one that its answer names.
    fn follow(&mut self, server: &str, how: How) -> Outcome<Option<u8>> {
        let Some(found) = self.ask(server, how)? else {
            return Ok(None);
        };
        let (host, _) = split(server);
        let refers = match how {
            How::Start => Refers::Iana,
            _ => servers::refers(host, &self.object, how != How::Named),
        };
        // An answer without a registrar is that of a name that is free. A registry can
        // name itself, and has said all.
        if refers == Refers::Registrar && found.is_none() {
            return Ok(Some(1));
        }
        if self.settings.stay && how != How::Start {
            return Ok(Some(0));
        }
        let next = found.filter(|next| !split(next).0.eq_ignore_ascii_case(host));
        match (refers, next) {
            (Refers::Iana, None) => return Ok(Some(1)),
            (_, None) => return Ok(Some(0)),
            // An empty name is that of a registrar without a server.
            (_, Some(next)) if next.is_empty() => return Ok(Some(0)),
            (_, Some(next)) => {
                if matches!(refers, Refers::Registry | Refers::Perhaps) {
                    writeln!(self.out, "\n\nFound a referral to {next}.\n")?;
                }
                self.ask(&next, How::Referred)?;
            }
        }
        Ok(Some(0))
    }

    /// Ask IANA which server a top-level domain has, and then that one. Some registries
    /// have a server that IANA does not name, by the usual rule, `guess`.
    fn under(&mut self, top: &str, guess: Option<&str>) -> Outcome<u8> {
        if let Some(server) = self.ask(IANA, How::Top(top))?.flatten() {
            return Ok(self.follow(&server, How::Chosen)?.unwrap_or(0));
        }
        let status = guess.map(|server| self.follow(server, How::Guessed));
        match status.transpose()?.flatten() {
            Some(status) => Ok(status),
            None => say("This TLD has no whois server.", 1),
        }
    }

    fn run(&mut self) -> Outcome<u8> {
        if let Some(server) = &self.settings.host {
            return Ok(self.follow(server, How::Named)?.unwrap_or(0));
        }
        if self.settings.iana {
            return Ok(self.follow(IANA, How::Start)?.unwrap_or(0));
        }
        if !self.settings.flags.is_empty() {
            let server = servers::Registry::Ripe.host();
            return Ok(self.follow(server, How::Chosen)?.unwrap_or(0));
        }
        if let Ok(text) = bu_inet::config("/etc/whois.conf") {
            if let Some(server) = configured(&text, &self.object)? {
                return Ok(self.follow(&server, How::Named)?.unwrap_or(0));
            }
        }
        let usual = env::var("WHOIS_SERVER").ok().filter(|s| !s.is_empty());
        let mut choice = servers::choose(&self.object, usual.as_deref());
        if let Choice::Inside(kind, address) = choice {
            writeln!(
                self.out,
                "\nQuerying for the IPv4 endpoint {address} of a {kind} IPv6 address.\n"
            )?;
            self.object = address.to_string();
            choice = servers::choose(&self.object, None);
        }
        self.go(choice, usual.as_deref())
    }

    fn go(&mut self, choice: Choice, usual: Option<&str>) -> Outcome<u8> {
        match choice {
            Choice::Ask(server) => {
                let how = match usual == Some(&*server) {
                    true => How::Named,
                    false => How::Chosen,
                };
                Ok(self.follow(&server, how)?.unwrap_or(0))
            }
            Choice::Usual(server, top) => match self.follow(&server, How::Guessed)? {
                Some(status) => Ok(status),
                None => self.under(&top, None),
            },
            Choice::Under(top) => self.under(&top, Some(&format!("whois.nic.{top}"))),
            Choice::Unassigned | Choice::Inside(..) => {
                say("No registry has this AS number or IP network.", 1)
            }
            Choice::Unknown => say("No whois server is known for this kind of object.", 1),
        }
    }
}

/// Where the name of a server comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How<'a> {
    /// The user, the configuration file, or the environment.
    Named,
    /// Our tables, or IANA.
    Chosen,
    /// The usual name for the server of a top-level domain, which may not exist.
    Guessed,
    /// The answer of another server.
    Referred,
    /// The first question of -I.
    Start,
    /// Which server knows this top-level domain?
    Top(&'a str),
}

/// What getaddrinfo(3) says.
fn unresolved(error: &io::Error) -> &'static str {
    let text = error.to_string();
    if text.contains("Temporary failure") || text.contains("Try again") {
        "Temporary failure in name resolution"
    } else {
        "Name or service not known"
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diagnostics = bu_diag::Diagnostics("whois");
    // Options that the environment gives come first.
    let mut args: Vec<OsString> = env::var_os("WHOIS_OPTIONS")
        .unwrap_or_default()
        .as_bytes()
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty())
        .map(|word| OsString::from_vec(word.to_vec()))
        .collect();
    args.extend(argv.skip(1));
    let (mut settings, words) = match parse(&args) {
        Ok(Request::Help) => return diagnostics.help(HELP, 0),
        Ok(Request::Version) => return diagnostics.version(env!("CARGO_PKG_VERSION"), 0),
        Ok(Request::Ask(settings, words)) if !words.is_empty() || settings.alone => {
            (settings, words)
        }
        Ok(_) => return diagnostics.usage("missing object", 1),
        Err(reason) => {
            let _ = diagnostics.usage_os(&reason, 1);
            return ExitCode::FAILURE;
        }
    };
    settings.hide |= env::var_os("WHOIS_HIDE").is_some();
    let utf8 = bu_bytes::Charset::of_locale() == bu_bytes::Charset::Utf8;
    let object = object(&words, utf8);
    let spoken = ["LC_MESSAGES", "LANG"].into_iter().filter_map(env::var_os);
    let spoken = spoken.into_iter().find(|name| !name.is_empty());
    // A second line would be a second question.
    let split = |text: &String| text.contains(['\n', '\r']);
    if split(&object) || settings.flags.iter().any(split) {
        return diagnostics.error("a question is one line", 1);
    }
    let mut status = 0;
    let mut stop = None;
    let written = bu_diag::stdout(|out| {
        let mut session = Session {
            settings: &settings,
            object,
            utf8,
            japanese: spoken.is_some_and(|name| name.as_bytes().starts_with(b"ja")),
            terminal: io::stdout().is_terminal(),
            out,
        };
        match session.run() {
            Ok(code) => status = code,
            Err(Stop::Output(error)) => return Err(error),
            // That nobody can be asked is an answer. What fails is an error.
            Err(Stop::Say(text, 1)) => {
                status = 1;
                writeln!(session.out, "{text}")?;
            }
            Err(Stop::Say(text, code)) => stop = Some((text, code)),
        }
        Ok(())
    });
    if let Err(error) = written {
        return diagnostics.error(bu_diag::write_error(&error), 1);
    }
    if let Some((text, code)) = stop {
        bu_sys::eprintln!("{text}");
        status = code;
    }
    status.into()
}
