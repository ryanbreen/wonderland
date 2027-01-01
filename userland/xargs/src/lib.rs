//! Build bounded argument vectors while reading stdin. The child's stdin
//! belongs to it only when a separate argument file or tty was requested.
#![forbid(unsafe_code)]
use bu_bytes::find_byte as find;
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        process::ExitStatusExt,
    },
    process::{Child, Command, ExitCode, Stdio},
};
const NO_ROOM: &str = "cannot fit single argument within argument list size limit";
const DIAG: Diagnostics = Diagnostics("xargs");
const HELP: &str = "Usage: xargs [OPTION]... [COMMAND [ARG]...]
Read arguments and run COMMAND (default echo) in batches.
 -0 --null                 split at NUL bytes
 -d --delimiter=BYTE       use a literal or escaped separator
 -a --arg-file=FILE        read arguments from FILE
 -E WORD, --eof[=WORD]     stop at the marker (-e alone clears it)
 -I TEXT, --replace[=TEXT] substitute one line (-i defaults to {})
 -L N, --max-lines[=N]     group logical lines (-l defaults to one)
 -n --max-args=N           group at most N arguments
 -s --max-chars=N          limit bytes including terminators
 -x --exit                 fail if the group cannot fit
 -P --max-procs=N          run N children concurrently (0 for unlimited)
    --process-slot-var=VAR export each child's slot
 -r --no-run-if-empty      skip the empty invocation
 -t --verbose              show each command
 -p --interactive          confirm each command
 -o --open-tty             give the child terminal input
    --show-limits          report argument capacity
    --help --version       show usage or version
";
const SPECS: &[Spec] = &[
    Spec::new("null", Some('0'), Arg::Flag),
    Spec::new("delimiter", Some('d'), Arg::Required),
    Spec::new("arg-file", Some('a'), Arg::Required),
    Spec::new("eof", Some('e'), Arg::Optional),
    Spec::new("E", Some('E'), Arg::Required),
    Spec::new("replace", Some('i'), Arg::Optional),
    Spec::new("I", Some('I'), Arg::Required),
    Spec::new("max-lines", Some('l'), Arg::Optional),
    Spec::new("L", Some('L'), Arg::Required),
    Spec::new("max-args", Some('n'), Arg::Required),
    Spec::new("max-chars", Some('s'), Arg::Required),
    Spec::new("exit", Some('x'), Arg::Flag),
    Spec::new("max-procs", Some('P'), Arg::Required),
    Spec::new("process-slot-var", None, Arg::Required),
    Spec::new("no-run-if-empty", Some('r'), Arg::Flag),
    Spec::new("verbose", Some('t'), Arg::Flag),
    Spec::new("interactive", Some('p'), Arg::Flag),
    Spec::new("open-tty", Some('o'), Arg::Flag),
    Spec::new("show-limits", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
#[derive(Default)]
enum Group {
    #[default]
    Auto,
    Args(usize),
    Lines(usize),
    Replace(Vec<u8>),
}
impl Group {
    fn label(&self) -> &str {
        match self {
            Self::Auto => "",
            Self::Args(_) => "--max-args",
            Self::Lines(_) => "--max-lines",
            Self::Replace(_) => "--replace",
        }
    }
}
#[derive(Default)]
struct Options {
    group: Group,
    size: usize,
    parallel: Option<usize>,
    slot: Option<OsString>,
    delim: Option<u8>,
    end: Option<Vec<u8>>,
    file: Option<OsString>,
    trace: bool,
    prompt: bool,
    tty: bool,
    strict: bool,
    skip: bool,
    cmd: Vec<OsString>,
}
/// The byte that -d names. The error is the whole message.
fn delimiter(text: &OsStr) -> Result<u8, String> {
    let bytes = text.as_bytes();
    let escape = match bytes {
        [b] => return Ok(*b),
        [b'\\', escape @ ..] => escape,
        _ => {
            return Err(format!(
                "Invalid input delimiter specification {}: the delimiter must be either a single character or an escape sequence starting with \\.",
                text.to_string_lossy()
            ))
        }
    };
    let (radix, digits, largest) = match escape {
        // What follows one of these letters is ignored.
        [b'a', ..] => return Ok(7),
        [b'b', ..] => return Ok(8),
        [b'f', ..] => return Ok(12),
        [b'n', ..] => return Ok(b'\n'),
        [b'r', ..] => return Ok(b'\r'),
        [b't', ..] => return Ok(b'\t'),
        [b'v', ..] => return Ok(11),
        [b'\\', ..] => return Ok(b'\\'),
        [b'x', digits @ ..] => (16, digits, "ff"),
        [b'0'..=b'9', ..] => (8, escape, "377"),
        _ => (0, escape, ""),
    };
    let problem = if radix == 0 {
        ".".to_owned()
    } else {
        let mut value = 0u32;
        let mut end = 0;
        while let Some(digit) = digits.get(end).and_then(|&b| char::from(b).to_digit(radix)) {
            value = value.saturating_mul(radix).saturating_add(digit);
            end += 1;
        }
        match u8::try_from(value) {
            Err(_) => format!("; character values must not exceed {largest}."),
            Ok(byte) if end == digits.len() => return Ok(byte),
            Ok(_) => format!(
                "; trailing characters {} not recognised.",
                String::from_utf8_lossy(&digits[end..])
            ),
        }
    };
    Err(format!(
        "Invalid escape sequence {} in input delimiter specification{problem}",
        text.to_string_lossy()
    ))
}
/// The value of an option that takes a number. One that is too large for any number is the largest one.
fn number(text: &OsStr) -> Option<i64> {
    let text = text.to_str()?.trim_start();
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let size = digits.parse().unwrap_or(i64::MAX);
    Some(if text.starts_with('-') { -size } else { size })
}
fn argument_limit() -> usize {
    // execve(2) on Linux uses the soft stack limit. A static sysconf
    // can report only the 128 KiB floor, before xargs reserves any space.
    #[cfg(target_os = "linux")]
    if let Ok([soft, _]) = bu_sys::shell::limit(bu_sys::shell::Limit::Stack) {
        return (soft.unwrap_or(u64::MAX) / 4).clamp(128 * 1024, 6 * 1024 * 1024) as usize;
    }
    bu_sys::configuration::system(0)
        .ok()
        .flatten()
        .unwrap_or(524288) as usize
}

/// The error is an exit status, once its message has been written.
fn parse(argv: impl Iterator<Item = OsString>) -> Result<Options, ExitCode> {
    let args: Vec<_> = argv.skip(1).collect();
    let usage = |e: String| DIAG.usage(e, 1);
    let parsed = bu_opt::parse(SPECS, &args, true).map_err(usage)?;
    let env_size: usize = env::vars_os().map(|(k, v)| k.len() + v.len() + 2).sum();
    let capacity = argument_limit().saturating_sub(env_size + 2048);
    let mut o = Options {
        size: capacity.min(131072),
        ..Default::default()
    };
    let mut limits = false;
    for opt in parsed.options {
        let v = opt.value.unwrap_or_default();
        let letter = match opt.name {
            "max-args" => "n",
            "max-lines" => "l",
            "max-chars" => "s",
            "max-procs" => "P",
            name => name,
        };
        let count = |least: i64| match number(v) {
            None => Err(usage(format!(
                "invalid number \"{}\" for -{letter} option",
                v.to_string_lossy()
            ))),
            Some(n) if n < least => {
                let problem = format!("value {n} for -{letter} option should be >= {least}");
                // Only a size is replaced by the nearest one that is possible.
                if letter == "s" {
                    DIAG.error(problem, 1);
                    Ok(least as usize)
                } else {
                    Err(usage(problem))
                }
            }
            Some(n) => Ok(n as usize),
        };
        let group = match opt.name {
            "help" => return Err(DIAG.help(HELP, 0)),
            "version" => return Err(DIAG.version(env!("CARGO_PKG_VERSION"), 0)),
            "max-args" => Group::Args(count(1)?),
            "L" | "max-lines" => Group::Lines(if opt.value.is_none() { 1 } else { count(1)? }),
            "I" | "replace" => {
                let key = opt.value.unwrap_or(OsStr::new("{}"));
                Group::Replace(key.as_bytes().to_vec())
            }
            other => {
                match other {
                    "null" => o.delim = Some(0),
                    "delimiter" => o.delim = Some(delimiter(v).map_err(|e| DIAG.error(e, 1))?),
                    "E" | "eof" => {
                        o.end = Some(opt.value.unwrap_or_default().as_bytes().to_vec())
                            .filter(|s| !s.is_empty())
                    }
                    "max-chars" => {
                        o.size = count(1)?;
                        if o.size > capacity {
                            bu_sys::eprintln!(
                                "xargs: value {} for -s option should be <= {capacity}",
                                o.size
                            );
                            o.size = capacity
                        }
                    }
                    "max-procs" => {
                        let n = count(0)?;
                        if n > i32::MAX as usize {
                            return Err(usage(format!(
                                "value {n} for -P option should be <= {}",
                                i32::MAX
                            )));
                        }
                        o.parallel = Some(n)
                    }
                    "process-slot-var" => {
                        let problem = if v.is_empty() {
                            "failed to unset environment variable : Invalid argument"
                        } else {
                            "option --process-slot-var may not be set to a value which includes `='"
                        };
                        if v.is_empty() || v.as_bytes().contains(&b'=') {
                            return Err(DIAG.error(problem, 1));
                        }
                        o.slot = Some(v.into())
                    }
                    "arg-file" => o.file = Some(v.into()),
                    "open-tty" => o.tty = true,
                    "verbose" => o.trace = true,
                    "interactive" => o.prompt = true,
                    "exit" => o.strict = true,
                    "no-run-if-empty" => o.skip = true,
                    "show-limits" => limits = true,
                    _ => unreachable!(),
                }
                continue;
            }
        };
        if matches!(o.group, Group::Replace(_)) && matches!(group, Group::Args(1)) {
            continue;
        }
        if !matches!(o.group, Group::Auto) && o.group.label() != group.label() {
            let name = match opt.name {
                "max-args" => "--max-args/-n",
                "L" => "-L",
                "max-lines" => "--max-lines/-l",
                _ => "--replace/-I/-i",
            };
            let old = o.group.label();
            bu_sys::eprintln!("xargs: warning: options {old} and {name} are mutually exclusive, ignoring previous {old} value");
        }
        o.group = group;
    }
    if limits {
        let _ = writeln!(io::stderr(), "Your environment variables take up {env_size} bytes\nPOSIX upper limit on argument length (this system): {capacity}\nPOSIX smallest allowable upper limit on argument length (all systems): 4096\nMaximum length of command we could actually use: {}\nSize of command buffer we are actually using: {}\nMaximum parallelism (--max-procs must be no greater): {}",capacity.saturating_sub(env_size),o.size,i32::MAX);
    }
    o.cmd = parsed.operands.into_iter().map(OsString::from).collect();
    if o.cmd.is_empty() {
        o.cmd.push("echo".into())
    }
    if o.delim.is_some() && o.end.is_some() {
        bu_sys::eprintln!("xargs: warning: the -E option has no effect if -0 or -d is used.\n");
    }
    Ok(o)
}

use bu_sys::{
    handlers::job_limit,
    signal::{Signal, SignalSet},
};

fn install(limit: usize) -> io::Result<()> {
    job_limit::install(limit).map_err(|e| io::Error::other(bu_sys::errno_name(&e)))
}

fn full(count: usize) -> bool {
    let limit = job_limit::get();
    limit != 0 && count >= limit
}

// Mask before inspecting the pool. sigsuspend atomically unblocks the three
// notifications so a resize between the capacity test and sleep cannot be lost.
fn wait_slot<T>(
    count: usize,
    mut scan: impl FnMut() -> io::Result<Option<T>>,
) -> io::Result<Option<T>> {
    let mut mask = SignalSet::default();
    for signal in [Signal::CHLD, Signal::USR1, Signal::USR2] {
        mask.insert(signal);
    }
    let old = mask.block()?;
    let result = loop {
        match scan() {
            Ok(None) if full(count) => {
                let _ = old.suspend_without(mask);
            }
            result => break result,
        }
    };
    old.restore()?;
    result
}

fn message(name: &OsStr, detail: &str) {
    let mut err = io::stderr().lock();
    let _ = err.write_all(b"xargs: ");
    let _ = err.write_all(name.as_bytes());
    let _ = writeln!(err, ": {detail}");
}

struct Jobs<'a> {
    o: &'a Options,
    children: Vec<(usize, Child)>,
    status: u8,
}
impl Jobs<'_> {
    fn reap(&mut self, block: bool, draining: bool) -> io::Result<bool> {
        let count = self.children.len();
        let mut scan = || {
            for (index, (_, child)) in self.children.iter_mut().enumerate() {
                if let Some(status) = child.try_wait()? {
                    return Ok(Some((index, status)));
                }
            }
            Ok(None)
        };
        let (index, result) = if !block {
            let Some(done) = scan()? else {
                return Ok(false);
            };
            done
        } else if !draining && self.o.parallel.is_some() {
            let Some(done) = wait_slot(count, scan)? else {
                return Ok(false);
            };
            done
        } else if count == 1 {
            (0, self.children[0].1.wait()?)
        } else {
            bu_sys::wait_for_child(scan)?
        };
        self.children.swap_remove(index);
        let name = &self.o.cmd[0];
        let code = match result.code() {
            Some(0) => 0,
            Some(255) => {
                message(name, "exited with status 255; aborting");
                124
            }
            Some(_) => 123,
            None => {
                message(
                    name,
                    &format!(
                        "terminated by signal {}",
                        result.signal().unwrap_or_default()
                    ),
                );
                125
            }
        };
        self.status = self.status.max(code);
        Ok(true)
    }
    /// Without -P, let the command end before more input is read, which may never come, or which
    /// a terminal has for the command. False means that nothing more is to run.
    fn settle(&mut self) -> io::Result<bool> {
        if self.o.parallel.is_none() && !self.children.is_empty() {
            self.reap(true, true)?;
        }
        Ok(self.status < 124)
    }
    fn launch(&mut self, words: &[&OsStr]) -> io::Result<()> {
        let o = self.o;
        // Many words take a while, and the last command can still run then.
        let mut cmd = Command::new(words[0]);
        cmd.args(&words[1..]);
        // Drain completed jobs even under -P0. Only block at capacity.
        while !self.children.is_empty() {
            if !self.reap(full(self.children.len()), false)? {
                break;
            }
        }
        if self.status >= 124 {
            return Ok(());
        }
        if o.trace || o.prompt {
            let line = words
                .iter()
                .map(|w| bu_quote::Style::ShellEscape.quote_bytes(w.as_bytes()))
                .collect::<Vec<_>>()
                .join(&b' ');
            io::stderr().write_all(&line)?;
            if o.prompt {
                let tty = File::open("/dev/tty").map_err(|e| {
                    io::Error::other(format!(
                        "failed to open /dev/tty for reading: {}",
                        bu_diag::file_error(&e)
                    ))
                })?;
                bu_sys::eprint!("?...");
                io::stderr().flush()?;
                let mut reply = Vec::new();
                io::BufReader::new(tty).read_until(b'\n', &mut reply)?;
                if !matches!(reply.first(), Some(b'y' | b'Y')) {
                    return Ok(());
                }
            } else {
                bu_sys::eprintln!()
            }
        }
        if o.tty {
            cmd.stdin(File::open("/dev/tty").map_err(|e| {
                io::Error::other(format!("‘/dev/tty’: {}", bu_diag::file_error(&e)))
            })?);
        } else {
            bu_sys::preserve_sigpipe(&mut cmd);
            if o.file.is_none() {
                cmd.stdin(Stdio::null());
            }
        }
        let slot = (0..=self.children.len())
            .find(|n| self.children.iter().all(|(s, _)| s != n))
            .unwrap();
        if let Some(key) = &o.slot {
            cmd.env(key, slot.to_string());
        }
        match cmd.spawn() {
            Ok(child) => self.children.push((slot, child)),
            Err(e)
                if bu_sys::errno::argument_list_too_long(&e)
                    && !o.strict
                    && matches!(o.group, Group::Auto | Group::Args(_))
                    && words.len() > o.cmd.len() + 1 =>
            {
                // The OS also charges for the argument pointer array. Divide
                // only the unlaunched items, preserving the fixed command.
                let mid = o.cmd.len() + (words.len() - o.cmd.len()) / 2;
                self.launch(&words[..mid])?;
                let mut rest: Vec<_> = o.cmd.iter().map(OsString::as_os_str).collect();
                rest.extend_from_slice(&words[mid..]);
                self.launch(&rest)?;
            }
            Err(e) => {
                message(words[0], &bu_diag::file_error(&e));
                self.status = if e.kind() == io::ErrorKind::NotFound {
                    127
                } else {
                    126
                };
            }
        }
        // The command runs on while the next one is prepared, which waits for it.
        Ok(())
    }
}
fn cost(words: &[OsString]) -> usize {
    words.iter().map(|w| w.len() + 1).sum()
}
fn replace(word: &OsStr, key: &[u8], item: &[u8], limit: usize) -> io::Result<OsString> {
    let mut bytes = word.as_bytes();
    let mut out = Vec::new();
    while let Some(i) = bytes.windows(key.len()).position(|x| x == key) {
        if out.len() + i + item.len() > limit {
            return Err(io::Error::other("argument list too long"));
        }
        out.extend(&bytes[..i]);
        out.extend(item);
        bytes = &bytes[i + key.len()..];
    }
    out.extend(bytes);
    Ok(OsString::from_vec(out))
}

/// Arguments that follow the fixed ones, one after another.
#[derive(Default)]
struct Words {
    text: Vec<u8>,
    /// Where each one ends.
    ends: Vec<usize>,
}
impl Words {
    fn push(&mut self, word: &[u8]) {
        self.text.extend_from_slice(word);
        self.ends.push(self.text.len());
    }
    fn iter(&self) -> impl Iterator<Item = &OsStr> {
        let mut start = 0;
        self.ends.iter().map(move |&end| {
            let word = &self.text[start..end];
            start = end;
            OsStr::from_bytes(word)
        })
    }
}

struct Batch<'a, 'b> {
    jobs: &'a mut Jobs<'b>,
    words: Words,
    bytes: usize,
    lines: usize,
    seen: bool,
}
impl Batch<'_, '_> {
    fn flush(&mut self) -> io::Result<()> {
        let fixed = self.jobs.o.cmd.iter().map(OsString::as_os_str);
        let words: Vec<_> = fixed.chain(self.words.iter()).collect();
        let result = self.jobs.launch(&words);
        self.words.text.clear();
        self.words.ends.clear();
        self.bytes = cost(&self.jobs.o.cmd);
        self.lines = 0;
        result
    }
    /// An argument as it was read. A NUL ends what the command gets of it, and the rest still
    /// counts for the size.
    fn item(&mut self, whole: &[u8]) -> io::Result<bool> {
        let o = self.jobs.o;
        let word = match o.delim {
            Some(0) => whole,
            _ => &whole[..find(whole, 0).unwrap_or(whole.len())],
        };
        if o.delim.is_none() && o.end.as_deref() == Some(word) {
            return Ok(false);
        }
        self.seen = true;
        if let Group::Replace(key) = &o.group {
            if whole.len() >= o.size {
                return Err(io::Error::other("argument line too long"));
            }
            if self.bytes > o.size {
                return Err(io::Error::other(NO_ROOM));
            }
            let mut words = vec![o.cmd[0].clone()];
            for w in &o.cmd[1..] {
                words.push(replace(w, key, word, o.size)?);
                if cost(&words) > o.size {
                    return Err(io::Error::other("argument list too long"));
                }
            }
            let words: Vec<_> = words.iter().map(OsString::as_os_str).collect();
            self.jobs.launch(&words)?;
        } else {
            if self.bytes + whole.len() + 1 > o.size {
                if self.words.ends.is_empty()
                    || matches!(o.group, Group::Lines(_))
                    || o.strict && matches!(o.group, Group::Args(_))
                {
                    // The word is too long for a command of its own, or it
                    // does not fit beside the others that -L or -x asks for.
                    let alone = cost(&o.cmd) + whole.len() + 1 > o.size;
                    let what = if alone { "line" } else { "list" };
                    return Err(io::Error::other(format!("argument {what} too long")));
                }
                self.flush()?;
                if self.bytes + whole.len() + 1 > o.size {
                    return Err(io::Error::other("argument line too long"));
                }
            }
            self.bytes += whole.len() + 1;
            self.words.push(word);
            if matches!(o.group, Group::Args(n) if self.words.ends.len() >= n) {
                self.flush()?
            }
        }
        Ok(self.jobs.status < 124)
    }
    fn line(&mut self) -> io::Result<()> {
        self.lines += 1;
        if matches!(self.jobs.o.group,Group::Lines(n) if self.lines>=n) {
            self.flush()?
        }
        Ok(())
    }
    fn read(&mut self, mut input: impl BufRead) -> io::Result<()> {
        let o = self.jobs.o;
        let replace = matches!(o.group, Group::Replace(_));
        // The bytes that end a run of plain ones, inside of quotation marks and outside.
        let mut special = [false; 256];
        for b in b"\0\n \t\x0b\x0c\r\\'\"" {
            special[usize::from(*b)] = true;
        }
        let mut word = Vec::new();
        let (mut quote, mut escaped, mut started, mut nonblank, mut warned) =
            (None, false, false, false, false);
        // Whether the last byte is a blank with a backslash. Like another blank at the end
        // of a line, it joins the next line to it.
        let mut joins = false;
        'input: loop {
            if !self.jobs.settle()? {
                return Ok(());
            }
            let ready = match input.fill_buf() {
                Ok(ready) => ready,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(io::Error::other(bu_diag::file_error(&e))),
            };
            if ready.is_empty() {
                break;
            }
            let mut rest = ready;
            while let Some((&b, after)) = rest.split_first() {
                if word.len() > o.size {
                    return Err(io::Error::other("argument line too long"));
                }
                if let Some(d) = o.delim {
                    let end = find(rest, d);
                    let (part, after) = rest.split_at(end.unwrap_or(rest.len()));
                    rest = after.get(1..).unwrap_or_default();
                    if end.is_some() && word.is_empty() {
                        if !self.item(part)? {
                            break 'input;
                        }
                    } else {
                        word.extend_from_slice(part);
                        if end.is_none() {
                            break;
                        }
                        if !self.item(&word)? {
                            break 'input;
                        }
                        word.clear();
                    }
                    self.line()?;
                    if self.jobs.status >= 124 {
                        return Ok(());
                    }
                    continue;
                }
                if !special[usize::from(b)] {
                    let end = after.iter().position(|&b| special[usize::from(b)]);
                    let (plain, after) = rest.split_at(end.map_or(rest.len(), |end| end + 1));
                    word.extend_from_slice(plain);
                    rest = after;
                    started = true;
                    (escaped, joins) = (false, false);
                    continue;
                }
                rest = after;
                let joined = std::mem::replace(&mut joins, escaped && matches!(b, b' ' | b'\t'));
                if b == 0 {
                    word.push(0);
                    if !warned {
                        bu_sys::eprintln!("xargs: WARNING: a NUL character occurred in the input.  It cannot be passed through in the argument list.  Did you mean to use the --null option?");
                        warned = true
                    }
                } else if escaped {
                    word.push(b);
                    escaped = false
                } else if let Some(q) = quote {
                    if b == q {
                        quote = None
                    } else if b == b'\n' {
                        return Err(unmatched(q));
                    } else {
                        word.push(b)
                    }
                } else if !started && matches!(b, 0x0b | 0x0c | b'\r') {
                    // Before an argument these are blanks too, such as the end of an empty
                    // line in a file from Windows. In one or after it they are text.
                } else if b == b'\n' || matches!(b, b' ' | b'\t') && (!replace || !started) {
                    let complete = started && !joined;
                    if started {
                        started = false;
                        if !self.item(&word)? {
                            break 'input;
                        }
                        word.clear();
                        nonblank = true;
                    }
                    if b == b'\n' && complete && nonblank {
                        self.line()?;
                        nonblank = false
                    }
                } else {
                    started = true;
                    match b {
                        b'\\' => escaped = true,
                        b'\'' | b'"' => quote = Some(b),
                        _ => word.push(b),
                    }
                }
                if self.jobs.status >= 124 {
                    return Ok(());
                }
            }
            let used = ready.len();
            input.consume(used);
        }
        // An empty last word counts for nothing without a newline or blank after it, also
        // when a quotation mark is all that is left of it.
        if !word.is_empty() {
            if let Some(q) = quote {
                return Err(unmatched(q));
            }
            self.item(&word)?;
        }
        if !self.words.ends.is_empty() || (!self.seen && !o.skip && !replace) {
            self.flush()?
        }
        Ok(())
    }
}
fn unmatched(q: u8) -> io::Error {
    io::Error::other(format!(
        "unmatched {} quote; by default quotes are special to xargs unless you use the -0 option",
        if q == b'\'' { "single" } else { "double" }
    ))
}
fn run(o: &Options) -> io::Result<u8> {
    bu_sys::default_sigchld()?;
    if let Some(n) = o.parallel {
        install(n)?;
    }
    let path = o.file.as_deref().unwrap_or(OsStr::new("-"));
    let input = bu_io::input(path).map_err(|e| {
        io::Error::other(format!(
            "Cannot open input file {}: {}",
            String::from_utf8(bu_quote::Style::Locale.quote_bytes(path.as_bytes())).unwrap(),
            bu_diag::file_error(&e)
        ))
    })?;
    let mut jobs = Jobs {
        o,
        children: vec![],
        status: 0,
    };
    let bytes = cost(&o.cmd);
    // With -I the first line counts before this.
    if bytes > o.size && !matches!(o.group, Group::Replace(_)) {
        return Err(io::Error::other(NO_ROOM));
    }
    if matches!(&o.group, Group::Replace(key) if key.is_empty()) && o.cmd.len() > 1 {
        return Err(io::Error::other("command too long"));
    }
    let mut batch = Batch {
        jobs: &mut jobs,
        words: Words::default(),
        bytes,
        lines: 0,
        seen: false,
    };
    let wrong = batch.read(input).err().map(|e| DIAG.error(e, 1));
    if wrong.is_some()
        && !batch.words.ends.is_empty()
        && !o.strict
        && !matches!(o.group, Group::Lines(_))
    {
        batch.flush()?;
    }
    while !jobs.children.is_empty() {
        jobs.reap(true, true)?;
    }
    // What a command returned counts for more than wrong input.
    Ok(match jobs.status {
        0 => u8::from(wrong.is_some()),
        status => status,
    })
}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    match parse(argv) {
        Err(code) => code,
        Ok(o) => run(&o).map_or_else(|e| DIAG.error(e, 1), ExitCode::from),
    }
}
