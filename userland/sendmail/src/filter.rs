//! Mail filters (milters): programs of their own that hear of each client and each message, and may
//! refuse or change it. What the filters can do and when they are called is in the manual pages of
//! the filter library, and how the lines X and InputMailFilters name them in the Installation and
//! Operation Guide. The form of what goes over the connection comes from records of a server and a
//! filter talking to each other: a size of four bytes, a letter, and its data.
use crate::{address, options, relay::Reply, saved::Saved, shown};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    io::{self, BufRead, Read, Seek, SeekFrom, Write},
    net::TcpStream,
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::PathBuf,
    time::{Duration, Instant},
};

/// The version that this server speaks.
const VERSION: u32 = 6;
/// The first versions in which a filter hears of commands that nobody knows, and of DATA.
const UNKNOWN: u32 = 3;
const DATA: u32 = 4;
/// What a filter may do to a message, by the constants of the library.
mod act {
    pub const ADD: u32 = 1;
    pub const BODY: u32 = 2;
    pub const TO: u32 = 4;
    pub const NOT_TO: u32 = 8;
    pub const CHANGE: u32 = 0x10;
    pub const HOLD: u32 = 0x20;
    pub const FROM: u32 = 0x40;
    pub const TO_WITH: u32 = 0x80;
    pub const LISTS: u32 = 0x100;
    pub const ALL: u32 = ADD | BODY | TO | NOT_TO | CHANGE | HOLD | FROM | TO_WITH | LISTS;
}
/// What a filter need not hear of, what it does not answer, and what else it asks for.
mod step {
    pub const NO_CONNECT: u32 = 1;
    pub const NO_HELLO: u32 = 2;
    pub const NO_MAIL: u32 = 4;
    pub const NO_RECIPIENT: u32 = 8;
    pub const NO_BODY: u32 = 0x10;
    pub const NO_FIELDS: u32 = 0x20;
    pub const NO_HEAD: u32 = 0x40;
    pub const QUIET_FIELDS: u32 = 0x80;
    pub const NO_UNKNOWN: u32 = 0x100;
    pub const NO_DATA: u32 = 0x200;
    pub const SKIP: u32 = 0x400;
    pub const REFUSED: u32 = 0x800;
    pub const QUIET_CONNECT: u32 = 0x1000;
    pub const QUIET_HELLO: u32 = 0x2000;
    pub const QUIET_MAIL: u32 = 0x4000;
    pub const QUIET_RECIPIENT: u32 = 0x8000;
    pub const QUIET_DATA: u32 = 0x1_0000;
    pub const QUIET_UNKNOWN: u32 = 0x2_0000;
    pub const QUIET_HEAD: u32 = 0x4_0000;
    pub const QUIET_BODY: u32 = 0x8_0000;
    /// Values come with the blank in front of them.
    pub const BLANKS: u32 = 0x10_0000;
    pub const ALL: u32 = 0x1f_ffff;
}

/// The largest answer, and how much of a body goes at once.
const MOST: usize = 1 << 20;
const PART: usize = 65535;
/// The largest answer to the greeting, which can have lists of macros.
const GREETING: usize = 1 << 16;
/// How much all macros of one step can have, with their names. The largest that a client chooses is a
/// field of the header, and the others are short, so no client gets there.
const MACROS: usize = 1 << 18;
/// How much one filter can change in a message besides the body, how much all of them can, and how long
/// one can say that it is not done yet.
const CHANGES: usize = 1 << 20;
const ALL_CHANGES: usize = 4 << 20;
const LONGEST: Duration = Duration::from_secs(1800);
/// The largest header, and the longest line in it (RFC 5322, section 2.1.1).
const HEADER: usize = 1 << 16;
const LINE: usize = 998;

/// What becomes of a client when a filter fails.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// Go on without the filter.
    Pass,
    Refuse,
    Later,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Place {
    Host(String, u16, bool),
    Local(PathBuf),
}
/// A line with X.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub name: String,
    place: Place,
    missing: Missing,
    /// How long to wait for the connection, for room to send, for an answer, and for the one to a
    /// whole message.
    connect: Duration,
    send: Duration,
    read: Duration,
    end: Duration,
}
impl Filter {
    /// Read such a line, without its letter.
    pub fn parse(line: &[u8]) -> Result<Self, String> {
        let text = String::from_utf8_lossy(line);
        let mut fields = text.split(',').map(str::trim);
        let name = fields.next().unwrap_or_default();
        let wrong = |what: &str| format!("X{}: {}", name.escape_debug(), what.escape_debug());
        if name.is_empty() || name.contains(|c: char| c.is_control() || c.is_whitespace()) {
            return Err(wrong("a filter needs a name"));
        }
        let mut place = None;
        let mut found = Self {
            name: name.into(),
            place: Place::Local(PathBuf::new()),
            missing: Missing::Pass,
            connect: Duration::from_secs(300),
            send: Duration::from_secs(10),
            read: Duration::from_secs(10),
            end: Duration::from_secs(300),
        };
        for field in fields.filter(|field| !field.is_empty()) {
            let (key, value) = field
                .split_once('=')
                .ok_or_else(|| wrong(&format!("= expected in {field}")))?;
            let value = value.trim();
            match key.chars().next() {
                Some('S') => {
                    place = Some(spot(value).ok_or_else(|| wrong(&format!("no socket: {value}")))?)
                }
                Some('F') => {
                    for flag in value.chars() {
                        found.missing = match flag {
                            'R' => Missing::Refuse,
                            'T' => Missing::Later,
                            _ => return Err(wrong(&format!("the flag {flag} is not known"))),
                        }
                    }
                }
                Some('T') => {
                    for part in value
                        .split(';')
                        .map(str::trim)
                        .filter(|part| !part.is_empty())
                    {
                        let odd = || wrong(&format!("no time: {part}"));
                        let (key, time) = part.split_once(':').ok_or_else(odd)?;
                        let time = options::seconds(time.trim().as_bytes(), 1).ok_or_else(odd)?;
                        let time = Duration::from_secs(time.unsigned_abs());
                        match key.trim() {
                            // The system has a limit of its own for this one, which is minutes.
                            "C" if time.is_zero() => {}
                            "C" => found.connect = time,
                            _ if time.is_zero() => return Err(odd()),
                            "S" => found.send = time,
                            "R" => found.read = time,
                            "E" => found.end = time,
                            _ => return Err(odd()),
                        }
                    }
                }
                _ => return Err(wrong(&format!("unknown field {key}"))),
            }
        }
        found.place = place.ok_or_else(|| wrong("a filter needs a socket"))?;
        Ok(found)
    }
}
fn spot(value: &str) -> Option<Place> {
    let (kind, rest) = value.split_once(':')?;
    let rest = rest.trim();
    match kind.trim() {
        "local" | "unix" if rest.starts_with('/') => {
            Some(Place::Local(OsStr::from_bytes(rest.as_bytes()).into()))
        }
        kind @ ("inet" | "inet6") => {
            let (port, host) = rest.split_once('@')?;
            let host = host.trim().trim_start_matches('[').trim_end_matches(']');
            let host = host.strip_prefix("IPv6:").unwrap_or(host);
            let port = bu_inet::service(port.trim().as_bytes(), b"tcp")
                .ok()
                .filter(|port| *port > 0)?;
            (!host.is_empty()).then(|| Place::Host(host.into(), port, kind == "inet6"))
        }
        _ => None,
    }
}

/// When a filter hears of something. The numbers are those of the library for the lists of macros.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Connect,
    Hello,
    Mail,
    Recipient,
    Data,
    End,
    Head,
}
/// The names of the macros that go to each filter at each stage.
pub type Macros = [Vec<String>; 7];
/// What a macro stands for now.
pub type Look<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The names of macros, each of them once.
pub fn macros(text: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut found = names(text);
    found.retain(|name| seen.insert(name.clone()));
    found
}
/// The names in an option or a filter's own list.
pub fn names(text: &str) -> Vec<String> {
    let words = text
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|word| !word.is_empty());
    words.map(String::from).collect()
}

/// What the filters say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Go,
    No(Reply),
    /// Take the message, and forget it.
    Discard,
}

/// One change of a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// A new field, at the end or at this place.
    Add(Option<usize>, Vec<u8>, Vec<u8>),
    /// The field of this name with this number has another value, or goes if there is none.
    Set(usize, Vec<u8>, Option<Vec<u8>>),
    To(Vec<u8>, Vec<u8>),
    NotTo(Vec<u8>),
    From(Vec<u8>, Vec<u8>),
    /// Keep the message until somebody looks at it.
    Hold(String),
}
/// What a filter does to a message.
#[derive(Default)]
pub struct Work {
    pub changes: Vec<Change>,
    pub body: Option<Saved>,
}

/// A field of the header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// With its name, and without the end of its last line.
    pub text: Vec<u8>,
    /// Whether this server added it, so that no filter hears of it.
    pub added: bool,
    /// Whether a filter took it out. Until that filter is done, the others keep their numbers.
    pub gone: bool,
}
impl Field {
    pub fn new(text: Vec<u8>, added: bool) -> Self {
        Self {
            text,
            added,
            gone: false,
        }
    }
}

trait Stream: Read + Write {
    /// Wait so long for something to read.
    fn patience(&self, limit: Duration) -> io::Result<()>;
    /// Tell the other end at once that this one has all that came, because more is to come.
    fn confirm(&self) {}
}
impl Stream for TcpStream {
    fn patience(&self, limit: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(limit))
    }
    /// A filter that sends its changes one by one waits for this after the first one, and the system
    /// would hold it back for 40 ms (RFC 1122, section 4.2.3.2, and RFC 896).
    #[cfg(target_os = "linux")]
    fn confirm(&self) {
        let _ = std::os::linux::net::TcpStreamExt::set_quickack(self, true);
    }
}
impl Stream for UnixStream {
    fn patience(&self, limit: Duration) -> io::Result<()> {
        self.set_read_timeout(Some(limit))
    }
}

fn odd(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

/// The connection to one filter, for one client.
struct Channel {
    filter: Filter,
    /// None when the filter has nothing more to do with this client.
    link: Option<Box<dyn Stream>>,
    /// Whether that is so because it failed.
    failed: bool,
    acts: u32,
    steps: u32,
    lists: [Option<Vec<String>>; 7],
    /// Whether it knows of a message, and whether it has nothing more to do with it.
    inside: bool,
    rests: bool,
}

/// An answer of a filter.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Go,
    Accept,
    Skip,
    Refuse,
    Later,
    Discard,
    Own(Reply),
}

impl Channel {
    fn open(filter: Filter) -> Self {
        Self {
            filter,
            link: None,
            failed: false,
            acts: 0,
            steps: 0,
            lists: Default::default(),
            inside: false,
            rests: false,
        }
    }

    fn begin(&mut self) -> io::Result<()> {
        let limit = self.filter.connect;
        let link: Box<dyn Stream> = match &self.filter.place {
            Place::Host(host, port, six) => {
                let mut all = bu_inet::endpoints(host.as_bytes(), *port)?;
                all.retain(|one| one.is_ipv6() == *six);
                let stream =
                    bu_inet::try_addresses(&all, |one| bu_inet::connect(one, Some(limit)))?;
                stream.set_nodelay(true)?;
                stream.set_write_timeout(Some(self.filter.send))?;
                Box::new(stream)
            }
            Place::Local(path) => {
                let until = Instant::now() + limit;
                loop {
                    let socket = bu_sys::socket::create_local()?;
                    match bu_sys::socket::connect_local(socket.as_fd(), path) {
                        Ok(()) => {
                            let stream = UnixStream::from(socket);
                            stream.set_nonblocking(false)?;
                            stream.set_write_timeout(Some(self.filter.send))?;
                            break Box::new(stream);
                        }
                        // Too many others wait there.
                        Err(e)
                            if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < until =>
                        {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        Err(e) => return Err(address::named(path, &e)),
                    }
                }
            }
        };
        self.link = Some(link);
        self.agree()
    }

    /// Hear what the filter wants to do, and what it wants to know.
    fn agree(&mut self) -> io::Result<()> {
        let mut said = Vec::new();
        for number in [VERSION, act::ALL, step::ALL] {
            said.extend(number.to_be_bytes());
        }
        self.put(b'O', &[&said])?;
        let (letter, data) = self.get(Instant::now() + self.filter.read, GREETING)?;
        let mut rest = &data[..];
        let mut number = || {
            let (head, more) = rest.split_first_chunk::<4>()?;
            rest = more;
            Some(u32::from_be_bytes(*head))
        };
        let (version, acts, steps) = (number(), number(), number());
        // The library answers so when the filter gives up at once.
        let (b'O', Some(version), Some(acts), Some(steps)) = (letter, version, acts, steps) else {
            return Err(odd("no agreement"));
        };
        if version < 2 || acts & !act::ALL != 0 || steps & !step::ALL != 0 {
            return Err(odd("it wants what this server does not have"));
        }
        // An older filter has no word for what came later, and cannot say that it does not want it.
        let mut unknown = 0;
        if version < UNKNOWN {
            unknown |= step::NO_UNKNOWN;
        }
        if version < DATA {
            unknown |= step::NO_DATA;
        }
        (self.acts, self.steps) = (acts, steps | unknown);
        while let Some((stage, more)) = rest.split_first_chunk::<4>() {
            let stage = usize::try_from(u32::from_be_bytes(*stage)).unwrap_or(usize::MAX);
            let end = more
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| odd("a damaged list of macros"))?;
            let list = self
                .lists
                .get_mut(stage)
                .ok_or_else(|| odd("a list of macros for no stage"))?;
            *list = Some(macros(&String::from_utf8_lossy(&more[..end])));
            rest = &more[end + 1..];
        }
        Ok(())
    }

    fn put(&mut self, letter: u8, parts: &[&[u8]]) -> io::Result<()> {
        self.put_after(Vec::new(), letter, parts)
    }
    /// Send something, and in front of it what is packed already.
    fn put_after(&mut self, mut whole: Vec<u8>, letter: u8, parts: &[&[u8]]) -> io::Result<()> {
        pack(&mut whole, letter, parts)?;
        let link = self.link.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        link.write_all(&whole).map_err(slow)
    }

    /// Read an answer that is no larger than this, until then.
    fn get(&mut self, until: Instant, most: usize) -> io::Result<(u8, Vec<u8>)> {
        let (letter, size) = self.head(until)?;
        if size > most {
            return Err(odd("an answer that is too large"));
        }
        Ok((letter, self.data(size, until)?))
    }
    /// The letter of the next answer, and the size of what follows it.
    fn head(&mut self, until: Instant) -> io::Result<(u8, usize)> {
        let mut head = [0; 5];
        self.fill(&mut head, until)?;
        let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if !(1..=MOST).contains(&size) {
            return Err(odd("an answer without a size that can be"));
        }
        Ok((head[4], size - 1))
    }
    fn data(&mut self, size: usize, until: Instant) -> io::Result<Vec<u8>> {
        let mut data = vec![0; size];
        self.fill(&mut data, until)?;
        Ok(data)
    }
    fn fill(&mut self, out: &mut [u8], until: Instant) -> io::Result<()> {
        let link = self.link.as_mut().ok_or(io::ErrorKind::NotConnected)?;
        let mut have = 0;
        while have < out.len() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::from(io::ErrorKind::TimedOut));
            }
            match link.patience(left) {
                // macOS says so when the other end is gone, and what it said before is still there.
                Err(e) if cfg!(target_os = "macos") && e.kind() == io::ErrorKind::InvalidInput => {}
                done => done?,
            }
            match link.read(&mut out[have..]) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(size) => have += size,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(slow(e)),
            }
        }
        Ok(())
    }

    /// Tell the filter something, and hear what it says to that. It gets the macros first.
    fn ask(
        &mut self,
        stage: Option<Stage>,
        letter: u8,
        parts: &[&[u8]],
        quiet: u32,
        own: &Macros,
        look: Look<'_>,
    ) -> io::Result<Answer> {
        let told = match stage {
            Some(stage) => self.told(stage, letter, own, look)?,
            None => Vec::new(),
        };
        self.put_after(told, letter, parts)?;
        if self.steps & quiet != 0 {
            return Ok(Answer::Go);
        }
        let start = Instant::now();
        loop {
            match self.get(Instant::now() + self.filter.read, MOST)? {
                // It is not done yet.
                (b'p', _) if start.elapsed() < LONGEST => {}
                (letter, data) => {
                    return answer(letter, &data)?
                        .ok_or_else(|| odd("an answer that has no meaning"))
                }
            }
        }
    }
    /// The macros of a step, packed.
    fn told(&self, stage: Stage, letter: u8, own: &Macros, look: Look<'_>) -> io::Result<Vec<u8>> {
        let list = self.lists[stage as usize]
            .as_ref()
            .unwrap_or(&own[stage as usize]);
        let mut whole = Vec::new();
        if list.is_empty() {
            return Ok(whole);
        }
        let mut out = Vec::new();
        for name in list {
            if let Some(value) = look(name) {
                if out.len() + name.len() + value.len() + 2 > MACROS {
                    return Err(odd("too many macros"));
                }
                for text in [name, &value] {
                    out.extend(text.bytes().filter(|&b| b != 0));
                    out.push(0);
                }
            }
        }
        pack(&mut whole, b'D', &[&[letter], &out])?;
        Ok(whole)
    }

    /// Whether the filter has a word in the message.
    fn listens(&self) -> bool {
        self.link.is_some() && self.inside && !self.rests
    }
    /// The filter has nothing more to do with this client.
    fn leave(&mut self) {
        if self.link.is_some() {
            let _ = self.put(b'Q', &[]);
            self.link = None;
        }
    }
    /// The message is over before its end.
    fn abort(&mut self) -> io::Result<()> {
        let listens = self.listens();
        (self.inside, self.rests) = (false, false);
        if listens {
            self.put(b'A', &[])?;
        }
        Ok(())
    }

    /// Give it a whole message, and hear what it does to it. The new body can have the size `most`, and
    /// the other changes what is `left`.
    fn message(
        &mut self,
        fields: &[Field],
        text: &mut Saved,
        start: u64,
        (most, left): (u64, &mut usize),
        own: &Macros,
        look: Look<'_>,
    ) -> io::Result<(Answer, Work)> {
        let done = |answer| Ok((answer, Work::default()));
        if self.steps & step::NO_FIELDS == 0 {
            for Field { text: field, .. } in
                fields.iter().filter(|field| !field.added && !field.gone)
            {
                let colon = field.iter().position(|&b| b == b':').unwrap_or(field.len());
                let mut value = field.get(colon + 1..).unwrap_or_default();
                if self.steps & step::BLANKS == 0 {
                    value = value.strip_prefix(b" ").unwrap_or(value);
                }
                let value: Vec<u8> = value
                    .iter()
                    .copied()
                    .filter(|b| !matches!(b, 0 | b'\r'))
                    .collect();
                match self.ask(
                    None,
                    b'L',
                    &[&field[..colon], b"\0", &value, b"\0"],
                    step::QUIET_FIELDS,
                    own,
                    look,
                )? {
                    Answer::Go | Answer::Skip => {}
                    other => return done(other),
                }
            }
        }
        if self.steps & step::NO_HEAD == 0 {
            match self.ask(Some(Stage::Head), b'N', &[], step::QUIET_HEAD, own, look)? {
                Answer::Go | Answer::Skip => {}
                other => return done(other),
            }
        }
        if self.steps & step::NO_BODY == 0 {
            let mut input = text.text()?;
            input.seek(SeekFrom::Start(start))?;
            let mut part = Vec::with_capacity(PART);
            let mut over = false;
            while !over {
                // Lines end on the wire as they do in SMTP.
                while part.len() < PART {
                    let have = input.fill_buf()?;
                    if have.is_empty() {
                        over = true;
                        break;
                    }
                    let mut used = 0;
                    for &b in have {
                        let room = PART - part.len();
                        if room < 2 {
                            break;
                        }
                        if b == b'\n' {
                            part.push(b'\r');
                        }
                        part.push(b);
                        used += 1;
                    }
                    input.consume(used);
                    if used == 0 {
                        break;
                    }
                }
                if part.is_empty() {
                    break;
                }
                match self.ask(None, b'B', &[&part], step::QUIET_BODY, own, look)? {
                    Answer::Go => {}
                    // It knows enough, and still has a word at the end.
                    Answer::Skip if self.steps & step::SKIP != 0 => break,
                    other => return done(other),
                }
                part.clear();
            }
        }
        let told = self.told(Stage::End, b'E', own, look)?;
        self.put_after(told, b'E', &[])?;
        self.end(most, left)
    }

    /// Hear what it does to the message, and its last word.
    fn end(&mut self, most: u64, left: &mut usize) -> io::Result<(Answer, Work)> {
        let mut changes = Vec::new();
        let mut own = CHANGES;
        let start = Instant::now();
        let mut until = start + self.filter.end;
        let mut next = |this: &mut Self| -> io::Result<(u8, Vec<u8>)> {
            loop {
                let limit = until.min(start + LONGEST);
                let (letter, size) = this.head(limit)?;
                if letter == b'p' {
                    this.data(size, limit)?;
                    until = Instant::now() + this.filter.end;
                    continue;
                }
                let needs = match letter {
                    b'h' | b'i' => act::ADD,
                    b'm' => act::CHANGE,
                    b'+' => act::TO,
                    b'2' => act::TO_WITH,
                    b'-' => act::NOT_TO,
                    b'e' => act::FROM,
                    b'q' => act::HOLD,
                    b'b' => act::BODY,
                    _ => return Ok((letter, this.data(size, limit)?)),
                };
                if this.acts & needs == 0 {
                    return Err(odd("a change that it did not ask for before"));
                }
                if letter != b'b' {
                    // What is not allowed takes no memory.
                    let cost = size + 64;
                    if cost > own.min(*left) {
                        return Err(odd("too many changes"));
                    }
                    (own, *left) = (own - cost, *left - cost);
                }
                let data = this.data(size, limit)?;
                if let Some(link) = &this.link {
                    link.confirm();
                }
                if letter == b'b' {
                    return Ok((letter, data));
                }
                changes.push(change(letter, &data).ok_or_else(|| odd("a damaged change"))?);
            }
        };
        let (mut letter, mut data) = next(self)?;
        let mut body = None;
        if letter == b'b' {
            // The parts of the new body can come between other changes.
            let mut trouble = None;
            let mut size = 0u64;
            body = Some(Saved::new(false, |out| {
                let mut lines = Lines::default();
                while letter == b'b' {
                    size += data.len() as u64;
                    if size > most {
                        trouble = Some(odd("a body that is too large"));
                        return Ok(());
                    }
                    lines.write(&data, out)?;
                    match next(self) {
                        Ok(found) => (letter, data) = found,
                        Err(e) => {
                            trouble = Some(e);
                            return Ok(());
                        }
                    }
                }
                lines.end(out)
            })?);
            if let Some(e) = trouble {
                return Err(e);
            }
        }
        let answer = answer(letter, &data)?.ok_or_else(|| odd("an answer that has no meaning"))?;
        Ok((answer, Work { changes, body }))
    }
}
/// Add a letter and its data, with their size in front of them.
fn pack(whole: &mut Vec<u8>, letter: u8, parts: &[&[u8]]) -> io::Result<()> {
    let size: usize = 1 + parts.iter().map(|part| part.len()).sum::<usize>();
    whole.extend(u32::try_from(size).map_err(io::Error::other)?.to_be_bytes());
    whole.push(letter);
    parts.iter().for_each(|part| whole.extend_from_slice(part));
    Ok(())
}
/// A limit that is over is the same as one that std tells in another way.
fn slow(e: io::Error) -> io::Error {
    match e.kind() {
        io::ErrorKind::WouldBlock => io::ErrorKind::TimedOut.into(),
        _ => e,
    }
}

/// The lines of a new body, with the ends that a message has in the queue.
#[derive(Default)]
struct Lines {
    /// Whether the last byte was a carriage return.
    held: bool,
    /// Whether the last line has no end.
    open: bool,
}
impl Lines {
    fn write(&mut self, data: &[u8], out: &mut dyn Write) -> io::Result<()> {
        for piece in data.split_inclusive(|b| matches!(b, b'\r' | b'\n')) {
            // Both together end one line.
            if std::mem::take(&mut self.held) && piece == b"\n" {
                continue;
            }
            match piece.split_last() {
                Some((b'\r', line)) => {
                    out.write_all(line)?;
                    out.write_all(b"\n")?;
                    self.held = true;
                }
                _ => out.write_all(piece)?,
            }
            self.open = !matches!(piece.last(), Some(b'\r' | b'\n'));
        }
        Ok(())
    }
    fn end(self, out: &mut dyn Write) -> io::Result<()> {
        if self.open {
            out.write_all(b"\n")?;
        }
        Ok(())
    }
}

/// The meaning of an answer, or none for another letter.
fn answer(letter: u8, data: &[u8]) -> io::Result<Option<Answer>> {
    Ok(Some(match letter {
        b'c' => Answer::Go,
        b'a' => Answer::Accept,
        b's' => Answer::Skip,
        b'r' => Answer::Refuse,
        b't' => Answer::Later,
        b'd' => Answer::Discard,
        b'y' => Answer::Own(reply(data).ok_or_else(|| odd("a damaged answer"))?),
        _ => return Ok(None),
    }))
}
/// An answer in the words of the filter, of one line or several.
fn reply(data: &[u8]) -> Option<Reply> {
    let text = String::from_utf8_lossy(data.strip_suffix(b"\0").unwrap_or(data)).into_owned();
    let code = text
        .get(..3)
        .filter(|code| code.bytes().all(|b| b.is_ascii_digit()))?;
    if !code.starts_with(['4', '5']) {
        return None;
    }
    let mut lines = Vec::new();
    for line in text.split('\n').take(32) {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let rest = line.strip_prefix(code)?;
        // A percent sign is written twice, as for printf(3).
        lines.push(
            rest.strip_prefix([' ', '-'])
                .unwrap_or(rest)
                .replace("%%", "%"),
        );
    }
    let mut text = lines.join("\n");
    let reply = |text: &str| Reply {
        code: code.parse().unwrap_or(550),
        text: text.into(),
        remote: false,
    };
    let given = text.split([' ', '\n']).next().unwrap_or_default();
    if given.is_empty() || reply(given).status() != given {
        text = format!("{}.0.0 {text}", &code[..1]);
    }
    Some(reply(&text))
}

/// The strings of a change, each with a zero at its end.
fn strings(data: &[u8]) -> Option<Vec<&[u8]>> {
    Some(data.strip_suffix(b"\0")?.split(|&b| b == 0).collect())
}
fn change(letter: u8, data: &[u8]) -> Option<Change> {
    let numbered = |data: &[u8]| {
        let (number, rest) = data.split_first_chunk::<4>()?;
        Some((
            usize::try_from(u32::from_be_bytes(*number)).ok()?,
            strings(rest)?
                .into_iter()
                .map(<[u8]>::to_vec)
                .collect::<Vec<_>>(),
        ))
    };
    match letter {
        b'h' => match strings(data)?[..] {
            [name, value] => Some(Change::Add(None, name.to_vec(), value.to_vec())),
            _ => None,
        },
        b'i' | b'm' => {
            let (number, words) = numbered(data)?;
            let [name, value] = <[Vec<u8>; 2]>::try_from(words).ok()?;
            Some(match letter {
                b'i' => Change::Add(Some(number), name, value),
                _ => Change::Set(
                    number.max(1),
                    name,
                    Some(value).filter(|value| !value.is_empty()),
                ),
            })
        }
        b'-' => match strings(data)?[..] {
            [address] => Some(Change::NotTo(address.to_vec())),
            _ => None,
        },
        b'+' | b'2' | b'e' => {
            let (address, more) = match strings(data)?[..] {
                [address] => (address, &b""[..]),
                [address, more] => (address, more),
                _ => return None,
            };
            Some(match letter {
                b'e' => Change::From(address.to_vec(), more.to_vec()),
                _ => Change::To(address.to_vec(), more.to_vec()),
            })
        }
        b'q' => match strings(data)?[..] {
            [reason] => Some(Change::Hold(
                String::from_utf8_lossy(reason).replace(char::is_control, " "),
            )),
            _ => None,
        },
        _ => None,
    }
}

/// Make a change of a field. The answer is false when the name is no name of a field.
pub fn alter(fields: &mut Vec<Field>, change: &Change, blanks: bool) -> bool {
    let (name, value) = match change {
        Change::Add(_, name, value) => (name, Some(value)),
        Change::Set(_, name, value) => (name, value.as_ref()),
        _ => return true,
    };
    if !(1..=200).contains(&name.len()) || !name.iter().all(|b| b.is_ascii_graphic() && *b != b':')
    {
        return false;
    }
    let same = |field: &Field| {
        !field.added
            && field.text.get(name.len()) == Some(&b':')
            && field.text[..name.len()].eq_ignore_ascii_case(name)
    };
    let all: Vec<usize> = (0..fields.len()).filter(|&at| same(&fields[at])).collect();
    let line = value.map(|value| Field::new(field(name, value, blanks), false));
    // One of a name that is there already goes in front of the others.
    let usual = all.first().copied().unwrap_or(fields.len());
    match (change, line) {
        (Change::Add(at, ..), Some(line)) => {
            fields.insert(at.unwrap_or(usual).min(fields.len()), line)
        }
        (Change::Set(number, ..), line) => match (all.get(number - 1), line) {
            (Some(&at), Some(line)) => fields[at] = line,
            (Some(&at), None) => fields[at].gone = true,
            // There are not so many of them, so this is one more.
            (None, Some(line)) => fields.insert(usual, line),
            (None, None) => {}
        },
        _ => {}
    }
    true
}
/// A field with a value that can have several lines. Whatever the filter says, it stays one field, and
/// each line has a length that the queue takes.
fn field(name: &[u8], value: &[u8], blanks: bool) -> Vec<u8> {
    let mut line = [name, b":"].concat();
    if !blanks {
        line.push(b' ');
    }
    let mut out = Vec::new();
    for (i, part) in value
        .split(|b| matches!(b, b'\n' | b'\r'))
        .filter(|part| !part.trim_ascii().is_empty())
        .enumerate()
    {
        if i > 0 {
            out.append(&mut line);
            out.extend(b"\r\n");
            if !matches!(part.first(), Some(b' ' | b'\t')) {
                line.push(b' ');
            }
        }
        line.extend(part.iter().filter(|&&b| b != 0));
        while line.len() > LINE {
            let blank = line[1..LINE]
                .iter()
                .rposition(|b| matches!(b, b' ' | b'\t'));
            let at = blank
                .map(|at| at + 1)
                .filter(|&at| !line[..at].trim_ascii().is_empty())
                .unwrap_or(LINE);
            let rest = line.split_off(at);
            out.append(&mut line);
            out.extend(b"\r\n");
            if !matches!(rest.first(), Some(b' ' | b'\t')) {
                line.push(b' ');
            }
            line.extend(rest);
        }
    }
    out.append(&mut line);
    out
}
/// Whether the queue takes a header of this size.
pub fn fits(fields: &[Field]) -> bool {
    fields
        .iter()
        .filter(|field| !field.gone)
        .map(|field| field.text.len() + 2)
        .sum::<usize>()
        < HEADER
}

/// The filters that a client has to pass.
#[derive(Default)]
pub struct Filters {
    all: Vec<Channel>,
    macros: Macros,
    log: Vec<String>,
    /// The one that spoke last.
    last: usize,
    /// How much the filters can still change in this message.
    left: usize,
}
impl Filters {
    /// Connect to each of them. This takes the rights that a local socket can need.
    pub fn open(filters: &[Filter], macros: &Macros) -> Self {
        let mut found = Self {
            all: filters.iter().cloned().map(Channel::open).collect(),
            macros: macros.clone(),
            ..Self::default()
        };
        for at in 0..found.all.len() {
            let begun = found.all[at].begin();
            found.settle(at, begun.map(|()| Answer::Go), false);
        }
        found
    }
    /// What went wrong since the last call.
    pub fn troubles(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// What an answer means for the client, or a failure in place of one. `whole` says that it is
    /// about the client and not about a message.
    fn settle(&mut self, at: usize, answer: io::Result<Answer>, whole: bool) -> Verdict {
        self.last = at;
        let one = &mut self.all[at];
        let answer = match answer {
            Ok(answer) => answer,
            Err(e) => {
                self.log.push(format!(
                    "filter {}: {}",
                    one.filter.name,
                    bu_diag::file_error(&e)
                ));
                (one.link, one.failed) = (None, true);
                return one.absent();
            }
        };
        match answer {
            Answer::Go | Answer::Skip => Verdict::Go,
            Answer::Accept => {
                if whole {
                    one.leave();
                } else {
                    one.rests = true;
                }
                Verdict::Go
            }
            // Nobody discards a client.
            Answer::Discard if whole => Verdict::Go,
            Answer::Discard => {
                one.rests = true;
                Verdict::Discard
            }
            Answer::Refuse => Verdict::No(refusal()),
            Answer::Later => Verdict::No(later()),
            Answer::Own(reply) => Verdict::No(reply),
        }
    }

    /// Ask each filter in turn, until one says no.
    fn each(
        &mut self,
        stage: Option<Stage>,
        letter: u8,
        parts: &[&[u8]],
        (skip, quiet): (u32, u32),
        look: Look<'_>,
    ) -> Verdict {
        let whole = matches!(stage, Some(Stage::Connect | Stage::Hello));
        for at in 0..self.all.len() {
            let one = &mut self.all[at];
            if one.failed && one.absent() != Verdict::Go {
                return one.absent();
            }
            // These two say something about the client, and one more about none.
            let hears = if whole || stage.is_none() {
                one.link.is_some()
            } else {
                one.listens()
            };
            if !hears || one.steps & skip != 0 {
                continue;
            }
            let answer = one.ask(stage, letter, parts, quiet, &self.macros, look);
            match self.settle(at, answer, whole) {
                Verdict::Go => {}
                verdict => return verdict,
            }
        }
        Verdict::Go
    }

    /// The name of the client, and the kind, the port, and the text of its address.
    pub fn connect(
        &mut self,
        name: &[u8],
        address: Option<(bool, u16, &str)>,
        look: Look<'_>,
    ) -> Verdict {
        let port;
        let more: [&[u8]; 4] = match address {
            Some((six, number, text)) => {
                port = number.to_be_bytes();
                [if six { b"6" } else { b"4" }, &port, text.as_bytes(), b"\0"]
            }
            None => [b"U", b"", b"", b""],
        };
        let parts = [&[name, b"\0"][..], &more[..]].concat();
        self.each(
            Some(Stage::Connect),
            b'C',
            &parts,
            (step::NO_CONNECT, step::QUIET_CONNECT),
            look,
        )
    }
    pub fn hello(&mut self, name: &[u8], look: Look<'_>) -> Verdict {
        self.each(
            Some(Stage::Hello),
            b'H',
            &[name, b"\0"],
            (step::NO_HELLO, step::QUIET_HELLO),
            look,
        )
    }
    pub fn mail(&mut self, words: &[Vec<u8>], look: Look<'_>) -> Verdict {
        for one in &mut self.all {
            (one.inside, one.rests) = (one.link.is_some(), false);
        }
        self.left = ALL_CHANGES;
        let verdict = self.each(
            Some(Stage::Mail),
            b'M',
            &[&list(words)],
            (step::NO_MAIL, step::QUIET_MAIL),
            look,
        );
        self.over(&verdict, false);
        verdict
    }
    /// A recipient. `known` says that the server takes it, so that an answer counts.
    pub fn recipient(&mut self, words: &[Vec<u8>], known: bool, look: Look<'_>) -> Verdict {
        let words = list(words);
        if known {
            let verdict = self.each(
                Some(Stage::Recipient),
                b'R',
                &[&words],
                (step::NO_RECIPIENT, step::QUIET_RECIPIENT),
                look,
            );
            if verdict == Verdict::Discard {
                self.over(&verdict, true);
            }
            return verdict;
        }
        for at in 0..self.all.len() {
            let one = &mut self.all[at];
            if one.listens() && one.steps & (step::REFUSED | step::NO_RECIPIENT) == step::REFUSED {
                let answer = one.ask(
                    Some(Stage::Recipient),
                    b'R',
                    &[&words],
                    step::QUIET_RECIPIENT,
                    &self.macros,
                    look,
                );
                self.settle(at, answer, false);
            }
        }
        Verdict::Go
    }
    pub fn data(&mut self, look: Look<'_>) -> Verdict {
        let verdict = self.each(
            Some(Stage::Data),
            b'T',
            &[],
            (step::NO_DATA, step::QUIET_DATA),
            look,
        );
        self.over(&verdict, verdict == Verdict::Discard);
        verdict
    }
    /// A command that this server does not know.
    pub fn unknown(&mut self, line: &[u8], look: Look<'_>) -> Verdict {
        let before: Vec<bool> = self.all.iter().map(|one| one.rests).collect();
        let verdict = self.each(
            None,
            b'U',
            &[line, b"\0"],
            (step::NO_UNKNOWN, step::QUIET_UNKNOWN),
            look,
        );
        for (one, rests) in self.all.iter_mut().zip(before) {
            one.rests = rests;
        }
        verdict
    }

    /// How many there are, for `message`.
    pub fn count(&self) -> usize {
        self.all.len()
    }
    /// Give a whole message to one of them, the text of which starts at `start`. What it does to the
    /// message comes back when it says that the message can go.
    pub fn message(
        &mut self,
        at: usize,
        fields: &[Field],
        (text, start): (&mut Saved, u64),
        most: u64,
        look: Look<'_>,
    ) -> (Verdict, Work) {
        let one = &mut self.all[at];
        if one.failed {
            return (one.absent(), Work::default());
        }
        if !one.listens() {
            return (Verdict::Go, Work::default());
        }
        let done = one.message(fields, text, start, (most, &mut self.left), &self.macros, look);
        one.inside = false;
        let (answer, work) = match done {
            Ok((answer, work)) => (Ok(answer), work),
            Err(e) => (Err(e), Work::default()),
        };
        let verdict = match self.settle(at, answer, false) {
            // At the end of a message the usual refusal has another code.
            Verdict::No(reply) if reply == refusal() => Verdict::No(Reply { code: 554, ..reply }),
            verdict => verdict,
        };
        (verdict, work)
    }
    /// The name of this one, and whether its values come with their blanks.
    pub fn known(&self, at: usize) -> (String, bool) {
        let one = &self.all[at];
        (one.filter.name.clone(), one.steps & step::BLANKS != 0)
    }

    /// The message that the client began is over.
    pub fn abort(&mut self) {
        for at in 0..self.all.len() {
            if let Err(e) = self.all[at].abort() {
                self.settle(at, Err(e), false);
            }
        }
    }
    /// After such a word no filter hears more of the message. The one that said it knows that, except
    /// where the library wants to be told.
    fn over(&mut self, verdict: &Verdict, tell: bool) {
        if *verdict == Verdict::Go {
            return;
        }
        if let Some(one) = self.all.get_mut(self.last) {
            (one.inside, one.rests) = (tell, false);
        }
        self.abort();
    }
    /// The client goes.
    pub fn close(&mut self) {
        for one in &mut self.all {
            let _ = one.abort();
            one.leave();
        }
    }
}
impl Channel {
    /// What holds without the filter.
    fn absent(&self) -> Verdict {
        match self.filter.missing {
            Missing::Pass => Verdict::Go,
            Missing::Refuse => Verdict::No(refusal()),
            Missing::Later => Verdict::No(later()),
        }
    }
}
fn refusal() -> Reply {
    Reply::ours(550, "5.7.1 Command rejected")
}
fn later() -> Reply {
    Reply::ours(451, "4.3.2 Please try again later")
}
fn list(words: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    for word in words {
        out.extend(word.iter().filter(|&&b| b != 0));
        out.push(0);
    }
    out
}

/// The filters of this list, in its order.
pub fn chosen(all: &[Filter], names: &[String]) -> Result<Vec<Filter>, String> {
    let find = |name: &String| {
        let found = all.iter().find(|filter| filter.name == *name);
        found.cloned().ok_or_else(|| {
            format!(
                "InputMailFilters: there is no line X{}",
                shown(name.as_bytes())
            )
        })
    };
    names.iter().map(find).collect()
}

#[cfg(test)]
#[path = "filter_tests.rs"]
mod tests;
