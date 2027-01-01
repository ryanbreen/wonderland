//! The command line: what to select, and how to show it.
use crate::{
    names::Names as Files,
    network::{self, Filter},
};
use bu_holds::{escaped, net::Names};
use bu_proc::Proc;
use bu_regex::Regex;
use std::{ffi::OsStr, fmt::Display, io, os::unix::ffi::OsStrExt, path::Path};

/// An error whose text stands for itself after the command's name.
pub fn refuse<T>(text: impl Display) -> io::Result<T> {
    Err(io::Error::other(text.to_string()))
}
fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&escaped(bytes)).into_owned()
}

/// A list of numbers to select, with ones to leave out.
#[derive(Default)]
pub struct Ids {
    pub wanted: Vec<u32>,
    pub excluded: Vec<u32>,
}
impl Ids {
    fn add(&mut self, id: u32, exclude: bool, what: &str) -> io::Result<()> {
        let (list, other) = if exclude {
            (&mut self.excluded, &self.wanted)
        } else {
            (&mut self.wanted, &self.excluded)
        };
        if other.contains(&id) {
            return refuse(format!("{what} {id} has been included and excluded."));
        }
        if !list.contains(&id) {
            list.push(id);
        }
        Ok(())
    }
}

/// A command's name, by its first characters or by a pattern.
pub struct Command {
    text: Vec<u8>,
    pattern: Option<Regex>,
}
impl Command {
    fn parse(raw: &[u8]) -> io::Result<Self> {
        let mut pattern = None;
        if let Some(rest) = raw.strip_prefix(b"/") {
            let Some(end) = rest.iter().rposition(|&b| b == b'/') else {
                return refuse(format!("regexp doesn't end with '/': {}", text(raw)));
            };
            let mut options = bu_regex::Options {
                sed: true,
                ..Default::default()
            };
            for flag in &rest[end + 1..] {
                match flag {
                    b'b' => options.extended = false,
                    b'x' => options.extended = true,
                    b'i' => options.icase = true,
                    _ => return refuse(format!("invalid regexp modifier: {}", text(&[*flag]))),
                }
            }
            match Regex::new_bytes(&rest[..end], options) {
                Ok(regex) => pattern = Some(regex),
                Err(e) => {
                    let (raw, why) = (text(raw), e.regcomp(&rest[..end]));
                    return refuse(format!("regexp error: {raw}: {why}"));
                }
            }
        } else if raw.len() > SYSTEM_NAME {
            return refuse(format!(
                "\"-c {}\" length ({}) > what system provides ({SYSTEM_NAME})",
                text(raw),
                raw.len()
            ));
        }
        let text = raw.to_vec();
        Ok(Self { text, pattern })
    }
    pub fn matches(&self, name: &[u8]) -> bool {
        match &self.pattern {
            Some(pattern) => pattern.is_match_bytes(name).unwrap_or(false),
            None => name.starts_with(&self.text),
        }
    }
    pub fn text(&self) -> String {
        text(&self.text)
    }
}
/// proc_pid_comm(5): the length of a name without its final null.
const SYSTEM_NAME: usize = 15;

/// One item of -d.
enum Descriptor {
    /// fd, every numbered descriptor.
    Numbered,
    Name(Vec<u8>),
    Range(u32, u32),
}
#[derive(Default)]
pub struct Descriptors {
    items: Vec<Descriptor>,
    exclude: bool,
}
impl Descriptors {
    fn add(&mut self, list: &[u8]) -> io::Result<()> {
        for item in list.split(|&b| b == b',').filter(|v| !v.is_empty()) {
            let raw = item.strip_prefix(b"^").unwrap_or(item);
            let exclude = raw.len() < item.len();
            if self.items.is_empty() {
                self.exclude = exclude;
            } else if self.exclude != exclude {
                let (one, many) = if exclude {
                    ("exclude", "include")
                } else {
                    ("include", "exclude")
                };
                return refuse(format!("{one} in an {many} -d list: {}", text(item)));
            }
            let number = |v: &[u8]| -> Option<u32> { std::str::from_utf8(v).ok()?.parse().ok() };
            self.items
                .push(if raw.first().is_some_and(u8::is_ascii_digit) {
                    let mut ends = raw.splitn(2, |&b| b == b'-');
                    let low = ends.next().and_then(number);
                    match (low, ends.next().map(number)) {
                        (Some(n), None) => Descriptor::Range(n, n),
                        (Some(low), Some(Some(high))) if low < high => Descriptor::Range(low, high),
                        (Some(_), Some(_)) => {
                            let raw = text(raw);
                            return refuse(format!("-d FD range's low >= its high: {raw}"));
                        }
                        _ => return refuse(format!("illegal FD number: {}", text(raw))),
                    }
                } else if raw == b"fd" {
                    Descriptor::Numbered
                } else if [
                    b"cwd".as_slice(),
                    b"DEL",
                    b"err",
                    b"mem",
                    b"mmap",
                    b"NOFD",
                    b"rtd",
                    b"txt",
                    b"unk",
                ]
                .contains(&raw)
                {
                    Descriptor::Name(raw.to_vec())
                } else {
                    return refuse("invalid fd type given in -d option");
                });
        }
        if self.items.is_empty() {
            return refuse("no file descriptor specified");
        }
        Ok(())
    }
    pub fn given(&self) -> bool {
        !self.items.is_empty()
    }
    /// Whether the list selects this descriptor, a number or a name such as cwd. A list of
    /// ones to leave out selects all others.
    pub fn select(&self, fd: &str) -> bool {
        let number = fd.parse::<u32>().ok();
        let named = self.items.iter().any(|item| match item {
            Descriptor::Numbered => number.is_some(),
            Descriptor::Name(name) => name == fd.as_bytes(),
            Descriptor::Range(low, high) => number.is_some_and(|n| (*low..=*high).contains(&n)),
        });
        named != self.exclude
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Amount {
    #[default]
    Either,
    Size,
    Offset,
}
pub struct Repeat {
    pub seconds: u64,
    pub count: Option<u64>,
    pub marker: Option<String>,
    /// +r stops once nothing is listed.
    pub until_none: bool,
}
pub struct Options {
    pub pids: Ids,
    pub users: Ids,
    pub groups: Ids,
    pub commands: Vec<Command>,
    pub other_commands: Vec<Command>,
    pub descriptors: Descriptors,
    pub files: Files,
    pub internet: Vec<Filter>,
    pub states: network::States,
    pub unix: bool,
    pub nfs: bool,
    /// +L N, files with fewer links than this.
    pub fewer_links: Option<u64>,
    /// -K selects processes with threads, and -K i leaves threads out.
    pub tasks: Option<bool>,
    pub and: bool,
    pub terse: bool,
    pub verbose: bool,
    pub quiet: bool,
    pub warnings: bool,
    pub numeric_users: bool,
    pub parent: bool,
    pub group: bool,
    pub links: bool,
    /// The characters of a command to show, or 0 for all of them.
    pub command_width: usize,
    pub amount: Amount,
    /// -H: sizes such as 12.5K.
    pub human: bool,
    /// The letter of +f that shows the flags of open(2): g for names, or G for numbers.
    pub flags: Option<u8>,
    /// The digits up to which an offset is decimal, or 0 for always.
    pub offset_digits: usize,
    /// The letters of -F.
    pub fields: Option<Vec<u8>>,
    pub repeat: Option<Repeat>,
    pub display: network::Display,
    /// -X: leave the tables of Internet sockets alone.
    pub skip_internet: bool,
    /// -E shows the holders of the other ends, and +E lists their files too.
    pub ends: Option<bool>,
}
impl Options {
    fn new(p: &Proc) -> Self {
        Self {
            pids: Ids::default(),
            users: Ids::default(),
            groups: Ids::default(),
            commands: Vec::new(),
            other_commands: Vec::new(),
            descriptors: Descriptors::default(),
            files: Files::default(),
            internet: Vec::new(),
            states: network::States::default(),
            unix: false,
            nfs: false,
            fewer_links: None,
            tasks: None,
            and: false,
            terse: false,
            verbose: false,
            quiet: false,
            warnings: true,
            numeric_users: false,
            parent: false,
            group: false,
            links: false,
            command_width: 9,
            amount: Amount::Either,
            human: false,
            flags: None,
            offset_digits: 8,
            fields: None,
            repeat: None,
            display: {
                let live = p.procfs() == Path::new("/proc");
                network::Display::new(Names::read(p), live)
            },
            skip_internet: false,
            ends: None,
        }
    }
    pub fn some_process(&self) -> bool {
        !self.pids.wanted.is_empty()
            || !self.users.wanted.is_empty()
            || !self.groups.wanted.is_empty()
            || !self.commands.is_empty()
            || self.tasks == Some(true)
    }
    /// -p decides alone which processes show anything, so that no other one has to be looked at.
    pub fn only_numbered(&self) -> bool {
        let others = !self.users.wanted.is_empty()
            || !self.groups.wanted.is_empty()
            || !self.commands.is_empty()
            || self.tasks == Some(true);
        !self.pids.wanted.is_empty() && !others && (self.and || !self.some_file())
    }
    pub fn some_file(&self) -> bool {
        !self.internet.is_empty() || self.some_other_file()
    }
    fn some_other_file(&self) -> bool {
        self.unix
            || self.nfs
            || self.fewer_links.is_some()
            || self.files.given()
            || self.descriptors.given()
    }
    /// -i is all there is to choose by, so that no other kind of socket can be shown.
    pub fn internet_only(&self) -> bool {
        !self.internet.is_empty() && !self.some_other_file() && !self.some_process()
    }
}
/// What the command line asks for.
pub enum Request {
    List(Box<Options>),
    /// None of the names is there.
    Nothing,
    Help,
    Version,
    Fields,
    /// +m: the device of every mounted file system.
    Mounts,
}
/// An option's value from the rest of its word or the next word. `fits` tells a value from
/// further options in the same word, and `next_fits` from an operand.
fn optional<'a>(
    rest: &mut &'a [u8],
    words: &mut std::iter::Peekable<std::slice::Iter<&'a [u8]>>,
    fits: fn(&[u8]) -> bool,
    next_fits: fn(&[u8]) -> bool,
) -> Option<&'a [u8]> {
    if rest.is_empty() {
        let next = |v: &&&[u8]| !matches!(v.first(), None | Some(b'-' | b'+')) && next_fits(v);
        return words.next_if(next).copied();
    }
    fits(rest).then(|| std::mem::take(rest))
}
/// An option's value, which has to be there.
fn required<'a>(
    rest: &mut &'a [u8],
    words: &mut std::iter::Peekable<std::slice::Iter<&'a [u8]>>,
    what: &str,
) -> io::Result<&'a [u8]> {
    if !rest.is_empty() {
        return Ok(std::mem::take(rest));
    }
    match words.next() {
        Some(value) => Ok(value),
        None => refuse(format!("no {what} specified")),
    }
}
fn digits(v: &[u8]) -> bool {
    v.first().is_some_and(u8::is_ascii_digit)
}
fn number(raw: &[u8]) -> Option<u64> {
    std::str::from_utf8(raw).ok()?.parse().ok()
}

pub fn parse(p: &Proc, args: &[&[u8]], err: &mut dyn io::Write) -> io::Result<Request> {
    let mut o = Options::new(p);
    o.files.spared.patience.leave(p);
    let mut words = args.iter().peekable();
    let mut directories: Vec<(&[u8], bool)> = Vec::new();
    // -x, for the directories of +d and +D.
    let mut cross = None;
    // -f takes every name as a plain file, and +f as a file system.
    let mut kind = None;
    while let Some(word) = words.next_if(|v| v.len() > 1 && matches!(v[0], b'-' | b'+')) {
        match **word {
            [b'-', b'-'] => break,
            _ if word == b"--help" => return Ok(Request::Help),
            _ if word == b"--version" => return Ok(Request::Version),
            _ => (),
        }
        let plus = word[0] == b'+';
        let mut rest = &word[1..];
        while let Some((&flag, tail)) = rest.split_first() {
            rest = tail;
            match (plus, flag) {
                (_, b'H') => o.human = true,
                (false, b'h' | b'?') => return Ok(Request::Help),
                (false, b'v') => return Ok(Request::Version),
                (false, b'a') => o.and = true,
                (false, b'b') => o.files.spared.careful = true,
                (_, b'e') => {
                    let raw = required(&mut rest, &mut words, "file system")?;
                    o.files.spared.add(p, raw, word[0] as char)?
                }
                (_, b'E') => o.ends = Some(plus),
                (false, b'l') => o.numeric_users = true,
                (false, b'n') => o.display.numeric_hosts = true,
                (false, b'P') => o.display.numeric_ports = true,
                // The port mapper is never asked.
                (false, b'M') => (),
                (true, b'M') => {
                    return refuse("+M is not supported: the port mapper is never asked")
                }
                (true, b'm') => {
                    if optional(&mut rest, &mut words, |_| true, |_| true).is_some() {
                        return refuse("+m takes no file: device numbers come from the system");
                    }
                    return Ok(Request::Mounts);
                }
                (_, b'O') => o.files.spared.patience.limit = None,
                (_, b'S') => {
                    let value = optional(&mut rest, &mut words, digits, digits);
                    let value = value.unwrap_or_default();
                    let end = value.iter().position(|b| !b.is_ascii_digit());
                    let (time, after) = value.split_at(end.unwrap_or(value.len()));
                    // More options can stand after the digits.
                    if !after.is_empty() {
                        rest = after;
                    }
                    let mut time = match time {
                        [] => bu_holds::patience::LIMIT,
                        _ => number(time).unwrap_or(u64::MAX),
                    };
                    if time < 2 {
                        writeln!(err, "lsof: WARNING: -S time ({time}) changed to 2")?;
                        time = 2;
                    }
                    o.files.spared.patience.limit = Some(std::time::Duration::from_secs(time));
                }
                (false, b'N') => o.nfs = true,
                (false, b'Q') => o.quiet = true,
                (false, b'R') => o.parent = true,
                (false, b't') => o.terse = true,
                (false, b'U') => o.unix = true,
                (false, b'V') => o.verbose = true,
                (_, b'w') => o.warnings = plus,
                (false, b'X') => o.skip_internet = true,
                (false, b'c') => {
                    let raw = required(&mut rest, &mut words, "command")?;
                    match raw.strip_prefix(b"^") {
                        Some(raw) => o.other_commands.push(Command::parse(raw)?),
                        None => o.commands.push(Command::parse(raw)?),
                    }
                }
                (true, b'c') => {
                    let raw = required(&mut rest, &mut words, "width")?;
                    let Some(width) = number(raw) else {
                        return refuse(format!("+c not followed by a width number: {}", text(raw)));
                    };
                    if width > SYSTEM_NAME as u64 {
                        return refuse(format!(
                            "+c {width} > what system provides ({SYSTEM_NAME})"
                        ));
                    }
                    o.command_width = width as usize;
                }
                (false, b'd') => {
                    o.descriptors
                        .add(required(&mut rest, &mut words, "file descriptor")?)?
                }
                (true, b'd' | b'D') => {
                    directories.push((required(&mut rest, &mut words, "directory")?, flag == b'D'))
                }
                (false, b'x') | (true, b'x') => {
                    let value = optional(&mut rest, &mut words, |_| true, |_| true);
                    let value = value.unwrap_or(b"fl");
                    if let Some(bad) = value.iter().find(|v| !b"fl".contains(v)) {
                        let bad = text(&[*bad]);
                        return refuse(format!("invalid character in -x option: {bad}"));
                    }
                    cross = Some((value.contains(&b'f'), value.contains(&b'l')));
                }
                (_, b'f') => {
                    let value = optional(&mut rest, &mut words, |_| true, |_| true);
                    let Some(value) = value else {
                        kind = Some(plus);
                        continue;
                    };
                    for letter in value {
                        match letter {
                            b'g' | b'G' => o.flags = plus.then_some(*letter),
                            // Addresses in the kernel, which Linux does not tell.
                            _ => {
                                let letter = text(&[*letter]);
                                return refuse(format!("unknown file struct option: {letter}"));
                            }
                        }
                    }
                }
                (false, b'F') => {
                    let value = optional(&mut rest, &mut words, |_| true, |_| true);
                    let value = value.unwrap_or(crate::output::EVERY_FIELD);
                    if value == b"?" {
                        return Ok(Request::Fields);
                    }
                    o.fields = Some(if value == b"0" {
                        [crate::output::EVERY_FIELD, b"0"].concat()
                    } else {
                        value.to_vec()
                    });
                }
                (false, b'g') => {
                    o.group = true;
                    let list = |v: &[u8]| digits(v) || v.starts_with(b"^");
                    if let Some(list) = optional(&mut rest, &mut words, list, |_| true) {
                        ids(&mut o.groups, list, "PGID", "process group ID")?;
                    }
                }
                (false, b'p') => ids(
                    &mut o.pids,
                    required(&mut rest, &mut words, "process ID")?,
                    "PID",
                    "process ID",
                )?,
                (false, b'u') => {
                    let list = required(&mut rest, &mut words, "user")?;
                    if list.iter().all(|b| b",^".contains(b)) {
                        // It would select as if there were no list.
                        return refuse("no user specified");
                    }
                    for item in list.split(|&b| b == b',') {
                        let raw = item.strip_prefix(b"^").unwrap_or(item);
                        if raw.is_empty() {
                            continue;
                        }
                        let Some(id) = p.user_id(raw)? else {
                            return refuse(format!("can't get UID for {}", text(raw)));
                        };
                        o.users.add(id, raw.len() < item.len(), "UID")?;
                    }
                }
                (false, b'i') => {
                    let value = optional(&mut rest, &mut words, |_| true, |_| true);
                    let value = value.unwrap_or_default();
                    match Filter::parse(value, &o.display) {
                        Ok(filter) => o.internet.push(filter),
                        Err(why) => return refuse(format!("{why} in: -i {}", text(value))),
                    }
                }
                (false, b'K') => {
                    let value = optional(&mut rest, &mut words, |v| v == b"i", |_| true);
                    if let Some(bad) = value.filter(|v| *v != b"i") {
                        return refuse(format!("-K not followed by i (but by {})", text(bad)));
                    }
                    o.tasks = Some(value.is_none());
                }
                (_, b'L') => {
                    let value = optional(&mut rest, &mut words, digits, digits);
                    if value.is_some() && !plus {
                        return refuse("no number may follow -L");
                    }
                    o.links = plus;
                    if let Some(value) = value {
                        let Some(count) = number(value) else {
                            return refuse(format!("illegal link count: {}", text(value)));
                        };
                        o.fewer_links = Some(count);
                    }
                }
                (false, b'o') => match optional(&mut rest, &mut words, digits, digits) {
                    None => o.amount = Amount::Offset,
                    Some(value) => match number(value) {
                        Some(n) => o.offset_digits = n as usize,
                        None => {
                            return refuse(format!("-o not followed by digits: {}", text(value)))
                        }
                    },
                },
                (false, b's') => match optional(&mut rest, &mut words, |_| true, |_| true) {
                    None => o.amount = Amount::Size,
                    Some(value) => o.states.add(value)?,
                },
                (_, b'r') => {
                    let time = |v: &[u8]| matches!(v.first(), Some(b'0'..=b'9' | b'c' | b'm'));
                    let value = optional(&mut rest, &mut words, time, time);
                    o.repeat = Some(repeat(value.unwrap_or_default(), plus)?);
                }
                (false, b'T') => {
                    let value = optional(&mut rest, &mut words, |_| true, |_| true);
                    let value = value.unwrap_or_default();
                    // f, w, and other letters are for facts that Linux does not tell.
                    if let Some(bad) = value.iter().find(|v| !b"fqs".contains(v)) {
                        return refuse(format!(
                            "unsupported TCP/TPI info selection: {}",
                            text(&[*bad])
                        ));
                    }
                    o.display.info = Some(value.to_vec());
                }
                _ => {
                    return refuse(format!(
                        "unknown option: {}{}",
                        word[0] as char,
                        text(&[flag])
                    ))
                }
            }
        }
    }
    if o.fields.is_some() && o.terse {
        return refuse("-F and -t are mutually exclusive");
    }
    if cross.is_some() && directories.is_empty() {
        return refuse("-x must accompany +d or +D");
    }
    if o.files.spared.careful {
        // -b waits for nothing but the few questions that it cannot do without.
        let limit = &mut o.files.spared.patience.limit;
        *limit = limit.map(|limit| limit.min(std::time::Duration::from_secs(2)));
    }
    if words.len() > 0 || !directories.is_empty() {
        o.files.spared.mounts = bu_holds::mounts::Mounts::read(p, None);
    }
    let (mounts, links) = cross.unwrap_or_default();
    for (name, all) in directories {
        let path = Path::new(OsStr::from_bytes(name));
        let walk = crate::names::Walk { all, mounts, links };
        o.files.directory(path, &walk, o.warnings, err)?;
    }
    let mut absent = words.len() > 0;
    for name in words {
        let path = Path::new(OsStr::from_bytes(name));
        absent &= !o.files.name(p, path, kind, o.quiet, err)?;
    }
    // With -Q the other lists still count.
    if absent && !o.quiet {
        return Ok(Request::Nothing);
    }
    Ok(Request::List(Box::new(o)))
}
fn ids(list: &mut Ids, value: &[u8], short: &str, what: &str) -> io::Result<()> {
    let mut any = false;
    for item in value.split(|&b| b == b',').filter(|v| !v.is_empty()) {
        let raw = item.strip_prefix(b"^").unwrap_or(item);
        let Some(id) = number(raw).and_then(|n| n.try_into().ok()) else {
            return refuse(format!("illegal {what}: {}", text(raw)));
        };
        list.add(id, raw.len() < item.len(), short)?;
        any = true;
    }
    if !any {
        return refuse(format!("no {what} specified"));
    }
    Ok(())
}
/// The seconds of -r, then cCOUNT, then mFORMAT.
fn repeat(value: &[u8], until_none: bool) -> io::Result<Repeat> {
    let bad = || io::Error::other(format!("invalid repeat time: {}", text(value)));
    let value = std::str::from_utf8(value).map_err(|_| bad())?;
    let (times, marker) = match value.split_once('m') {
        Some((times, marker)) => (times, Some(marker.to_owned())),
        None => (value, None),
    };
    let (seconds, count) = match times.split_once('c') {
        Some((seconds, count)) => (seconds, Some(count.parse().map_err(|_| bad())?)),
        None => (times, None),
    };
    Ok(Repeat {
        seconds: match seconds {
            "" => 15,
            _ => seconds.parse().map_err(|_| bad())?,
        },
        count,
        marker,
        until_none,
    })
}
