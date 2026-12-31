//! What the command line asks for.
use crate::inject::Injection;
use crate::sets::{Calls, Numbers};
use crate::summary::{Column, Order};
use bu_opt::{Arg::*, OptionValue, Spec};
use bu_sys::errno;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;

pub const TABLE: &[Spec] = &[
    Spec::new("columns", Some('a'), Required),
    Spec::new("output-append-mode", Some('A'), Flag),
    Spec::new("detach-on", Some('b'), Required),
    Spec::new("summary-only", Some('c'), Flag),
    Spec::new("summary", Some('C'), Flag),
    Spec::new("debug", Some('d'), Flag),
    Spec::short_only("D", 'D'),
    Spec::new("daemonize", None, Optional),
    Spec::short_value("e", 'e'),
    Spec::new("env", Some('E'), Required),
    Spec::short_only("f", 'f'),
    Spec::new("follow-forks", None, Flag),
    Spec::short_only("F", 'F'),
    Spec::new("output-separately", None, Flag),
    Spec::new("help", Some('h'), Flag),
    Spec::new("instruction-pointer", Some('i'), Flag),
    Spec::new("interruptible", Some('I'), Required),
    Spec::new("stack-trace", Some('k'), Optional),
    Spec::new("stack-traces", None, Optional),
    Spec::new("stack-trace-frame-limit", None, Required),
    Spec::new("syscall-limit", None, Required),
    Spec::new("syscall-number", Some('n'), Flag),
    Spec::new("output", Some('o'), Required),
    Spec::new("summary-syscall-overhead", Some('O'), Required),
    Spec::new("attach", Some('p'), Required),
    Spec::new("trace-path", Some('P'), Required),
    Spec::short_only("q", 'q'),
    Spec::short_only("r", 'r'),
    Spec::new("relative-timestamps", None, Optional),
    Spec::new("string-limit", Some('s'), Required),
    Spec::new("summary-sort-by", Some('S'), Required),
    Spec::short_only("t", 't'),
    Spec::new("absolute-timestamps", None, Optional),
    Spec::new("timestamps", None, Optional),
    Spec::short_only("T", 'T'),
    Spec::new("syscall-times", None, Optional),
    Spec::new("user", Some('u'), Required),
    Spec::new("summary-columns", Some('U'), Required),
    Spec::new("no-abbrev", Some('v'), Flag),
    Spec::new("version", Some('V'), Flag),
    Spec::new("summary-wall-clock", Some('w'), Flag),
    Spec::short_only("x", 'x'),
    Spec::new("strings-in-hex", None, Optional),
    Spec::new("const-print-style", Some('X'), Required),
    Spec::short_only("y", 'y'),
    Spec::new("decode-fds", None, Optional),
    Spec::short_only("Y", 'Y'),
    Spec::new("decode-pids", None, Required),
    Spec::new("successful-only", Some('z'), Flag),
    Spec::new("failed-only", Some('Z'), Flag),
    Spec::new("argv0", None, Required),
    Spec::new("kill-on-exit", None, Flag),
    Spec::new("seccomp-bpf", None, Flag),
    Spec::new("always-show-pid", None, Flag),
    Spec::new("pidns-translation", None, Flag),
    Spec::new("trace", None, Required),
    Spec::new("trace-fds", None, Required),
    Spec::new("signal", None, Required),
    Spec::new("signals", None, Required),
    Spec::new("status", None, Required),
    Spec::new("abbrev", None, Required),
    Spec::new("verbose", None, Required),
    Spec::new("raw", None, Required),
    Spec::new("read", None, Required),
    Spec::new("write", None, Required),
    Spec::new("quiet", None, Optional),
    Spec::new("silent", None, Optional),
    Spec::new("silence", None, Optional),
    Spec::new("inject", None, Required),
    Spec::new("fault", None, Required),
    Spec::new("kvm", None, Required),
    Spec::new("secontext", None, Optional),
    Spec::new("tips", None, Optional),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Names {
    Abbreviated,
    Raw,
    Verbose,
}

/// Which strings are written in hexadecimal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hex {
    None,
    /// Characters that need an escape.
    Characters,
    /// Whole strings that have such a character.
    Strings,
    All,
}
impl Hex {
    /// Whether one character is enough for all of a string.
    pub fn is_for_strings(self) -> bool {
        matches!(self, Hex::Strings | Hex::All)
    }
}

/// The number of digits after the point of a second.
pub type Precision = usize;

/// What -c, -C, and their helpers ask for.
pub struct Summary {
    /// Leave the trace itself out.
    pub only: bool,
    pub wall: bool,
    pub order: Order,
    pub columns: Vec<Column>,
    /// Taken off each call.
    pub overhead: u64,
}

/// The messages that -q leaves out.
pub mod quiet {
    pub const ATTACH: u8 = 1;
    pub const EXIT: u8 = 2;
    pub const PATH: u8 = 4;
    pub const PERSONALITY: u8 = 8;
    pub const THREAD: u8 = 16;
}

/// How a call can end, for -e status=.
pub mod status {
    pub const SUCCESSFUL: u8 = 1;
    pub const FAILED: u8 = 2;
    pub const UNFINISHED: u8 = 4;
    pub const UNAVAILABLE: u8 = 8;
    pub const DETACHED: u8 = 16;
    pub const ALL: u8 = 31;
}

/// What -y tells of a descriptor.
pub mod decode {
    pub const PATH: u8 = 1;
    pub const SOCKET: u8 = 2;
    pub const DEVICE: u8 = 4;
    pub const EVENTFD: u8 = 8;
    pub const PIDFD: u8 = 16;
    pub const SIGNALFD: u8 = 32;
    pub const ALL: u8 = 63;
    /// What --decode-pids tells of a process.
    pub const COMMAND: u8 = 1;
    pub const NAMESPACE: u8 = 2;
}

pub struct Config {
    pub traced: Calls,
    pub abbreviated: Calls,
    pub followed: Calls,
    pub raw: Calls,
    pub signals: Numbers,
    pub statuses: u8,
    pub read: Numbers,
    pub write: Numbers,
    /// Only calls on these descriptors, or on these files.
    pub descriptors: Option<Numbers>,
    pub paths: Vec<Vec<u8>>,
    pub injections: Vec<Injection>,
    pub quiet: u8,
    pub length: usize,
    pub hex: Hex,
    pub names: Names,
    pub fds: u8,
    pub pids: u8,
    pub column: usize,
    /// The time of day: whether it is the number of seconds since 1970, and its precision.
    pub clock: Option<(bool, Precision)>,
    pub relative: Option<Precision>,
    pub duration: Option<Precision>,
    pub instruction: bool,
    pub numbered: bool,
    pub children: bool,
    pub separate: bool,
    pub show_pid: bool,
    pub output: Option<Vec<u8>>,
    pub append: bool,
    pub interruptible: u8,
    /// 0, or how far the tracer moves away: a grandchild, its own process group, or its own session.
    pub daemon: u8,
    pub kill: bool,
    pub filter: bool,
    /// Detach at execve(2).
    pub leave_at_exec: bool,
    pub limit: Option<u64>,
    /// The most frames of a stack that are shown after each call.
    pub frames: Option<u64>,
    /// Shown at the end.
    pub tip: crate::tips::Chosen,
    pub summary: Option<Summary>,
    pub attach: Vec<i32>,
    pub user: Option<OsString>,
    pub first_word: Option<OsString>,
    pub environment: Vec<(OsString, Option<OsString>)>,
    pub debug: bool,
}

pub enum Request {
    Help,
    Version,
    Trace(Box<Config>),
}

/// Why the command line is refused, and whether the way to the help follows.
pub struct Refusal {
    pub message: OsString,
    pub hint: bool,
}

pub fn refuse<T>(message: impl Into<OsString>) -> Result<T, Refusal> {
    Err(Refusal { message: message.into(), hint: false })
}
fn misused<T>(message: impl Into<OsString>) -> Result<T, Refusal> {
    Err(Refusal { message: message.into(), hint: true })
}
/// The message with the word that the user gave, whatever bytes it has.
pub fn about(before: &str, word: &[u8], after: &str) -> OsString {
    let mut message = OsString::from(before);
    message.push(OsStr::from_bytes(word));
    message.push(after);
    message
}

fn precision(text: &[u8]) -> Option<Precision> {
    match text {
        b"s" => Some(0),
        b"ms" => Some(3),
        b"us" => Some(6),
        b"ns" => Some(9),
        _ => None,
    }
}

/// `[[format:]format],[[precision:]precision]`
fn clock(text: &[u8], option: &str) -> Result<Option<(bool, Precision)>, Refusal> {
    let mut kind = Some(false);
    let mut digits = 0;
    for part in text.split(|&byte| byte == b',') {
        let format = part.strip_prefix(b"format:").unwrap_or(part);
        let exact = part.strip_prefix(b"precision:").unwrap_or(part);
        match format {
            b"none" => kind = None,
            b"time" => kind = Some(false),
            b"unix" => kind = Some(true),
            _ => match precision(exact) {
                Some(given) => digits = given,
                None => return misused(about(&format!("invalid --{option} argument: '"), text, "'")),
            },
        }
    }
    Ok(kind.map(|unix| (unix, digits)))
}

/// A time such as 5, 1.5s, or 20ms, in nanoseconds. Without a unit it is in microseconds.
pub fn time(text: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(text).ok()?;
    let (number, unit) = [("ns", 1.0), ("us", 1e3), ("ms", 1e6), ("s", 1e9)]
        .iter()
        .find_map(|(unit, worth)| text.strip_suffix(unit).map(|number| (number, *worth)))
        .unwrap_or((text, 1e3));
    if !number.starts_with(|first: char| first.is_ascii_digit() || first == '.' || first == '+') {
        return None;
    }
    let value = number.parse::<f64>().ok()? * unit;
    (0.0..1e18).contains(&value).then_some(value as u64)
}

fn natural(value: &OsStr) -> Option<u64> {
    let text = value.to_str()?;
    text.starts_with(|first: char| first.is_ascii_digit()).then(|| text.parse().ok())?
}

/// Bits for the words of a list, with ! before it for all the others, and `all` and `none`.
fn words(text: &[u8], what: &str, known: &[(&[u8], u8)], all: u8) -> Result<u8, Refusal> {
    let (negated, list) = match text.strip_prefix(b"!") {
        Some(list) => (true, list),
        None => (false, text),
    };
    let mut bits = match list {
        b"all" => all,
        b"none" => 0,
        _ => {
            let mut bits = 0;
            for word in list.split(|&byte| byte == b',') {
                match known.iter().find(|entry| entry.0 == word) {
                    Some((_, bit)) => bits |= bit,
                    None => return refuse(about(&format!("invalid {what} '"), word, "'")),
                }
            }
            bits
        }
    };
    if negated {
        bits = all & !bits;
    }
    Ok(bits)
}

const QUIET: &[(&[u8], u8)] = &[
    (b"attach", quiet::ATTACH),
    (b"exit", quiet::EXIT),
    (b"path-resolution", quiet::PATH),
    (b"personality", quiet::PERSONALITY),
    (b"thread-execve", quiet::THREAD),
    (b"superseded", quiet::THREAD),
];
const STATUS: &[(&[u8], u8)] = &[
    (b"successful", status::SUCCESSFUL),
    (b"failed", status::FAILED),
    (b"unfinished", status::UNFINISHED),
    (b"unavailable", status::UNAVAILABLE),
    (b"detached", status::DETACHED),
];
const DECODE_FDS: &[(&[u8], u8)] = &[
    (b"path", decode::PATH),
    (b"socket", decode::SOCKET),
    (b"dev", decode::DEVICE),
    (b"eventfd", decode::EVENTFD),
    (b"pidfd", decode::PIDFD),
    (b"signalfd", decode::SIGNALFD),
];
const DECODE_PIDS: &[(&[u8], u8)] = &[(b"comm", decode::COMMAND), (b"pidns", decode::NAMESPACE)];
const ALL_QUIET: u8 = 31;

/// What the options so far say, where a later one can change what an earlier one meant.
struct Reading {
    config: Config,
    quiet_count: usize,
    quiet_given: bool,
    clock_count: usize,
    fork_count: usize,
    old_fork: bool,
    children: bool,
    /// The long options that have a short form of another shape, by name.
    seen: Vec<&'static str>,
    hex_count: usize,
    fd_count: usize,
    tracer_count: u8,
    /// What --daemonize says.
    daemon: u8,
    filters: usize,
    overhead: u64,
    order: Option<Order>,
    columns: Option<Vec<Column>>,
    wall: bool,
    only: bool,
    both: bool,
    interruptible: Option<u8>,
    stacks: bool,
    frames: u64,
}

impl Reading {
    /// -e QUALIFIER=SET, or the same as a long option.
    fn qualify(&mut self, qualifier: &str, text: &[u8]) -> Result<(), Refusal> {
        let config = &mut self.config;
        match qualifier {
            "trace" | "t" => config.traced = Calls::parse(text)?,
            "abbrev" | "a" => config.abbreviated = Calls::parse(text)?,
            "verbose" | "v" => config.followed = Calls::parse(text)?,
            "raw" | "x" => config.raw = Calls::parse(text)?,
            "signal" | "signals" | "s" => config.signals = Numbers::signals(text)?,
            "read" | "reads" | "r" => config.read = Numbers::descriptors(text)?,
            "write" | "writes" | "w" => config.write = Numbers::descriptors(text)?,
            "trace-fds" | "trace-fd" | "fd" | "fds" => config.descriptors = Some(Numbers::descriptors(text)?),
            "status" => {
                config.statuses = words(text, "status", STATUS, status::ALL)?;
            }
            "quiet" | "silent" | "silence" | "q" => {
                config.quiet = words(text, "quiet", QUIET, ALL_QUIET)?;
                self.quiet_given = true;
            }
            "decode-fds" | "decode-fd" => {
                self.seen.push("decode-fds");
                config.fds = words(text, "decode-fds", DECODE_FDS, decode::ALL)?;
            }
            "decode-pids" | "decode-pid" => {
                config.pids = words(text, "decode-pids", DECODE_PIDS, 3)?;
            }
            "inject" | "fault" => config.injections.push(Injection::parse(qualifier, text)?),
            "kvm" => {
                if text != b"vcpu" {
                    return refuse(about("invalid -e kvm= argument: '", text, "'"));
                }
                return refuse("the reasons why a virtual processor stopped (-e kvm=vcpu) are not supported");
            }
            _ => unreachable!("no other qualifier is passed on"),
        }
        Ok(())
    }

    /// -e EXPRESSION.
    fn express(&mut self, text: &[u8]) -> Result<(), Refusal> {
        if let Some(at) = text.iter().position(|&byte| byte == b'=') {
            let qualifier = std::str::from_utf8(&text[..at]).unwrap_or_default();
            if QUALIFIERS.contains(&qualifier) {
                return self.qualify(qualifier, &text[at + 1..]);
            }
        }
        self.qualify("trace", text)
    }

    fn option(&mut self, option: &OptionValue<'_>) -> Result<(), Refusal> {
        let value = option.value.unwrap_or_default();
        let bytes = value.as_bytes();
        let bad = |name: &str| misused(about(&format!("invalid {name} argument: '"), bytes, "'"));
        let config = &mut self.config;
        self.seen.push(option.name);
        match option.name {
            "columns" => match natural(value).filter(|&value| value <= 1 << 20) {
                Some(column) => config.column = column as usize,
                None => return bad("-a"),
            },
            "output-append-mode" => config.append = true,
            "detach-on" => {
                if bytes != b"execve" {
                    return refuse(about("Syscall '", bytes, "' for -b isn't supported"));
                }
                config.leave_at_exec = true;
            }
            "summary-only" => self.only = true,
            "summary" => self.both = true,
            "debug" => config.debug = true,
            "D" => self.tracer_count += 1,
            "daemonize" => {
                self.daemon = match option.value.map(OsStr::as_bytes) {
                    None | Some(b"grandchild") => 1,
                    Some(b"pgroup" | b"pgrp") => 2,
                    Some(b"session") => 3,
                    _ => return bad("--daemonize"),
                }
            }
            "e" => return self.express(bytes),
            "env" => {
                let at = bytes.iter().position(|&byte| byte == b'=');
                let name = OsStr::from_bytes(&bytes[..at.unwrap_or(bytes.len())]).to_owned();
                config.environment.push((name, at.map(|at| OsStr::from_bytes(&bytes[at + 1..]).to_owned())));
            }
            "f" => self.fork_count += 1,
            "follow-forks" => self.children = true,
            "F" => self.old_fork = true,
            "output-separately" => config.separate = true,
            "instruction-pointer" => config.instruction = true,
            "interruptible" => {
                self.interruptible = Some(match bytes {
                    b"1" | b"anywhere" => 1,
                    b"2" | b"waiting" => 2,
                    b"3" | b"never" => 3,
                    b"4" | b"never_tstp" => 4,
                    _ => return bad("-I"),
                })
            }
            "stack-trace" | "stack-traces" => match option.value.map(OsStr::as_bytes) {
                None | Some(b"symbol") => self.stacks = true,
                Some(b"source") => {
                    return refuse("the lines of the source (--stack-trace=source) are not supported by this build of strace");
                }
                _ => return bad("--stack-trace"),
            },
            "stack-trace-frame-limit" => match natural(value).filter(|&limit| limit > 0) {
                Some(limit) => self.frames = limit,
                None => return bad("--stack-trace-frame-limit"),
            },
            "syscall-limit" => match natural(value).filter(|&limit| limit > 0) {
                Some(limit) => config.limit = Some(limit),
                None => return bad("--syscall-limit"),
            },
            "syscall-number" => config.numbered = true,
            "output" => config.output = Some(bytes.to_vec()),
            "summary-syscall-overhead" => match time(bytes) {
                Some(overhead) => self.overhead = overhead,
                None => return bad("-O"),
            },
            "attach" => {
                for word in bytes.split(|byte| b", \t\n".contains(byte)).filter(|word| !word.is_empty()) {
                    let id = natural(OsStr::from_bytes(word)).and_then(|id| i32::try_from(id).ok());
                    match id.filter(|&id| id > 0) {
                        Some(id) if id as u32 == std::process::id() => {
                            return refuse("I'm sorry, I can't let you do that, Dave.");
                        }
                        Some(id) => config.attach.push(id),
                        None => return refuse(about("Invalid process id: '", word, "'")),
                    }
                }
            }
            "trace-path" => config.paths.push(bytes.to_vec()),
            "q" => self.quiet_count += 1,
            "r" => config.relative = Some(6),
            "relative-timestamps" => {
                config.relative = match option.value {
                    None => Some(6),
                    Some(value) => match precision(value.as_bytes()) {
                        None => return bad("--relative-timestamps"),
                        given => given,
                    },
                }
            }
            "string-limit" => match natural(value).filter(|&value| value <= 1 << 30) {
                Some(length) => config.length = length as usize,
                None => return bad("-s"),
            },
            "summary-sort-by" => match Order::parse(bytes) {
                Some(order) => self.order = Some(order),
                None => return misused(about("invalid sortby: '", bytes, "'")),
            },
            "t" => self.clock_count += 1,
            "absolute-timestamps" | "timestamps" => {
                config.clock = match option.value {
                    None => Some((false, 0)),
                    Some(_) => clock(bytes, option.name)?,
                }
            }
            "T" => config.duration = Some(6),
            "syscall-times" => {
                config.duration = match option.value {
                    None => Some(6),
                    Some(value) => match precision(value.as_bytes()) {
                        None => return bad("--syscall-times"),
                        given => given,
                    },
                }
            }
            "user" => config.user = Some(value.to_owned()),
            "summary-columns" => {
                self.columns = Some(Column::list(bytes).map_err(|message| Refusal { message, hint: true })?);
            }
            "no-abbrev" => config.abbreviated = Calls::NONE,
            "summary-wall-clock" => self.wall = true,
            "x" => self.hex_count += 1,
            "strings-in-hex" => {
                config.hex = match option.value.map(OsStr::as_bytes) {
                    None | Some(b"all") => Hex::All,
                    Some(b"none") => Hex::None,
                    Some(b"non-ascii-chars") => Hex::Characters,
                    Some(b"non-ascii") => Hex::Strings,
                    _ => return bad("--strings-in-hex"),
                }
            }
            "const-print-style" => {
                config.names = match bytes {
                    b"raw" => Names::Raw,
                    b"abbrev" => Names::Abbreviated,
                    b"verbose" => Names::Verbose,
                    _ => return bad("-X"),
                }
            }
            "y" => self.fd_count += 1,
            "Y" => config.pids = decode::COMMAND,
            "pidns-translation" => config.pids = decode::NAMESPACE,
            "decode-fds" if option.value.is_none() => config.fds = decode::PATH,
            "successful-only" | "failed-only" => {
                self.filters |= if option.name == "failed-only" { 2 } else { 1 };
                config.statuses =
                    if option.name == "failed-only" { status::FAILED } else { status::SUCCESSFUL };
            }
            "argv0" => config.first_word = Some(value.to_owned()),
            "kill-on-exit" => config.kill = true,
            "seccomp-bpf" => config.filter = true,
            "always-show-pid" => config.show_pid = true,
            "quiet" | "silent" | "silence" if option.value.is_none() => self.quiet_count += 1,
            "secontext" => return refuse("SELinux context printing (--secontext option) is not supported by this build of strace"),
            "tips" => match crate::tips::read(option.value.map_or(b"", OsStr::as_bytes)) {
                Some(tip) => config.tip = tip,
                None => return bad("--tips"),
            },
            qualifier => return self.qualify(qualifier, bytes),
        }
        Ok(())
    }
}

/// The words before = in -e.
const QUALIFIERS: &[&str] = &[
    "trace", "t", "abbrev", "a", "verbose", "v", "raw", "x", "signal", "signals", "s", "read", "reads", "r",
    "write", "writes", "w", "trace-fds", "trace-fd", "fd", "fds", "status", "quiet", "silent", "silence", "q",
    "decode-fds", "decode-fd", "decode-pids", "decode-pid", "inject", "fault", "kvm",
];

/// Read the options, and hand the program and its arguments back. `warn` gets what is no reason to stop.
pub fn read<'a>(
    args: &'a [OsString],
    mut warn: impl FnMut(&str),
) -> Result<(Request, Vec<&'a OsStr>), Refusal> {
    let (parsed, result) = bu_opt::getopt_leading(TABLE, args);
    let mut reading = Reading {
        config: Config {
            traced: Calls::ALL,
            abbreviated: Calls::ALL,
            followed: Calls::ALL,
            raw: Calls::NONE,
            signals: Numbers::ALL,
            statuses: status::ALL,
            read: Numbers::NONE,
            write: Numbers::NONE,
            descriptors: None,
            paths: Vec::new(),
            injections: Vec::new(),
            quiet: 0,
            length: 32,
            hex: Hex::None,
            names: Names::Abbreviated,
            fds: 0,
            pids: 0,
            column: 40,
            clock: None,
            relative: None,
            duration: None,
            instruction: false,
            numbered: false,
            children: false,
            separate: false,
            show_pid: false,
            output: None,
            append: false,
            interruptible: 2,
            daemon: 0,
            kill: false,
            filter: false,
            leave_at_exec: false,
            limit: None,
            frames: None,
            tip: None,
            summary: None,
            attach: Vec::new(),
            user: None,
            first_word: None,
            environment: Vec::new(),
            debug: false,
        },
        quiet_count: 0,
        quiet_given: false,
        clock_count: 0,
        fork_count: 0,
        old_fork: false,
        children: false,
        seen: Vec::new(),
        hex_count: 0,
        fd_count: 0,
        tracer_count: 0,
        daemon: 0,
        filters: 0,
        overhead: 0,
        order: None,
        columns: None,
        wall: false,
        only: false,
        both: false,
        interruptible: None,
        stacks: false,
        frames: 256,
    };
    for option in &parsed.options {
        match option.name {
            "help" => return Ok((Request::Help, Vec::new())),
            "version" => return Ok((Request::Version, Vec::new())),
            _ => reading.option(option)?,
        }
    }
    if let Err(message) = result {
        return misused(message);
    }
    // The program and all that follows its name.
    let operands: Vec<&OsStr> = match parsed.operands.first() {
        None => Vec::new(),
        Some(first) => {
            let at = args.iter().position(|word| std::ptr::eq(word.as_os_str(), *first));
            args[at.unwrap_or(args.len())..].iter().map(OsString::as_os_str).collect()
        }
    };
    settle(reading, !operands.is_empty(), &mut warn).map(|config| (Request::Trace(Box::new(config)), operands))
}

/// Whether the kernel takes a filter without no_new_privs, under which set-user-ID programs lose their rights.
fn can_filter() -> bool {
    const ADMIN: u64 = 1 << 21;
    bu_sys::privilege::capabilities().is_ok_and(|sets| sets.effective & ADMIN != 0)
}

/// Check what does not go together, and put the counted options in place.
fn settle(mut reading: Reading, has_program: bool, warn: &mut dyn FnMut(&str)) -> Result<Config, Refusal> {
    let mut config = reading.config;
    let together = |short: &str, long: &'static str| refuse(format!("-{short} and --{long} cannot be provided simultaneously"));
    for (short, count, long) in [
        ("f", reading.fork_count, "follow-forks"),
        ("D", usize::from(reading.tracer_count), "daemonize"),
        ("t", reading.clock_count, "absolute-timestamps"),
        ("t", reading.clock_count, "timestamps"),
        ("x", reading.hex_count, "strings-in-hex"),
        ("y", reading.fd_count, "decode-fds"),
    ] {
        if count > 0 && reading.seen.contains(&long) {
            return together(short, if long == "timestamps" { "absolute-timestamps" } else { long });
        }
    }
    reading.tracer_count = reading.tracer_count.max(reading.daemon);
    if !has_program {
        if config.first_word.is_some() {
            return misused("PROG [ARGS] must be specified with --argv0");
        }
        if reading.tracer_count > 0 {
            return misused("PROG [ARGS] must be specified with -D/--daemonize");
        }
        // A tip can be all that somebody wants.
        if config.attach.is_empty() && config.tip.is_none() {
            return misused("must have PROG [ARGS] or -p PID");
        }
    }
    if reading.tracer_count > 3 {
        let count = reading.tracer_count;
        return misused(format!("Too many -D's ({count}), maximum supported -D count is 3"));
    }
    config.daemon = reading.tracer_count;
    if config.kill && !config.attach.is_empty() {
        return refuse("--kill-on-exit and -p/--attach are mutually exclusive options");
    }
    if reading.old_fork {
        warn("option -F is deprecated, please use -f/--follow-forks instead");
        reading.fork_count = reading.fork_count.max(1);
    }
    config.frames = reading.stacks.then_some(reading.frames);
    config.children = reading.children || reading.fork_count > 0;
    config.separate |= reading.fork_count > 1;
    let summary = reading.only || reading.both;
    if summary && config.separate {
        return misused(
            "(-c/--summary-only or -C/--summary) and -ff/--output-separately are mutually exclusive",
        );
    }
    if reading.only && reading.both {
        return misused("-c/--summary-only and -C/--summary are mutually exclusive");
    }
    if !summary {
        if reading.wall {
            return misused("-w/--summary-wall-clock must be given with (-c/--summary-only or -C/--summary)");
        }
        if reading.columns.is_some() {
            return misused("-U/--summary-columns must be given with (-c/--summary-only or -C/--summary)");
        }
        if reading.order.is_some() {
            warn("-S/--summary-sort-by has no effect without (-c/--summary-only or -C/--summary)");
        }
    }
    let is_pipe = matches!(config.output.as_deref(), Some([b'|' | b'!', ..]));
    if config.separate && is_pipe {
        return misused("piping the output and -ff/--output-separately are mutually exclusive");
    }
    if config.output.is_none() {
        if config.append {
            warn("-A/--output-append-mode has no effect without -o/--output");
        }
        if config.separate && reading.fork_count < 2 {
            warn("--output-separately has no effect without -o/--output");
        }
        config.separate = false;
    }
    if reading.clock_count > 0 {
        config.clock = Some(match reading.clock_count {
            1 => (false, 0),
            2 => (false, 6),
            _ => (true, 6),
        });
    }
    match reading.hex_count {
        0 => {}
        1 => config.hex = Hex::Strings,
        _ => config.hex = Hex::All,
    }
    match reading.fd_count {
        0 => {}
        1 => config.fds |= decode::PATH,
        _ => config.fds = decode::ALL,
    }
    if reading.only {
        for (is_given, name) in [
            (config.instruction, "-i/--instruction-pointer"),
            (reading.stacks, "-k/--stack-trace"),
            (config.numbered, "-n/--syscall-number"),
            (config.relative.is_some(), "-r/--relative-timestamps"),
            (config.clock.is_some(), "-t/--absolute-timestamps"),
            (config.duration.is_some(), "-T/--syscall-times"),
            (config.fds != 0, "-y/--decode-fds"),
            (config.pids & decode::COMMAND != 0, "-Y/--decode-pids"),
        ] {
            if is_given {
                warn(&format!("{name} has no effect with -c/--summary-only"));
            }
        }
    }
    if reading.filters == 3 {
        warn(concat!(
            "Only the last of -z/--successful-only/-Z/--failed-only options will take effect. ",
            "See status qualifier for more complex filters."
        ));
    }
    if config.filter {
        if !config.attach.is_empty() {
            warn("--seccomp-bpf is not enabled for processes attached with -p");
        }
        if !config.children {
            warn("--seccomp-bpf cannot be used without -f/--follow-forks, disabling");
            config.filter = false;
        } else if config.leave_at_exec {
            warn("--seccomp-bpf is not enabled because it is not compatible with -b");
            config.filter = false;
        } else if config.limit.is_some() {
            warn("--seccomp-bpf is not enabled because it is not compatible with --syscall-limit");
            config.filter = false;
        } else if config.user.is_some() && !can_filter() {
            warn("--seccomp-bpf is not enabled because with -u it needs CAP_SYS_ADMIN");
            config.filter = false;
        } else if has_program && config.traced == Calls::ALL {
            warn("Seccomp filter is requested but there are no syscalls to filter.  See -e trace to filter syscalls.");
            config.filter = false;
        }
        // A program under the filter fails without a tracer, so it must not be left behind.
        config.kill |= config.filter && config.attach.is_empty();
        config.filter &= config.kill;
    }
    let to_file = config.output.is_some();
    if reading.quiet_given && reading.quiet_count > 0 {
        return refuse("-q and -e quiet/--quiet cannot be provided simultaneously");
    }
    if !reading.quiet_given {
        // A program's own output is not mixed with messages when the trace goes elsewhere.
        let given = reading.quiet_count + usize::from(to_file && has_program && config.attach.is_empty());
        config.quiet = match (given, reading.quiet_count) {
            (0, _) => 0,
            (_, 0 | 1) => quiet::ATTACH | quiet::PERSONALITY,
            (_, 2) => quiet::ATTACH | quiet::PERSONALITY | quiet::EXIT,
            _ => ALL_QUIET & !quiet::PATH,
        };
    }
    config.show_pid |= config.children && to_file && !config.separate;
    config.interruptible = reading.interruptible.unwrap_or(match config.daemon {
        0 if to_file && has_program => 3,
        0 => 2,
        _ => 4,
    });
    if summary {
        config.summary = Some(Summary {
            only: reading.only,
            wall: reading.wall,
            order: reading.order.unwrap_or(Order::Time),
            columns: reading.columns.unwrap_or_else(Column::usual),
            overhead: reading.overhead,
        });
    }
    Ok(config)
}

/// The number of an error by its name or its number, for an injection.
pub fn error_number(word: &[u8]) -> Option<u16> {
    let word = std::str::from_utf8(word).ok()?;
    if word.starts_with(|first: char| first.is_ascii_digit()) {
        return word.parse().ok().filter(|error| (1..=4095).contains(error));
    }
    bu_calls::ERRORS.iter().find(|error| error.0.eq_ignore_ascii_case(word)).map(|error| error.1)
}

/// The text of an error number, as the C library has it.
pub fn error_words(number: i32) -> String {
    errno::words(number).map_or_else(|| format!("Unknown error {number}"), str::to_string)
}
