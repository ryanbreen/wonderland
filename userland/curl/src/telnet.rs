//! telnet:// (RFC 854). What standard input has goes to the server, and what the
//! server sends is the output, until the server ends the connection. The
//! options of RFC 856, 858, 1073, 1091, 1096, and 1572 are settled on the way.
use super::{
    address::Parts,
    connect, meter,
    options::Options,
    talk::{failed, Talk, URL, WEIRD},
    trace,
    transfer::{sending, transport, Counted, Try, LARGE, TIME, UNREAD},
    Result, BAD,
};
use bu_http::url::Url;
use std::{
    cell::Cell,
    fs::File,
    io::{self, Read, Write},
    os::fd::AsFd,
};

/// The commands of RFC 854.
const SE: u8 = 240;
const SB: u8 = 250;
const WILL: u8 = 251;
const WONT: u8 = 252;
const DO: u8 = 253;
const DONT: u8 = 254;
const IAC: u8 = 255;
/// The options that this side can have.
const BINARY: u8 = 0;
const ECHO: u8 = 1;
const AHEAD: u8 = 3;
const TERMINAL: u8 = 24;
const SIZE: u8 = 31;
const DISPLAY: u8 = 35;
const VARIABLES: u8 = 39;
/// The most bytes of a parameter that a server can send, as in the reference.
const LONGEST: usize = 512;
/// So much, with every byte of it twice, fits into a socket that has any room.
const PIECE: usize = 1 << 10;

/// Whether a transfer is one with this protocol. Its standard input is a
/// conversation, so no one reads it to the end first.
pub(crate) fn talks(opts: &Options, url: &[u8]) -> bool {
    Parts::read(Some(opts), url).scheme == b"telnet"
}

pub(crate) fn telnet(this: &mut Try, url: &Url) -> Result<()> {
    let mut talk = Talk::open(this, url, "telnet", false)?;
    talk.connection.until(this.deadline);
    let result =
        Session::new(this, url).and_then(|mut session| converse(this, &mut talk, &mut session));
    let result = match result {
        Err(error) if error == TIME => Err(failed(TIME.0, "Time-out".into())),
        other => other,
    };
    // A server of this protocol does not know when a transfer ends, so nothing
    // else can use the connection.
    match result {
        Ok(()) => talk.end(this, result),
        Err(_) => {
            talk.close(this);
            result
        }
    }
}

/// Bytes for the server: a file, or standard input as its bytes arrive.
struct Input {
    live: Option<File>,
    /// What is still to go out.
    queue: Vec<u8>,
}
impl Input {
    fn open(this: &Try) -> Result<Self> {
        let named = this.job.upload.as_ref().filter(|_| this.put);
        match this.body {
            Some(body) if named.is_some_and(|name| !typed(name)) => Ok(Self {
                live: None,
                queue: body.bytes.whole()?.into_owned(),
            }),
            _ => Ok(Self {
                live: io::stdin()
                    .as_fd()
                    .try_clone_to_owned()
                    .ok()
                    .map(File::from),
                queue: Vec::new(),
            }),
        }
    }
    /// Take what is there.
    fn read(&mut self) -> Result<()> {
        let mut bytes = [0; 16 << 10];
        let count = match self.live.as_mut().map(|file| file.read(&mut bytes)) {
            Some(Ok(count)) => count,
            Some(Err(error)) if error.kind() == io::ErrorKind::Interrupted => return Ok(()),
            Some(Err(_)) => return Err(UNREAD),
            None => 0,
        };
        if count == 0 {
            // The server can have more to say.
            self.live = None;
        }
        self.queue = bytes[..count].to_vec();
        Ok(())
    }
}
/// Whether -T reads standard input.
pub(crate) fn typed(name: &[u8]) -> bool {
    matches!(name, b"-" | b".")
}
fn doubled(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &byte in bytes {
        out.push(byte);
        if byte == IAC {
            out.push(IAC);
        }
    }
    out
}

fn converse(this: &mut Try, talk: &mut Talk, session: &mut Session) -> Result<()> {
    let opts = this.opts;
    let head = opts.has("head");
    let mut input = Input::open(this)?;
    let written = Cell::new(0);
    let mut quiet = false;
    loop {
        // Both sides have their turn, however much the other one has to say.
        let live = input.live.as_ref().filter(|_| input.queue.is_empty());
        let live = live.map(|file| file.as_fd());
        let sends = !input.queue.is_empty();
        let ready = talk.connection.watch(quiet, sends, live);
        let (room, typed) = ready.map_err(transport)?;
        if typed {
            input.read()?;
        } else if room {
            let count = input.queue.len().min(PIECE);
            let bytes = doubled(&input.queue[..count]);
            talk.give(&bytes).map_err(sending)?;
            input.queue.drain(..count);
            this.info.uploaded += count as u64;
            this.info.asked += bytes.len() as u64;
            meter::sent(count);
        }
        let heard = talk.there();
        quiet = matches!(&heard, Err(error) if error.kind() == io::ErrorKind::WouldBlock);
        match heard {
            Ok(Some(_)) => {}
            Ok(None) => return Ok(()),
            Err(_) if quiet => continue,
            Err(error) => {
                let error = connect::failure(error);
                return Err(match error == TIME {
                    true => error,
                    false => failed(error.0, error.1.into()),
                });
            }
        }
        let bytes = talk.waiting().to_vec();
        talk.consume(bytes.len());
        let mut out = Counted::new(&mut *this.sink, opts, &written);
        let heard = session.read(&bytes, &mut |text| {
            if head {
                return Err(None);
            }
            trace::got(text);
            meter::got(text.len());
            out.write_all(text).map_err(Some)
        });
        this.info.size = written.get();
        let answer = std::mem::take(&mut session.answer);
        if !answer.is_empty() {
            talk.give(&answer).map_err(sending)?;
        }
        heard.map_err(|error| {
            // As in the reference, there is no output that -I allows.
            let Some(error) = error else {
                return WEIRD;
            };
            let error = this.sink.cause(transport(error));
            if error.0 == LARGE.0 {
                trace::info(error.1);
            }
            error
        })?;
    }
}

/// Whether an option is on for one side (RFC 1143). No side ever asks for the
/// end of one here.
#[derive(Clone, Copy, PartialEq, Default)]
enum State {
    #[default]
    Off,
    /// This side asked for it.
    Asked,
    On,
}
/// Where the bytes of the server stand.
#[derive(Clone, Copy, PartialEq)]
enum At {
    Text,
    /// After CR, where NUL has no meaning (RFC 854).
    Return,
    Command,
    /// After WILL, WONT, DO, or DONT.
    Option(u8),
    Parameter,
    ParameterCommand,
}
/// What takes a piece of the text of the server.
type Taker<'a> = dyn FnMut(&[u8]) -> std::result::Result<(), Option<io::Error>> + 'a;

struct Session {
    terminal: Option<Vec<u8>>,
    display: Option<Vec<u8>>,
    /// Each name with its value, if it has one.
    variables: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    size: Option<(u16, u16)>,
    binary: bool,
    at: At,
    own: [State; 256],
    other: [State; 256],
    /// Whether the server settles options, and whether this side asked for its
    /// own after that.
    settles: bool,
    asked: bool,
    parameter: Vec<u8>,
    /// What the server hears next.
    answer: Vec<u8>,
}
impl Default for Session {
    fn default() -> Self {
        Self {
            terminal: None,
            display: None,
            variables: Vec::new(),
            size: None,
            binary: true,
            at: At::Text,
            own: [State::Off; 256],
            other: [State::Off; 256],
            settles: false,
            asked: false,
            parameter: Vec::new(),
            answer: Vec::new(),
        }
    }
}
impl Session {
    fn new(this: &mut Try, url: &Url) -> Result<Self> {
        let mut session = Self::default();
        if let Some((user, _)) = this.login(url)?.filter(|(user, _)| !user.is_empty()) {
            if !user.is_ascii() {
                return Err(BAD);
            }
            // Some of these stand for the start of another variable.
            if user.iter().any(u8::is_ascii_control) {
                return Err(URL);
            }
            session.variables.push((b"USER".to_vec(), Some(user)));
        }
        for option in this.opts.all("telnet-option") {
            session.set(option)?;
        }
        Ok(session)
    }
    /// Take the text of a -t.
    fn set(&mut self, option: &[u8]) -> Result<()> {
        let shown = String::from_utf8_lossy(option);
        let wrong = || failed(49, format!("Syntax error in telnet option: {shown}"));
        let equals = option.iter().position(|b| *b == b'=').ok_or_else(wrong)?;
        let (name, value) = (&option[..equals], &option[equals + 1..]);
        // As in the reference, a value counts only if any server can read it.
        let plain = value.is_ascii();
        match &name.to_ascii_uppercase()[..] {
            b"TTYPE" if plain => self.terminal = Some(value.to_vec()),
            b"XDISPLOC" if plain => self.display = Some(value.to_vec()),
            b"NEW_ENV" if plain => {
                let (name, value) = super::split(value, b',');
                let whole = equals + 1 + name.len() < option.len();
                let value = whole.then(|| value.to_vec());
                self.variables.push((name.to_vec(), value));
            }
            b"TTYPE" | b"XDISPLOC" | b"NEW_ENV" => {}
            b"WS" => self.size = Some(size(value).ok_or_else(wrong)?),
            b"BINARY" => self.binary = number(value).0 == Some(1),
            _ => return Err(failed(48, format!("Unknown telnet option {shown}"))),
        }
        Ok(())
    }
    /// Whether this side takes an option for itself when the server asks.
    fn has(&self, option: u8) -> bool {
        match option {
            BINARY => self.binary,
            AHEAD | SIZE => true,
            TERMINAL => self.terminal.is_some(),
            DISPLAY => self.display.is_some(),
            VARIABLES => !self.variables.is_empty(),
            _ => false,
        }
    }
    /// Whether the server can have an option.
    fn lets(&self, option: u8) -> bool {
        match option {
            BINARY => self.binary,
            ECHO | AHEAD => true,
            _ => false,
        }
    }

    /// Read what came. The text goes to `take`, in pieces between commands.
    fn read(
        &mut self,
        bytes: &[u8],
        take: &mut Taker,
    ) -> std::result::Result<(), Option<io::Error>> {
        // The start of the text that no one took yet.
        let mut start = None;
        for (at, &byte) in bytes.iter().enumerate() {
            let text = match (self.at, byte) {
                (At::Text | At::Return, IAC) => {
                    self.at = At::Command;
                    false
                }
                (At::Return, 0) => {
                    self.at = At::Text;
                    false
                }
                (At::Text | At::Return, _) => {
                    self.at = if byte == b'\r' { At::Return } else { At::Text };
                    true
                }
                (At::Command, IAC) => {
                    self.at = At::Text;
                    true
                }
                (At::Parameter, IAC) => {
                    self.at = At::ParameterCommand;
                    false
                }
                (At::Parameter, _) => {
                    self.keep(byte);
                    false
                }
                (At::ParameterCommand, IAC) => {
                    self.at = At::Parameter;
                    self.keep(byte);
                    false
                }
                (At::ParameterCommand, _) => {
                    self.parameter(byte);
                    false
                }
                (At::Command, _) => {
                    self.command(byte);
                    false
                }
                (At::Option(command), _) => {
                    self.at = At::Text;
                    self.settle(command, byte);
                    false
                }
            };
            if text {
                start.get_or_insert(at);
            } else if let Some(start) = start.take() {
                take(&bytes[start..at])?;
            }
        }
        if let Some(start) = start {
            take(&bytes[start..])?;
        }
        if self.settles && !self.asked {
            self.asked = true;
            self.ask();
        }
        Ok(())
    }
    fn keep(&mut self, byte: u8) {
        if self.parameter.len() < LONGEST {
            self.parameter.push(byte);
        }
    }
    fn command(&mut self, byte: u8) {
        self.at = match byte {
            WILL | WONT | DO | DONT => At::Option(byte),
            SB => {
                self.parameter.clear();
                At::Parameter
            }
            _ => {
                trace::info(&format!("RCVD IAC {}", command(byte)));
                At::Text
            }
        };
    }
    /// Send a command about an option.
    fn say(&mut self, word: u8, option: u8) {
        trace::info(&format!("SENT {} {}", command(word), named(option)));
        self.answer.extend([IAC, word, option]);
    }
    /// The server says what it wants, or answers.
    fn settle(&mut self, word: u8, option: u8) {
        trace::info(&format!("RCVD {} {}", command(word), named(option)));
        self.settles = true;
        let own = matches!(word, DO | DONT);
        let (agrees, yes, no) = match own {
            true => (self.has(option), WILL, WONT),
            false => (self.lets(option), DO, DONT),
        };
        let states = if own { &mut self.own } else { &mut self.other };
        let state = &mut states[usize::from(option)];
        let before = *state;
        let on = matches!(word, WILL | DO);
        *state = match on && (agrees || before != State::Off) {
            true => State::On,
            false => State::Off,
        };
        // An answer goes out only to a change, so that no two sides answer each
        // other for ever.
        match (before, on) {
            (State::Off, true) if agrees => self.say(yes, option),
            (State::Off, true) | (State::On, false) => self.say(no, option),
            _ => {}
        }
        if own && on && option == SIZE && before != State::On {
            let (width, height) = self.size.unwrap_or_default();
            let size = [width.to_be_bytes(), height.to_be_bytes()].concat();
            self.tell(SIZE, &size);
        }
    }
    /// Ask for the options that this side likes to have.
    fn ask(&mut self) {
        for option in 0..=VARIABLES {
            let at = usize::from(option);
            let likes = self.has(option) && (option != SIZE || self.size.is_some());
            if likes && self.own[at] == State::Off {
                self.own[at] = State::Asked;
                self.say(WILL, option);
            }
            let likes = self.lets(option) && option != ECHO;
            if likes && self.other[at] == State::Off {
                self.other[at] = State::Asked;
                self.say(DO, option);
            }
        }
    }

    /// The end of a parameter: SE, or a command that has no place in one.
    fn parameter(&mut self, byte: u8) {
        let end = match byte {
            SE => None,
            _ => {
                let word = command(byte);
                trace::info(&format!("In SUBOPTION processing, RCVD IAC {word}"));
                Some(word)
            }
        };
        let text = std::mem::take(&mut self.parameter);
        show("RCVD", &text, end);
        const IS: u8 = 0;
        let value = match text.first() {
            Some(&TERMINAL) => self.terminal.clone(),
            Some(&DISPLAY) => self.display.clone(),
            Some(&VARIABLES) => {
                let mut all = Vec::new();
                for (name, value) in &self.variables {
                    all.push(0);
                    all.extend(name);
                    if let Some(value) = value {
                        all.push(1);
                        all.extend(value);
                    }
                }
                Some(all)
            }
            _ => None,
        };
        if let (Some(&option), Some(value)) = (text.first(), value) {
            self.tell(option, &[&[IS], &value[..]].concat());
        }
        self.at = At::Text;
        if byte != SE {
            self.command(byte);
        }
    }
    /// Send a parameter.
    fn tell(&mut self, option: u8, text: &[u8]) {
        show("SENT", &[&[option], text].concat(), None);
        self.answer.extend([IAC, SB, option]);
        self.answer.extend(doubled(text));
        self.answer.extend([IAC, SE]);
    }
}

/// The digits at the start of a text, and what follows them.
fn number(text: &[u8]) -> (Option<u16>, &[u8]) {
    let end = text.iter().position(|b| !b.is_ascii_digit());
    let (digits, rest) = text.split_at(end.unwrap_or(text.len()));
    let digits = std::str::from_utf8(digits).ok();
    (digits.and_then(|text| text.parse().ok()), rest)
}
/// The width and the height in "80x24".
fn size(text: &[u8]) -> Option<(u16, u16)> {
    let (width, rest) = number(text);
    let (height, _) = number(rest.strip_prefix(b"x")?);
    Some((width?, height?))
}

/// The names of the commands from 236 up, as the trace of the reference has
/// them.
fn command(byte: u8) -> String {
    const NAMES: [&str; 20] = [
        "EOF", "SUSP", "ABORT", "EOR", "SE", "NOP", "DMARK", "BRK", "IP", "AO", "AYT", "EC", "EL",
        "GA", "SB", "WILL", "WONT", "DO", "DONT", "IAC",
    ];
    let own = byte.checked_sub(236).map(usize::from);
    own.map_or(byte.to_string(), |at| NAMES[at].into())
}
/// The same for the options, whose list IANA keeps.
const NAMES: [&str; 40] = [
    "BINARY",
    "ECHO",
    "RCP",
    "SUPPRESS GO AHEAD",
    "NAME",
    "STATUS",
    "TIMING MARK",
    "RCTE",
    "NAOL",
    "NAOP",
    "NAOCRD",
    "NAOHTS",
    "NAOHTD",
    "NAOFFD",
    "NAOVTS",
    "NAOVTD",
    "NAOLFD",
    "EXTEND ASCII",
    "LOGOUT",
    "BYTE MACRO",
    "DE TERMINAL",
    "SUPDUP",
    "SUPDUP OUTPUT",
    "SEND LOCATION",
    "TERM TYPE",
    "END OF RECORD",
    "TACACS UID",
    "OUTPUT MARKING",
    "TTYLOC",
    "3270 REGIME",
    "X3 PAD",
    "NAWS",
    "TERM SPEED",
    "LFLOW",
    "LINEMODE",
    "XDISPLOC",
    "OLD-ENVIRON",
    "AUTHENTICATION",
    "ENCRYPT",
    "NEW-ENVIRON",
];
fn named(option: u8) -> String {
    match (NAMES.get(usize::from(option)), option) {
        (Some(name), _) => (*name).into(),
        (None, 255) => "EXOPL".into(),
        _ => option.to_string(),
    }
}

/// Text of the server for the terminal of the user, where a control byte could
/// do more than show.
fn tame(text: &[u8]) -> Vec<u8> {
    let harmless = |b: &u8| if b.is_ascii_control() { b'.' } else { *b };
    text.iter().map(harmless).collect()
}

/// Tell the trace about a parameter, in the many lines of the reference.
fn show(way: &str, text: &[u8], end: Option<String>) {
    if !trace::on() {
        return;
    }
    trace::info(&format!("{way} IAC SB "));
    if let Some(end) = end {
        for text in ["(terminated by ", "IAC ", &end, ", not IAC SE) "] {
            trace::info(text);
        }
    }
    let Some((&option, rest)) = text.split_first() else {
        trace::info("(Empty suboption?)");
        return;
    };
    let name = named(option);
    trace::info(&match option {
        TERMINAL | DISPLAY | VARIABLES | SIZE => name,
        _ if usize::from(option) < NAMES.len() => format!("{name} (unsupported)"),
        _ => format!("{option} (unknown)"),
    });
    if option == SIZE {
        if let [a, b, c, d, ..] = *rest {
            let (width, height) = (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]));
            trace::info(&format!("Width: {width} ; Height: {height}"));
        }
        return;
    }
    let what = rest.first().copied();
    match what {
        Some(0) => trace::info(" IS"),
        Some(1) => trace::info(" SEND"),
        Some(2) => trace::info(" INFO/REPLY"),
        Some(3) => trace::info(" NAME"),
        _ => {}
    }
    let rest = rest.get(1..).unwrap_or_default();
    match option {
        TERMINAL | DISPLAY => trace::note(&[b" \"", &tame(rest)[..], b"\""].concat()),
        VARIABLES if what == Some(0) => {
            trace::info(" ");
            for byte in rest.iter().skip(1) {
                match byte {
                    0 => trace::info(", "),
                    1 => trace::info(" = "),
                    _ => trace::note(&tame(&[*byte])),
                }
            }
        }
        VARIABLES => {}
        _ => rest
            .iter()
            .for_each(|byte| trace::info(&format!(" {byte:02x}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// The text and the answers to some bytes, however they are cut.
    fn heard(session: impl Fn() -> Session, bytes: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let read = |parts: [&[u8]; 2]| {
            let (mut session, mut out) = (session(), Vec::new());
            for part in parts.iter().filter(|part| !part.is_empty()) {
                let mut take = |text: &[u8]| {
                    out.extend(text);
                    Ok(())
                };
                assert!(session.read(part, &mut take).is_ok());
            }
            (out, session.answer)
        };
        let whole = read([bytes, b""]);
        for at in 0..bytes.len() {
            let (start, end) = bytes.split_at(at);
            assert_eq!(read([start, end]).0, whole.0);
        }
        whole
    }
    #[test]
    fn text() {
        let bytes = b"a\r\0b\r\nc\xff\xf1d\xff\xffe\xff\xfa\x18\x01\xff\xfff\xff\xf0g\r\xff\xf9\0";
        assert_eq!(
            heard(Session::default, bytes),
            (b"a\rb\r\ncd\xffeg\r\0".to_vec(), Vec::new())
        );
    }
    #[test]
    fn options() {
        let set = |options: &'static [&[u8]]| {
            move || {
                let mut session = Session {
                    asked: true,
                    ..Session::default()
                };
                options.iter().for_each(|o| session.set(o).unwrap());
                session
            }
        };
        let none = set(&[]);
        // Nothing answers a state that stays as it is.
        let bytes = b"\xff\xfb\x01\xff\xfb\x01\xff\xfc\x01\xff\xfc\x01\xff\xfd\x01\xff\xfe\x01";
        assert_eq!(
            heard(none, bytes).1,
            b"\xff\xfd\x01\xff\xfe\x01\xff\xfc\x01"
        );
        let sized = set(&[b"ws=255x24"]);
        assert_eq!(
            heard(sized, b"\xff\xfd\x1f").1,
            b"\xff\xfb\x1f\xff\xfa\x1f\x00\xff\xff\x00\x18\xff\xf0"
        );
        let all = set(&[b"TTYPE=vt", b"NEW_ENV=A,b,c", b"NEW_ENV=D"]);
        assert_eq!(
            heard(all, b"\xff\xfa\x18\x01\xff\xf0\xff\xfa\x27\x01\xff\xf0").1,
            b"\xff\xfa\x18\0vt\xff\xf0\xff\xfa\x27\0\0A\x01b,c\0D\xff\xf0"
        );
        // A command ends a parameter that has no end, and counts itself.
        assert_eq!(
            heard(all, b"\xff\xfa\x18\x01\xff\xfd\x01").1,
            b"\xff\xfa\x18\0vt\xff\xf0\xff\xfc\x01"
        );
        let mut session = Session::default();
        for (option, status) in [
            (&b"TTYPE"[..], 49),
            (b"WS=80", 49),
            (b"WS=65536x1", 49),
            (b"=a", 48),
        ] {
            assert_eq!(session.set(option).unwrap_err().0, status);
        }
    }
}
