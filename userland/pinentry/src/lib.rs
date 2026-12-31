//! pinentry(1): asks for a passphrase on a terminal for another program, which tells it with
//! commands what to ask and gets the answer (the manual of pinentry, "Pinentry's Assuan Protocol").
#![forbid(unsafe_code)]

mod screen;

use bu_assuan::{
    fault::{self, Fault, PINENTRY},
    talk::split,
    wire, Talk,
};
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_secret::Secret;
use bu_sys::shell::{set_limit, Limit};
use screen::{Screen, Stop};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, IsTerminal},
    os::fd::AsFd,
    process::ExitCode,
    time::Duration,
};

const TABLE: [Spec; 13] = [
    Spec::new("debug", Some('d'), Arg::Flag),
    Spec::new("display", Some('D'), Arg::Required),
    Spec::new("ttyname", Some('T'), Arg::Required),
    Spec::new("ttytype", Some('N'), Arg::Required),
    Spec::new("lc-ctype", Some('C'), Arg::Required),
    Spec::new("lc-messages", Some('M'), Arg::Required),
    Spec::new("timeout", Some('o'), Arg::Required),
    Spec::new("no-global-grab", Some('g'), Arg::Flag),
    Spec::new("parent-wid", Some('W'), Arg::Required),
    Spec::new("colors", Some('c'), Arg::Required),
    Spec::new("ttyalert", Some('a'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
/// The options that whoever asks may set, of which only the first ones have an effect here.
const OPTIONS: [&str; 26] = [
    "ttyname",
    "default-ok",
    "default-cancel",
    "default-prompt",
    "ttytype",
    "ttyalert",
    "lc-ctype",
    "lc-messages",
    "display",
    "grab",
    "no-grab",
    "parent-wid",
    "touch-file",
    "owner",
    "invisible-char",
    "formatted-passphrase",
    "formatted-passphrase-hint",
    "constraints-enforce",
    "constraints-hint-short",
    "constraints-hint-long",
    "constraints-error-title",
    "allow-external-password-cache",
    "allow-emacs-prompt",
    "default-pwmngr",
    "default-yes",
    "default-no",
];
/// These are for a window with a mouse.
const FOR_WINDOWS: [&str; 5] = [
    "default-cf-visi",
    "default-tt-visi",
    "default-tt-hide",
    "default-capshint",
    "pinentry-mode",
];

/// What was set for the next question.
#[derive(Default)]
struct Asks {
    terminal: Option<OsString>,
    time: Option<Duration>,
    title: String,
    description: String,
    prompt: String,
    error: String,
    /// The passphrase is typed twice, with this in front of the second one.
    repeat: Option<String>,
    differs: String,
    ok: String,
    not_ok: String,
    cancel: String,
    usual_ok: String,
    usual_cancel: String,
    usual_prompt: String,
}
fn fault(code: u32) -> Fault {
    Fault::new(PINENTRY, code)
}
/// A fault that ends the talk as well, because the user closed it or the asker is gone.
struct End {
    fault: Fault,
    ends: bool,
}
impl From<Fault> for End {
    fn from(fault: Fault) -> Self {
        Self { fault, ends: false }
    }
}
impl From<Stop> for End {
    fn from(own: Stop) -> Self {
        let code = match own {
            Stop::Closed => fault::FULLY_CANCELLED,
            Stop::Timeout => fault::TIMEOUT,
            Stop::Gone => fault::CANCELLED,
        };
        Self {
            fault: fault(code),
            ends: own != Stop::Timeout,
        }
    }
}
impl From<io::Error> for End {
    fn from(_: io::Error) -> Self {
        fault(fault::CANCELLED).into()
    }
}
type Result<T> = std::result::Result<T, End>;

/// Text for a terminal: only the ends of lines are left of what could move its cursor.
fn shown(raw: &[u8]) -> String {
    let mut own = Vec::new();
    wire::plain(raw, &mut own);
    let own = String::from_utf8_lossy(&own).replace("\r\n", "\n");
    let hidden = |c: &char| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    own.chars()
        .filter(|c| *c == '\n' || !c.is_control() && !hidden(c))
        .collect()
}
/// The words in front of what is typed.
fn front(own: &str) -> String {
    match own.ends_with(':') {
        true => format!("{own} "),
        false => format!("{own}: "),
    }
}
/// A line for each choice, with its letter underlined, which is no other one's: the one behind a _,
/// or else the first one of the text that is free, or one in front of the text.
fn choices(all: &[&str]) -> Vec<(char, String)> {
    let mut taken = Vec::new();
    let mut free = |own: char| {
        let own = own.to_ascii_lowercase();
        let is_free = own.is_ascii_alphanumeric() && !taken.contains(&own);
        if is_free {
            taken.push(own);
        }
        is_free
    };
    let marked = all.iter().map(|own| {
        let at = own.find('_')?;
        let is_free = own[at + 1..].starts_with(&mut free);
        is_free.then_some(at + 1)
    });
    // The letters that somebody chose come first.
    let marked: Vec<_> = marked.collect();
    let lines = all.iter().zip(marked).map(|(own, at)| {
        let at = at.or_else(|| own.find(&mut free));
        let Some(at) = at else {
            let letter = ('1'..='9').chain('a'..='z').find(|own| free(*own));
            let letter = letter.unwrap_or('0');
            return (letter, format!("  [\x1b[4m{letter}\x1b[0m] {own}\n"));
        };
        let (before, rest) = own.split_at(at);
        let before = before.strip_suffix('_').unwrap_or(before);
        let (letter, after) = rest.split_at(1);
        let line = format!("  {before}\x1b[4m{letter}\x1b[0m{after}\n");
        (rest.as_bytes()[0].to_ascii_lowercase().into(), line)
    });
    lines.collect()
}

impl Asks {
    fn open(&self) -> Result<File> {
        let none = || fault(fault::CANCELLED);
        let name = self.terminal.as_deref().ok_or_else(none)?;
        let own = File::options().read(true).write(true).open(name)?;
        match own.is_terminal() {
            true => Ok(own),
            false => Err(none().into()),
        }
    }
    /// What stands above a question.
    fn above(&self) -> String {
        let mut own = match (&self.description[..], &self.title[..]) {
            ("", "") => "pinentry".into(),
            ("", title) => title.into(),
            (own, _) => own.to_string(),
        };
        own.push('\n');
        own
    }
    fn alarm(text: &str) -> String {
        format!("\n *** \x1b[1;31m{text}\x1b[0m ***\n\n")
    }
    /// A passphrase, and whether it was typed twice.
    fn secret(&mut self, asker: &File) -> Result<(Secret, bool)> {
        let terminal = self.open()?;
        let screen = Screen::new(&terminal, asker.as_fd(), self.time)?;
        screen.show(&self.above())?;
        let error = std::mem::take(&mut self.error);
        if !error.is_empty() {
            screen.show(&Self::alarm(&error))?;
        }
        let repeat = self.repeat.take();
        let prompt = match &self.prompt[..] {
            "" => front(&self.usual_prompt),
            own => front(own),
        };
        loop {
            screen.show(&prompt)?;
            let own = screen.line()?;
            let Some(repeat) = &repeat else {
                return Ok((own, false));
            };
            screen.show(&front(repeat))?;
            let again = screen.line()?;
            if own[..] == again[..] {
                return Ok((own, true));
            }
            let text = match &self.differs[..] {
                "" => "The two are not the same",
                own => own,
            };
            screen.show(&Self::alarm(text))?;
        }
    }
    /// A yes, or the fault that stands for the other answers.
    fn confirm(&mut self, asker: &File, one_button: bool) -> Result<()> {
        let terminal = self.open()?;
        let screen = Screen::new(&terminal, asker.as_fd(), self.time)?;
        let ok = match &self.ok[..] {
            "" => &self.usual_ok,
            own => own,
        };
        let cancel = match &self.cancel[..] {
            "" => &self.usual_cancel[..],
            own => own,
        };
        let mut text = self.above();
        let error = std::mem::take(&mut self.error);
        if !error.is_empty() {
            text += &Self::alarm(&error);
        }
        let all = [
            (ok, 0),
            (cancel, fault::CANCELLED),
            (&self.not_ok[..], fault::NOT_CONFIRMED),
        ];
        let count = if one_button { 1 } else { 3 };
        let all = all.iter().take(count).filter(|own| !own.0.is_empty());
        let (texts, codes): (Vec<_>, Vec<_>) = all.copied().unzip();
        let lines = choices(&texts);
        lines.iter().for_each(|own| text += &own.1);
        screen.show(&text)?;
        if one_button {
            return Ok(screen.any_key()?);
        }
        let letters: String = lines.iter().map(|own| own.0).collect();
        match codes[screen.letter(&letters)?] {
            0 => Ok(()),
            code => Err(fault(code).into()),
        }
    }
    fn option(&mut self, rest: &[u8]) -> std::result::Result<(), Fault> {
        // The = may stand alone, and the dashes of a command line may be in front.
        let end = rest.iter().position(|b| matches!(b, b'=' | b' '));
        let (name, value) = rest.split_at(end.unwrap_or(rest.len()));
        let value = value.trim_ascii_start();
        let value = value.strip_prefix(b"=").unwrap_or(value).trim_ascii_start();
        let name = String::from_utf8_lossy(name);
        let name = name.trim_start_matches("--");
        if name.is_empty() {
            return Err(Fault::new(32, fault::SYNTAX).with("argument required"));
        }
        let text = shown(value);
        match name {
            "ttyname" => self.terminal = Some(bu_sys::os_str(value).to_owned()),
            "default-ok" => self.usual_ok = text,
            "default-cancel" => self.usual_cancel = text,
            "default-prompt" => self.usual_prompt = text,
            own if OPTIONS.contains(&own) || FOR_WINDOWS.contains(&own) => {}
            _ => return Err(fault(fault::UNKNOWN_OPTION)),
        }
        Ok(())
    }
}

/// What a command asks, in the order of the manual.
const HELP: [&str; 24] = [
    "NOP",
    "OPTION",
    "BYE",
    "RESET",
    "HELP",
    "SETDESC",
    "SETPROMPT",
    "SETKEYINFO",
    "SETREPEAT",
    "SETREPEATERROR",
    "SETREPEATOK",
    "SETERROR",
    "SETOK",
    "SETNOTOK",
    "SETCANCEL",
    "GETPIN",
    "CONFIRM",
    "MESSAGE",
    "SETQUALITYBAR",
    "SETQUALITYBAR_TT",
    "SETGENPIN",
    "SETGENPIN_TT",
    "GETINFO",
    "SETTITLE",
];

fn serve(asks: &mut Asks) -> io::Result<()> {
    // The library's own streams would keep a copy of the passphrase.
    let input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let output = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    let asker = input.try_clone()?;
    let mut talk = Talk::new(input, output, 32);
    let own = std::process::id();
    talk.ok(&format!("Pleased to meet you, process {own}"))?;
    while let Some(line) = talk.command()? {
        let (word, rest) = split(&line);
        let text = || shown(rest);
        let done: Result<()> = match &word[..] {
            "BYE" => return talk.ok("closing connection"),
            "NOP" => Ok(()),
            "RESET" => {
                *asks = Asks {
                    terminal: asks.terminal.take(),
                    time: asks.time,
                    usual_ok: std::mem::take(&mut asks.usual_ok),
                    usual_cancel: std::mem::take(&mut asks.usual_cancel),
                    usual_prompt: std::mem::take(&mut asks.usual_prompt),
                    ..Asks::default()
                };
                Ok(())
            }
            "HELP" => {
                for own in HELP {
                    talk.remark(own)?;
                }
                Ok(())
            }
            "OPTION" => asks.option(rest).map_err(End::from),
            "SETDESC" => {
                asks.description = text();
                Ok(())
            }
            "SETPROMPT" => {
                asks.prompt = text();
                Ok(())
            }
            "SETTITLE" => {
                asks.title = text();
                Ok(())
            }
            "SETERROR" => {
                asks.error = text();
                Ok(())
            }
            "SETREPEAT" => {
                asks.repeat = Some(text());
                Ok(())
            }
            "SETREPEATERROR" => {
                asks.differs = text();
                Ok(())
            }
            "SETOK" => {
                asks.ok = text();
                Ok(())
            }
            "SETNOTOK" => {
                asks.not_ok = text();
                Ok(())
            }
            "SETCANCEL" => {
                asks.cancel = text();
                Ok(())
            }
            "SETTIMEOUT" => {
                asks.time = seconds(rest);
                Ok(())
            }
            // A terminal shows none of these.
            "SETREPEATOK" | "SETKEYINFO" | "SETQUALITYBAR" | "SETQUALITYBAR_TT" | "SETGENPIN"
            | "SETGENPIN_TT" => Ok(()),
            "GETPIN" => match asks.secret(&asker) {
                Ok((own, twice)) => {
                    if twice {
                        talk.status("PIN_REPEATED", "")?;
                    }
                    talk.data(&own)?;
                    Ok(())
                }
                Err(e) => Err(e),
            },
            "CONFIRM" | "MESSAGE" => asks.confirm(
                &asker,
                word == "MESSAGE" || rest.starts_with(b"--one-button"),
            ),
            "GETINFO" => match rest {
                b"version" => talk.data(env!("CARGO_PKG_VERSION").as_bytes()).map(Ok)?,
                b"pid" => talk.data(own.to_string().as_bytes()).map(Ok)?,
                b"flavor" => talk.data(b"tty").map(Ok)?,
                b"ttyinfo" => {
                    let name = asks.terminal.as_deref().unwrap_or(OsStr::new("-"));
                    let name = name.to_string_lossy();
                    talk.data(format!("{name} - - - 0/0 -").as_bytes())
                        .map(Ok)?
                }
                _ => Err(fault(fault::ARGUMENT).into()),
            },
            // There is no other store of passphrases to clear one from.
            "CLEARPASSPHRASE" => Err(fault(257).into()),
            "END" | "CANCEL" | "AUTH" => Err(Fault::new(32, fault::NOT_IMPLEMENTED).into()),
            _ => Err(Fault::new(32, fault::UNKNOWN).into()),
        };
        match done {
            Ok(()) => talk.ok("")?,
            Err(own) => {
                let is_gone = own.ends || own.fault.kind() == fault::TIMEOUT;
                if is_gone && word == "CONFIRM" {
                    talk.status("BUTTON_INFO", "close")?;
                }
                talk.error(&own.fault)?;
                if own.ends {
                    return Ok(());
                }
            }
        }
    }
    Ok(())
}
/// So many seconds. None for zero, and for what is no number.
fn seconds(raw: &[u8]) -> Option<Duration> {
    let own = std::str::from_utf8(raw).ok()?.trim().parse::<u32>().ok()?;
    (own > 0).then(|| Duration::from_secs(own.into()))
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let words: Vec<OsString> = argv.skip(1).collect();
    let version = || Diagnostics("pinentry").version(env!("CARGO_PKG_VERSION"), 0);
    let mut asks = Asks {
        usual_ok: "OK".into(),
        usual_prompt: "PIN:".into(),
        ..Asks::default()
    };
    // An option that is unknown is told, and whoever asks gets an answer all the same.
    let (parsed, done) = bu_opt::getopt_partial(&TABLE, &words);
    if let Err(why) = done {
        bu_sys::eprintln!("pinentry: {}", why.to_string_lossy());
    }
    for own in parsed.options {
        let value = own.value.unwrap_or_default();
        match own.name {
            "help" => {
                bu_sys::print!("{}", include_str!("help.txt"));
                return ExitCode::SUCCESS;
            }
            "version" => return version(),
            "ttyname" => asks.terminal = Some(value.to_owned()),
            "timeout" => asks.time = seconds(value.as_encoded_bytes()),
            _ => {}
        }
    }
    // No copy of the memory gets into a file or to another process.
    let _ = set_limit(Limit::Core, [Some(0); 2]);
    let _ = bu_sys::privilege::set_dumpable(false);
    match serve(&mut asks) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[test]
fn a_choice_has_a_letter() {
    let own = |all: &[&str]| choices(all).iter().map(|own| own.0).collect::<String>();
    assert_eq!(own(&["_Yes, use it", "Do _not", "Take it"]), "ynt");
    // Those of the agent for a certificate that comes with a wrong fingerprint.
    assert_eq!(own(&["Correct", "_Cancel", "Wrong"]), "ocw");
    assert_eq!(own(&["_Same", "_Same", "\u{4e0d}", "_", "ss_"]), "sa123");
    let line = &choices(&["Do _not", "no"])[1].1;
    assert_eq!(line, "  n\x1b[4mo\x1b[0m\n");
    assert_eq!(shown(b"a%0D%0Ab%1B[2J%25"), "a\nb[2J%");
}
