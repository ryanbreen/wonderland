//! The destinations of syslog.conf. Each one holds back the copies of a message that
//! come after it, and then writes how many there were.
use crate::{bad, forward::Forward};
use bu_sys::errno::ENXIO;
use bu_syslog::Rule;
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, IsTerminal, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// How long copies are held back at first, and after they went on for that long.
const FIRST: Duration = Duration::from_secs(30);
const LATER: Duration = Duration::from_secs(60);

/// A message with its header taken apart.
#[derive(Clone)]
pub struct Message {
    pub priority: u8,
    pub stamp: Vec<u8>,
    pub host: Vec<u8>,
    pub body: Vec<u8>,
    /// Another host sent it, or it is about this program's start. It goes to no other host.
    pub stays: bool,
}

impl Message {
    /// The whole message as RFC 5424 has it, with the time of now, as the sender's has whole seconds.
    fn modern(&self) -> Vec<u8> {
        let stamp = bu_syslog::stamp(true).unwrap_or_default();
        let end = |b: &u8| b"[: ".contains(b);
        let word = self.body.split(end).next().unwrap_or_default();
        let named = !word.is_empty() && word.len() <= 48 && word.iter().all(u8::is_ascii_graphic);
        // NAME: TEXT or NAME[PID]: TEXT. Anything else is a text without a program.
        let (tag, pid, text) = Some(&self.body[word.len()..])
            .filter(|_| named)
            .and_then(|rest| {
                let (pid, rest) = match rest.strip_prefix(b"[") {
                    None => (&b""[..], rest),
                    Some(rest) => rest.split_at(rest.iter().position(|&b| b == b']')?),
                };
                let rest = rest.strip_prefix(b"]").unwrap_or(rest);
                let digits = pid.iter().all(u8::is_ascii_digit);
                let text = rest.strip_prefix(b":").filter(|_| digits)?;
                Some((word, pid, text.strip_prefix(b" ").unwrap_or(text)))
            })
            .unwrap_or((b"", b"", &self.body));
        let header = bu_syslog::Message {
            pri: self.priority,
            host: &self.host,
            stamp: stamp.as_bytes(),
            tag,
            pid,
            modern: true,
        };
        header.encode(text)
    }
}

/// The file of an action, if its lines are to be as in RFC 5424. sysklogd has this option.
fn modern(action: &[u8]) -> Option<&[u8]> {
    let file = action.strip_suffix(b";RFC5424")?.trim_ascii_end();
    (file.starts_with(b"/") || file.starts_with(b"-/")).then_some(file)
}

struct Output {
    rule: Rule,
    pipe: Option<File>,
    last: Option<Message>,
    copies: u32,
    /// When the last line was written, and how long copies may wait after that.
    since: Instant,
    wait: Duration,
    /// Its last error was reported.
    failed: bool,
}

pub struct Options {
    pub file: Option<PathBuf>,
    pub directory: PathBuf,
    pub sync: bool,
    pub debug: bool,
    /// Send nothing to other hosts.
    pub alone: bool,
}

pub struct Outputs {
    options: Options,
    all: Vec<Output>,
    hosts: Vec<Forward>,
}

/// The files in a directory, in the order of their names. One that is not there has none.
fn files(directory: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    match fs::read_dir(directory) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
        Ok(entries) => {
            for entry in entries {
                let path = entry?.path();
                if fs::metadata(&path).is_ok_and(|m| m.is_file()) {
                    found.push(path);
                }
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Read the rules, and what is wrong with them. The ones that can be read hold without
/// the others in the directory.
fn rules(options: &Options, wrong: &mut Vec<String>) -> io::Result<Vec<Rule>> {
    let mut texts = Vec::new();
    let mut found = Vec::new();
    let default = Path::new("/etc/syslog.conf");
    let path = options.file.as_deref().unwrap_or(default);
    match fs::read(path) {
        Err(e) if options.file.is_none() && e.kind() == io::ErrorKind::NotFound => {}
        text => texts.push((path.to_path_buf(), text.map_err(|e| named(path, &e))?)),
    }
    let more = files(&options.directory).unwrap_or_else(|e| {
        wrong.push(bu_diag::file_error(&named(&options.directory, &e)));
        Vec::new()
    });
    for path in more {
        match fs::read(&path) {
            Ok(text) => texts.push((path, text)),
            Err(e) => wrong.push(bu_diag::file_error(&named(&path, &e))),
        }
    }
    if texts.is_empty() {
        texts.push((default.to_path_buf(), b"*.* /var/log/messages".to_vec()));
    }
    for (path, text) in &texts {
        found.extend(bu_syslog::rules(text, |line| {
            wrong.push(format!(
                "{}: line {line} is not a rule; skipping it",
                path.display()
            ));
        }));
    }
    Ok(found)
}

pub fn named(path: &Path, error: &io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("{}: {}", path.display(), bu_diag::file_error(error)),
    )
}

/// Show what -d asks for. Nobody has to be there to read it.
fn show(line: std::fmt::Arguments<'_>) {
    let _ = writeln!(bu_sys::stdout(), "{line}");
}

/// The flags to open a device or a pipe with, which must not hold up the others.
fn device() -> i32 {
    (bu_sys::OpenFlags::NONBLOCK | bu_sys::OpenFlags::NOFOLLOW) as i32 | bu_sys::terminal::O_NOCTTY
}

/// Write a line to a named pipe. It stays open, so that its reader does not see an end
/// between two messages.
fn feed(pipe: &mut Option<File>, path: &Path, line: &[u8]) -> io::Result<()> {
    if let Some(out) = pipe {
        match out.write_all(line) {
            // Its reader went away. Another one can be there already.
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => *pipe = None,
            result => return result.map_err(|e| named(path, &e)),
        }
    }
    let open = || {
        let mut options = OpenOptions::new();
        let out = options.write(true).custom_flags(device()).open(path)?;
        if !out.metadata()?.file_type().is_fifo() {
            return Err(bad("expected a named pipe"));
        }
        Ok(out)
    };
    let mut out = match open() {
        // Nobody listens, as at the /dev/xconsole of Debian's rules before xconsole starts.
        Err(e) if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(ENXIO) => {
            return Ok(())
        }
        out => out.map_err(|e| named(path, &e))?,
    };
    out.write_all(line).map_err(|e| named(path, &e))?;
    *pipe = Some(out);
    Ok(())
}

/// A line for a terminal. That does what control characters say, and anybody can send a
/// message. They appear as cat -v shows them.
fn visible(line: &[u8]) -> Vec<u8> {
    let mut safe = Vec::new();
    let show = |safe: &mut Vec<u8>, b: u8| {
        if !b.is_ascii() {
            safe.extend_from_slice(b"M-");
        }
        safe.extend_from_slice(&[b'^', b & 0x7f ^ 0x40]);
    };
    for part in line.utf8_chunks() {
        for c in part.valid().chars() {
            match (c, u8::try_from(c)) {
                ('\n', _) => safe.extend_from_slice(b"\r\n"),
                ('\t', _) => safe.push(b'\t'),
                // From 0x80 to 0x9f too, as one byte of Latin-1 or two of UTF-8.
                (_, Ok(b)) if c.is_control() => show(&mut safe, b),
                _ => safe.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            }
        }
        for &b in part.invalid() {
            match b {
                0x80..=0x9f => show(&mut safe, b),
                _ => safe.push(b),
            }
        }
    }
    safe
}

/// Write a line to a file or the terminals of users.
fn deliver(action: &[u8], line: &[u8], sync: bool) -> io::Result<()> {
    if action.starts_with(b"/") || action.starts_with(b"-/") {
        let path = Path::new(OsStr::from_bytes(
            action.strip_prefix(b"-").unwrap_or(action),
        ));
        let write = || {
            let mut out = OpenOptions::new()
                .create(true)
                .append(true)
                .mode(0o640)
                .custom_flags(bu_sys::terminal::O_NOCTTY)
                .open(path)?;
            if out.is_terminal() {
                out.write_all(&visible(line))?;
            } else {
                out.write_all(line)?;
            }
            if sync && !action.starts_with(b"-") {
                out.sync_data()?;
            }
            Ok(())
        };
        return write().map_err(|e| named(path, &e));
    }
    let safe = visible(line);
    for login in bu_utmp::current(None)? {
        if login.active()
            && (action == b"*" || action.split(|&c| c == b',').any(|u| u == login.user))
            && login.tty().is_some_and(|m| m.file_type().is_char_device())
        {
            let path = Path::new("/dev").join(OsStr::from_bytes(&login.line));
            if let Ok(mut out) = OpenOptions::new()
                .write(true)
                .custom_flags(device())
                .open(path)
            {
                let _ = out.write_all(&safe);
            }
        }
    }
    Ok(())
}

impl Output {
    fn new(rule: Rule) -> Self {
        Self {
            rule,
            pipe: None,
            last: None,
            copies: 0,
            since: Instant::now(),
            wait: FIRST,
            failed: false,
        }
    }

    fn put(
        &mut self,
        message: &Message,
        hosts: &mut [Forward],
        options: &Options,
    ) -> Option<String> {
        self.since = Instant::now();
        let action = &self.rule.action;
        let sent = if let Some(name) = action.strip_prefix(b"@") {
            let host = hosts.iter_mut().find(|h| h.name() == name);
            if let Some(host) = host.filter(|_| !message.stays && !options.alone) {
                let start = format!("<{}>", message.priority);
                host.send(&[start.as_bytes(), &message.stamp, b" ", &message.body].concat());
            }
            Ok(())
        } else if action == b"-" {
            // The preview exposes the selected input without local metadata.
            let line = [&message.body[..], b"\n"].concat();
            let mut out = io::stdout();
            if out.is_terminal() {
                out.write_all(&visible(&line))
            } else {
                out.write_all(&line)
            }
        } else if let Some(file) = modern(action) {
            let line = [&message.modern()[..], b"\n"].concat();
            deliver(file, &line, options.sync)
        } else {
            let line = [&message.stamp, &message.host, &message.body].map(|part| &part[..]);
            let line = [&line.join(&b' ')[..], b"\n"].concat();
            match action.strip_prefix(b"|") {
                Some(path) => feed(&mut self.pipe, Path::new(OsStr::from_bytes(path)), &line),
                None => deliver(action, &line, options.sync),
            }
        };
        let Err(error) = sent else {
            self.failed = false;
            return None;
        };
        (!std::mem::replace(&mut self.failed, true)).then(|| bu_diag::file_error(&error))
    }

    /// Write the copies that were held back.
    fn flush(&mut self, hosts: &mut [Forward], options: &Options) -> Option<String> {
        self.wait = LATER;
        let mut last = self.last.clone()?;
        match std::mem::take(&mut self.copies) {
            0 => return None,
            1 => {}
            n => last.body = format!("last message repeated {n} times").into_bytes(),
        }
        self.put(&last, hosts, options)
    }

    fn take(
        &mut self,
        message: &Message,
        hosts: &mut [Forward],
        options: &Options,
        wrong: &mut Vec<String>,
    ) {
        // Another host gets the priority too, and an error must not go unseen there among
        // the copies of a message that says the same. The other places have only the text.
        let sent = self.rule.action.starts_with(b"@");
        let same = |last: &Message| {
            last.body == message.body
                && last.host == message.host
                && (!sent || last.priority == message.priority)
        };
        // The preview has every line, and so has a file with the time and priority of each.
        let each = self.rule.action == b"-" || modern(&self.rule.action).is_some();
        if self.last.as_ref().is_some_and(same) && !each {
            self.last = Some(message.clone());
            self.copies += 1;
            if self.since.elapsed() >= self.wait {
                wrong.extend(self.flush(hosts, options));
            }
            return;
        }
        wrong.extend(self.flush(hosts, options));
        wrong.extend(self.put(message, hosts, options));
        self.last = Some(message.clone());
        self.wait = FIRST;
    }
}

fn finish(hosts: Vec<Forward>, limit: Duration) -> Vec<String> {
    let end = Instant::now() + limit;
    let left = || end.saturating_duration_since(Instant::now());
    let news = hosts.into_iter().flat_map(|host| host.finish(left()));
    news.collect()
}

impl Outputs {
    pub fn load(options: Options) -> io::Result<(Self, Vec<String>)> {
        let mut outputs = Self {
            options,
            all: Vec::new(),
            hosts: Vec::new(),
        };
        let wrong = outputs.reload()?;
        Ok((outputs, wrong))
    }

    /// Read the rules, or keep the old ones if that fails. A host that both name keeps
    /// the messages that wait for it. The result is what is wrong with the rules.
    pub fn reload(&mut self) -> io::Result<Vec<String>> {
        let mut wrong = Vec::new();
        let rules = rules(&self.options, &mut wrong)?;
        wrong.extend(self.flush());
        self.all = rules.into_iter().map(Output::new).collect();
        for output in &mut self.all {
            // A log exists from the start, and a wrong place for one is told now.
            let action = &output.rule.action;
            let action = modern(action).unwrap_or(action);
            if action.starts_with(b"/") || action.starts_with(b"-/") {
                if let Err(e) = deliver(action, b"", false) {
                    output.failed = true;
                    wrong.push(bu_diag::file_error(&e));
                }
            }
        }
        let mut old = std::mem::take(&mut self.hosts);
        for output in &self.all {
            let Some(name) = output.rule.action.strip_prefix(b"@") else {
                continue;
            };
            if self.options.alone || self.hosts.iter().any(|h| h.name() == name) {
                continue;
            }
            let host = match old.iter().position(|h| h.name() == name) {
                Some(i) => {
                    let host = old.swap_remove(i);
                    host.renew();
                    host
                }
                None => Forward::new(name),
            };
            self.hosts.push(host);
        }
        // The others are named no more. What waits for them is sent now or never.
        wrong.extend(finish(old, Duration::from_millis(100)));
        if self.options.debug {
            for output in &self.all {
                show(format_args!(
                    "rule for {}",
                    output.rule.action.escape_ascii()
                ));
            }
        }
        Ok(wrong)
    }

    /// Give a message to each destination whose rule selects it. The result is what
    /// went wrong, each error once until the destination works again.
    pub fn write(&mut self, message: &Message) -> Vec<String> {
        let mut wrong = Vec::new();
        if self.options.debug {
            show(format_args!(
                "<{}> from {}: {}",
                message.priority,
                message.host.escape_ascii(),
                message.body.escape_ascii()
            ));
        }
        for output in &mut self.all {
            let rule = &output.rule;
            if rule.matches(message.priority) && rule.takes(&message.body) {
                if self.options.debug {
                    show(format_args!("    to {}", rule.action.escape_ascii()));
                }
                output.take(message, &mut self.hosts, &self.options, &mut wrong);
            }
        }
        wrong
    }

    /// Write a mark where nothing else was written lately, so that the log shows that
    /// the system was up.
    pub fn mark(&mut self, message: &Message, lately: Duration) -> Vec<String> {
        let mut wrong = Vec::new();
        for output in &mut self.all {
            let quiet = output.last.is_none() || output.since.elapsed() >= lately;
            let rule = &output.rule;
            if rule.matches(message.priority) && rule.takes(&message.body) && quiet {
                wrong.extend(output.flush(&mut self.hosts, &self.options));
                wrong.extend(output.put(message, &mut self.hosts, &self.options));
                output.last = None;
            }
        }
        wrong
    }

    /// Write all copies that were held back.
    pub fn flush(&mut self) -> Vec<String> {
        let write = |output: &mut Output| output.flush(&mut self.hosts, &self.options);
        self.all.iter_mut().filter_map(write).collect()
    }

    /// Write the copies that were held back long enough.
    pub fn flush_old(&mut self) -> Vec<String> {
        let old = |o: &&mut Output| o.copies > 0 && o.since.elapsed() >= o.wait;
        let write = |output: &mut Output| output.flush(&mut self.hosts, &self.options);
        self.all.iter_mut().filter(old).filter_map(write).collect()
    }

    /// The time until copies have to be written.
    pub fn next(&self) -> Option<Duration> {
        let held = self.all.iter().filter(|o| o.copies > 0);
        held.map(|o| o.wait.saturating_sub(o.since.elapsed())).min()
    }

    /// What went wrong with the other hosts since the last time.
    pub fn news(&self) -> Vec<String> {
        self.hosts.iter().flat_map(Forward::news).collect()
    }

    /// Send what waits to the hosts whose address is known, for no longer than this, and
    /// nothing after that. The result is what went wrong with them.
    pub fn finish(&mut self, limit: Duration) -> Vec<String> {
        finish(std::mem::take(&mut self.hosts), limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(priority: u8) -> Message {
        Message {
            priority,
            stamp: b"Dec 19 01:02:03".to_vec(),
            host: b"here".to_vec(),
            body: b"job: same".to_vec(),
            stays: false,
        }
    }

    #[test]
    fn a_terminal_gets_no_control_characters() {
        let line = b"a\x1b[2J\tb\x07 \xc2\x9b2J \x9b2J \xc3\xa9 \xe9\n";
        let safe = b"a^[[2J\tb^G M-^[2J M-^[2J \xc3\xa9 \xe9\r\n";
        assert_eq!(
            visible(line).escape_ascii().to_string(),
            safe.escape_ascii().to_string()
        );
    }

    #[test]
    fn a_file_in_the_new_format_has_the_parts_of_each_message() {
        for (body, rest) in [
            ("sshd[12]: a b", "here sshd 12 - - a b"),
            ("job: same", "here job - - - same"),
            ("no program", "here - - - - no program"),
            ("a[b]: c", "here - - - - a[b]: c"),
            ("a[1", "here - - - - a[1"),
        ] {
            let message = Message {
                body: body.into(),
                ..message(38)
            };
            let line = String::from_utf8(message.modern()).unwrap();
            let (header, found) = line.split_once(" here").unwrap();
            assert_eq!(format!("here{found}"), rest);
            assert!(header.starts_with("<38>1 20") && header.len() == 38, "{header}");
        }
        assert_eq!(modern(b"-/var/log/a ;RFC5424"), Some(&b"-/var/log/a"[..]));
        assert_eq!(modern(b"@a;RFC5424"), None);
    }

    #[test]
    fn another_host_hears_of_an_error_among_copies() {
        let options = Options {
            file: None,
            directory: PathBuf::new(),
            sync: false,
            debug: false,
            alone: false,
        };
        for (action, held) in [("@there", 0), ("/dev/null", 1)] {
            let rule = bu_syslog::rules(format!("*.* {action}\n").as_bytes(), |_| ()).remove(0);
            let mut output = Output::new(rule);
            for priority in [14, 11] {
                output.take(&message(priority), &mut [], &options, &mut Vec::new());
            }
            assert_eq!(output.copies, held, "{action}");
        }
    }

    /// As inetutils-syslogd 2:2.6-3+deb13u3 writes them.
    #[test]
    fn marks_go_to_no_program_block() {
        let directory = std::env::temp_dir().join(format!("log-mark-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let at = |name: &str| directory.join(name);
        let text = format!(
            "!sshd\n*.* {}\n!*\n*.* {}\n",
            at("sshd").display(),
            at("all").display()
        );
        fs::write(at("rules"), text).unwrap();
        let options = Options {
            file: Some(at("rules")),
            directory: at("none"),
            sync: false,
            debug: false,
            alone: true,
        };
        let (mut outputs, wrong) = Outputs::load(options).unwrap();
        let mark = Message {
            body: b"-- MARK --".to_vec(),
            ..message(198)
        };
        assert!(wrong.is_empty() && outputs.mark(&mark, Duration::ZERO).is_empty());
        let sizes = ["sshd", "all"].map(|name| fs::metadata(at(name)).unwrap().len());
        fs::remove_dir_all(&directory).unwrap();
        assert_eq!(sizes, [0, 32]);
    }
}
