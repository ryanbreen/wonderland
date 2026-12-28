//! The commands at the prompt and in ~/.telnetrc.
use crate::{
    client::Client,
    environ::Environ,
    keys,
    options::*,
    session::{Session, Source, EDIT, LITERAL, TABS, TRAP},
    tables::{self, Choice},
    terminal::{say, Aside},
};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
        process::CommandExt,
    },
    path::PathBuf,
    process::Command,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Next {
    /// Another command, as this one failed or only told something.
    Stay,
    /// Back to the session, if there is one.
    Resume,
    Exit,
}

/// The words of a line. Quotes keep spaces.
pub fn words(line: &[u8]) -> Vec<Vec<u8>> {
    let mut words = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut quote = None;
    for &byte in line {
        match quote {
            Some(end) if byte == end => quote = None,
            None if matches!(byte, b'"' | b'\'') => {
                quote = Some(byte);
                word.get_or_insert_default();
            }
            None if byte.is_ascii_whitespace() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(byte),
        }
    }
    words.extend(word);
    words
}

fn told(message: &str) -> io::Result<Next> {
    say(message.as_bytes())?;
    say(b"\n")?;
    Ok(Next::Stay)
}
/// Some messages quote a word, which can have any bytes.
fn quoted(before: &str, word: &[u8], after: &str) -> io::Result<Next> {
    say(&[before.as_bytes(), word, after.as_bytes(), b"\n"].concat())?;
    Ok(Next::Stay)
}
/// The same two for what goes to standard error.
fn warned(message: &str) -> io::Result<Next> {
    warned_of(message, b"", "")
}
fn warned_of(before: &str, word: &[u8], after: &str) -> io::Result<Next> {
    bu_sys::messages().write_all(&[before.as_bytes(), word, after.as_bytes(), b"\n"].concat())?;
    Ok(Next::Stay)
}
fn unconnected() -> io::Result<Next> {
    told("?Need to be connected first.")
}
/// "1 argument", "0 arguments", and "1-2 arguments".
fn count(least: usize, most: usize) -> String {
    match (least, most) {
        (1, 1) => "1 argument".into(),
        (least, most) if least == most => format!("{least} arguments"),
        (least, most) => format!("{least}-{most} arguments"),
    }
}

/// Pick one of a few subcommands, and check how many words come after it.
fn pick<'a>(
    command: &str,
    table: &'a [(&'static str, usize, usize)],
    words: &[Vec<u8>],
) -> Result<&'a str, io::Result<Next>> {
    let Some(word) = words.first() else {
        return Err(warned(&format!(
            "Need an argument to '{command}' command.  '{command} ?' for help."
        )));
    };
    let names = table.iter().map(|(name, ..)| *name);
    let (name, least, most) = match tables::find(names, word) {
        Choice::One(at) => table[at],
        Choice::None => {
            return Err(warned_of(
                "'",
                word,
                &format!("': unknown argument ('{command} ?' for help)."),
            ));
        }
        Choice::Several => {
            let end = format!("': ambiguous argument ('{command} ?' for help).");
            return Err(warned_of("'", word, &end));
        }
    };
    if !(least..=most).contains(&(words.len() - 1)) {
        let only = least == most || words.len() - 1 > most;
        let only = if only { "only " } else { "" };
        return Err(warned(&format!(
            "Need {only}{} to '{command} {name}' command.  '{command} ?' for help.",
            count(least, most)
        )));
    }
    Ok(name)
}

/// What the user wants of a toggle.
#[derive(Clone, Copy, PartialEq)]
enum Turn {
    On,
    Off,
    Over,
}
impl Turn {
    fn of(self, now: bool) -> bool {
        match self {
            Turn::On => true,
            Turn::Off => false,
            Turn::Over => !now,
        }
    }
}

fn toggle<'a>(session: &'a mut Session, name: &str) -> Option<&'a mut bool> {
    let toggles = &mut session.toggles;
    Some(match name {
        "autoflush" => &mut toggles.flush,
        "autosynch" => &mut toggles.synch,
        "autologin" => &mut toggles.login,
        "skiprc" => &mut toggles.skip,
        "crlf" => &mut toggles.newline,
        "crmod" => &mut toggles.map,
        "localchars" => &mut toggles.local,
        "debug" => &mut toggles.debug,
        "netdata" => &mut session.trace.network,
        "prettydump" => &mut session.trace.pretty,
        "options" => &mut session.trace.options,
        "termdata" => &mut session.trace.terminal,
        _ => return None,
    })
}

fn capital(on: bool) -> &'static str {
    if on {
        "Will"
    } else {
        "Won't"
    }
}

impl Client {
    /// Read commands until one of them leads back to the session or to the end.
    pub fn prompt(&mut self) -> io::Result<Next> {
        loop {
            say(b"telnet> ")?;
            if std::mem::take(&mut self.hidden) && !self.input.kept().is_empty() {
                let rest = self.input.kept().to_vec();
                say(&rest)?;
                say(b"\n")?;
            }
            let line = match self.input.line() {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    say(b"\n")?;
                    self.interrupted()?;
                    continue;
                }
                line => line?,
            };
            let next = match line {
                Some(line) => self.command(&line, false)?,
                None => {
                    say(b"\n")?;
                    self.quit()?
                }
            };
            if next == Next::Exit || next == Next::Resume && self.connected() {
                return Ok(next);
            }
        }
    }

    /// The commands in ~/.telnetrc for the host.
    pub fn startup(&mut self) -> io::Result<Next> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let Some(Ok(mut file)) = home.map(|home| File::open(home.join(".telnetrc"))) else {
            return Ok(Next::Resume);
        };
        let known = file.metadata()?;
        // It can run programs, so whoever can write it would act as this user.
        if known.mode() & 0o002 != 0 || ![0, bu_sys::user_ids().1].contains(&known.uid()) {
            let text = "telnet: ~/.telnetrc is not used, as somebody else can write it\n";
            bu_sys::messages().write_all(text.as_bytes())?;
            return Ok(Next::Resume);
        }
        let mut data = Vec::new();
        if file.read_to_end(&mut data).is_err() {
            return Ok(Next::Resume);
        }
        for line in tables::commands_for(&self.host, &data) {
            if self.command(line, true)? == Next::Exit {
                return Ok(Next::Exit);
            }
            if !self.connected() {
                break;
            }
        }
        Ok(Next::Resume)
    }

    /// Run one line.
    pub fn command(&mut self, line: &[u8], file: bool) -> io::Result<Next> {
        // Turning this off lasts for one command, as in the original.
        self.session.toggles.local = true;
        let line = line.trim_ascii_start();
        if let Some(command) = line.strip_prefix(b"!") {
            return self.shell(command.trim_ascii());
        }
        let words = words(line);
        let Some((first, words)) = words.split_first() else {
            return Ok(Next::Resume);
        };
        let names = tables::COMMANDS.iter().map(|(name, _)| *name);
        let older = tables::find(tables::DEPRECATED.iter().map(|(name, _)| *name), first);
        let at = match tables::find(names.chain(["help"]), first) {
            Choice::One(at) => at,
            Choice::None if older != Choice::None => return self.older(older, words),
            other => {
                let kind = match other {
                    Choice::None => "?Invalid command",
                    _ => "?Ambiguous command",
                };
                return if file {
                    quoted(&format!("{kind}: "), first, "")
                } else {
                    told(kind)
                };
            }
        };
        match tables::COMMANDS.get(at).map_or("?", |(name, _)| *name) {
            "close" if self.connected() => {
                self.close()?;
                Ok(if self.single { Next::Exit } else { Next::Stay })
            }
            "logout" if self.connected() => {
                self.session.ask(DO, LOGOUT)?;
                Ok(Next::Resume)
            }
            "close" | "logout" => unconnected(),
            "display" => self.display(words),
            "mode" => self.mode(words),
            "open" => self.open_command(words),
            "quit" => self.quit(),
            "send" => self.send_command(words),
            "set" => self.set(words),
            "unset" => self.turn(words, Turn::Off),
            "status" => self.status(),
            "toggle" => self.turn(words, Turn::Over),
            "slc" => self.slc(words),
            "auth" => self.auth(words),
            "encrypt" => self.encrypt(words),
            "z" => {
                self.suspend()?;
                Ok(Next::Resume)
            }
            "environ" => self.environ(words, file),
            _ => help(words),
        }
    }

    /// The commands crmod and escape, which others have replaced.
    fn older(&mut self, command: Choice, words: &[Vec<u8>]) -> io::Result<Next> {
        if command == Choice::One(0) {
            say(b"Deprecated usage - please use 'toggle crmod' in the future.\n")?;
            let map = &mut self.session.toggles.map;
            *map = !*map;
            let how = if *map { "Will" } else { "Won't" };
            say(format!("{how} map carriage return on output.\n").as_bytes())?;
            return Ok(Next::Resume);
        }
        let given = words.first().map_or(String::new(), |word| {
            format!(" {}", String::from_utf8_lossy(word))
        });
        told(&format!(
            "Deprecated usage - please use 'set escape{given}' in the future."
        ))?;
        let key = match words.first() {
            Some(word) => word.clone(),
            None => {
                say(b"new escape character: ")?;
                match self.input.line() {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => return told(""),
                    line => line?.unwrap_or_default(),
                }
            }
        };
        if !key.is_empty() {
            self.session.keys.escape = keys::parse(&key);
        }
        let shown = keys::show(self.session.keys.escape);
        say(format!("Escape character is '{shown}'.\n").as_bytes())?;
        Ok(Next::Resume)
    }

    fn quit(&mut self) -> io::Result<Next> {
        if self.connected() {
            self.close()?;
        }
        Ok(Next::Exit)
    }

    fn shell(&mut self, command: &[u8]) -> io::Result<Next> {
        let shell = std::env::var_os("SHELL").filter(|shell| !shell.is_empty());
        let shell = PathBuf::from(shell.unwrap_or_else(|| "/bin/sh".into()));
        let mut child = Command::new(&shell);
        child.arg0(shell.file_name().unwrap_or_default());
        if !command.is_empty() {
            child
                .arg("-c")
                .arg(OsStr::from_bytes(&[command, b"\n"].concat()));
        }
        bu_sys::stdout().flush()?;
        let aside = Aside::new()?;
        let ended = child.status();
        drop(aside);
        if let Some(link) = &mut self.link {
            link.signals.forget_keys();
        }
        if let Err(e) = ended {
            let name = shell.display();
            return warned(&format!("telnet: {name}: {}", bu_diag::file_error(&e)));
        }
        Ok(Next::Resume)
    }

    fn open_command(&mut self, given: &[Vec<u8>]) -> io::Result<Next> {
        if self.connected() {
            return quoted("?Already connected to ", &self.host, "");
        }
        let mut list = given.to_vec();
        if list.is_empty() {
            say(b"(to) ")?;
            match self.input.line()? {
                Some(line) => list = words(&line),
                None => {
                    self.input.again();
                    bu_sys::eprintln!("?Name of host was not understood.");
                }
            }
        }
        let mut way = self.given.clone();
        let mut words = list.iter();
        let mut rest = Vec::new();
        let mut complete = true;
        while let Some(word) = words.next() {
            match &word[..] {
                b"-4" => way.four = Some(true),
                b"-6" => way.four = Some(false),
                b"-a" => self.session.toggles.login = true,
                b"-l" | b"-b" => match words.next() {
                    Some(value) if word == b"-l" => way.user = Some(value.clone()),
                    Some(value) => way.local = Some(value.clone()),
                    None => complete = false,
                },
                _ => {
                    rest.push(word);
                    rest.extend(words.by_ref());
                }
            }
        }
        let asks = rest.iter().any(|word| *word == b"?" || *word == b"help");
        if asks || !complete || !(1..=2).contains(&rest.len()) {
            return told("usage: open [-4] [-6] [-l user] [-b addr] [-a] host-name [port]");
        }
        self.way = way;
        self.open(rest[0], rest.get(1).map(|port| &port[..]))
    }

    /// Put the name for the server among the variables: the one that the user gave, or their
    /// own if they want that.
    pub fn introduce(&mut self) {
        let account = || {
            let user = bu_sys::accounts::user_by_id(bu_sys::user_ids().0);
            user.map(|user| user.name)
        };
        let own = || {
            let name = std::env::var_os("USER").map(OsStringExt::into_vec);
            name.or_else(account)
        };
        let name = match &self.way.user {
            Some(name) => Some(name.clone()),
            None if self.session.toggles.login => own(),
            None => None,
        };
        if let Some(name) = name {
            self.session.variables.define(b"USER", &name);
        }
    }

    // What the user sees.

    fn status(&self) -> io::Result<Next> {
        let session = &self.session;
        let mut lines = Vec::new();
        if self.connected() {
            lines.extend([b"Connected to ", &self.host[..], b".\n"].concat());
            let mode = session.mode();
            let local = |on| if on { "Local" } else { "No" };
            let mut text = String::new();
            if session.options.our(LINEMODE).want {
                text += "Operating with LINEMODE option\n";
                text += &format!("{} line editing\n", local(mode.edit));
                text += &format!("{} catching of signals\n", local(mode.trap));
                text += &format!("Special characters are {}\n", source(session.source));
            } else if session.options.their(AHEAD).want {
                text += "Operating in single character mode\nCatching signals locally\n";
            } else {
                text += "Operating in obsolete linemode\n";
            }
            text += if mode.echo { "Local" } else { "Remote" };
            text += " character echo\n";
            if session.options.our(FLOW).want {
                text += &format!("{} flow control\n", local(mode.flow));
            }
            lines.extend(text.into_bytes());
        } else {
            lines.extend(b"No connection.\n");
        }
        say(&lines)?;
        told(&format!(
            "Escape character is '{}'.",
            keys::show(session.keys.escape)
        ))?;
        Ok(Next::Resume)
    }

    fn display(&mut self, words: &[Vec<u8>]) -> io::Result<Next> {
        let toggles: Vec<_> = tables::toggles().collect();
        let keys = tables::KEYS.map(|key| key.0);
        let mut chosen = Vec::new();
        for word in words.iter().filter(|word| !tables::asks(word)) {
            // A word can stand for one of each kind.
            let found = [&toggles[..], &keys].map(|names| {
                let found = tables::find(names.iter().copied(), word);
                if let Choice::One(at) = found {
                    chosen.push(names[at]);
                }
                found
            });
            if found.contains(&Choice::Several) {
                return quoted("?Ambiguous argument '", word, "'.");
            }
            if found == [Choice::None, Choice::None] {
                return quoted("?Unknown argument '", word, "'.");
            }
        }
        if words.is_empty() {
            chosen = [&toggles[..], &keys].concat();
        }
        let mut text = Vec::new();
        for name in chosen {
            if name == "echo" && words.is_empty() {
                text.push(b'\n');
            }
            text.extend(self.shown(name));
        }
        if self.connected() {
            text.extend(self.option_states().into_bytes());
        }
        say(&text)?;
        Ok(Next::Resume)
    }
    /// The line of one key or toggle.
    fn shown(&mut self, name: &str) -> Vec<u8> {
        if name == "tracefile" {
            return [
                format!("{name:16}\"").as_bytes(),
                self.trace_name(),
                b"\"\n",
            ]
            .concat();
        }
        if let Some(key) = self.key(name) {
            return format!("{name:16}[{}]\n", keys::show(key)).into_bytes();
        }
        // The others have nothing to say here.
        let Some((_, _, what)) = tables::TOGGLES.iter().find(|toggle| toggle.0 == name) else {
            return Vec::new();
        };
        match toggle(&mut self.session, name) {
            Some(on) if !what.is_empty() => {
                format!("{} {what}.\n", capital(*on).to_ascii_lowercase()).into_bytes()
            }
            _ => Vec::new(),
        }
    }
    fn trace_name(&self) -> &[u8] {
        let file = self.session.trace.file.as_ref();
        file.map_or(b"(standard output)", |(name, _)| name)
    }
    fn key(&self, name: &str) -> Option<u8> {
        let keys = &self.session.keys;
        Some(match tables::KEYS.iter().find(|key| key.0 == name)?.1 {
            Some(function) => keys.functions[function].value,
            None => match name {
                "echo" => keys.echo,
                "escape" => keys.escape,
                "rlogin" => keys.rlogin,
                _ => return None,
            },
        })
    }
    fn option_states(&self) -> String {
        let table = &self.session.options;
        let mut text = String::new();
        for option in 0..=255 {
            let sides = [
                ("DO", "DONT", "DO_DONT", table.their(option)),
                ("WILL", "WONT", "WILL_WONT", table.our(option)),
            ];
            for (yes, no, both, state) in sides {
                let name = name(option);
                if state.asked > 0 {
                    let want = if state.want { yes } else { no };
                    text += &format!("resp {both} {name}: {}\n", state.asked);
                    text += &format!("want {want:4} {name}\n");
                } else if state.on {
                    text += &format!("     {yes:4} {name}\n");
                }
            }
        }
        text
    }

    // What the user changes.

    fn set(&mut self, words: &[Vec<u8>]) -> io::Result<Next> {
        if words.len() == 1 && tables::asks(&words[0]) {
            return told(&tables::settings_help("enable", true));
        }
        let format = "Format is 'set Name Value'\n'set ?' for help.";
        let Some(word) = words.first().filter(|_| words.len() < 3) else {
            return told(format);
        };
        let name = match tables::setting(word) {
            Ok(name) => name,
            Err(Choice::Several) if words.len() == 1 && tables::starts_a_key(word) => {
                return told(format);
            }
            Err(other) => return unknown("set", word, other),
        };
        if tables::toggles().any(|toggle| toggle == name) {
            let turn = match words.get(1).map(|value| &value[..]) {
                None | Some(b"on") => Turn::On,
                Some(b"off") => Turn::Off,
                Some(_) => {
                    return told("Format is 'set togglename [on|off]'\n'set ?' for help.");
                }
            };
            return self.turn_one(name, turn);
        }
        let Some(value) = words.get(1) else {
            return told(format);
        };
        if name == "tracefile" {
            self.trace_to(value)?;
            let text = [b"tracefile set to \"", self.trace_name(), b"\".\n"].concat();
            say(&text)?;
        } else {
            self.set_key(name, keys::parse(value))?;
        }
        Ok(Next::Resume)
    }
    fn set_key(&mut self, name: &str, value: u8) -> io::Result<()> {
        let session = &mut self.session;
        say(format!("{name} character is '{}'.\n", keys::show(value)).as_bytes())?;
        let function = tables::KEYS
            .iter()
            .find(|key| key.0 == name)
            .and_then(|key| key.1);
        match function {
            Some(function) => {
                let old = session.keys.triplet(function);
                session.keys.set(function, value);
                if session.keys.triplet(function) != old {
                    session.send_keys(Some(function))?;
                }
            }
            None => {
                *match name {
                    "echo" => &mut session.keys.echo,
                    "escape" => &mut session.keys.escape,
                    _ => &mut session.keys.rlogin,
                } = value;
            }
        }
        Ok(())
    }
    pub fn trace_to(&mut self, name: &[u8]) -> io::Result<()> {
        self.session.trace.file = None;
        if name != b"-" {
            match File::create(OsStr::from_bytes(name)) {
                Ok(file) => self.session.trace.file = Some((name.to_vec(), file)),
                Err(_) => drop(warned_of("Cannot open ", name, ".")?),
            }
        }
        Ok(())
    }

    /// The commands unset and toggle.
    fn turn(&mut self, words: &[Vec<u8>], turn: Turn) -> io::Result<Next> {
        let (command, verb) = match turn {
            Turn::Off => ("unset", "disable"),
            _ => ("toggle", "toggle"),
        };
        if words.is_empty() {
            return warned(&format!(
                "Need an argument to '{command}' command.  '{command} ?' for help."
            ));
        }
        for word in words {
            if tables::asks(word) {
                return told(&tables::settings_help(verb, turn == Turn::Off));
            }
            let names: Vec<_> = tables::toggles().collect();
            let found = match tables::find(names.iter().copied(), word) {
                _ if turn == Turn::Off => tables::setting(word),
                Choice::One(at) => Ok(names[at]),
                other => Err(other),
            };
            match found {
                Ok(name) if names.contains(&name) => drop(self.turn_one(name, turn)?),
                Ok("tracefile") => {
                    self.trace_to(b"-")?;
                    say(b"tracefile reset to \"(standard output)\".\n")?;
                }
                Ok(name) => self.set_key(name, 0)?,
                Err(other) => return unknown(command, word, other),
            }
        }
        Ok(Next::Resume)
    }
    fn turn_one(&mut self, name: &str, turn: Turn) -> io::Result<Next> {
        match name {
            "binary" => return self.binary(turn, [true, true]),
            "inbinary" => return self.binary(turn, [true, false]),
            "outbinary" => return self.binary(turn, [false, true]),
            _ => {}
        }
        let Some(on) = toggle(&mut self.session, name) else {
            return Ok(Next::Resume);
        };
        *on = turn.of(*on);
        let on = *on;
        let what = match name {
            "crlf" if on => "send carriage returns as telnet <CR><LF>",
            "crlf" => "send carriage returns as telnet <CR><NUL>",
            _ => tables::TOGGLES
                .iter()
                .find(|toggle| toggle.0 == name)
                .map_or("", |t| t.2),
        };
        let word = if name == "crlf" { "Will" } else { capital(on) };
        say(format!("{word} {what}.\n").as_bytes())?;
        if name == "debug" && on {
            self.debug_now();
        }
        Ok(Next::Resume)
    }
    /// Ask for binary text, or for the usual one, on the way in and on the way out.
    fn binary(&mut self, turn: Turn, ways: [bool; 2]) -> io::Result<Next> {
        let table = &self.session.options;
        let now = match self.connected() {
            true => [table.their(BINARY).want, table.our(BINARY).want],
            false => self.binary,
        };
        let chosen = || ways.into_iter().zip(now).filter(|(way, _)| *way);
        let on = turn.of(chosen().all(|(_, now)| now));
        let same = chosen().all(|(_, now)| now == on);
        let kind = if on { "binary" } else { "network ascii" };
        let text = match (ways, same) {
            ([true, true], false) => format!("Negotiating {kind} mode with remote host."),
            ([true, true], true) => match on {
                true => format!("Already operating in {kind} mode with remote host."),
                false => format!("Already in {kind} mode with remote host."),
            },
            ([true, _], false) => format!("Negotiating {kind} mode on input."),
            ([true, _], true) => format!("Already receiving in {kind} mode."),
            (_, false) => format!("Negotiating {kind} mode on output."),
            (_, true) => format!("Already transmitting in {kind} mode."),
        };
        told(&text)?;
        for ((way, wish), command) in ways
            .into_iter()
            .zip(&mut self.binary)
            .zip([if on { DO } else { DONT }, if on { WILL } else { WONT }])
        {
            if way && self.link.is_some() {
                self.session.ask(command, BINARY)?;
            } else if way {
                *wish = on;
            }
        }
        Ok(Next::Resume)
    }

    fn mode(&mut self, words: &[Vec<u8>]) -> io::Result<Next> {
        let help = "'mode ?' for help.";
        let [word] = words else {
            return told(&format!("'mode' command requires an argument\n{help}"));
        };
        if tables::asks(word) {
            return told(tables::MODE_HELP);
        }
        let names = [
            "character",
            "line",
            "isig",
            "-isig",
            "edit",
            "-edit",
            "softtabs",
            "-softtabs",
            "litecho",
            "-litecho",
        ];
        let at = match tables::find(names.into_iter(), word) {
            Choice::One(at) => at,
            Choice::None => return warned_of("Unknown mode '", word, "' ('mode ?' for help)."),
            Choice::Several => {
                return warned_of("Ambiguous mode '", word, "' ('mode ?' for help).")
            }
        };
        if !self.connected() {
            unconnected()?;
            return told(help);
        }
        let session = &mut self.session;
        match names[at] {
            "character" => {
                if session.linemode() {
                    session.bits = 0;
                    session.ask(WONT, LINEMODE)?;
                    session.options.ours[usize::from(LINEMODE)].on = false;
                }
                session.ask(DO, AHEAD)?;
                session.ask(DO, ECHO)?;
            }
            "line" if !session.linemode() => {
                session.ask(DONT, AHEAD)?;
                session.ask(WILL, LINEMODE)?;
                session.ask(DONT, ECHO)?;
            }
            "line" => {}
            _ if !session.options.our(LINEMODE).want => {
                return told(&format!(
                    "?Need to have LINEMODE option enabled first.\n{help}"
                ));
            }
            name => {
                let bit = [TRAP, EDIT, TABS, LITERAL][at / 2 - 1];
                let new = match name.starts_with('-') {
                    true => session.bits & !bit,
                    false => session.bits | bit,
                };
                if new != session.bits {
                    session.bits = new;
                    session.send_mode()?;
                }
            }
        }
        Ok(Next::Resume)
    }

    fn slc(&mut self, words: &[Vec<u8>]) -> io::Result<Next> {
        let table = [
            ("export", 0, 0),
            ("import", 0, 0),
            ("check", 0, 0),
            ("?", 0, 0),
            ("help", 0, 0),
        ];
        let name = match pick("slc", &table, words) {
            Ok(name) => name,
            Err(next) => return next,
        };
        let session = &mut self.session;
        match name {
            "export" => {
                session.source = Source::Local;
                session.keys.reset(session.terminal.as_ref());
                session.send_keys(None)?;
            }
            "import" => {
                session.source = Source::RemoteDefaults;
                session.request_keys(keys::DEFAULT)?;
            }
            "check" => {
                session.source = Source::Remote;
                session.request_keys(keys::VARIABLE)?;
            }
            _ => drop(told(tables::SLC_HELP)?),
        }
        told(&format!(
            "Special characters are {}",
            source(session.source)
        ))?;
        Ok(Next::Resume)
    }

    /// A command of ~/.telnetrc changes the variables for its connection only.
    fn environ(&mut self, words: &[Vec<u8>], file: bool) -> io::Result<Next> {
        let table = [
            ("define", 2, 2),
            ("undefine", 1, 1),
            ("export", 1, 1),
            ("unexport", 1, 1),
            ("send", 1, 1),
            ("list", 0, 0),
            ("?", 0, 0),
            ("help", 0, 0),
        ];
        let command = match pick("environ", &table, words) {
            Ok(name) => name,
            Err(next) => return next,
        };
        let session = &mut self.session;
        let name = words.get(1).map_or(&b""[..], |name| name);
        let change = |variables: &mut Environ| match command {
            "define" => variables.define(name, &words[2]),
            "undefine" => variables.0.retain(|variable| variable.name != name),
            _ => {
                if let Some(variable) = variables.find(name) {
                    variable.export = command == "export";
                }
            }
        };
        match command {
            "define" | "undefine" | "export" | "unexport" => {
                change(&mut session.variables);
                if !file {
                    change(&mut self.own);
                }
            }
            "send" => {
                let reason = if !session.options.our(ENVIRON).on {
                    "Telnet ENVIRON option not enabled"
                } else if session.variables.find(name).is_none() {
                    "variable not defined"
                } else {
                    session.send_variable(name)?;
                    return Ok(Next::Resume);
                };
                warned_of("Cannot send '", name, &format!("': {reason}"))?;
            }
            "list" => {
                let mut text = Vec::new();
                for variable in &session.variables.0 {
                    text.extend(if variable.export { b"* " } else { b"  " });
                    text.extend(&variable.name);
                    text.resize(
                        text.len() + 20usize.saturating_sub(variable.name.len()),
                        b' ',
                    );
                    text.extend([b" ", &variable.value[..], b"\n"].concat());
                }
                say(&text)?;
            }
            _ => drop(told(tables::ENVIRON_HELP)?),
        }
        Ok(Next::Resume)
    }

    fn send_command(&mut self, words: &[Vec<u8>]) -> io::Result<Next> {
        if words.is_empty() {
            return told("need at least one argument for 'send' command\n'send ?' for help");
        }
        // Nothing goes out before all of it makes sense.
        let mut list = Vec::new();
        let mut rest = words.iter();
        while let Some(word) = rest.next() {
            let names = tables::SEND.iter().map(|(name, ..)| *name);
            let at = match tables::find(names.chain(["?", "help"]), word) {
                Choice::One(at) => at,
                other => {
                    let kind = if other == Choice::None {
                        "Unknown"
                    } else {
                        "Ambiguous"
                    };
                    quoted(&format!("{kind} send argument '"), word, "'")?;
                    return told("'send ?' for help.");
                }
            };
            let Some(&(name, code, _)) = tables::SEND.get(at) else {
                return told(&tables::send_help());
            };
            if name == "getstatus" && self.connected() && !self.session.options.their(STATUS).want {
                return told("Remote side does not support STATUS option");
            }
            let mut option = 0;
            if (WILL..=DONT).contains(&code) {
                let Some(word) = rest.next() else {
                    return warned(&format!(
                        "Need 1 argument to 'send {name}' command.  'send {name} ?' for help."
                    ));
                };
                if word == b"?" || word == b"help" {
                    return told(&tables::options_help(name));
                }
                option = match tables::option(word) {
                    Ok(option) => option,
                    Err(kind) => {
                        let end = format!("': {kind} ('send {name} ?' for help).");
                        return warned_of("'", word, &end);
                    }
                };
                if !self.connected() {
                    return unconnected();
                }
            }
            list.push((name, code, option));
        }
        if !self.connected() {
            unconnected()?;
            return told("'send ?' for help");
        }
        let session = &mut self.session;
        for (name, code, option) in list {
            match name {
                "escape" if session.keys.escape != 0 => session.out.push(session.keys.escape),
                "escape" => {}
                "synch" => session.synch()?,
                "getstatus" => session.request_status()?,
                "do" | "dont" | "will" | "wont" => session.ask(code, option)?,
                _ => session.command(code)?,
            }
        }
        Ok(Next::Resume)
    }

    // Nothing here proves who the user is, or keeps the text secret.

    fn auth(&mut self, words: &[Vec<u8>]) -> io::Result<Next> {
        let table = [
            ("status", 0, 0),
            ("disable", 1, 1),
            ("enable", 1, 1),
            ("?", 0, 0),
            ("help", 0, 0),
        ];
        let name = match pick("auth", &table, words) {
            Ok(name) => name,
            Err(next) => return next,
        };
        match name {
            "status" => {
                told("Authentication disabled")?;
                Ok(Next::Resume)
            }
            "disable" | "enable" if words[1] == b"?" || words[1] == b"help" => told(&format!(
                "auth {name} 'type'\nWhere 'type' is one of:\n\tNULL"
            )),
            // This type is what a server hears when there is no other.
            "disable" | "enable" if words[1].eq_ignore_ascii_case(b"null") => Ok(Next::Resume),
            "disable" | "enable" => quoted("", &words[1], ": invalid authentication type"),
            _ => told(tables::AUTH_HELP),
        }
    }
    fn encrypt(&mut self, words: &[Vec<u8>]) -> io::Result<Next> {
        let table = [
            ("enable", 1, 2),
            ("disable", 1, 2),
            ("type", 1, 2),
            ("start", 0, 1),
            ("stop", 0, 1),
            ("input", 0, 0),
            ("-input", 0, 0),
            ("output", 0, 0),
            ("-output", 0, 0),
            ("status", 0, 0),
            ("?", 0, 0),
            ("help", 0, 0),
        ];
        let name = match pick("encrypt", &table, words) {
            Ok(name) => name,
            Err(next) => return next,
        };
        let word = words.get(1).map_or(&b""[..], |word| word);
        let asks = word == b"?" || word == b"help";
        match name {
            "enable" | "disable" | "type" if asks => told(&format!(
                "Usage: encrypt {name} <type> [input|output]\nValid encryption types:"
            )),
            "enable" | "disable" | "type" => quoted("", word, ": invalid encryption type"),
            "start" | "stop" if asks => told(&format!("Usage: encrypt {name} [input|output]")),
            "status" => Ok(Next::Resume),
            "?" | "help" => told(tables::ENCRYPT_HELP),
            _ if !self.connected() => unconnected(),
            "start" | "input" | "output" => {
                let both = name == "start" && word.is_empty();
                if both || name == "input" || word == b"input" {
                    told("No previous decryption mode, decryption not enabled")?;
                }
                if both || name == "output" || word == b"output" {
                    told("No previous encryption mode, encryption not enabled")?;
                }
                Ok(Next::Stay)
            }
            _ => Ok(Next::Resume),
        }
    }
}

fn source(source: Source) -> &'static str {
    match source {
        Source::Local => "local values",
        Source::Remote => "remote values",
        Source::RemoteDefaults => "remote default values",
    }
}

fn unknown(command: &str, word: &[u8], choice: Choice) -> io::Result<Next> {
    let kind = if choice == Choice::None {
        "unknown"
    } else {
        "ambiguous"
    };
    warned_of(
        "'",
        word,
        &format!("': {kind} argument ('{command} ?' for help)."),
    )
}

fn help(words: &[Vec<u8>]) -> io::Result<Next> {
    if words.is_empty() {
        let mut list = "Commands may be abbreviated.  Commands are:\n\n".to_string();
        for (name, help) in tables::COMMANDS {
            list += &format!("{name:8}\t{help}\n");
        }
        say(list.as_bytes())?;
    }
    for word in words {
        if tables::asks(word) {
            told("print help information")?;
            continue;
        }
        let lists = [&tables::COMMANDS[..], &tables::DEPRECATED];
        let names = |at: usize| lists[at].iter().map(|(name, _)| *name);
        let found = match tables::find(names(0), word) {
            Choice::None => (1, tables::find(names(1), word)),
            found => (0, found),
        };
        match found.1 {
            Choice::One(at) => told(lists[found.0][at].1)?,
            Choice::None => quoted("?Invalid help command ", word, "")?,
            Choice::Several => quoted("?Ambiguous help command ", word, "")?,
        };
    }
    Ok(Next::Stay)
}

#[cfg(test)]
mod tests {
    use super::words;

    #[test]
    fn quotes_keep_words_together() {
        let split = |line: &str| -> Vec<String> {
            let words = words(line.as_bytes()).into_iter();
            words.map(|word| String::from_utf8(word).unwrap()).collect()
        };
        assert_eq!(split("  a  b\tc "), ["a", "b", "c"]);
        assert_eq!(
            split("a 'b \"c' \"\" x\"y z\"w"),
            ["a", "b \"c", "", "xy zw"]
        );
        assert_eq!(split("a \"b c"), ["a", "b c"]);
    }
}
