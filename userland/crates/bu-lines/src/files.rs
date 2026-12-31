use super::{
    buffer::Text,
    buffers::Leaving,
    commands::words,
    diagnostic,
    encoding::Encoding,
    file::{self, Unsaved},
    format::{strip_crlf, Forced, Form},
    interrupted,
    messages::DAMAGED,
    names::{Pattern, Rules},
    outside::Known,
    seen,
    value::Value,
    Editor, Result, FILTER_FAILED, FOLDER, MODIFIED, REFUSED, RESTRICTED, UNOPENED, UNREADABLE,
    WRITE,
};
use bu_sys::{
    isatty,
    screen::{self, ECHO, ICANON, ISIG, VMIN, VTIME},
    set_terminal_attributes,
    terminal::TCSANOW,
    terminal_attributes,
};
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read, Seek, Write},
    os::fd::AsFd,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::Path,
    process::{Command, ExitStatus, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

/// Ask below the lines of ex, where one key without Enter is the answer. Measured: what was
/// typed before the question is no answer, and the text about a yes takes the question's line.
fn agreed_below(question: &str) -> io::Result<bool> {
    let (stdin, mut out) = (io::stdin(), bu_sys::stdout());
    let tty = stdin.as_fd();
    let saved = terminal_attributes(tty)?;
    let mut single = saved;
    // Ctrl-C is an answer too.
    single.c_lflag &= !(ECHO | ICANON | ISIG);
    (single.c_cc[VMIN], single.c_cc[VTIME]) = (1, 0);
    screen::discard_input(tty)?;
    set_terminal_attributes(tty, TCSANOW, &single)?;
    let mut ask = || loop {
        write!(out, "{question}")?;
        out.flush()?;
        let mut key = [0];
        let count = loop {
            match screen::read_input(tty, &mut key) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted && !interrupted() => {}
                result => break result?,
            }
        };
        match key[0] {
            b'y' if count > 0 => {
                write!(out, "\r{:1$}\r", "", question.len())?;
                return Ok(true);
            }
            b'n' | 3 | 0x1b | 0 => {
                writeln!(out, "n")?;
                return Ok(false);
            }
            b' '..=b'~' => writeln!(out, "{}", char::from(key[0]))?,
            _ => writeln!(out)?,
        }
    };
    let result = ask();
    // The rest of the key, or what was typed after it, is no command.
    screen::discard_input(tty)?;
    set_terminal_attributes(tty, TCSANOW, &saved)?;
    result
}

/// What was read from a file or a command.
pub(crate) struct Reading {
    pub data: Vec<u8>,
    /// How many bytes the file has.
    pub size: usize,
    pub form: Form,
    /// Some of its bytes are not in the text, because ++bad= says so.
    pub lossy: bool,
    /// What to say about a file of ex.
    pub flags: Option<String>,
}

impl Reading {
    /// Something that is already text.
    fn text(data: Vec<u8>) -> Self {
        Self {
            size: data.len(),
            data,
            form: Form::default(),
            lossy: false,
            flags: None,
        }
    }
}

pub(crate) const UNWRITTEN: &str = "The option write is off";
pub(crate) const APART: &str = "The option buftype says that this text is no file";
pub(crate) const NO_WRITER: &str = "No commands for BufWriteCmd write this text";
pub(crate) const UNFIT: &str = "The encoding of the file lacks a character";
pub(crate) const IGNORED: &str = "No file that wildignore leaves";

/// Whether the user can write a file. Nothing is written to find out.
fn can_write(name: &[u8]) -> bool {
    let path = Path::new(OsStr::from_bytes(name));
    let Some(meta) = fs::metadata(path).ok().filter(fs::Metadata::is_file) else {
        return true;
    };
    // Measured: a mode that lets nobody write counts for root too.
    if meta.mode() & 0o222 == 0 {
        return false;
    }
    let refused = [
        io::ErrorKind::PermissionDenied,
        io::ErrorKind::ReadOnlyFilesystem,
    ];
    match fs::OpenOptions::new().write(true).open(path) {
        Ok(_) => true,
        Err(e) => !refused.contains(&e.kind()),
    }
}

/// Why a file is not written: another program wrote it.
pub(crate) const CHANGED: &str = "The file changed since it was read";
const PARTIAL: &str = "Partial write requires !";
const EXISTS: &str = "File exists";
pub(crate) const IS_FOLDER: &str = "The output file is a folder";
const WENT: &str = "Not written, because a command for BufWritePre went to another file";
/// Why ed does not write a file: its text would be lost.
const NOT_READ: &str = "The file was not read";

/// What the file of a text's name was when all of the text was read from it, or was written
/// to it as a whole. Only then, and while the file is still that, can the text replace it
/// without !. Text that is added to a file, and a part of the text, change nothing here.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Disk {
    /// It was not read yet, or nobody can look at it.
    #[default]
    Unread,
    /// The text came from elsewhere, and got the name later.
    Foreign,
    /// It is there, and could not be read. In ed the text has its name all the same.
    Refused,
    Missing,
    /// Its device, its inode, its size, and when it was written.
    File([u64; 3], (i64, i64)),
    /// The device and the inode of something else, such as a terminal.
    Special([u64; 2]),
}

impl Disk {
    fn of(m: &fs::Metadata) -> Self {
        Self::File([m.dev(), m.ino(), m.size()], (m.mtime(), m.mtime_nsec()))
    }
    pub(crate) fn now(name: &[u8]) -> Self {
        match fs::metadata(OsStr::from_bytes(name)) {
            Ok(m) if m.is_file() => Self::of(&m),
            Ok(m) => Self::Special([m.dev(), m.ino()]),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::Missing,
            Err(_) => Self::Unread,
        }
    }
    /// What a file is that could not be read.
    pub(crate) fn unreadable(name: &[u8]) -> Self {
        match Self::now(name) {
            Self::Missing => Self::Missing,
            _ => Self::Refused,
        }
    }
    /// Whether a name leads to this file, whatever it has now.
    pub(crate) fn is_at(self, path: &Path) -> bool {
        let same = |m: fs::Metadata| matches!(self, Self::File([dev, ino, _], _) if (dev, ino) == (m.dev(), m.ino()));
        fs::metadata(path).is_ok_and(same)
    }
    /// Why the text cannot take the place of what is there now, if it cannot.
    fn refusal(self, now: Self) -> Option<&'static str> {
        match self {
            Self::File(..) | Self::Special(_) if self == now => None,
            Self::File(..) | Self::Special(_) => Some(CHANGED),
            _ => Some(EXISTS),
        }
    }
}

/// Take the first part of a name for what it stands for: ~ is the home directory, and a
/// variable has its value. Vim's reference manual, editing.txt.
pub(super) fn expanded(text: &[u8]) -> Vec<u8> {
    let mut name = Vec::new();
    let mut rest = text;
    if let Some(home) = std::env::var_os("HOME") {
        if text == b"~" || text.starts_with(b"~/") {
            name.extend_from_slice(home.as_bytes());
            rest = &text[1..];
        }
    }
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        match (b == b'$').then(|| variable(&mut rest)).flatten() {
            Some(value) => name.extend(value),
            None => name.push(b),
        }
    }
    name
}

/// The value of the variable whose name comes next, if there is one.
fn variable(rest: &mut &[u8]) -> Option<Vec<u8>> {
    let letter = |b: &&u8| b.is_ascii_alphanumeric() || **b == b'_';
    let length = rest.iter().take_while(letter).count();
    let value = std::env::var_os(OsStr::from_bytes(&rest[..length]))?;
    *rest = &rest[length..];
    Some(value.as_bytes().to_vec())
}

/// Say how a command ended, below what it printed.
fn tell_status(status: ExitStatus, out: &mut dyn Write) -> Result<()> {
    let code = status.code().unwrap_or(-1);
    writeln!(out, "\nshell returned {code}").map_err(|_| WRITE)
}

/// All of a device or a pipe. One without an end, such as /dev/zero, never ends its line, and
/// the original refuses a line of more than 2 GiB too.
fn read_all(mut from: impl Read) -> io::Result<Vec<u8>> {
    const LONGEST: usize = i32::MAX as usize;
    let (mut data, mut block) = (Vec::new(), vec![0; 1 << 16]);
    let mut line = 0;
    loop {
        let read = match from.read(&mut block) {
            Ok(0) => return Ok(data),
            Ok(count) => &block[..count],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let first = read.iter().position(|&byte| byte == b'\n');
        if line + first.unwrap_or(read.len()) > LONGEST {
            return Err(io::Error::other("Line too long"));
        }
        line = match read.iter().rposition(|&byte| byte == b'\n') {
            Some(at) => read.len() - at - 1,
            None => line + read.len(),
        };
        data.try_reserve(read.len())?;
        data.extend_from_slice(read);
    }
}

impl Editor {
    // POSIX.1-2024 ed, Asynchronous Events. Run after unwinding the
    // interrupted command, even if the terminal can no longer print.
    pub(crate) fn hangup(&mut self, out: &mut dyn Write) -> u8 {
        if self.options.ex {
            // POSIX ex exits unsuccessfully. GNU ed's hangup capture exits 0.
            let _ = self.rescue();
            return 1;
        }
        if self.buffer.modified() && !self.buffer.is_empty() {
            match self.write_hup() {
                Ok(bytes) => {
                    let _ = self.count(bytes, out);
                }
                Err(_) => return 1,
            }
        }
        0
    }
    /// Keep all unsaved text when a signal ends ex or vi. -r finds the copies, and what no folder
    /// for copies takes goes where the text of ed does.
    pub fn rescue(&mut self) -> Result<()> {
        let mut result = self.preserve_all();
        let leave = |editor: &mut Self| match editor.buffer.is_empty() {
            true => Ok(0),
            false => editor.write_hup(),
        };
        // A copy that was made leaves a text that counts as saved.
        let mut left = Vec::new();
        if self.buffer.modified() {
            left.push(leave(self));
        }
        for number in self.unsaved() {
            left.extend(self.within(number, leave));
        }
        if !left.is_empty() && left.iter().all(io::Result::is_ok) {
            result = Err("No folder takes a copy for -r. The unsaved text is in ed.hup");
        }
        result
    }
    /// Write the text to ed.hup in the current folder, or else in the home directory, and say how
    /// long it is. ex can have several texts, and leaves a file with that name as it is: the next
    /// one is ed.hup.2.
    fn write_hup(&self) -> io::Result<usize> {
        let text = self.buffer.bytes();
        // A copy with other characters than the file is better than none.
        let ends = self.buffer.form.ends;
        let bytes = self.in_form(self.buffer.form, text.clone(), true);
        let bytes = bytes.unwrap_or_else(|_| ends.encode(text));
        let current = Path::new(OsStr::from_bytes(&self.name));
        let save = |dir: &Path| {
            let mut target = dir.join("ed.hup");
            let mut number = 1;
            while self.options.ex && target.symlink_metadata().is_ok() {
                number += 1;
                target = dir.join(format!("ed.hup.{number}"));
            }
            file::save_recovery(dir, &target, current, &bytes)
        };
        save(Path::new(".")).or_else(|error| {
            let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
            home.map_or(Err(error), |home| save(Path::new(&home)))
        })?;
        Ok(bytes.len())
    }
    pub(crate) fn checked(&self, name: &[u8]) -> Result<()> {
        if name.is_empty() {
            return Err("No current filename");
        }
        if !self.options.ex && name.ends_with(b"/") && !name.starts_with(b"!") {
            return Err(FOLDER);
        }
        // GNU ed(1), --unsafe-names. Shell operands are commands, not paths.
        if !self.options.ex
            && !self.options.unsafe_names
            && !name.starts_with(b"!")
            && name.iter().any(|b| (1..=31).contains(b))
        {
            return Err("Control characters 1-31 not allowed in file names");
        }
        if self.options.restricted && !self.options.ex {
            if name.starts_with(b"!") {
                return Err("Shell access restricted");
            }
            if name.contains(&b'/') || name == b".." {
                return Err("Directory access restricted");
            }
        }
        Ok(())
    }
    fn io_error(&self, name: &[u8], err: io::Error) {
        if !self.options.quiet && !self.options.ex {
            let _ = diagnostic(name, &bu_diag::file_error(&err));
        }
    }
    /// Notice a file that cannot be written, for the warning that comes with the first
    /// change of its text. What a command printed leaves the notice of the file before it.
    pub(crate) fn notice(&mut self, name: &[u8], pipe: bool) {
        if self.options.ex {
            return;
        }
        let read_only = if pipe {
            self.read_only.is_some()
        } else {
            Path::new(OsStr::from_bytes(name)).is_dir() || !can_write(name)
        };
        self.read_only = read_only.then(|| self.buffer.revision());
    }
    /// Say once that the changed text came from a file that cannot be written.
    pub(crate) fn warn_read_only(&mut self) {
        let changed = |revision: &mut u64| *revision != self.buffer.revision();
        if self.read_only.take_if(changed).is_some() && !self.options.quiet {
            let _ = diagnostic(&self.name, "warning: read-only file");
        }
    }
    fn count(&self, n: usize, out: &mut dyn Write) -> Result<()> {
        if !self.options.script && !self.options.ex {
            writeln!(out, "{n}").map_err(|_| WRITE)?
        }
        Ok(())
    }
    /// The option -Z of vi and ex.
    pub(crate) fn unrestricted(&self) -> Result<()> {
        if self.options.restricted {
            return Err(RESTRICTED);
        }
        Ok(())
    }
    /// Whether a command that leaves the text writes it.
    pub(crate) fn writes_first(&self) -> bool {
        self.flag("autowrite") || self.flag("autowriteall")
    }
    fn shell(&mut self, cmd: &[u8], out: &mut dyn Write) -> Result<Command> {
        if self.options.ex {
            if self.buffer.modified() && self.writes_first() {
                self.save(out)?;
            }
            let command = self.ex_shell(cmd)?;
            out.flush().map_err(|_| WRITE)?;
            return Ok(command);
        }
        if self.options.restricted {
            return Err("Shell access restricted");
        }
        let mut text = Vec::new();
        let mut expanded = false;
        let mut rest = cmd;
        if let Some(tail) = cmd.strip_prefix(b"!") {
            if self.last_shell.is_empty() {
                return Err("No previous command");
            }
            text.extend_from_slice(&self.last_shell);
            rest = tail;
            expanded = true;
        }
        while let Some((&c, tail)) = rest.split_first() {
            rest = tail;
            if c == b'\\' && !tail.is_empty() {
                // Measured: a backslash goes away in front of a % alone.
                if tail[0] != b'%' {
                    text.push(c);
                }
                text.push(tail[0]);
                rest = &tail[1..];
            } else if c == b'%' {
                self.checked(&self.name)?;
                // A name that the shell would split or act on is quoted as one
                // word. So is a name that could be an assignment, and a number
                // in front of a redirection, whose descriptor it would be. At
                // the end, `!!>` can add the redirection later.
                let plain =
                    |b: &u8| b.is_ascii_alphanumeric() || b"%+,-./:@_".contains(b) || *b >= 128;
                let descriptor = matches!(tail.first(), None | Some(b'<' | b'>'))
                    && self.name.iter().all(u8::is_ascii_digit);
                if self.name.iter().all(plain) && !descriptor {
                    text.extend_from_slice(&self.name)
                } else {
                    text.push(b'\'');
                    for &b in &self.name {
                        if b == b'\'' {
                            text.extend_from_slice(b"'\\''")
                        } else {
                            text.push(b)
                        }
                    }
                    text.push(b'\'');
                }
                expanded = true
            } else {
                text.push(c)
            }
        }
        if expanded {
            let shown = if self.options.ex {
                seen(&text)
            } else {
                text[..].into()
            };
            out.write_all(&shown)
                .and_then(|_| out.write_all(b"\n"))
                .map_err(|_| WRITE)?;
        }
        out.flush().map_err(|_| WRITE)?;
        self.last_shell = text;
        let mut command = Command::new("/bin/sh");
        command.arg0("sh").arg("-c");
        command.arg(OsStr::from_bytes(&self.last_shell));
        Ok(command)
    }
    // POSIX ex Escape. Only user-entered shell text is program source.
    // Pass filenames through the environment even for quoted placeholders
    // and repeated commands. No byte of a pathname enters the script.
    fn ex_shell(&mut self, cmd: &[u8]) -> Result<Command> {
        self.unrestricted()?;
        self.expect_changes();
        let mut script = Vec::new();
        // Measured: the last command has the names that it had when it ran.
        let mut names = match cmd.contains(&b'!') {
            true => self.last_names.clone(),
            false => Vec::new(),
        };
        let mut quote = 0;
        let mut escapes = false;
        let mut it = cmd.iter().copied().peekable();
        while let Some(b) = it.next() {
            let escaped = std::mem::take(&mut escapes);
            match b {
                b'\\' => match it.next_if(|b| matches!(b, b'%' | b'#' | b'!')) {
                    // Measured: this is so after another backslash too.
                    Some(sign) => script.push(sign),
                    None => {
                        script.push(b);
                        escapes = !escaped && quote != b'\'';
                    }
                },
                b'\'' | b'"' if !escaped => {
                    if quote == b {
                        quote = 0;
                    } else if quote == 0 {
                        quote = b;
                    }
                    script.push(b);
                }
                b'%' | b'#' | b'<' => {
                    let rest: Vec<u8> = it.clone().collect();
                    let mut rest = &rest[..];
                    if b == b'<' && !Self::is_special(rest) {
                        script.push(b);
                        continue;
                    }
                    let before = rest.len();
                    let first = names.len();
                    if let Some(listed) = self.listed_names(b, &mut rest)? {
                        names.extend_from_slice(listed);
                    } else {
                        let (name, quoted) = self.changed_name(b, &mut rest)?;
                        // The shell gets a name as one word anyway, except between these.
                        names.push(match quoted && quote == b'"' {
                            true => super::names::quoted_for_shell(&name),
                            false => name,
                        });
                    }
                    if let Some(last) = (before - rest.len()).checked_sub(1) {
                        it.nth(last);
                    }
                    let delimiter = match quote {
                        b'"' => b"" as &[u8],
                        b'\'' => b"'\"",
                        _ => b"\"",
                    };
                    for at in first..names.len() {
                        if at > first {
                            script.push(b' ');
                        }
                        script.extend_from_slice(delimiter);
                        script.extend_from_slice(format!("${{EX_NAME{}}}", at + 1).as_bytes());
                        script.extend(delimiter.iter().rev());
                    }
                }
                b'!' => {
                    if self.last_shell.is_empty() {
                        return Err("No previous command");
                    }
                    script.extend_from_slice(&self.last_shell);
                }
                _ => script.push(b),
            }
        }
        self.last_shell = script;
        let mut command = Command::new(OsStr::from_bytes(self.value("shell")));
        command.arg("-c").arg(OsStr::from_bytes(&self.last_shell));
        for (at, name) in names.iter().enumerate() {
            command.env(format!("EX_NAME{}", at + 1), OsStr::from_bytes(name));
        }
        self.last_names = names;
        Ok(command)
    }
    /// Text as the input of a command, on an unlinked descriptor: feeding a large text to a
    /// pipe could block the output drain, and a command that does not read all of it would
    /// end the editor with SIGPIPE. POSIX open(O_EXCL), unlink and lseek.
    pub(super) fn staged(text: &[u8]) -> Result<fs::File> {
        // Two editors can filter at once in one process.
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!(".ex-filter-{}-{number}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let mut input = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| "Cannot stage filter input")?;
        fs::remove_file(path).map_err(|_| "Cannot unlink filter input")?;
        input
            .write_all(text)
            .and_then(|_| input.rewind())
            .map_err(|_| WRITE)?;
        Ok(input)
    }
    pub fn filter(&mut self, lo: usize, hi: usize, cmd: &[u8], out: &mut dyn Write) -> Result<()> {
        self.buffer.check(lo, hi)?;
        let text = self.for_command(lo, hi);
        let marked = Encoding::marked(&text).is_some();
        let input = Self::staged(&text)?;
        // POSIX ex Escape merges the streams in write order. Drain the
        // shared pipe before waiting, and reap the child even on read error.
        let (mut reader, writer) = io::pipe().map_err(|_| "Cannot open filter pipe")?;
        let stderr = writer
            .try_clone()
            .map_err(|_| "Cannot duplicate filter pipe")?;
        let mut child = self
            .ex_shell(cmd)?
            .stdin(input)
            .stdout(writer)
            .stderr(stderr)
            .spawn()
            .map_err(|_| "Cannot execute filter")?;
        let mut data = Vec::new();
        let read = reader.read_to_end(&mut data);
        drop(reader);
        let status = child.wait().map_err(|_| "Cannot wait for filter")?;
        read.map_err(|_| "Cannot read filter output")?;
        self.decode_output(&mut data, marked);
        if !status.success() {
            out.write_all(&data).map_err(|_| WRITE)?;
            return Err(FILTER_FAILED);
        }
        let nothing = data.is_empty() || self.ask && data == b"\n";
        if self.buffer.is_empty() && self.options.ex && nothing {
            // Measured: a text without lines stays one.
            self.fruitless = !self.ask;
            return Ok(());
        }
        self.rework(lo, hi, Text::lines(data).collect());
        self.buffer.focus(lo);
        Ok(())
    }
    /// Say before a shell command that the files do not have all of the text.
    pub(crate) fn warn_unsaved(&self, out: &mut dyn Write) -> Result<()> {
        let warn = self.options.ex && !self.options.script && self.flag("warn");
        if warn && self.any_modified() && !self.writes_first() {
            writeln!(out, "[No write since last change]").map_err(|_| WRITE)?;
        }
        Ok(())
    }
    pub(crate) fn escape(
        &mut self,
        range: Option<(usize, usize)>,
        cmd: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        if let Some((lo, hi)) = range.filter(|_| self.options.ex) {
            let (lo, hi) = match self.buffer.is_empty() {
                true => (1, 1),
                false => (lo, hi),
            };
            self.filter(lo, hi, cmd, out)?;
            self.tell_here("ShellFilterPost");
            self.note(hi - lo + 1, "filtered");
            // Measured: it does not say how many lines came or went.
            self.quiet = true;
            return Ok(());
        }
        self.warn_unsaved(out)?;
        let mut command = self.shell(cmd, out)?;
        let mut run = |input| command.stdin(input).status();
        let status = match self.options.ex {
            true => run(Stdio::inherit()),
            false => self.unread.lend(run),
        }
        .map_err(|_| "Cannot execute shell")?;
        self.tell_here("ShellCmdPost");
        if self.options.ex && !self.options.script && !status.success() {
            tell_status(status, out)?;
        } else if !self.options.script {
            writeln!(out, "!").map_err(|_| WRITE)?;
        }
        Ok(())
    }
    /// Run a program of :make and :grep, whose arguments have their names already.
    pub(crate) fn run_program(&mut self, program: &[u8], out: &mut dyn Write) -> Result<()> {
        self.unrestricted()?;
        self.expect_changes();
        self.warn_unsaved(out)?;
        out.flush().map_err(|_| WRITE)?;
        let mut command = Command::new(OsStr::from_bytes(self.value("shell")));
        command.arg("-c").arg(OsStr::from_bytes(program));
        let status = command.stdin(Stdio::inherit()).status();
        let status = status.map_err(|_| "Cannot execute shell")?;
        let code = super::value::Value::Number(status.code().unwrap_or(-1).into());
        self.own_variables.insert(b"shell_error".to_vec(), code);
        self.tell_here("ShellCmdPost");
        Ok(())
    }
    /// What a command gets of the text. Measured: its lines end as those of the file.
    fn for_command(&self, lo: usize, hi: usize) -> Vec<u8> {
        let text = self.buffer.range(lo, hi);
        match self.options.ex && !self.compatible {
            true => self.buffer.form.ends.encode(text),
            false => text,
        }
    }
    /// What a file gets of the text, which has its last line or not. Fails, and says where,
    /// if the encoding lacks one of the characters. Vim writes another one there.
    pub(crate) fn in_form(&self, form: Form, mut text: Vec<u8>, last: bool) -> Result<Vec<u8>> {
        if form.open && last && text.ends_with(b"\n") {
            text.pop();
        }
        form.encode(text).map_err(|_| UNFIT)
    }
    /// What a file or a command holds, and for a file of ex what to say about it.
    pub(crate) fn read(
        &mut self,
        name: &[u8],
        startup: bool,
        pipe: bool,
        out: &mut dyn Write,
    ) -> Result<Reading> {
        self.checked(name)?;
        let mut data = if pipe {
            let cmd = &name[1..];
            if self.options.ex {
                return Ok(Reading::text(self.read_command(cmd)?));
            }
            let mut command = self.shell(cmd, out)?;
            command.stdout(Stdio::piped()).stderr(Stdio::inherit());
            self.unread
                .lend(|input| {
                    let mut child = command.stdin(input).spawn()?;
                    // The pipe closes before the wait, so a command that never stops ends too.
                    let read = child.stdout.take().map_or(Ok(Vec::new()), read_all);
                    child.wait().and(read)
                })
                .map_err(|_| "Cannot open input pipe")?
        } else {
            let mut opened = false;
            let read = fs::File::open(OsStr::from_bytes(name)).and_then(|mut file| {
                opened = true;
                if self.options.ex || file.metadata()?.is_file() {
                    let mut data = Vec::new();
                    return file.read_to_end(&mut data).map(|_| data);
                }
                read_all(file)
            });
            match read {
                Ok(data) => data,
                Err(e) => {
                    let missing = e.kind() == io::ErrorKind::NotFound;
                    self.io_error(name, e);
                    if startup && missing && self.options.ex {
                        self.tell_new(name);
                        // A new file gets the format that comes first.
                        let mut reading = Reading::text(Vec::new());
                        let (form, ..) = self.decode(&mut reading.data, true);
                        let encoding = self.forced.encoding;
                        reading.form = self.fresh_form();
                        reading.form.ends = form.ends;
                        reading.form.encoding = encoding.unwrap_or(reading.form.encoding);
                        return Ok(reading);
                    }
                    if opened && !self.options.ex {
                        return Err(UNREADABLE);
                    }
                    return Err(self.blame(name, UNOPENED));
                }
            }
        };
        if !data.is_empty() && !data.ends_with(b"\n") && !data.contains(&0) && !self.options.ex {
            data.push(b'\n');
            if !self.options.script {
                writeln!(out, "Newline appended").map_err(|_| WRITE)?
            }
        }
        if self.options.strip_cr {
            strip_crlf(&mut data);
        }
        let size = data.len();
        if startup {
            self.count(size, out)?;
        }
        if !self.options.ex {
            return Ok(Reading::text(data));
        }
        let mut flags = Vec::new();
        if startup {
            self.options.readonly |= !can_write(name);
        }
        if self.options.readonly && startup {
            flags.push("[RO]");
        }
        let (form, said, size, lossy) = self.decode(&mut data, startup);
        flags.push(&said);
        let mut flags = flags.concat();
        if !flags.is_empty() {
            flags.insert(0, ' ');
        }
        Ok(Reading {
            data,
            size,
            form,
            lossy,
            flags: Some(flags),
        })
    }
    /// What a command prints, its errors too, for :r with a command.
    fn read_command(&mut self, cmd: &[u8]) -> Result<Vec<u8>> {
        const PIPE: &str = "Cannot open input pipe";
        let (mut reader, writer) = io::pipe().map_err(|_| PIPE)?;
        let errors = writer.try_clone().map_err(|_| PIPE)?;
        let mut child = self
            .ex_shell(cmd)?
            .stdin(Stdio::inherit())
            .stdout(writer)
            .stderr(errors)
            .spawn()
            .map_err(|_| PIPE)?;
        let mut data = Vec::new();
        let read = reader.read_to_end(&mut data);
        let status = child.wait().map_err(|_| PIPE)?;
        read.map_err(|_| "Cannot read filter output")?;
        self.decode_output(&mut data, false);
        if !status.success() {
            self.note = format!("shell returned {}", status.code().unwrap_or(-1));
        }
        Ok(data)
    }
    /// The form of what the command that runs writes.
    pub(crate) fn form_to_write(&self) -> Form {
        let mut form = self.buffer.form;
        form.open &= self.forced.binary.unwrap_or(self.buffer.keeps_end);
        if self.binary() {
            // Vim's reference manual, binary: the bytes are what the text has.
            form = Form {
                open: form.open,
                ..Form::default()
            };
        }
        form.ends = self.forced.ends.unwrap_or(form.ends);
        form.encoding = self.forced.encoding.unwrap_or(form.encoding);
        form
    }
    pub(crate) fn load(&mut self, name: &[u8], data: impl Into<Vec<u8>>, form: Form) {
        let data = data.into();
        self.toggle = false;
        // Measured: after e in the command list of ed's g nothing can be undone.
        (self.side, self.started) = (None, None);
        self.cut = !self.options.ex && self.in_global;
        self.loaded = true;
        let partial = !self.options.ex && !data.is_empty() && !data.ends_with(b"\n");
        self.buffer.load(data, partial);
        self.buffer.passing = super::buffers::is_passing(self.value("buftype"));
        self.comes_from(Disk::Unread);
        self.known = match self.options.ex && !name.is_empty() {
            true => Known::of(name),
            false => Known::default(),
        };
        if self.options.ex {
            self.buffer.form = form;
            self.buffer.keep_form();
            if !self.buffer.is_empty() {
                // Measured: '' is there from the start, and moves with the first line.
                let _ = self.buffer.mark(b'\'', 1, 0);
            }
            self.fasten();
        } else if !name.starts_with(b"!") {
            self.name = name.to_vec()
        }
    }
    pub fn open(&mut self, name: &[u8], out: &mut dyn Write) -> Result<()> {
        if self.options.ex {
            let how = Leaving {
                force: true,
                ..Default::default()
            };
            return self.visit(name, how, out);
        }
        let pipe = name.starts_with(b"!");
        // A change that comes while the file is read counts as one after it.
        let disk = Disk::now(name);
        let reading = self.read(name, true, pipe, out)?;
        self.load(name, reading.data, Form::default());
        self.notice(name, pipe);
        self.comes_from(disk);
        Ok(())
    }
    /// Note what the text was read from, or written to.
    pub(crate) fn comes_from(&mut self, disk: Disk) {
        self.disk = disk;
        self.buffer.filed = matches!(disk, Disk::File(..));
    }
    /// Make what another program gives the text, which has no name and is not saved.
    pub fn open_input(&mut self, mut data: Vec<u8>) {
        let (form, said, size, _) = self.decode(&mut data, true);
        self.load(b"", data, form);
        self.buffer.focus(1);
        if !self.readonly() {
            self.buffer.unsaved();
        }
        let space = if said.is_empty() { "" } else { " " };
        let flags = format!("{space}{said}");
        self.tell_file(b"-stdin-", &flags, (self.buffer.len(), size), "");
    }
    /// A file name as a command line takes it: the opposite of what filename does. At its
    /// start some characters would be more than a part of a name.
    pub fn escaped(name: &[u8]) -> Vec<u8> {
        let mut text = Vec::new();
        for (at, b) in name.iter().enumerate() {
            if b" \t\n\\%#$|*?[{<!\"'`".contains(b) || at == 0 && b"+>~".contains(b) {
                text.push(b'\\');
            }
            text.push(*b);
        }
        text
    }
    /// The one file that a command line names. A pattern that matches none is the name of a
    /// new file.
    pub(crate) fn filename(&self, arg: &[u8]) -> Result<Vec<u8>> {
        let pattern = self.pattern_of(arg)?;
        if pattern.wild.is_empty() {
            return Ok(pattern.text);
        }
        let rules = self.file_rules();
        let Some(mut files) = self.files_of(&pattern, &rules)? else {
            return Ok(pattern.text);
        };
        // Measured: one of a usual kind wins over any number of the others.
        let usual = files.iter().filter(|name| !rules.is_last(name)).count();
        match (files.len(), usual) {
            // Vim says nothing then, and stays in its file.
            (0, _) => Err(IGNORED),
            (1, _) | (_, 1) => Ok(files.swap_remove(0)),
            _ => Err("Too many file names"),
        }
    }
    /// The files that a list of names stands for.
    pub(crate) fn filenames(&self, args: &[u8]) -> Result<Vec<Vec<u8>>> {
        let mut all = Vec::new();
        // Measured: a list of files does not mind wildignorecase.
        let mut rules = self.file_rules();
        rules.any_case = false;
        for arg in words(args) {
            if self.options.ex && arg == b"##" {
                all.extend_from_slice(self.listed_names(b'#', &mut &arg[1..])?.unwrap_or(&[]));
                continue;
            }
            let pattern = self.pattern_of(arg)?;
            match pattern.wild.is_empty() {
                true => all.push(pattern.text),
                false => match self.files_of(&pattern, &rules)? {
                    None => all.push(pattern.text),
                    Some(files) => all.extend(files),
                },
            }
        }
        match all.is_empty() && !args.trim_ascii().is_empty() {
            true => Err(IGNORED),
            false => Ok(all),
        }
    }
    /// The files that a pattern stands for without those of wildignore, or None if it has
    /// none at all.
    fn files_of(&self, pattern: &Pattern, rules: &Rules) -> Result<Option<Vec<Vec<u8>>>> {
        let files = pattern.files(rules);
        self.checkpoint()?;
        let all = Rules {
            any_case: rules.any_case,
            ..Default::default()
        };
        let none = files.is_empty() && pattern.files(&all).is_empty();
        Ok((!none).then_some(files))
    }
    pub(crate) fn pattern_of(&self, arg: &[u8]) -> Result<Pattern> {
        let mut pattern = Pattern::default();
        if !self.options.ex || !arg.iter().any(|b| b"%#\\~$*?[<".contains(b)) {
            pattern.text = arg.to_vec();
            return Ok(pattern);
        }
        let name = &mut pattern.text;
        let mut rest = arg;
        // Vim's reference manual, editing.txt: ~ is the home directory.
        if let Some(home) = std::env::var_os("HOME") {
            if arg == b"~" || arg.starts_with(b"~/") {
                name.extend_from_slice(home.as_bytes());
                rest = &arg[1..];
            }
        }
        while let Some((&b, tail)) = rest.split_first() {
            rest = tail;
            match b {
                b'%' | b'#' => match self.listed_names(b, &mut rest)? {
                    Some(listed) => name.extend(listed.join(&b' ')),
                    None => name.extend(self.name_for(b, &mut rest)?),
                },
                b'$' => match variable(&mut rest) {
                    Some(value) => name.extend(value),
                    None => name.push(b),
                },
                // Measured: it goes away in front of any character.
                b'\\' if !rest.is_empty() => {
                    name.push(rest[0]);
                    rest = &rest[1..];
                }
                b'<' if Self::is_special(rest) => name.extend(self.name_for(b, &mut rest)?),
                b'*' | b'?' | b'[' => {
                    pattern.wild.push(name.len());
                    name.push(b);
                }
                _ => name.push(b),
            }
        }
        // Without its ] a [ stands for itself.
        let text = &pattern.text;
        let closes = |at: usize| text[at + 1..].iter().skip(1).any(|&b| b == b']');
        pattern.wild.retain(|&at| text[at] != b'[' || closes(at));
        Ok(pattern)
    }
    fn asks_to_write_over(&self) -> bool {
        match self.ask {
            true => self.asker.is_some(),
            false => self.asks_below(),
        }
    }
    /// Whether ex can ask the one who types its commands.
    fn asks_below(&self) -> bool {
        self.options.ex && !self.options.script && {
            isatty(io::stdin().as_fd()) && isatty(io::stdout().as_fd())
        }
    }
    /// Ask whether to write to a file that another program changed. Measured: ! does not
    /// say so before the question, and after a no the command has not failed.
    fn write_over(&mut self, name: &[u8], out: &mut dyn Write) -> Result<()> {
        const WARNING: &str = "WARNING: The file has been changed since reading it!!!\n";
        const QUESTION: &str = "Do you really want to write to it (y/n)?";
        let asker = self.asker.clone().filter(|_| self.ask);
        if asker.is_none() && !self.asks_below() {
            return Ok(());
        }
        let mut text = Vec::new();
        if !self.hushing {
            text.extend([Self::quoted(name).as_bytes(), b"\n"].concat());
        }
        text.extend_from_slice(WARNING.as_bytes());
        self.asked += 1;
        let Some(asker) = asker else {
            out.write_all(&text).map_err(|_| WRITE)?;
            out.flush().map_err(|_| WRITE)?;
            self.declined = !agreed_below(QUESTION).unwrap_or(false);
            return match self.declined {
                true => Err(REFUSED),
                false => Ok(()),
            };
        };
        let (agreed, others) = asker.agree(&text, QUESTION);
        text.extend_from_slice(others.as_bytes());
        if !agreed {
            text.extend([QUESTION.as_bytes(), b"n\n"].concat());
            self.declined = true;
        }
        out.write_all(&text).map_err(|_| WRITE)?;
        match agreed {
            true => Ok(()),
            false => Err(REFUSED),
        }
    }
    /// Run the commands for BufWritePre, and tell the name that the file has after them.
    /// Run the commands of an event about a part of the text and a file.
    fn run_for_file(
        &mut self,
        event: &'static str,
        name: &[u8],
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let (number, version) = (self.number, self.buffer.revision());
        // Measured: the text that takes the lines has no part in it.
        let told = if event.starts_with("FileRead") {
            0
        } else {
            number
        };
        let coming = super::coming::Coming {
            event,
            file: name.to_vec(),
            number: told,
            values: vec![
                ("cmdarg", Value::Text(self.forced_text())),
                ("cmdbang", Value::Number(i64::from(force))),
            ],
            about: None,
        };
        self.run_coming(out)?;
        self.run_with(&coming, out)?;
        // The lines that the command is about have to be the ones that it was given.
        let same = self.number == number && self.buffer.revision() == version;
        match same || !event.ends_with("Pre") {
            true => Ok(()),
            false => Err(WENT),
        }
    }
    fn before_writing(&mut self, name: &[u8], out: &mut dyn Write) -> Result<Vec<u8>> {
        let (number, current) = (self.number, self.name == name);
        let name = self.fire_before("BufWritePre", name, name, out)?;
        if self.number != number {
            // The text that is here now is not the one of that file.
            return Err(WENT);
        }
        Ok(match current {
            true => self.name.clone(),
            false => name,
        })
    }
    /// Do a command that writes or reads a file, or names one. S is a w for :saveas, and X
    /// one for the commands that take no other command in place of a name.
    pub(crate) fn file_command(
        &mut self,
        cmd: u8,
        range: Option<(usize, usize)>,
        arg: &[u8],
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        // A no that was said before is about another write.
        self.declined = false;
        if arg.is_empty() {
            self.not_aside()?;
        } else if cmd == b'f' {
            self.can_leave()?;
        }
        // Decide whether this is a shell command before expanding a
        // pathname. The current file's name may itself begin with '!'.
        // Measured: of the commands of ex only :w and :r take a shell command. :wq, :x, :up,
        // :sav, and :wn write a file of that name.
        let pipe = arg.starts_with(b"!") && (!self.options.ex || matches!(cmd, b'w' | b'r' | b'f'))
            || (!self.options.ex && arg.is_empty() && self.name.starts_with(b"!"));
        let name = if arg.is_empty() {
            self.name.clone()
        } else if pipe {
            arg.to_vec()
        } else {
            self.filename(arg)?
        };
        let writes = self.options.ex && !pipe && !matches!(cmd, b'e' | b'E' | b'f' | b'r');
        if writes && arg.is_empty() && self.is_apart() {
            return Err(APART);
        }
        // :f alone also describes a text that has no name.
        let nameless = self.options.ex && cmd == b'f' && name.is_empty();
        if !nameless {
            self.checked(&name)?;
        }
        match cmd {
            b'f' => {
                if pipe {
                    return Err(if self.options.ex {
                        "Invalid filename"
                    } else {
                        "Invalid redirection"
                    });
                }
                let foreign = self.name != name;
                if !nameless {
                    self.rename(name, false)?;
                }
                if foreign {
                    self.disk = Disk::Foreign;
                }
                if self.ask {
                    self.note = self.describe();
                    return Ok(());
                } else if self.silent() {
                    let text = self.describe();
                    self.keep_message(text.as_bytes());
                    return Ok(());
                } else if self.options.ex {
                    out.write_all(self.describe().as_bytes())
                        .map_err(|_| WRITE)?;
                } else {
                    for &b in &self.name {
                        if b.is_ascii_control() {
                            write!(out, "\\{b:03o}").map_err(|_| WRITE)?;
                        } else {
                            out.write_all(&[b]).map_err(|_| WRITE)?;
                        }
                    }
                }
                writeln!(out).map_err(|_| WRITE)?;
            }
            b'e' | b'E' if self.options.ex => {
                let how = Leaving {
                    force,
                    ..Default::default()
                };
                self.by_number |= arg.starts_with(b"#");
                let result = self.visit(&name, how, out);
                self.by_number = false;
                result?;
            }
            b'e' | b'E' => {
                // ed accepts a repeated command as confirmation.
                if cmd == b'e' && self.buffer.modified() && !self.warned {
                    return Err(MODIFIED);
                }
                let disk = Disk::now(&name);
                let reading = self.read(&name, false, pipe, out)?;
                self.count(reading.size, out)?;
                // Measured: x has nothing to put into the next text.
                self.buffer.registers.clear();
                self.load(&name, reading.data, Form::default());
                self.notice(&name, pipe);
                self.comes_from(disk);
            }
            b'r' => {
                if self.forced.edit {
                    return Err("++edit is not here for :read");
                }
                let at = range.map_or(
                    if self.options.ex {
                        self.buffer.dot
                    } else {
                        self.buffer.len()
                    },
                    |r| r.1,
                );
                // The file names the buffer of ed even if it cannot be read.
                if !self.options.ex && self.name.is_empty() && !pipe {
                    self.name = name.clone();
                    self.disk = Disk::unreadable(&name);
                }
                self.start_over();
                let file = self.options.ex && !pipe;
                if file && self.awaits_for("FileReadCmd", &name) {
                    self.with_place(|editor| {
                        editor.buffer.focus(at.max(1));
                        editor.run_for_file("FileReadCmd", &name, force, out)
                    })?;
                    self.mention(&name);
                    return Ok(());
                }
                let there = file && Disk::now(&name) != Disk::Missing;
                if file && !there {
                    self.mention(&name);
                }
                if there && self.awaits("FileReadPre") {
                    self.run_for_file("FileReadPre", &name, force, out)?;
                }
                let reading = self.read(&name, false, pipe, out)?;
                if self.disk == Disk::Refused && self.name == name {
                    self.disk = Disk::Unread;
                }
                let lines: Vec<_> = Text::lines(reading.data).collect();
                if let Some(flags) = reading.flags {
                    self.tell_file(&name, &flags, (lines.len(), reading.size), " read");
                }
                let count = lines.len();
                // Measured: ex takes a file into an empty text without the empty line.
                let instead = self.options.ex && self.buffer.is_empty() && !pipe && !self.ask;
                let at = if instead { 0 } else { at };
                if self.ask {
                    // Measured: undoing it goes to the line above it, or for a file to where
                    // the cursor was, if that is there.
                    let (row, col) = (self.buffer.dot, self.cursor);
                    let place = if pipe { (at, 0) } else { (row, col) };
                    self.buffer.place(place.0, place.1);
                }
                let gone = usize::from(instead && count > 0);
                self.buffer.replace(at, gone, lines);
                if !self.options.ex && count == 0 {
                    self.buffer.dot = at;
                }
                self.warn_read_only();
                self.count(reading.size, out)?;
                if self.ask && self.buffer.len() > at {
                    // Measured: the output of a command leaves the cursor at its end.
                    let row = if pipe { at + count } else { at + 1 };
                    self.went = Some((row, None));
                }
                if self.name.is_empty() && !pipe && !self.options.ex {
                    self.name.clone_from(&name)
                } else if !pipe {
                    self.mention(&name);
                }
                // Measured: ex shows no line after the output of a command.
                self.shown |= pipe;
                if file && self.awaits("FileReadPost") && count > 0 {
                    self.buffer.finish();
                    self.buffer.mark(b'[', at + 1, 0)?;
                    self.buffer.mark(b']', at + count, 0)?;
                    self.with_place(|editor| {
                        editor.run_for_file("FileReadPost", &name, force, out)
                    })?;
                } else if pipe && self.options.ex {
                    self.tell_here("ShellFilterPost");
                }
            }
            _ => {
                if self.options.ex && !pipe && !self.flag("write") {
                    return Err(UNWRITTEN);
                }
                // Measured: the line that an empty text has for addresses is not written.
                let range = range.filter(|_| !self.options.ex || !self.buffer.is_empty());
                let (lo, hi) = range.unwrap_or((1, self.buffer.len()));
                if range.is_some() {
                    self.buffer.check(lo, hi)?
                }
                // Vim's reference manual, BufWritePre: only for the whole text.
                let fires = !pipe && cmd != b'W' && lo == 1 && hi == self.buffer.len();
                let events = match (cmd == b'W', fires) {
                    _ if pipe || !self.options.ex => ["", "", ""],
                    (true, _) => ["FileAppendCmd", "FileAppendPre", "FileAppendPost"],
                    (_, true) => ["BufWriteCmd", "BufWritePre", "BufWritePost"],
                    _ => ["FileWriteCmd", "FileWritePre", "FileWritePost"],
                };
                let told = self.awaits_for(events[0], &name) || self.awaits(events[1]);
                if told && !fires && !force && self.name == name && !self.flag("writeany") {
                    // Measured: a part of the file itself is refused before anyone is told.
                    if !self.flag("confirm") && cmd != b'W' {
                        return Err(PARTIAL);
                    }
                }
                if told && fires && self.name != name && cmd != b'S' {
                    self.mention(&name);
                }
                if self.awaits_for(events[0], &name) {
                    self.buffer.mark(b'[', lo, 0)?;
                    self.buffer.mark(b']', hi.max(1), 0)?;
                    self.with_place(|editor| editor.run_for_file(events[0], &name, force, out))?;
                    if cmd == b'S' && self.name != name {
                        return self.rename(name, true);
                    }
                    if self.name != name {
                        self.mention(&name);
                    }
                    return Ok(());
                }
                if self.options.ex && self.name == name && self.value("buftype") == b"acwrite" {
                    return Err(NO_WRITER);
                }
                if !fires && self.awaits(events[1]) {
                    self.run_for_file(events[1], &name, force, out)?;
                }
                let (name, lo, hi) = match fires && self.awaits("BufWritePre") {
                    true => {
                        let name = self.before_writing(&name, out)?;
                        // Measured: the lines that the commands add are written too.
                        (name, 1, self.buffer.len())
                    }
                    false => (name, lo, hi),
                };
                let path = Path::new(OsStr::from_bytes(&name));
                let unnamed = self.name.is_empty();
                let full = lo == 1 && hi == self.buffer.len();
                let current = self.name == name;
                // What is added to a file takes nothing from it.
                let adds = self.options.ex && cmd == b'W';
                if self.options.ex && !force && !pipe {
                    if self.options.readonly {
                        let start = b"'readonly' option is set for \"";
                        let end = b"\".\nDo you wish to write anyway?";
                        let question = [&start[..], &name, end].concat();
                        if !self.asks_whether(&question, false)? {
                            return Err("File is read-only");
                        }
                    }
                    let exists = path.try_exists().map_err(|_| "Cannot check output file")?;
                    if exists && !adds {
                        if path.is_dir() {
                            let whole = fs::canonicalize(path).unwrap_or(path.into());
                            return Err(self.blame(whole.as_os_str().as_bytes(), IS_FOLDER));
                        }
                        let refusal = match current {
                            true => self.disk.refusal(Disk::now(&name)),
                            false => Some(EXISTS),
                        };
                        // Where somebody can be asked, that comes next.
                        let asks = refusal == Some(CHANGED) && self.asks_to_write_over();
                        let refusal = refusal.filter(|_| !asks && !self.flag("writeany"));
                        let question = [b"Overwrite existing file \"", &name[..], b"\"?"].concat();
                        let asked =
                            refusal == Some(EXISTS) && self.asks_whether(&question, false)?;
                        if let Some(error) = refusal.filter(|_| !asked) {
                            return Err(error);
                        }
                        let question = b"Write partial file?";
                        if !full && !asked && !self.asks_whether(question, false)? {
                            return Err(PARTIAL);
                        }
                    }
                }
                let now = Disk::now(&name);
                let another = self.options.ex && !pipe && current && now != Disk::Missing;
                if another && self.disk.refusal(now) == Some(CHANGED) {
                    self.write_over(&name, out)?;
                }
                // Another way to say the name leads to the same file.
                let refused = self.disk == Disk::Refused && path.is_file() && {
                    let same = |a: &Path, b: &Path| {
                        let id = |path| fs::metadata(path).map(|m| (m.dev(), m.ino())).ok();
                        id(a) == id(b)
                    };
                    current || same(path, Path::new(OsStr::from_bytes(&self.name)))
                };
                if refused && cmd != b'W' {
                    return Err(NOT_READ);
                }
                if self.options.ex && !pipe && !current {
                    self.not_loaded(&name)?;
                }
                let mut form = self.form_to_write();
                // Measured: the mark is only at the start of a file.
                form.mark &= !(adds && path.exists());
                let last = hi == self.buffer.len();
                let bytes = match pipe && self.forced == Forced::default() {
                    true => self.for_command(lo, hi),
                    false => self.in_form(form, self.buffer.range(lo, hi), last)?,
                };
                let is_new = self.options.ex && !pipe && !path.exists();
                if pipe {
                    if let Some(asker) = &self.asker {
                        asker.stay();
                    }
                    let mut command = self.shell(&name[1..], out)?;
                    if self.silent() {
                        // Measured: what the command writes is a message here.
                        command.stdout(Stdio::null());
                    }
                    let input = match self.options.ex {
                        true => Self::staged(&bytes)?.into(),
                        false => Stdio::piped(),
                    };
                    let mut child = command
                        .stdin(input)
                        .spawn()
                        .map_err(|_| "Cannot open output pipe")?;
                    let pipe = child.stdin.take();
                    let sent = pipe.map_or(Ok(()), |mut pipe| {
                        bu_sys::unbroken(|| pipe.write_all(&bytes)).and_then(|sent| sent)
                    });
                    let status = child.wait().map_err(|_| WRITE)?;
                    // diff returns 1 for different files even after a successful write.
                    let failed = self.options.ex && !status.success();
                    if sent.is_err() || failed && self.options.script {
                        return Err(WRITE);
                    }
                    if failed && !self.silent() {
                        tell_status(status, out)?;
                    }
                } else {
                    if self.options.ex {
                        // Measured: the name is said first, and then again with the size.
                        self.keep_message(format!("{} ", Self::quoted(&name)).as_bytes());
                    }
                    self.keep_text_of(path);
                    let result = if cmd == b'W' {
                        fs::OpenOptions::new()
                            // Vim's reference manual, :w_a: the file has to be there.
                            .create(force || !self.options.ex)
                            .append(true)
                            .open(path)
                            .and_then(|mut f| f.write_all(&bytes))
                    } else {
                        let way = self.way_to_save(path, force && self.options.ex)?;
                        let replaced = file::replace(path, &way, |f| f.write_all(&bytes));
                        let closed = |e: &io::Error| e.kind() == io::ErrorKind::PermissionDenied;
                        let saved = match replaced {
                            Err(e) if way.forced && closed(&e) => {
                                file::overrule(path, &way, &bytes)
                            }
                            replaced => replaced,
                        };
                        match saved.as_ref().err().and_then(Unsaved::of) {
                            Some(Unsaved::NoCopy(why)) if self.options.ex => {
                                return Err(self.without_backup(path, &way, why));
                            }
                            Some(why @ Unsaved::Damaged(_)) if self.options.ex => {
                                let text = format!("{} {why}", Self::quoted(&name));
                                return Err(self.blame(text.as_bytes(), DAMAGED));
                            }
                            _ => saved,
                        }
                    };
                    result.map_err(|e| {
                        if self.options.ex && e.kind() == io::ErrorKind::StorageFull {
                            return "No space left on device";
                        }
                        self.io_error(&name, e);
                        self.blame(&name, super::messages::UNWRITABLE)
                    })?;
                    if full
                        && (!self.options.ex
                            || !adds
                                && (current
                                    || self.name.is_empty() && self.value("buftype").is_empty()))
                    {
                        self.buffer.written();
                    }
                    if self.options.ex {
                        let lines = if self.buffer.is_empty() {
                            0
                        } else {
                            hi + 1 - lo
                        };
                        let converted = form.encoding.converts();
                        let mut flags = String::from(" ");
                        for (on, flag) in [
                            (converted, "[converted]"),
                            (is_new, "[New]"),
                            (form.open && last, "[noeol]"),
                            (true, form.ends.flag()),
                        ] {
                            flags += if on { flag } else { "" };
                        }
                        let mut size = bytes.len();
                        if converted {
                            // Measured: the characters count as the editor has them.
                            let text = form.ends.encode(self.buffer.range(lo, hi));
                            size = text.len() - usize::from(form.open && last);
                            size += if form.mark {
                                form.encoding.mark().len()
                            } else {
                                0
                            };
                        }
                        let done = if adds { " appended" } else { " written" };
                        self.tell_file(&name, flags.trim_end(), (lines, size), done);
                    }
                    // Measured: a file that has other text too is not the one of this text.
                    // Where Vim is compatible it is, but only :w! writes it.
                    let adopts = self.name.is_empty()
                        && [&b""[..], b"help", b"nowrite"].contains(&self.value("buftype"))
                        && (!self.options.ex || full && (!adds || self.compatible));
                    if refused {
                        // What it holds is still not in the text.
                    } else if full && !adds && (adopts || current) {
                        self.comes_from(Disk::now(&name));
                        self.known = Known::of(&name);
                        self.is_in_file(&name, form);
                        self.write_changes(&name);
                        if force && current && !self.compatible {
                            self.options.readonly = false;
                        }
                    } else if adopts {
                        self.disk = Disk::Foreign;
                    }
                    if adopts {
                        self.name = name.clone();
                        if self.options.ex {
                            self.set_alternate(None);
                        }
                    } else if !current {
                        self.mention(&name);
                    }
                    if cmd == b'S' && (unnamed || !current) {
                        // The text is saved as it is now, and not as the commands for
                        // BufWritePost leave it.
                        self.rename(name.clone(), true)?;
                        self.buffer.saved();
                        self.comes_from(Disk::now(&name));
                        self.is_in_file(&name, form);
                    }
                }
                self.count(bytes.len(), out)?;
                if fires {
                    self.fire("BufWritePost", &name, out)?;
                } else if self.awaits(events[2]) {
                    self.run_for_file(events[2], &name, force, out)?;
                } else if pipe && self.options.ex {
                    self.tell_here("ShellFilterPost");
                }
            }
        }
        Ok(())
    }
}
