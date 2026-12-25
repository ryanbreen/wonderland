//! The state of the program, and the commands apart from the transfers.
use crate::{
    input::{broken, Input, Watch},
    names::{self, Changes},
    netrc::{self, Macro},
    table,
};
use bu_ftp::{Session, Show};
use bu_sys::socket::{set, Setting};
use std::{
    ffi::OsStr,
    io::{self, Write},
    net::{SocketAddr, TcpStream},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::PathBuf,
    process::Command,
};

/// How a file travels.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Ascii,
    Binary,
    Ebcdic,
    /// Bytes of eight bits in whatever unit the server has.
    Tenex,
}
impl Kind {
    fn code(self) -> &'static [u8] {
        match self {
            Self::Ascii => b"A",
            Self::Binary => b"I",
            Self::Ebcdic => b"E",
            Self::Tenex => b"L 8",
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Ascii => "ascii",
            Self::Binary => "binary",
            Self::Ebcdic => "ebcdic",
            Self::Tenex => "tenex",
        }
    }
    fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"ascii" => Self::Ascii,
            b"binary" | b"image" => Self::Binary,
            b"ebcdic" => Self::Ebcdic,
            b"tenex" => Self::Tenex,
            _ => return None,
        })
    }
}

pub struct Settings {
    pub verbose: bool,
    pub bell: bool,
    /// Ask before each file of several.
    pub ask: bool,
    pub glob: bool,
    pub sunique: bool,
    pub runique: bool,
    pub changes: Changes,
    /// Take away the carriage returns of text.
    pub strip: bool,
    pub marks: bool,
    /// The bytes for a mark.
    pub block: u64,
    pub ports: bool,
    pub extended: bool,
    pub passive: bool,
    pub debug: i64,
    pub trace: bool,
    /// IPv4 only, or IPv6 only.
    pub family: Option<bool>,
    /// Where the next transfer starts.
    pub restart: u64,
    pub kind: Kind,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            verbose: false,
            bell: false,
            ask: true,
            glob: true,
            sunique: false,
            runique: false,
            changes: Changes::default(),
            strip: true,
            marks: false,
            block: 1024,
            ports: true,
            extended: false,
            passive: false,
            debug: 0,
            trace: false,
            family: None,
            restart: 0,
            kind: Kind::Ascii,
        }
    }
}

/// A server.
pub struct Link {
    pub session: Session,
    host: Vec<u8>,
    /// The type that the server has now, if that is certain.
    pub sent: Option<Kind>,
}

/// The words of a command. The answer to a question extends its line.
pub struct Args {
    pub line: Vec<u8>,
    pub words: Vec<Vec<u8>>,
}
impl Args {
    pub fn new(line: &[u8]) -> Self {
        let words = names::words(line).into_iter().map(|(word, _)| word);
        Self {
            words: words.collect(),
            line: line.to_vec(),
        }
    }
    pub fn get(&self, at: usize) -> Option<&[u8]> {
        self.words.get(at).map(Vec::as_slice)
    }
    /// The line as it is, from this word on.
    fn rest(&self, at: usize) -> &[u8] {
        let words = names::words(&self.line);
        words.get(at).map_or(b"", |(_, start)| &self.line[*start..])
    }
    fn joined(&self, at: usize) -> Vec<u8> {
        self.words.get(at..).unwrap_or_default().join(&b' ')
    }
}

/// The error of a command that has said what is wrong.
#[derive(Debug)]
struct Told;
impl std::fmt::Display for Told {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
}
impl std::error::Error for Told {}
pub fn told() -> io::Error {
    io::Error::other(Told)
}
fn is_told(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Told>())
}

pub fn say(text: &[u8]) -> io::Result<()> {
    bu_sys::stdout().write_all(&[text, b"\n"].concat())
}
/// An error message with a name in it as it is.
pub fn complain(name: &[u8], error: &io::Error) {
    let text = bu_diag::file_error(error);
    let text = [b"ftp: ", name, b": ", text.as_bytes(), b"\n"].concat();
    let _ = io::stderr().write_all(&text);
}
fn on(value: bool) -> &'static str {
    if value {
        "on"
    } else {
        "off"
    }
}

/// How deep macros can call each other.
const DEEP: usize = 64;

pub struct Client {
    pub set: Settings,
    /// The server that commands go to. While `proxy` runs one, this is the
    /// second server.
    pub main: Option<Link>,
    pub other: Option<Link>,
    pub proxied: bool,
    /// Replies tell which server they are from.
    labels: bool,
    pub input: Input,
    macros: Vec<Macro>,
    /// How many macros run now.
    depth: usize,
    last: Option<Vec<u8>>,
    /// There was a connection.
    began: bool,
    pub login: bool,
    pub netrc: Option<PathBuf>,
    /// For an interruption that no command knows about yet.
    pub watch: Watch,
    /// The user knows that `trace` does not work.
    warned: bool,
}

impl Client {
    pub fn new(input: Input) -> Self {
        Self {
            set: Settings::default(),
            main: None,
            other: None,
            proxied: false,
            labels: false,
            input,
            macros: Vec::new(),
            depth: 0,
            last: None,
            began: false,
            login: true,
            netrc: None,
            watch: Watch::new(),
            warned: false,
        }
    }

    pub fn link(&mut self) -> io::Result<&mut Link> {
        let link = self.main.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        let (session, set) = (&mut link.session, &self.set);
        session.verbose = set.verbose;
        session.debug = set.debug > 0;
        session.passive = set.passive;
        session.extended = set.extended;
        session.ports = set.ports;
        session.label.clear();
        if self.labels {
            session.label.extend(&link.host);
            session.label.push(b':');
        }
        Ok(link)
    }
    pub fn command(&mut self, verb: &[u8], arg: Option<&[u8]>) -> io::Result<Vec<u8>> {
        self.link()?.session.command(verb, arg)
    }
    /// What a reply that the user did not ask for shows.
    fn behind(&self) -> Show {
        match (self.set.debug > 0, self.set.verbose) {
            (false, _) => Show::Nothing,
            (true, false) => Show::Refusals,
            (true, true) => Show::All,
        }
    }
    /// Send a command without a word about it, except in debugging.
    pub fn quietly(&mut self, verb: &[u8], arg: Option<&[u8]>) -> io::Result<Vec<u8>> {
        let show = self.behind();
        self.link()?.session.ask(verb, arg, show)
    }
    /// Send a command and show all of the reply.
    fn aloud(&mut self, verb: &[u8], arg: Option<&[u8]>) -> io::Result<()> {
        self.link()?.session.ask(verb, arg, Show::All).map(|_| ())
    }

    /// Whether the command has as many words after its name. Otherwise ask for
    /// the rest.
    pub fn need(
        &mut self,
        args: &mut Args,
        count: usize,
        question: &str,
        usage: &str,
    ) -> io::Result<bool> {
        if args.words.len() > count {
            return Ok(true);
        }
        let Some(answer) = self.input.ask(format!("({question}) ").as_bytes())? else {
            writeln!(bu_sys::stdout())?;
            return Ok(false);
        };
        *args = Args::new(&[&args.line[..], b" ", &answer].concat());
        if args.words.len() > count {
            return Ok(true);
        }
        writeln!(bu_sys::stdout(), "usage: {usage}")?;
        Ok(false)
    }

    /// Run a line. The result tells whether to go on.
    pub fn run(&mut self, line: &[u8]) -> io::Result<bool> {
        let mut args = Args::new(line);
        let Some(name) = args.get(0) else {
            return Ok(true);
        };
        let command = match table::command(name) {
            Ok(command) => command,
            Err(why) => return say(&[why.as_bytes(), b" command"].concat()).map(|()| true),
        };
        if !command.alone && self.main.is_none() {
            writeln!(bu_sys::stdout(), "Not connected.")?;
            return Ok(true);
        }
        let result = self.guard(|client| client.act(command.name, &mut args));
        if command.bell && self.set.bell {
            let mut out = bu_sys::stdout();
            out.write_all(b"\x07")?;
            out.flush()?;
        }
        result
    }
    /// Connect to the server that the command line names. The result tells
    /// whether to go on.
    pub fn start(&mut self, words: &[Vec<u8>]) -> io::Result<bool> {
        match self.guard(|client| client.open("ftp", words)) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(true),
            result => result,
        }
    }
    /// Do something, tell what went wrong, and forget a server that is gone.
    /// Only an interruption is an error.
    fn guard(&mut self, act: impl FnOnce(&mut Self) -> io::Result<bool>) -> io::Result<bool> {
        self.watch = Watch::new();
        let mut result = act(self);
        if result.is_ok() && self.watch.check().is_err() {
            // The key came while a reply was on its way.
            writeln!(bu_sys::stdout())?;
            result = Err(broken());
        }
        if let Err(error) = &result {
            let kind = error.kind();
            let quiet = matches!(
                kind,
                io::ErrorKind::ConnectionAborted | io::ErrorKind::Interrupted
            );
            if !quiet && !is_told(error) {
                bu_sys::eprintln!("ftp: {}", bu_diag::file_error(error));
            }
        }
        if self
            .main
            .as_ref()
            .is_some_and(|link| link.session.is_lost())
        {
            self.leave();
        }
        if self
            .other
            .as_ref()
            .is_some_and(|link| link.session.is_lost())
        {
            self.other = None;
            self.labels = false;
        }
        match result {
            // It ends the macros too.
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Err(e),
            Err(_) => Ok(true),
            Ok(go) => Ok(go),
        }
    }
    /// Forget the server.
    pub fn leave(&mut self) {
        self.main = None;
        if self.proxied {
            self.labels = false;
        } else {
            self.macros.clear();
        }
    }

    fn act(&mut self, name: &str, args: &mut Args) -> io::Result<bool> {
        let toggle = |name: &str, value: &mut bool| {
            *value = !*value;
            writeln!(bu_sys::stdout(), "{name} {}.", on(*value))
        };
        let set = &mut self.set;
        match name {
            "!" => self.shell(args.rest(1))?,
            "$" => return self.play(args),
            "account" => self.account(args)?,
            "append" => self.put(b"APPE", args)?,
            "ascii" => self.choose(Kind::Ascii)?,
            "bell" => toggle("Bell mode", &mut set.bell)?,
            "binary" | "image" => self.choose(Kind::Binary)?,
            "bye" | "quit" | "exit" => {
                for _ in 0..2 {
                    if self.main.is_some() {
                        let _ = self.command(b"QUIT", None);
                        self.main = None;
                    }
                    self.main = self.other.take();
                }
                return Ok(false);
            }
            "case" => toggle("Case mapping", &mut set.changes.case)?,
            "cd" => {
                if self.need(args, 1, "remote-directory", "cd remote-directory")? {
                    self.command(b"CWD", args.get(1))?;
                }
            }
            "cdup" => drop(self.command(b"CDUP", None)?),
            "chmod" => {
                const USAGE: &str = "chmod mode file-name";
                if args.words.len() < 2 && !self.need(args, 1, "mode", USAGE)? {
                    return Ok(true);
                }
                if self.need(args, 2, "file-name", USAGE)? {
                    let text = [b"CHMOD ", &args.words[1][..], b" ", &args.words[2]].concat();
                    self.command(b"SITE", Some(&text))?;
                }
            }
            "close" | "disconnect" => {
                self.command(b"QUIT", None)?;
                self.leave();
            }
            "cr" => toggle("Carriage Return stripping", &mut set.strip)?,
            "delete" => {
                if self.need(args, 1, "remote-file", "delete remote-file")? {
                    self.command(b"DELE", args.get(1))?;
                }
            }
            "debug" => {
                set.debug = match args.get(1) {
                    Some(text) if number(text) < 0 => {
                        return say(&[text, b": bad debugging value."].concat()).map(|()| true);
                    }
                    Some(text) => number(text),
                    None => i64::from(set.debug == 0),
                };
                let (state, value) = (on(set.debug > 0), set.debug);
                writeln!(bu_sys::stdout(), "Debugging {state} (debug={value}).")?;
            }
            "dir" | "ls" => self.list(b"LIST", name, args)?,
            "nlist" => self.list(b"NLST", name, args)?,
            "epsv4" => {
                set.extended = !set.extended;
                let state = on(set.extended);
                writeln!(bu_sys::stdout(), "Use of EPRT/EPSV for IPv4: {state}.")?;
            }
            "form" => writeln!(bu_sys::stdout(), "We only support non-print format, sorry.")?,
            "mode" => writeln!(bu_sys::stdout(), "We only support stream mode, sorry.")?,
            "struct" => writeln!(bu_sys::stdout(), "We only support file structure, sorry.")?,
            "get" | "recv" | "newer" | "reget" => self.get(name, args)?,
            "glob" => toggle("Globbing", &mut set.glob)?,
            "hash" => {
                set.marks = args.get(1).is_some() || !set.marks;
                if let Some(text) = args.get(1) {
                    set.block = block(text);
                }
                let block = set.block;
                match set.marks {
                    true => writeln!(
                        bu_sys::stdout(),
                        "Hash mark printing on ({block} bytes/hash mark)."
                    )?,
                    false => writeln!(bu_sys::stdout(), "Hash mark printing off.")?,
                }
            }
            "help" | "?" => table::help(&args.words[1..], self.proxied)?,
            "idle" | "umask" => {
                let verb = name.to_ascii_uppercase().into_bytes();
                let value = args.get(1).map(|text| [b" ", text].concat());
                self.aloud(b"SITE", Some(&[verb, value.unwrap_or_default()].concat()))?;
            }
            "ipany" | "ipv4" | "ipv6" => {
                set.family = match name {
                    "ipany" => None,
                    name => Some(name == "ipv4"),
                };
                writeln!(
                    bu_sys::stdout(),
                    "Selecting addresses: {}.",
                    family(set.family)
                )?;
            }
            "lcd" => self.lcd(args)?,
            "lpwd" => folder("is")?,
            "macdef" => self.macdef(args)?,
            "mdelete" | "mget" | "mput" => self.several(name, args)?,
            "mdir" => self.lists(b"LIST", name, args)?,
            "mls" => self.lists(b"NLST", name, args)?,
            "mkdir" | "rmdir" => {
                if self.need(args, 1, "directory-name", &format!("{name} directory-name"))? {
                    let verb = if name == "mkdir" { b"MKD" } else { b"RMD" };
                    self.command(verb, args.get(1))?;
                }
            }
            "modtime" => {
                if self.need(args, 1, "filename", "modtime filename")? {
                    let name = args.words[1].clone();
                    let reply = self.quietly(b"MDTM", Some(&name))?;
                    match time(&reply) {
                        Some([year, month, day, hour, minute, second]) => {
                            let time = format!(
                                "\t{month:02}/{day:02}/{year:04} {hour:02}:{minute:02}:{second:02} GMT"
                            );
                            say(&[&name[..], time.as_bytes()].concat())?;
                        }
                        None => say(&reply)?,
                    }
                }
            }
            "nmap" => {
                let to = if args.words.len() < 2 {
                    set.changes.nmap = None;
                    writeln!(bu_sys::stdout(), "Nmap off.")?;
                    return Ok(true);
                } else if self.need(args, 2, "mapout", "nmap [mapin mapout]")? {
                    args.rest(2).to_vec()
                } else {
                    return Ok(true);
                };
                self.set.changes.nmap = Some((args.words[1].clone(), to));
            }
            "ntrans" => {
                set.changes.ntrans = args.get(1).map(|from| {
                    let to = args.get(2).unwrap_or_default();
                    (from.to_vec(), to.to_vec())
                });
                if set.changes.ntrans.is_none() {
                    writeln!(bu_sys::stdout(), "Ntrans off.")?;
                }
            }
            "open" => {
                if self.main.is_some() {
                    self.command(b"NOOP", None)?;
                    let host = self.link()?.host.clone();
                    say(&[b"Already connected to ", &host[..], b", use close first."].concat())?;
                    return Ok(true);
                }
                if args.words.len() < 2 {
                    if let Some(host) = &self.last {
                        args.words.push(host.clone());
                    }
                }
                if self.need(args, 1, "to", "open host-name [port]")? {
                    return self.open("open", &args.words[1..]);
                }
            }
            "passive" => toggle("Passive mode", &mut set.passive)?,
            "prompt" => toggle("Interactive mode", &mut set.ask)?,
            "proxy" => self.proxy(args)?,
            "sendport" => toggle("Use of PORT cmds", &mut set.ports)?,
            "put" | "send" => {
                let verb = if set.sunique { b"STOU" } else { b"STOR" };
                self.put(verb, args)?;
            }
            "pwd" => self.aloud(b"PWD", None)?,
            "quote" => {
                if self.need(args, 1, "command line to send", "quote line-to-send")? {
                    let text = args.joined(1);
                    let mut reply = self.command(&text, None)?;
                    while reply[0] == b'1' && self.watch.check().is_ok() {
                        if !self.set.verbose {
                            say(&reply)?;
                        }
                        reply = self.link()?.session.end()?;
                    }
                    let verb = args.words[1].to_ascii_uppercase();
                    if matches!(&verb[..], b"TYPE" | b"REIN") {
                        self.link()?.sent = None;
                    }
                }
            }
            "rstatus" => drop(self.command(b"STAT", args.get(1))?),
            "rhelp" => self.aloud(b"HELP", args.get(1))?,
            "rename" => {
                const USAGE: &str = "rename from-name to-name";
                if args.words.len() < 2 && !self.need(args, 1, "from-name", USAGE)? {
                    return Ok(true);
                }
                if self.need(args, 2, "to-name", USAGE)?
                    && self.command(b"RNFR", args.get(1))?[0] == b'3'
                {
                    self.command(b"RNTO", args.get(2))?;
                }
            }
            "reset" => while self.link()?.session.drain()? && self.watch.check().is_ok() {},
            "restart" => match args.get(1) {
                None => writeln!(bu_sys::stdout(), "restart: offset not specified")?,
                Some(text) => {
                    set.restart = number(text).max(0).unsigned_abs();
                    let place = set.restart;
                    writeln!(
                        bu_sys::stdout(),
                        "restarting at {place}. execute get, put or append to initiate transfer"
                    )?;
                }
            },
            "runique" => toggle("Receive unique", &mut set.runique)?,
            "site" => {
                if self.need(args, 1, "arguments to SITE command", "site line-to-send")? {
                    self.command(b"SITE", Some(&args.joined(1)))?;
                }
            }
            "size" => {
                if self.need(args, 1, "filename", "size filename")? {
                    // The size is that of a transfer of this type (RFC 3659).
                    self.settle(self.set.kind)?;
                    self.command(b"SIZE", args.get(1))?;
                }
            }
            "status" => self.status()?,
            "system" => drop(self.command(b"SYST", None)?),
            "sunique" => toggle("Store unique", &mut set.sunique)?,
            "tenex" => self.choose(Kind::Tenex)?,
            "trace" => toggle("Packet tracing", &mut set.trace)?,
            "type" => match args.words.len() {
                1 => writeln!(
                    bu_sys::stdout(),
                    "Using {} mode to transfer files.",
                    set.kind.name()
                )?,
                2 => match Kind::named(&args.words[1]) {
                    Some(kind) => self.choose(kind)?,
                    None => say(&[&args.words[1][..], b": unknown mode"].concat())?,
                },
                _ => writeln!(
                    bu_sys::stdout(),
                    "usage: type [ ascii | binary | image | ebcdic | tenex ]"
                )?,
            },
            "user" => self.user(args)?,
            "verbose" => toggle("Verbose mode", &mut set.verbose)?,
            _ => return Err(io::ErrorKind::Unsupported.into()),
        }
        Ok(true)
    }

    /// Set the type because the user says so.
    pub fn choose(&mut self, kind: Kind) -> io::Result<()> {
        if self.command(b"TYPE", Some(kind.code()))?[0] == b'2' {
            self.set.kind = kind;
            self.link()?.sent = Some(kind);
        }
        Ok(())
    }
    /// Give the server the type of the next transfer, if it has another one.
    pub fn settle(&mut self, kind: Kind) -> io::Result<()> {
        if self.link()?.sent == Some(kind) {
            return Ok(());
        }
        let reply = self.quietly(b"TYPE", Some(kind.code()))?;
        if reply[0] != b'2' {
            say(&reply)?;
            return Err(told());
        }
        self.link()?.sent = Some(kind);
        Ok(())
    }

    fn shell(&mut self, text: &[u8]) -> io::Result<()> {
        let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
        if self.set.debug > 0 {
            say(shell.as_bytes())?;
        }
        bu_sys::stdout().flush()?;
        let mut command = Command::new(&shell);
        if !text.is_empty() {
            command.arg("-c").arg(OsStr::from_bytes(text));
        }
        bu_sys::launch::with_pager_signals(|| command.status().map(|_| ()))
            .map_err(|e| bu_diag::labeled(shell.display(), e))
    }

    fn macdef(&mut self, args: &mut Args) -> io::Result<()> {
        if args.words.len() < 2 {
            let Some(answer) = self.input.ask(b"(macro name) ")? else {
                return writeln!(bu_sys::stdout());
            };
            *args = Args::new(&[&args.line[..], b" ", &answer].concat());
        }
        let Some(name) = args.get(1) else {
            return writeln!(bu_sys::stdout(), "Usage: macdef macro_name");
        };
        if self.set.ask {
            let text = "Enter macro line by line, terminating it with a null line";
            writeln!(bu_sys::stdout(), "{text}")?;
        }
        let mut text = Vec::new();
        loop {
            match self.input.ask(b"")? {
                None => {
                    writeln!(bu_sys::stdout(), "macdef:end of file encountered")?;
                    return Ok(());
                }
                Some(line) if line.is_empty() => break,
                Some(line) => text.extend([&line[..], b"\n"].concat()),
            }
        }
        self.macros.push((name.to_vec(), text));
        Ok(())
    }
    /// Run a macro.
    fn play(&mut self, args: &mut Args) -> io::Result<bool> {
        if args.words.len() < 2 {
            let Some(answer) = self.input.ask(b"(macro name) ")? else {
                writeln!(bu_sys::stdout())?;
                return Ok(true);
            };
            *args = Args::new(&[&args.line[..], b" ", &answer].concat());
        }
        let Some(name) = args.get(1) else {
            writeln!(bu_sys::stdout(), "Usage: $ macro_name.")?;
            return Ok(true);
        };
        let Some((_, text)) = self.macros.iter().find(|(own, _)| own == name) else {
            say(&[b"'", name, b"' macro not found."].concat())?;
            return Ok(true);
        };
        let text = names::expanded(text, &args.words[1..]);
        self.lines(&text)
    }
    /// Run the text of a macro. The result tells whether to go on.
    fn lines(&mut self, text: &[u8]) -> io::Result<bool> {
        if self.depth == DEEP {
            return Err(io::Error::other("macros call each other too deeply"));
        }
        self.depth += 1;
        let result = self.each_line(text);
        self.depth -= 1;
        result
    }
    fn each_line(&mut self, text: &[u8]) -> io::Result<bool> {
        for line in text.split_inclusive(|b| *b == b'\n') {
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            // What cannot run ends the macro, but not one that called it.
            let name = Args::new(line).words.into_iter().next();
            let end = name.and_then(|name| match table::command(&name) {
                Ok(command) if command.alone || self.main.is_some() => None,
                Ok(command) => Some(format!("Not connected, needed for '{}'.", command.name)),
                Err(why) => {
                    let name = String::from_utf8_lossy(&name);
                    Some(format!("{why} command: '{name}'."))
                }
            });
            if let Some(text) = end {
                writeln!(bu_sys::stdout(), "{text}")?;
                break;
            }
            if self.set.verbose {
                say(line)?;
            }
            if !self.run(line)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn lcd(&mut self, args: &Args) -> io::Result<()> {
        let place = match &args.words[1..] {
            [] => names::own_home().ok_or_else(|| io::Error::other("no home directory"))?,
            [name] if self.set.glob => names::local(name).swap_remove(0),
            [name] => name.clone(),
            _ => return writeln!(bu_sys::stdout(), "usage: lcd local-directory"),
        };
        if let Err(error) = std::env::set_current_dir(OsStr::from_bytes(&place)) {
            complain(&[b"dir: ", &place[..]].concat(), &error);
            return Err(told());
        }
        folder("now")
    }

    fn status(&mut self) -> io::Result<()> {
        let mut out = bu_sys::stdout();
        let (main, other) = match self.proxied {
            true => (&self.main, &None),
            false => (&self.main, &self.other),
        };
        let mut line = |text: &[u8]| out.write_all(&[text, b"\n"].concat());
        match main {
            Some(link) => line(&[b"Connected to ", &link.host[..], b"."].concat())?,
            None => line(b"Not connected.")?,
        }
        let set = &self.set;
        line(format!("Connection addressing: {}", family(set.family)).as_bytes())?;
        match other {
            Some(link) => {
                line(&[b"Connected for proxy commands to ", &link.host[..], b"."].concat())?
            }
            None if self.proxied => {}
            None => line(b"No proxy connection.")?,
        }
        let [mode, kind, form, structure] = match self.began {
            true => ["stream", set.kind.name(), "non-print", "file"],
            false => [""; 4],
        };
        line(
            format!("Mode: {mode}; Type: {kind}; Form: {form}; Structure: {structure}").as_bytes(),
        )?;
        for pairs in [
            &[
                ("Verbose", set.verbose),
                ("Bell", set.bell),
                ("Prompting", set.ask),
                ("Globbing", set.glob),
            ][..],
            &[
                ("Store unique", set.sunique),
                ("Receive unique", set.runique),
            ],
            &[("Case", set.changes.case), ("CR stripping", set.strip)],
        ] {
            let texts: Vec<_> = pairs
                .iter()
                .map(|(name, value)| format!("{name}: {}", on(*value)))
                .collect();
            line(texts.join("; ").as_bytes())?;
        }
        for (name, pair) in [("Ntrans", &set.changes.ntrans), ("Nmap", &set.changes.nmap)] {
            match pair {
                Some((from, to)) => {
                    line(&[name.as_bytes(), b": (in) ", from, b" (out) ", to].concat())?
                }
                None => line(format!("{name}: off").as_bytes())?,
            }
        }
        let (marks, ports, extended) = (on(set.marks), on(set.ports), on(set.extended));
        line(format!("Hash mark printing: {marks}; Use of PORT cmds: {ports}").as_bytes())?;
        line(format!("Use of EPRT/EPSV for IPv4: {extended}").as_bytes())?;
        if !self.macros.is_empty() {
            line(b"Macros:")?;
        }
        for (name, _) in &self.macros {
            line(&[b"\t", &name[..]].concat())?;
        }
        Ok(())
    }

    /// Run a command with the second server.
    fn proxy(&mut self, args: &mut Args) -> io::Result<()> {
        if !self.need(args, 1, "command", "proxy command")? {
            return Ok(());
        }
        let command = match table::command(&args.words[1]) {
            Ok(command) => command,
            Err(why) => return say(&[why.as_bytes(), b" command"].concat()),
        };
        if !command.proxy {
            return writeln!(bu_sys::stdout(), "?Invalid proxy command");
        }
        if !command.alone && self.second().is_none() {
            return writeln!(bu_sys::stdout(), "Not connected");
        }
        let mut args = Args::new(args.rest(1));
        if self.proxied {
            return self.act(command.name, &mut args).map(|_| ());
        }
        std::mem::swap(&mut self.main, &mut self.other);
        self.proxied = true;
        let result = self.act(command.name, &mut args);
        if self
            .main
            .as_ref()
            .is_some_and(|link| link.session.is_lost())
        {
            self.leave();
        }
        self.proxied = false;
        std::mem::swap(&mut self.main, &mut self.other);
        result.map(|_| ())
    }
    fn second(&self) -> &Option<Link> {
        if self.proxied {
            &self.main
        } else {
            &self.other
        }
    }

    /// Connect to a server and log in. `by` is the name of the command. The
    /// macro `init` can end the program, as the result tells.
    pub fn open(&mut self, by: &str, words: &[Vec<u8>]) -> io::Result<bool> {
        let usage = || writeln!(bu_sys::stdout(), "usage: {by} host-name [port]").map(|()| true);
        let (place, port) = match words {
            [place] => (place, None),
            [place, port] => (place, Some(port)),
            _ => return usage(),
        };
        let at = place.iter().position(|b| *b == b'@');
        let (user, host) = match at {
            Some(at) => (Some(place[..at].to_vec()), &place[at + 1..]),
            None => (None, &place[..]),
        };
        let port = match port.map(|port| bu_inet::service(port, b"tcp").map_err(|_| port)) {
            None => 21,
            Some(Ok(port)) => port,
            Some(Err(port)) => {
                say(&[host, b": bad port -- ", port].concat())?;
                return usage();
            }
        };
        self.last = Some(host.to_vec());
        let stream = self.connect(host, port)?;
        self.trace(&stream);
        // For a data connection at the port of this one.
        let _ = set(stream.as_fd(), Setting::ReuseAddress, 1);
        if self.set.verbose {
            say(&[b"Connected to ", host, b"."].concat())?;
        }
        let mut session = Session::new(stream);
        session.verbose = self.set.verbose;
        if session.greeting()?[0] != b'2' {
            return Err(told());
        }
        self.main = Some(Link {
            session,
            host: host.to_vec(),
            sent: Some(Kind::Ascii),
        });
        self.began = true;
        if self.login && !self.sign_in(host, user)? {
            return Ok(false);
        }
        if self.main.is_none() {
            return Ok(true);
        }
        let reply = self.quietly(b"SYST", None)?;
        if let Some(system) = reply.strip_prefix(b"215 ") {
            let system = system
                .split(u8::is_ascii_whitespace)
                .next()
                .unwrap_or_default();
            if self.set.verbose {
                say(&[b"Remote system type is ", system, b"."].concat())?;
            }
            if reply.starts_with(b"215 UNIX Type: L8") {
                self.set.kind = Kind::Binary;
                if self.set.verbose {
                    writeln!(bu_sys::stdout(), "Using binary mode to transfer files.")?;
                }
            }
        }
        self.labels = self.proxied || self.other.is_some();
        Ok(true)
    }
    /// `trace`: let the system record the packets of a connection.
    pub fn trace(&mut self, stream: &TcpStream) {
        if self.set.trace {
            if let Err(error) = set(stream.as_fd(), Setting::Debug, 1) {
                // Only some users can, so the next connection will not fare better.
                if !std::mem::replace(&mut self.warned, true) {
                    complain(b"packet tracing", &error);
                }
            }
        }
    }
    fn connect(&mut self, host: &[u8], port: u16) -> io::Result<TcpStream> {
        let mut addresses = bu_inet::endpoints(host, port).map_err(|e| {
            // No name server answered. Each C library has its own words for that.
            let text = bu_diag::file_error(&e);
            let again = text.contains("Try again") || text.contains("Temporary failure");
            complain(
                host,
                &io::Error::other(match again {
                    true => "Temporary failure in name resolution",
                    false => "Name or service not known",
                }),
            );
            told()
        })?;
        if let Some(four) = self.set.family {
            addresses.retain(|address: &SocketAddr| address.is_ipv4() == four);
            if addresses.is_empty() {
                complain(
                    host,
                    &io::Error::other("Address family for hostname not supported"),
                );
                return Err(told());
            }
        }
        for (at, address) in addresses.iter().enumerate() {
            if at > 0 {
                bu_sys::eprintln!("ftp: Trying {} ...", address.ip());
            }
            match bu_ftp::connect(*address) {
                Ok(stream) => return Ok(stream),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    writeln!(bu_sys::stdout())?;
                    return Err(e);
                }
                Err(e) => {
                    complain(
                        format!("connect to address {}", address.ip()).as_bytes(),
                        &e,
                    );
                }
            }
        }
        bu_sys::eprintln!("ftp: no response from host");
        Err(told())
    }

    /// Log in after a connection, as the .netrc file says or as the user does.
    /// The result tells whether to go on.
    fn sign_in(&mut self, host: &[u8], user: Option<Vec<u8>>) -> io::Result<bool> {
        let home = || std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".netrc"));
        let own = std::env::var_os("NETRC").map(PathBuf::from);
        let path = self.netrc.clone().or(own).or_else(home);
        let entry = match path.map(|path| netrc::read(&path, host)).transpose() {
            Ok(entry) => entry.unwrap_or_default(),
            Err(error) => {
                bu_sys::eprintln!("ftp: {}", bu_diag::file_error(&error));
                return Ok(true);
            }
        };
        if !self.proxied {
            self.macros.extend(entry.macros);
        }
        // The password in the file is for the user that it names.
        let same = user.is_none() || entry.user.is_none() || user == entry.user;
        let (password, account) = match same {
            true => (entry.password, entry.account),
            false => (None, None),
        };
        let user = match user.or(entry.user) {
            Some(user) => user,
            None => {
                let own = bu_sys::accounts::user_by_id(bu_sys::user_ids().0);
                let own = own.map(|user| user.name).unwrap_or_default();
                let question = [b"Name (", host, b":", &own[..], b"): "].concat();
                match self.input.ask(&question)? {
                    Some(name) if !name.is_empty() => name,
                    _ => own,
                }
            }
        };
        if !self.enter(&user, password, account)? {
            bu_sys::eprintln!("ftp: Login failed.");
            return Ok(true);
        }
        let init = self.macros.iter().find(|(name, _)| name == b"init");
        if let (false, Some((_, text))) = (self.proxied, init) {
            let text = text.clone();
            return self.lines(&names::expanded(&text, &[b"init".to_vec()]));
        }
        Ok(true)
    }
    /// Say who the user is. The result tells whether the server takes it.
    fn enter(
        &mut self,
        user: &[u8],
        password: Option<Vec<u8>>,
        account: Option<Vec<u8>>,
    ) -> io::Result<bool> {
        let mut account = account;
        let mut reply = self.command(b"USER", Some(user))?;
        if reply[0] == b'3' {
            let password = match password {
                Some(password) => password,
                None => self.input.password("Password: ")?,
            };
            reply = self.command(b"PASS", Some(&password))?;
        }
        if reply[0] == b'3' {
            let text = match account.take() {
                Some(account) => account,
                None => self.input.password("Account: ")?,
            };
            reply = self.command(b"ACCT", Some(&text))?;
        }
        if reply[0] != b'2' {
            return Ok(false);
        }
        if let Some(account) = account {
            self.command(b"ACCT", Some(&account))?;
        }
        Ok(true)
    }
    fn user(&mut self, args: &mut Args) -> io::Result<()> {
        const USAGE: &str = "user username [password] [account]";
        if !self.need(args, 1, "username", USAGE)? {
            return Ok(());
        }
        if args.words.len() > 4 {
            return writeln!(bu_sys::stdout(), "usage: {USAGE}");
        }
        let word = |at| args.get(at).map(<[u8]>::to_vec);
        if !self.enter(&args.words[1], word(2), word(3))? {
            writeln!(bu_sys::stdout(), "Login failed.")?;
        }
        Ok(())
    }
    fn account(&mut self, args: &Args) -> io::Result<()> {
        let text = match args.words.len() {
            1 => self.input.password("Account:")?,
            _ => args.joined(1),
        };
        self.command(b"ACCT", Some(&text)).map(|_| ())
    }
}

/// The number that a text begins with, or 0.
fn number(text: &[u8]) -> i64 {
    let digits = text.iter().enumerate();
    let end = digits
        .take_while(|(at, b)| b.is_ascii_digit() || *at == 0 && matches!(b, b'-' | b'+'))
        .count();
    let text = std::str::from_utf8(&text[..end]).unwrap_or_default();
    text.parse().unwrap_or(0)
}
/// The bytes for a mark, with a unit of 1024, or a power of it, after the number.
fn block(text: &[u8]) -> u64 {
    let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
    let unit = match text.get(digits) {
        Some(b'k' | b'K') => 1 << 10,
        Some(b'm' | b'M') => 1 << 20,
        Some(b'g' | b'G') => 1 << 30,
        _ => 1,
    };
    let size = number(text).unsigned_abs().checked_mul(unit);
    size.filter(|size| digits > 0 && *size > 0).unwrap_or(1024)
}
fn family(only: Option<bool>) -> &'static str {
    match only {
        None => "any",
        Some(true) => "IPv4",
        Some(false) => "IPv6",
    }
}
fn folder(what: &str) -> io::Result<()> {
    let folder = std::env::current_dir()?;
    let start = format!("Local directory {what} ");
    say(&[start.as_bytes(), folder.as_os_str().as_bytes()].concat())
}

/// The time in a reply to MDTM (RFC 3659, section 2.3), from the year to the
/// second. It is in UTC.
pub fn time(reply: &[u8]) -> Option<[u64; 6]> {
    let text = reply.strip_prefix(b"213 ")?;
    let digits = std::str::from_utf8(text.get(..14)?).ok()?;
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let field = |from: usize, to: usize| digits[from..to].parse().ok();
    Some([
        field(0, 4)?,
        field(4, 6)?,
        field(6, 8)?,
        field(8, 10)?,
        field(10, 12)?,
        field(12, 14)?,
    ])
}
