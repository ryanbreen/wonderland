//! The commands of the user, which go to the server or are done here, and the server's answers.
use crate::{
    lines::Lines,
    words::{first, is_so, number, Words},
};
use bu_assuan::wire;
use bu_diag::file_error;
use bu_pgp::say::{shown, Console};
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    process::{Command, Stdio},
    thread::sleep,
    time::Duration,
};

/// How often a file can run others.
const DEEPEST: usize = 64;

/// The other end.
pub struct Server {
    pub lines: wire::Lines<Box<dyn Read>>,
    pub to: Box<dyn Write>,
    /// The same as a socket, which files can go through.
    pub socket: Option<UnixStream>,
}
/// How the data of the server is shown.
#[derive(Default)]
pub struct Show {
    pub hex: bool,
    pub decode: bool,
    /// Variables stand in the lines.
    pub words: bool,
}
#[derive(Clone, Copy)]
enum Kind {
    Value,
    File,
    Program,
}
/// What the server gets when it asks for something.
struct Answer {
    name: Vec<u8>,
    kind: Kind,
    text: Vec<u8>,
}
enum Data {
    Shown,
    Output,
    To(File),
}
pub struct Session<'a> {
    pub con: &'a Console,
    pub server: Server,
    pub show: Show,
    pub words: Words,
    /// Blanks at the start of a line mean nothing.
    trims: bool,
    answers: Vec<Answer>,
    data: Data,
    /// The remarks of the server are its answer.
    remarks: bool,
    open: Vec<File>,
    inputs: Vec<Lines>,
}
/// Whether there is more to do.
#[derive(PartialEq)]
enum Next {
    More,
    Done,
}

/// Open a file as fopen(3) does with this mode.
fn opened(name: &[u8], mode: &[u8]) -> io::Result<File> {
    let mut how = OpenOptions::new();
    let both = mode.contains(&b'+');
    match mode.first() {
        Some(b'r') => how.read(true).write(both),
        Some(b'w') => how.write(true).read(both).truncate(true),
        Some(b'a') => how.append(true).read(both),
        _ => return Err(io::ErrorKind::InvalidInput.into()),
    };
    if mode[0] != b'r' {
        match mode.contains(&b'x') {
            true => how.create_new(true),
            false => how.create(true),
        };
    }
    how.open(OsStr::from_bytes(name))
}
/// Rows of sixteen bytes, as numbers and as characters.
fn dumped(raw: &[u8]) -> String {
    let mut out = String::new();
    for (at, row) in raw.chunks(16).enumerate() {
        out += &format!("D[{:04X}] ", at * 16);
        for at in 0..16 {
            out += if at == 8 { " " } else { "" };
            out += &row.get(at).map_or("   ".into(), |b| format!(" {b:02X}"));
        }
        let sign = |b: &u8| match b {
            32..=126 => char::from(*b),
            _ => '.',
        };
        let signs: String = row.iter().map(sign).collect();
        out += &format!("   {signs:16}\n");
    }
    out
}
fn padded(name: &[u8]) -> Vec<u8> {
    let mut own = name.to_vec();
    own.resize(own.len().max(20), b' ');
    own.push(b' ');
    own
}

impl<'a> Session<'a> {
    pub fn new(con: &'a Console, server: Server, home: &OsStr, show: Show) -> Self {
        Self {
            con,
            server,
            trims: show.words,
            show,
            words: Words::new(home),
            answers: Vec::new(),
            data: Data::Shown,
            remarks: false,
            open: Vec::new(),
            inputs: Vec::new(),
        }
    }
    /// Take lines from there before all others.
    pub fn read(&mut self, from: Lines) {
        self.inputs.push(from);
    }
    pub fn run(&mut self) -> io::Result<()> {
        while let Some(input) = self.inputs.last_mut() {
            if input.waits() {
                self.con.flush();
            }
            if self.con.is_lost() {
                break;
            }
            let Some(line) = input.next()? else {
                if let Some(Err(e)) = input.typing().map(|own| own.save()) {
                    let why = file_error(&e);
                    self.con
                        .log(format_args!("cannot write the history: {why}"));
                }
                self.inputs.pop();
                continue;
            };
            let line = match self.trims {
                true => line.trim_ascii_start(),
                false => &line,
            };
            let next = match line.strip_prefix(b"/") {
                Some(own) => self.command(own)?,
                None => {
                    let line = self.replaced(line);
                    self.send(&line);
                    Next::More
                }
            };
            for own in std::mem::take(&mut self.words.faults) {
                self.con.log(own);
            }
            if next == Next::Done {
                break;
            }
        }
        for input in &mut self.inputs {
            if let Some(own) = input.typing() {
                let _ = own.save();
            }
        }
        self.con.flush();
        Ok(())
    }
    fn replaced(&mut self, text: &[u8]) -> Vec<u8> {
        match self.show.words {
            true => self.words.replaced(text),
            false => text.to_vec(),
        }
    }

    /// Send a line, and show what comes back.
    fn send(&mut self, line: &[u8]) {
        if line.len() >= wire::LONGEST {
            self.con.log("the line is too long, and was not sent");
            return;
        }
        let whole = [line, b"\n"].concat();
        let done = self.server.to.write_all(&whole);
        if let Err(e) = done.and_then(|()| self.server.to.flush()) {
            let why = file_error(&e);
            self.con.log(format_args!("sending line failed: {why}"));
            return;
        }
        // The server has nothing to say to these.
        if line.is_empty() || line[0] == b'#' {
            return;
        }
        self.remarks = first(line).0.eq_ignore_ascii_case(b"HELP");
        if let Err(why) = self.hear(None) {
            self.con.log(format_args!("receiving line failed: {why}"));
        }
    }
    /// Tell the agent where the user is. What it does not want to know is no fault.
    pub fn greet(&mut self, all: &[String]) {
        for own in all.iter().filter(|own| !own.contains('\n')) {
            let line = format!("OPTION {own}\n");
            if self.tell(line.as_bytes()).is_err() || self.hear(Some(&mut Vec::new())).is_err() {
                return;
            }
        }
    }
    /// The answer to a command, or only its data into `into`.
    fn hear(&mut self, mut into: Option<&mut Vec<u8>>) -> Result<(), String> {
        // Whether the last data has no end of a line.
        let mut is_open = false;
        // Whoever has the data on standard output wants nothing else there.
        let shows = !matches!(self.data, Data::Output);
        loop {
            let line = match self.server.lines.next() {
                Ok(Some(own)) => own,
                Ok(None) => return Err("End of file".into()),
                Err(e) => return Err(file_error(&e)),
            };
            let (word, _) = first(line);
            let is_end = matches!(word, b"OK" | b"ERR");
            if let Some(into) = &mut into {
                if let (b"D", Some(own)) = (word, line.get(2..)) {
                    wire::plain(own, into);
                }
                if word == b"INQUIRE" {
                    self.server
                        .to
                        .write_all(b"CAN\n")
                        .map_err(|e| file_error(&e))?;
                }
                match is_end {
                    true => return Ok(()),
                    false => continue,
                }
            }
            if word != b"D" && std::mem::take(&mut is_open) {
                self.con.out("\n");
            }
            match word {
                b"D" => {
                    let raw = line.get(2..).unwrap_or_default();
                    let mut own = Vec::new();
                    match &mut self.data {
                        Data::Shown if self.show.hex => own.extend(dumped(raw).bytes()),
                        Data::Shown if self.show.decode => {
                            own.extend(b"D ");
                            let mut plain = Vec::new();
                            wire::plain(raw, &mut plain);
                            for (at, part) in plain.split_inclusive(|b| *b == b'\n').enumerate() {
                                own.extend(&b"D "[..if at > 0 { 2 } else { 0 }]);
                                own.extend(part);
                            }
                            is_open = !own.ends_with(b"\n");
                        }
                        Data::Shown => {
                            own.extend(line);
                            own.push(b'\n');
                        }
                        Data::Output => wire::plain(raw, &mut own),
                        Data::To(to) => {
                            wire::plain(raw, &mut own);
                            to.write_all(&own).map_err(|e| file_error(&e))?;
                            own.clear();
                        }
                    }
                    self.con.out(own);
                }
                b"INQUIRE" => {
                    let question = line[b"INQUIRE".len()..].trim_ascii_start().to_vec();
                    // Only told: somebody is asked now, and there is nothing to answer.
                    if first(&question).0 == b"PINENTRY_LAUNCHED" {
                        let done = self.server.to.write_all(b"END\n");
                        done.map_err(|e| file_error(&e))?;
                        continue;
                    }
                    if shows {
                        self.con.line(line);
                    }
                    self.answer(&question)?;
                }
                b"S" | b"OK" | b"ERR" => {
                    if shows {
                        self.con.line(line);
                    } else if word == b"ERR" {
                        self.con.log(String::from_utf8_lossy(line));
                    }
                    if is_end {
                        return Ok(());
                    }
                }
                own if own.first() == Some(&b'#') => {
                    if shows && (self.remarks || self.con.verbose.get() > 0) {
                        self.con.line(line);
                    }
                }
                _ if line.is_empty() => {}
                _ => return Err("Invalid IPC response".into()),
            }
        }
    }
    /// Give the server what it asks for, as it was defined, or nothing.
    fn answer(&mut self, question: &[u8]) -> Result<(), String> {
        let (name, _) = first(question);
        let mut all = self.answers.iter();
        let own = all.find(|own| own.name == name || own.name == b"*");
        let own = own.map(|own| (own.kind, own.text.clone()));
        let end = match own {
            None => &b"CANCEL\n"[..],
            Some((Kind::Value, own)) => {
                let own = self.words.get(&own).unwrap_or_default().to_vec();
                self.give(&mut &own[..])?;
                b"END\n"
            }
            Some((Kind::File, own)) => match File::open(OsStr::from_bytes(&own)) {
                Ok(mut from) => {
                    self.give(&mut from)?;
                    &b"END\n"[..]
                }
                Err(e) => {
                    let (name, why) = (shown(&own), file_error(&e));
                    self.con.log(format_args!("error opening '{name}': {why}"));
                    b"CANCEL\n"
                }
            },
            Some((Kind::Program, own)) => {
                self.con.flush();
                let mut command = Command::new("/bin/sh");
                command.arg("-c").arg(OsStr::from_bytes(&own)).arg("sh");
                let words = question.split(u8::is_ascii_whitespace);
                command.args(words.filter(|own| !own.is_empty()).map(OsStr::from_bytes));
                let child = command.stdin(Stdio::null()).stdout(Stdio::piped()).spawn();
                let mut child = match child {
                    Ok(own) => own,
                    Err(e) => {
                        let why = file_error(&e);
                        self.con.log(format_args!("cannot run sh: {why}"));
                        return self.tell(b"CANCEL\n");
                    }
                };
                let given = match child.stdout.take() {
                    Some(mut from) => self.give(&mut from),
                    None => Ok(()),
                };
                let is_well = child.wait().is_ok_and(|own| own.success());
                given?;
                match is_well {
                    true => &b"END\n"[..],
                    false => b"CAN\n",
                }
            }
        };
        self.tell(end)
    }
    fn tell(&mut self, line: &[u8]) -> Result<(), String> {
        let to = &mut self.server.to;
        let done = to.write_all(line).and_then(|()| to.flush());
        done.map_err(|e| file_error(&e))
    }
    fn give(&mut self, from: &mut dyn Read) -> Result<(), String> {
        let mut room = bu_secret::Secret(vec![0; 1 << 16]);
        loop {
            // Each part ends its line, which is as good as one long one.
            match from.read(&mut room.0) {
                Ok(0) => return Ok(()),
                Ok(count) => {
                    wire::data(&mut self.server.to, &room[..count]).map_err(|e| file_error(&e))?
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(file_error(&e)),
            }
        }
    }

    fn command(&mut self, line: &[u8]) -> io::Result<Next> {
        let (name, raw) = first(line);
        if !matches!(name, b"let" | b"while") {
            let rest = self.replaced(raw);
            return self.simple(name, &rest);
        }
        let Some(input) = self.inputs.last_mut() else {
            return Ok(Next::Done);
        };
        if name == b"while" {
            let condition = match self.show.words {
                true => self.words.replaced(raw),
                false => raw.to_vec(),
            };
            input.begin(true, raw, is_so(&condition))?;
            return Ok(Next::More);
        }
        let (name, value) = first(raw);
        if name.is_empty() {
            return Ok(Next::More);
        }
        let value = self.replaced(value);
        self.words.set(name, value);
        Ok(Next::More)
    }
    fn simple(&mut self, name: &[u8], rest: &[u8]) -> io::Result<Next> {
        let con = self.con;
        let (word, after) = first(rest);
        match name {
            b"bye" => return Ok(Next::Done),
            b"echo" => con.line(rest),
            b"showvar" => {
                for (name, value) in self.words.list() {
                    con.line([&padded(name), value].concat());
                }
            }
            b"definq" | b"definqfile" | b"definqprog" => {
                let kind = match name {
                    b"definq" => Kind::Value,
                    b"definqfile" => Kind::File,
                    _ => Kind::Program,
                };
                let own = Answer {
                    name: word.to_vec(),
                    kind,
                    text: after.trim_ascii_end().to_vec(),
                };
                // The one for all other questions stays last.
                let others = self.answers.iter().position(|own| own.name == b"*");
                let at = others.filter(|_| word != b"*");
                self.answers.insert(at.unwrap_or(self.answers.len()), own);
            }
            b"showdef" => {
                for own in &self.answers {
                    let kind = match own.kind {
                        Kind::Value => b"v ",
                        Kind::File => b"f ",
                        Kind::Program => b"p ",
                    };
                    con.line([&padded(&own.name)[..], kind, &own.text].concat());
                }
            }
            b"cleardef" => self.answers.clear(),
            b"datafile" => {
                self.data = match rest.trim_ascii_end() {
                    b"" => Data::Shown,
                    b"-" => Data::Output,
                    own => match File::create(OsStr::from_bytes(own)) {
                        Ok(own) => Data::To(own),
                        Err(e) => {
                            let (name, why) = (shown(own), file_error(&e));
                            con.log(format_args!("can't open '{name}': {why}"));
                            Data::Shown
                        }
                    },
                }
            }
            b"hex" => self.show.hex = true,
            b"nohex" => self.show.hex = false,
            b"decode" => self.show.decode = true,
            b"nodecode" => self.show.decode = false,
            b"subst" => (self.show.words, self.trims) = (true, true),
            b"nosubst" => self.show.words = false,
            b"open" => {
                let (file, mode) = first(after);
                if let Some(own) = self.opened(file, mode) {
                    let number = own.as_raw_fd().to_string();
                    self.words.set(word, number.into());
                    self.open.push(own);
                }
            }
            b"close" => {
                let own = number(word);
                let count = self.open.len();
                self.open.retain(|one| i64::from(one.as_raw_fd()) != own);
                if self.open.len() == count {
                    con.log("given fd has not been opened");
                }
            }
            b"showopen" => {
                for own in &self.open {
                    con.line(format!("{:<15}", own.as_raw_fd()));
                }
            }
            b"sendfd" => {
                if let Some(own) = self.opened(word, after) {
                    self.send_file(&own);
                }
            }
            b"serverpid" => {
                let mut own = Vec::new();
                match self
                    .tell(b"GETINFO pid\n")
                    .and_then(|()| self.hear(Some(&mut own)))
                {
                    Ok(()) => self.words.server = Some(number(&own)).filter(|own| *own > 0),
                    Err(why) => con.log(format_args!("cannot ask for the process: {why}")),
                }
            }
            b"sleep" => {
                con.flush();
                sleep(Duration::from_secs(1));
            }
            b"run" => {
                let name = rest.trim_ascii_end();
                let own = match self.inputs.len() > DEEPEST {
                    true => Err("too many files run one another".into()),
                    false => File::open(OsStr::from_bytes(name)).map_err(|e| file_error(&e)),
                };
                match own {
                    Ok(own) => self.read(Lines::file(own)),
                    Err(why) => {
                        let name = shown(name);
                        con.log(format_args!("cannot open run file '{name}': {why}"));
                    }
                }
            }
            b"if" => {
                if let Some(input) = self.inputs.last_mut() {
                    input.begin(false, rest, is_so(rest))?;
                }
            }
            b"end" => {
                let input = self.inputs.last();
                let Some(own) = input.and_then(|own| own.end()) else {
                    con.log("stray /end command encountered - ignored");
                    return Ok(Next::More);
                };
                let again = own.map(<[u8]>::to_vec);
                let again = again.is_some_and(|own| is_so(&self.replaced(&own)));
                if let Some(input) = self.inputs.last_mut() {
                    input.ended(again);
                }
            }
            b"history" if rest.trim_ascii_end() == b"--clear" => {
                self.inputs.iter_mut().for_each(Lines::forget);
            }
            b"history" => con.log("Only \"/history --clear\" is supported"),
            b"help" => con.out(include_str!("commands.txt")),
            name => {
                let name = shown(name);
                con.log(format_args!("unknown command '{name}'"));
            }
        }
        Ok(Next::More)
    }
    fn opened(&self, name: &[u8], mode: &[u8]) -> Option<File> {
        let mode = match mode.trim_ascii_end() {
            b"" => b"r",
            own => own,
        };
        let own = opened(name, mode).map_err(|e| {
            let (name, mode, why) = (shown(name), shown(mode), file_error(&e));
            self.con.log(format_args!(
                "can't open '{name}' in \"{mode}\" mode: {why}"
            ));
        });
        own.ok()
    }
    /// Give the server a file that is open here, with a remark that it is on its way.
    fn send_file(&mut self, own: &File) {
        let number = own.as_raw_fd();
        let done = match &self.server.socket {
            None => Err("the server is behind a pipe".into()),
            Some(socket) => {
                let sent = bu_sys::passing::send_file(socket, b'#', own.as_fd());
                let line = format!(" descriptor {number} is in flight\n");
                let sent = sent.and_then(|()| self.server.to.write_all(line.as_bytes()));
                sent.map_err(|e| file_error(&e))
            }
        };
        if let Err(why) = done {
            self.con
                .log(format_args!("sending descriptor {number} failed: {why}"));
        }
    }
}
