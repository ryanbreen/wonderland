use super::{
    address::{number, take},
    buffer::Text,
    command_line,
    maps::WindowCommand,
    more, read_line, seen,
    settings::Scope,
    substitute::replacement_field,
    Editor, Result, ADDRESS, MODIFIED, UNKNOWN, WRITE,
};
use std::{
    ffi::OsStr,
    io::{self, BufRead, Write},
    os::unix::ffi::OsStrExt,
};

fn suffix(s: &[u8]) -> Result<Option<u8>> {
    match s.trim_ascii() {
        [] => Ok(None),
        [c @ (b'p' | b'l' | b'n' | b'#')] => Ok(Some(*c)),
        _ => Err("Invalid command suffix"),
    }
}
/// The print mode of a line printed both numbered and unambiguously.
pub(crate) const NUMBERED_LIST: u8 = b'L';
/// ed's print suffix, measured against the reference: any run of l, n, and
/// p, with no blanks, combining their effects. `first` is a print command's
/// own letter, which counts as one of the run.
pub(crate) fn ed_suffix(first: Option<u8>, s: &[u8]) -> Result<Option<u8>> {
    let (mut list, mut numbered) = (false, false);
    if s.iter().enumerate().any(|(i, c)| s[..i].contains(c)) {
        return Err("Invalid command suffix");
    }
    for &c in first.iter().chain(s) {
        match c {
            b'l' => list = true,
            b'n' => numbered = true,
            b'p' => {}
            _ => return Err("Invalid command suffix"),
        }
    }
    Ok(
        (first.is_some() || !s.is_empty()).then_some(match (list, numbered) {
            (true, true) => NUMBERED_LIST,
            (true, false) => b'l',
            (false, true) => b'n',
            (false, false) => b'p',
        }),
    )
}
fn ex_command(s: &mut &[u8]) -> Result<u8> {
    // Unique short forms for the line commands in POSIX ex.
    let n = s.iter().take_while(|c| c.is_ascii_alphabetic()).count();
    if s.first().is_some_and(u8::is_ascii_uppercase) {
        return Err(UNKNOWN);
    }
    if n <= 1 || s.starts_with(b"k") {
        return take(s).map(|c| match c {
            b'x' => b'X',
            b'n' => b'N',
            b'o' => b'O',
            b'@' => b'M',
            _ => c,
        });
    }
    let cmd = match &s[..n] {
        b"ar" | b"args" => b'F',
        b"cd" | b"chdir" => b'I',
        b"ne" | b"next" => b'N',
        b"open" | b"op" => b'O',
        b"preserve" | b"pre" => b'P',
        b"recover" | b"rec" => b'T',
        b"rewind" | b"rew" => b'L',
        b"shell" | b"sh" => b'H',
        b"suspend" | b"su" | b"stop" => b'K',
        b"tag" | b"ta" => b'U',
        b"version" | b"ve" => b'J',
        b"append" | b"ap" => b'a',
        b"insert" | b"in" => b'i',
        b"change" | b"ch" => b'c',
        b"delete" | b"del" | b"de" => b'd',
        b"yank" | b"ya" => b'y',
        b"put" | b"pu" => b'x',
        b"print" | b"pr" => b'p',
        b"number" | b"nu" => b'n',
        b"list" | b"li" => b'l',
        b"join" | b"jo" => b'j',
        b"move" | b"mo" => b'm',
        b"copy" | b"co" => b't',
        b"mark" | b"ma" => b'k',
        b"undo" | b"un" => b'u',
        b"redo" | b"red" => b'R',
        b"edit" | b"ed" => b'e',
        b"read" | b"re" => b'r',
        b"file" | b"fi" => b'f',
        b"write" | b"wr" => b'w',
        b"quit" | b"qu" => b'q',
        b"wq" => b'X',
        b"xit" => b'Z',
        b"substitute" | b"sub" => b's',
        b"global" | b"gl" => b'g',
        b"vglobal" => b'v',
        b"set" | b"se" => b'S',
        b"source" | b"so" => b'@',
        b"visual" | b"vi" => b'V',
        _ => return Err(UNKNOWN),
    };
    *s = &s[n..];
    Ok(cmd)
}

// POSIX ex Command Line Parsing. A shell or global command consumes
// the remainder. In a substitution the bars inside either field are data.
fn separator(editor: &Editor, cmd: u8, args: &[u8]) -> Result<Option<usize>> {
    if matches!(cmd, b'!' | b'g' | b'v')
        || matches!(cmd, b'w' | b'r')
            && args.starts_with(b" ")
            && args.trim_ascii_start().starts_with(b"!")
    {
        return Ok(None);
    }
    let mut rest = args;
    let fields = |b: &u8| !b.is_ascii_alphanumeric() && !b" &|\"\\".contains(b);
    if cmd == b's' && rest.first().is_some_and(fields) {
        let delim = take(&mut rest)?;
        if !editor.pattern_field(&mut rest, delim)?.1 || !replacement_field(&mut rest, delim).1 {
            return Ok(None);
        }
    }
    while !rest.is_empty() {
        match take(&mut rest)? {
            b'|' => return Ok(Some(args.len() - rest.len() - 1)),
            b'\\' if !rest.is_empty() => {
                take(&mut rest)?;
            }
            _ => {}
        }
    }
    Ok(None)
}

/// A command with nothing before it but its address.
fn bare(line: &[u8]) -> &[u8] {
    let range = |b: &u8| !b.is_ascii_alphabetic() && *b != b'&';
    &line[line.iter().take_while(|b| range(b)).count()..]
}

/// Whether a command line starts with a substitution.
pub fn is_substitution(line: &[u8]) -> bool {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii();
    let name = bare(line);
    name.starts_with(b"&")
        || name
            .strip_prefix(b"s")
            .is_some_and(|rest| !word(*rest.first().unwrap_or(&b'/')))
}

/// Whether a command goes to a line though it changes nothing: one with an address does,
/// and a substitution that only counts.
fn moves(line: &[u8]) -> bool {
    let line = line.trim_ascii_start();
    let line = line.strip_prefix(b":").unwrap_or(line).trim_ascii_start();
    if is_substitution(line) {
        let flags = line.rsplit(|b| !b.is_ascii_alphanumeric()).next();
        return flags.unwrap_or_default().contains(&b'n');
    }
    let address = |b: &u8| b.is_ascii_digit() || b".$'/?\\+-%,;".contains(b);
    // Measured: a mark, a yank, and a write do not go to their lines.
    let name = bare(line);
    let name = &name[..name.iter().take_while(|b| b.is_ascii_alphabetic()).count()];
    let stays = name.starts_with(b"k")
        || name.starts_with(b"ma")
        || name.starts_with(b"ret")
        || matches!(
            name,
            b"y" | b"ya" | b"yan" | b"yank" | b"w" | b"wr" | b"wri" | b"writ" | b"write"
        )
        || line.ends_with(b"=");
    line.first().is_some_and(address) && !stays
}

/// The command after a + in front of a file's name, which runs in that file.
pub(crate) fn first_command(s: &mut &[u8]) -> Result<Option<Vec<u8>>> {
    if s.starts_with(b"++") {
        return Err("Invalid argument");
    }
    let Some(rest) = s.strip_prefix(b"+") else {
        return Ok(None);
    };
    let mut command = Vec::new();
    let mut at = 0;
    while at < rest.len() && !rest[at].is_ascii_whitespace() {
        if rest[at] == b'\\' && at + 1 < rest.len() {
            at += 1;
        }
        command.push(rest[at]);
        at += 1;
    }
    *s = rest[at..].trim_ascii_start();
    if command.is_empty() {
        command.push(b'$');
    }
    Ok(Some(command))
}

/// What comes after a substitution that asks. The lines of :g have its command, and the
/// lines where it did not run yet by their identities.
pub(crate) enum Later {
    /// Commands, one on each line, and whether they are those of :g.
    Lines(Vec<u8>, bool),
    Global(Vec<u64>, Vec<u8>),
}

impl Later {
    pub(crate) fn is_global(&self) -> bool {
        matches!(self, Self::Lines(_, true) | Self::Global(..))
    }
}

impl Editor {
    /// Run commands with one on each line, until one asks something.
    fn run_list(&mut self, list: &mut &[u8], out: &mut dyn Write) -> Result<()> {
        while let Some(line) = command_line(list)? {
            self.execute(&line, list, out)?;
            if self.quit {
                break;
            }
            if self.asking.is_some() {
                self.defer(list);
                break;
            }
        }
        Ok(())
    }
    /// Keep commands for when a substitution has its answers.
    pub fn defer(&mut self, list: &[u8]) {
        if list.is_empty() {
            return;
        }
        match self.later.back_mut() {
            Some(Later::Lines(text, global)) if *global == self.in_global => {
                text.push(b'\n');
                text.extend_from_slice(list);
            }
            _ => {
                let lines = Later::Lines(list.to_vec(), self.in_global);
                self.later.push_back(lines);
            }
        }
    }
    /// Run some of the commands that a substitution kept waiting.
    pub(crate) fn step(&mut self, step: Later, out: &mut dyn Write) -> Result<()> {
        match step {
            Later::Lines(text, global) => {
                let before = std::mem::replace(&mut self.in_global, global);
                let result = self.run_list(&mut &text[..], out);
                self.in_global = before;
                result
            }
            Later::Global(ids, text) => self.over_lines(ids, b'g', &text, &mut io::empty(), out),
        }
    }
    /// Run the command that came with a file's name.
    pub(crate) fn run_first(
        &mut self,
        command: Option<Vec<u8>>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let Some(command) = command else {
            return Ok(());
        };
        let note = self.take_note();
        let before = (self.buffer.dot, self.went.take());
        if command.iter().all(u8::is_ascii_digit) {
            // A number past the end is the last line.
            let row = number(&mut &command[..])?.unwrap_or(1);
            self.buffer.focus(row);
            self.went = Some((self.buffer.dot, None));
            self.note = note;
            return Ok(());
        }
        if command.starts_with(b"/") && self.place.is_none() {
            // The first line counts too for a pattern.
            self.buffer.dot = self.buffer.len();
        }
        if let Err(error) = self.execute(&command, &mut io::empty(), out) {
            (self.buffer.dot, self.went) = before;
            self.ahead = note;
            return Err(error);
        }
        if self.went.is_none() {
            self.went = Some((self.buffer.dot, None));
        }
        if self.note.is_empty() {
            self.note = note;
        }
        Ok(())
    }
    /// End the editor, unless there is text to save. ed says so once.
    fn leave_text(&mut self, force: bool, out: &mut dyn Write) -> Result<()> {
        let shown = self.elsewhere.contains(&self.number);
        let modified = !force && self.buffer.modified() && !shown;
        if modified && !self.flag("hidden") && (!self.warned || self.options.ex) {
            return Err(MODIFIED);
        }
        let close = WindowCommand::Close { force, hide: false };
        if self.window_command(close, out)? {
            return Ok(());
        }
        if !force {
            self.check_arguments()?;
        }
        if modified && self.options.ex {
            // Hidden text stays when a window closes, but not when the editor ends.
            let name = self.name.clone();
            return Err(self.blame_file(&name));
        }
        // Text that is not to be saved does not go with the text of other files.
        self.check_others(out)?;
        self.quit = true;
        Ok(())
    }
    /// Undo or redo. On the screen the other commands of the line run when there is nothing.
    fn undone(
        &mut self,
        run: fn(&mut crate::Buffer) -> Result<(usize, Option<usize>)>,
    ) -> Result<()> {
        match run(&mut self.buffer) {
            Ok(place) if self.ask => self.went = Some(place),
            Err(e) if self.ask => self.note = String::from_utf8_lossy(&self.explain(e)).into(),
            result => {
                result?;
            }
        }
        Ok(())
    }
    /// The print suffix after a command: ed's strict form, or ex's.
    fn print_suffix(&self, s: &[u8]) -> Result<Option<u8>> {
        if self.options.ex {
            suffix(s)
        } else {
            ed_suffix(None, s)
        }
    }
    pub(crate) fn print(
        &mut self,
        lo: usize,
        hi: usize,
        how: u8,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.buffer.check(lo, hi)?;
        for i in lo..=hi {
            self.checkpoint()?;
            let text = &self.buffer.lines[i - 1].text;
            if self.numbered || matches!(how, b'n' | b'#' | NUMBERED_LIST) {
                // Measured: a script has wider numbers than a terminal.
                if self.options.ex {
                    let width = if self.options.script {
                        7
                    } else {
                        self.buffer.len().to_string().len().max(3)
                    };
                    write!(out, "{i:width$} ")
                } else {
                    write!(out, "{i}\t")
                }
                .map_err(|_| WRITE)?;
            }
            if matches!(how, b'l' | NUMBERED_LIST) || self.options.ex && self.flag("list") {
                // POSIX ed List uses C escapes and three-digit octal.
                for &b in text.iter() {
                    match b {
                        b'\\' => out.write_all(b"\\\\"),
                        b'\t' => out.write_all(b"\\t"),
                        b'\r' => out.write_all(b"\\r"),
                        7 => out.write_all(b"\\a"),
                        8 => out.write_all(b"\\b"),
                        11 => out.write_all(b"\\v"),
                        12 => out.write_all(b"\\f"),
                        b' '..=b'~' => out.write_all(&[b]),
                        _ => write!(out, "\\{b:03o}"),
                    }
                    .map_err(|_| WRITE)?;
                }
                if !self.options.traditional {
                    out.write_all(b"$").map_err(|_| WRITE)?
                }
            } else if self.options.ex {
                out.write_all(&seen(text)).map_err(|_| WRITE)?
            } else {
                out.write_all(text).map_err(|_| WRITE)?
            }
            out.write_all(b"\n").map_err(|_| WRITE)?;
        }
        self.buffer.dot = hi;
        self.shown = true;
        Ok(())
    }
    fn global(
        &mut self,
        range: (usize, usize),
        kind: u8,
        mut s: &[u8],
        input: &mut dyn BufRead,
        out: &mut dyn Write,
    ) -> Result<()> {
        if self.in_global {
            return Err("Cannot nest global commands");
        }
        self.substituted = (0, 0);
        let (lo, hi) = range;
        self.buffer.check(lo, hi)?;
        let delim = self.delimiter(&mut s)?;
        let (pattern, _) = self.pattern_field(&mut s, delim)?;
        let re = self.matcher(&pattern)?;
        let positive = matches!(kind, b'g' | b'G');
        let mut ids = Vec::new();
        for row in lo..=hi {
            self.checkpoint()?;
            if re.matches(&self.buffer, row)? == positive {
                ids.push(self.buffer.lines[row - 1].id)
            }
        }
        if s.is_empty() {
            s = b"p"
        }
        if ids.is_empty() && self.options.ex {
            let pattern = String::from_utf8_lossy(&self.last_pattern);
            self.note = match positive {
                true => format!("Pattern not found: {pattern}"),
                false => format!("Pattern found in every line: {pattern}"),
            };
        }
        self.over_lines(ids, kind, s, input, out)
    }
    /// Run the commands of :g on some lines.
    fn over_lines(
        &mut self,
        ids: Vec<u64>,
        kind: u8,
        s: &[u8],
        input: &mut dyn BufRead,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.in_global = true;
        let result = (|| {
            let mut previous = Vec::new();
            let mut hint = 1;
            let mut ids = ids.into_iter();
            while let Some(id) = ids.next() {
                self.checkpoint()?;
                let Some(row) = self.buffer.position_near(id, hint) else {
                    continue;
                };
                hint = row;
                self.buffer.dot = row;
                let mut list = s;
                if kind.is_ascii_uppercase() {
                    self.print(row, row, b'p', out)?;
                    out.flush().map_err(|_| WRITE)?;
                    let line = command_line(input)?.ok_or("Unexpected end of file")?;
                    if line.is_empty() {
                        continue;
                    }
                    if line != b"&" {
                        previous = line
                    }
                    if previous.is_empty() {
                        return Err("No previous command");
                    }
                    list = &previous;
                }
                self.run_list(&mut list, out)?;
                if self.asking.is_some() {
                    self.later
                        .push_back(Later::Global(ids.collect(), s.to_vec()));
                    break;
                }
                if self.quit {
                    break;
                }
            }
            Ok(())
        })();
        self.in_global = false;
        if self.options.ex && self.asking.is_none() {
            self.tell_substitutions();
        }
        result
    }
    fn source(&mut self, path: &[u8], out: &mut dyn Write) -> Result<()> {
        if self.in_global {
            return Err("Invalid global command");
        }
        // Measured: all of the file is one change for undo.
        let held = self.buffer.hold(true);
        let result = self.source_file(path, &mut Vec::new(), out);
        self.buffer.hold(held);
        // Each command has said what it did.
        self.quiet = true;
        result
    }
    pub(crate) fn execute(
        &mut self,
        line: &[u8],
        input: &mut dyn BufRead,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut next = Some(line);
        while let Some(part) = next.take() {
            self.asked_more = self.asked_more.saturating_sub(1);
            self.checkpoint()?;
            let before = (self.buffer.dot, self.buffer.revision(), self.went);
            let typed = std::mem::take(&mut self.typed);
            let result = self.single(part, &mut next, input, out);
            if self.options.ex {
                let own = part.len() - next.map_or(0, |rest| rest.len() + 1);
                self.land(&part[..own], before, typed, result.is_ok());
            }
            result?;
            if self.quit {
                break;
            }
            if self.asking.is_some() {
                // A newline inside a command had a backslash.
                let rest = next.unwrap_or_default().split(|&b| b == b'\n');
                self.defer(&rest.collect::<Vec<_>>().join(&b"\\\n"[..]));
                break;
            }
            // Measured: on the screen the commands of a line are undone together.
            if next.is_some() && !self.in_global && !self.ask && self.buffer.finish() {
                self.toggle = false
            }
        }
        Ok(())
    }
    /// Keep where a command of a line left the cursor, for the ones after it.
    fn land(
        &mut self,
        part: &[u8],
        (dot, revision, went): (usize, u64, Option<(usize, Option<usize>)>),
        typed: bool,
        done: bool,
    ) {
        if self.typed {
            return;
        }
        let changed = (dot, revision) != (self.buffer.dot, self.buffer.revision());
        if !changed && !(done && moves(part)) {
            self.typed = typed;
            return;
        }
        self.moved = true;
        if self.went == went {
            self.went = None;
        }
        self.cursor = self.first_text();
    }
    /// The column of the first text in the current line, or of its last blank.
    pub(crate) fn first_text(&self) -> usize {
        let line = self.buffer.line(self.buffer.dot).unwrap_or_default();
        let blanks = line.iter().take_while(|b| matches!(b, b' ' | b'\t'));
        blanks.count().min(line.len().saturating_sub(1))
    }
    fn single<'a>(
        &mut self,
        line: &'a [u8],
        next: &mut Option<&'a [u8]>,
        input: &mut dyn BufRead,
        out: &mut dyn Write,
    ) -> Result<()> {
        let ex = self.options.ex;
        let mut s = line.trim_ascii_start();
        if ex {
            s = s.strip_prefix(b":").unwrap_or(s).trim_ascii_start();
            if s.starts_with(b"\"") || s.is_empty() {
                return Ok(());
            }
        }
        // The numbers before some commands are not those of lines.
        let range = match ex.then(|| more::numbered(&mut s)).flatten() {
            Some(range) => Some(range),
            None => self.addresses(&mut s)?,
        };
        s = s.trim_ascii_start();
        let dot = self.buffer.dot;
        let len = self.buffer.len();
        let (mut lo, mut hi) = range.unwrap_or((dot, dot));
        if s.is_empty() || ex && s.starts_with(b"|") {
            if let Some(rest) = s.strip_prefix(b"|") {
                *next = Some(rest);
            }
            let n = range.map_or(dot + 1, |r| r.1);
            if self.ask && range.is_some() {
                // On the screen the cursor goes there, and the line is there to see.
                self.buffer.dot = n.min(len);
                return Ok(());
            }
            return self.print(n, n, b'p', out);
        }
        // ed has none of these, and its own commands start with the same letters.
        if let Some((what, bang)) = ex.then(|| more::command(&mut s)).flatten() {
            let end = what.end(self, s);
            *next = end.map(|end| &s[end + 1..]);
            let args = &s[..end.unwrap_or(s.len())];
            return self.more(what, bang, range, args, out);
        }
        let exit_if_clean = ex && s.starts_with(b"x");
        let mut cmd = if ex {
            let name = s;
            ex_command(&mut s).inspect_err(|_| self.detail = name.trim_ascii_end().to_vec())?
        } else {
            take(&mut s)?
        };
        if cmd == b'#' && !ex {
            return Ok(());
        }
        if ex {
            if let Some(i) = separator(self, cmd, s)? {
                *next = Some(&s[i + 1..]);
                s = &s[..i];
            }
        }
        if cmd == b'w' && s.starts_with(b"q") {
            cmd = b'X';
            s = &s[1..]
        }
        if exit_if_clean {
            cmd = if self.buffer.modified() { b'X' } else { b'q' }
        }
        // These act on the whole buffer or on none of it.
        if !ex && range.is_some() && b"!EHPQefhqu".contains(&cmd) {
            return Err("Unexpected address");
        }
        if self.in_global && matches!(cmd, b'u' | b'R' | b'e' | b'E' | b'@') {
            return Err("Invalid global command");
        }
        let force =
            ex && matches!(
                cmd,
                b'w' | b'X'
                    | b'q'
                    | b'e'
                    | b'j'
                    | b'g'
                    | b'I'
                    | b'N'
                    | b'F'
                    | b'T'
                    | b'L'
                    | b'U'
                    | b'K'
                    | b'x'
                    | b'a'
                    | b'i'
                    | b'c'
            ) && s.starts_with(b"!");
        if force {
            s = &s[1..]
        }
        if force && cmd == b'g' {
            cmd = b'v'
        }
        if ex && cmd == b'w' && s.trim_ascii_start().starts_with(b">>") {
            cmd = b'W';
            s = &s.trim_ascii_start()[2..]
        }
        let mut reg = None;
        if ex && matches!(cmd, b'd' | b'y' | b'x' | b'p' | b'n' | b'l') {
            s = s.trim_ascii_start();
            if matches!(cmd, b'd' | b'y' | b'x')
                && s.first()
                    .is_some_and(|b| b.is_ascii_alphabetic() || cmd == b'x' && b.is_ascii_digit())
            {
                reg = Some(take(&mut s)?);
                s = s.trim_ascii_start();
            }
            if let Some(n) = number(&mut s)? {
                if n == 0 {
                    return Err(ADDRESS);
                }
                lo = hi;
                hi = lo.checked_add(n - 1).ok_or(ADDRESS)?;
            }
        }
        if ex && lo == 0 && len > 0 && b"dysjgv<>cklpn#z&~T".contains(&cmd) {
            // Where line 0 has no meaning it is line 1.
            lo = 1;
            hi = hi.max(1);
        }
        let mut print = None;
        match cmd {
            b'p' | b'l' | b'n' if !ex => {
                let how = ed_suffix(Some(cmd), s)?.unwrap_or(cmd);
                return self.print(lo, hi, how, out);
            }
            b'p' | b'l' | b'n' | b'#' => {
                if !s.trim_ascii().is_empty() {
                    return Err("Invalid command suffix");
                }
                return self.print(lo, hi, cmd, out);
            }
            b'=' => {
                print = self.print_suffix(s)?;
                writeln!(out, "{}", range.map_or(len, |r| r.1)).map_err(|_| WRITE)?;
            }
            b'a' | b'i' | b'c' => {
                print = self.print_suffix(s)?;
                let (at, remove) = match cmd {
                    b'c' => {
                        self.buffer.check(lo, hi)?;
                        (lo - 1, hi - lo + 1)
                    }
                    b'i' => (hi.saturating_sub(1), 0),
                    _ => (hi, 0),
                };
                let auto = ex && !self.options.script && (self.flag("autoindent") != force);
                let mut indent: Vec<u8> = if auto {
                    self.buffer
                        .line(hi)
                        .unwrap_or_default()
                        .iter()
                        .copied()
                        .take_while(|b| matches!(b, b' ' | b'\t'))
                        .collect()
                } else {
                    vec![]
                };
                let mut data = Vec::new();
                loop {
                    match read_line(input) {
                        Ok(Some(mut text)) if text != b"." => {
                            if ex && self.flag("beautify") {
                                text.retain(|b| !b.is_ascii_control() || *b == b'\t');
                            }
                            if auto && !text.is_empty() {
                                text.splice(..0, indent.iter().copied());
                                indent = text
                                    .iter()
                                    .copied()
                                    .take_while(|b| matches!(b, b' ' | b'\t'))
                                    .collect();
                            }
                            data.push(Text::from(text));
                        }
                        Ok(_) => break,
                        Err(err) => {
                            // POSIX ex Asynchronous Events requires keeping
                            // completed lines and discarding the partial line.
                            if crate::interrupted() && !data.is_empty() {
                                self.buffer.replace(at, remove, data);
                            }
                            return Err(err);
                        }
                    }
                }
                self.buffer.replace(at, remove, data);
            }
            b'd' | b'y' => {
                print = self.print_suffix(s)?;
                self.buffer.check(lo, hi)?;
                if cmd == b'y' || self.options.ed_compat || ex {
                    self.buffer.yank(lo, hi, reg, ex && cmd == b'd')
                }
                if cmd == b'd' {
                    self.buffer.replace(lo - 1, hi - lo + 1, vec![])
                } else {
                    self.note(hi - lo + 1, "yanked");
                }
            }
            b'x' => {
                print = self.print_suffix(s)?;
                if hi > len {
                    return Err(ADDRESS);
                }
                if force {
                    // pu! puts above the line.
                    hi = hi.saturating_sub(1);
                }
                let data = self
                    .buffer
                    .register(reg.unwrap_or(b'"'))
                    .ok_or("Nothing in the register")?
                    .0
                    .to_vec();
                if self.has_own_line() && range.is_none() && !force {
                    hi = 1;
                }
                let last = hi + data.len();
                self.buffer.replace(hi, 0, data);
                self.buffer.span_lines(hi + 1, last);
            }
            b'j' => {
                print = self.print_suffix(s)?;
                if lo == hi && (range.is_none() || ex) {
                    hi += 1
                }
                self.buffer.check(lo, hi)?;
                if lo == hi {
                    return if let Some(how) = print {
                        self.print(dot, dot, how, out)
                    } else {
                        Ok(())
                    };
                }
                let (data, _) = self.joined(lo, hi, !ex || force);
                self.buffer
                    .replace(lo - 1, hi - lo + 1, vec![Text::from(data)]);
                self.quiet = true;
            }
            b'k' => {
                self.buffer.check(lo, hi)?;
                if ex {
                    s = s.trim_ascii_start();
                }
                if !ex && s.first().is_none_or(u8::is_ascii_whitespace) {
                    return Err("Invalid command suffix");
                }
                let key = take(&mut s)?;
                if !key.is_ascii_lowercase() && !(ex && key.is_ascii_alphabetic()) {
                    return Err("Invalid mark character");
                }
                print = self.print_suffix(s)?;
                self.forget_far_marks(|other| other == key);
                self.buffer.mark(key, hi, 0)?;
            }
            b'm' | b't' => {
                self.buffer.check(lo, hi)?;
                let mut dest = self.address(&mut s)?.unwrap_or(dot);
                print = self.print_suffix(s)?;
                if cmd == b'm' {
                    if (lo..hi).contains(&dest) {
                        return Err("Invalid destination");
                    }
                    let block = self.buffer.lines[lo - 1..hi].to_vec();
                    self.buffer.splice(lo - 1, hi - lo + 1, vec![]);
                    if dest >= hi {
                        dest -= hi - lo + 1
                    }
                    self.buffer.splice(dest, 0, block);
                    self.note(hi - lo + 1, "moved");
                } else {
                    let block = self.buffer.lines[lo - 1..hi]
                        .iter()
                        .map(|l| l.text.clone())
                        .collect();
                    self.buffer.replace(dest, 0, block)
                }
            }
            b'u' | b'R' => {
                print = self.print_suffix(s)?;
                // GNU ed and compatible ex toggle a change on consecutive u.
                // The engine's undo and redo operations remain independent.
                // The screen has the whole history.
                let ex = ex && !self.ask;
                if cmd == b'R' || (self.options.ed_compat || ex) && self.toggle {
                    if !ex || self.toggle {
                        self.undone(crate::Buffer::redo)?;
                    }
                    self.toggle = false;
                } else {
                    self.undone(crate::Buffer::undo)?;
                    self.toggle = true;
                }
            }
            b's' => print = self.substitute(lo, hi, s, input, out)?,
            b'&' if ex => print = self.substitute(lo, hi, s, input, out)?,
            // The last substitution, with the last pattern of any command.
            b'~' if ex => print = self.substitute(lo, hi, &[b"r", s].concat(), input, out)?,
            b'V' | b'O' if ex && !self.options.script && !self.in_global => {
                if !s.trim_ascii().is_empty() {
                    return Err("Invalid visual command");
                }
                self.buffer.dot = hi;
                self.visual = true;
                self.open_mode = cmd == b'O';
            }
            b'V' if ex => return Err("visual requires a terminal"),
            b'O' if ex => return Err("open requires a terminal"),
            b'g' | b'v' | b'G' | b'V' => {
                self.global(range.unwrap_or((1, len)), cmd, s, input, out)?
            }
            b'f' | b'r' | b'e' | b'E' | b'w' | b'W' | b'X' => {
                if !ex && !s.is_empty() && !s[0].is_ascii_whitespace() {
                    return Err("Unexpected command suffix");
                }
                let mut s = s.trim_ascii_start();
                let first = match ex && cmd == b'e' {
                    true => first_command(&mut s)?,
                    false => None,
                };
                self.file_command(cmd, range, s, force, out)?;
                self.run_first(first, out)?;
                if cmd == b'X' {
                    // Measured: wq does not leave text that its file does not have, in ed
                    // and in ex.
                    self.leave_text(force, out)?;
                }
            }
            b'!' => self.escape(range, s, out)?,
            b'F' if ex && s.trim_ascii().is_empty() => self.show_args(out)?,
            b'N' | b'L' | b'F' if ex => {
                let mut s = s.trim_ascii();
                let first = first_command(&mut s)?;
                let count = range.map_or(1, |r| r.1);
                self.advance(cmd == b'L', force, count, s, out)?;
                self.run_first(first, out)?;
            }
            b'I' if ex => {
                if !force && self.buffer.modified() && !self.name.starts_with(b"/") {
                    return Err(MODIFIED);
                }
                let path = match s.trim_ascii() {
                    b"" => std::env::var_os("HOME").ok_or("HOME is unset")?,
                    b"-" => {
                        let before = self.last_folder.clone();
                        before.ok_or("No previous directory")?.into_os_string()
                    }
                    path => OsStr::from_bytes(&self.filename(path)?).to_owned(),
                };
                let before = std::env::current_dir().ok();
                // LOCPATH can be relative to the directory of the start.
                bu_nls::own_places();
                std::env::set_current_dir(&path)
                    .map_err(|_| self.blame(path.as_bytes(), "Cannot change directory"))?;
                self.last_folder = before;
                if let Some(folder) = std::env::current_dir().ok().filter(|_| self.ask) {
                    self.note = folder.display().to_string();
                }
            }
            b'P' if ex => self.preserve()?,
            b'T' if ex => self.recover(&self.filename(s.trim_ascii())?, force)?,
            b'U' if ex => self.tag(s.trim_ascii(), force)?,
            b'J' if ex => {
                writeln!(out, "Wonderland ex {}", self.options.version).map_err(|_| WRITE)?
            }
            b'H' if ex => {
                out.flush().map_err(|_| WRITE)?;
                std::process::Command::new(OsStr::from_bytes(self.value("shell")))
                    .status()
                    .map_err(|_| "Cannot execute shell")?;
            }
            b'K' if ex => {
                if self.flag("autowrite") && self.buffer.modified() && !force {
                    self.file_command(b'w', None, b"", false, out)?;
                }
                out.flush().map_err(|_| WRITE)?;
                bu_sys::process::kill(std::process::id() as i32, bu_sys::signal::SIGSTOP)
                    .map_err(|_| "Cannot suspend")?;
            }
            b'M' if ex => {
                if self.depth > 0 {
                    return Err("Recursive macro");
                }
                let text = self.macro_bytes(*s.trim_ascii().first().ok_or("Missing buffer")?)?;
                self.depth += 1;
                let mut list = text.as_slice();
                let result = self.run_list(&mut list, out);
                self.depth -= 1;
                result?;
            }
            b'<' | b'>' if ex => {
                s = s.trim_ascii();
                if let Some(n) = number(&mut s)? {
                    lo = hi;
                    hi = hi
                        .checked_add(n)
                        .and_then(|v| v.checked_sub(1))
                        .ok_or(ADDRESS)?;
                }
                print = suffix(s)?;
                self.shift(lo, hi, cmd == b'>')?;
                self.note(
                    hi - lo + 1,
                    if cmd == b'>' {
                        ">ed 1 time"
                    } else {
                        "<ed 1 time"
                    },
                );
                self.buffer.focus(hi);
            }
            4 if ex => {
                let rows = self.num("scroll").max(1);
                self.print(hi + 1, (hi + rows).min(len), b'p', out)?;
            }
            b'P' => {
                print = self.print_suffix(s)?;
                self.prompt = !self.prompt
            }
            b'h' | b'H' => {
                print = self.print_suffix(s)?;
                if cmd == b'H' {
                    self.options.verbose = !self.options.verbose
                }
                if cmd == b'h' || self.options.verbose {
                    if let Some(err) = self.last_error {
                        writeln!(out, "{err}").map_err(|_| WRITE)?
                    }
                }
            }
            b'q' | b'Q' => {
                // GNU ed takes a print suffix on q and Q without printing a line.
                if ex && !s.trim_ascii().is_empty() {
                    return Err("Invalid command suffix");
                }
                if !ex {
                    self.print_suffix(s)?;
                }
                self.leave_text(force || cmd == b'Q', out)?;
            }
            b'S' if ex => self.set_options(Scope::Both, s, out)?,
            b'@' if ex => self.source(&self.filename(s.trim_ascii_start())?, out)?,
            b'z' if ex && matches!(s.first(), Some(b'-' | b'.' | b'=' | b'^')) => {
                let style = take(&mut s)?;
                let rows = number(&mut s)?.unwrap_or_else(|| self.num("window")).max(1);
                let end = match style {
                    b'-' => hi,
                    b'^' => hi.saturating_sub(rows),
                    _ => hi.saturating_add(rows / 2),
                };
                let start = end.saturating_sub(rows - 1).max(1);
                self.print(start, end.min(len), suffix(s)?.unwrap_or(b'p'), out)?;
                if style == b'=' {
                    self.buffer.focus(hi);
                }
            }
            b'z' => {
                if !ex && s.starts_with(b"0") {
                    return Err("Invalid command suffix");
                }
                let start = if ex && s.starts_with(b"+") {
                    s = &s[1..];
                    hi + 1
                } else if range.is_some() {
                    hi
                } else {
                    dot + 1
                };
                if let Some(n) = number(&mut s)? {
                    self.options.window = Some(n)
                }
                // GNU ed's LINES and the suite terminal's 24 rows leave a prompt line.
                // ex z+ includes the next line and a window of following lines.
                let rows = self.options.window.unwrap_or(23);
                let end = start
                    .saturating_add(rows.saturating_sub(usize::from(!ex)))
                    .min(len);
                // GNU ed rejects the scroll's first line before its suffix.
                if !ex && (start == 0 || start > len) {
                    return Err(ADDRESS);
                }
                let how = self.print_suffix(s)?.unwrap_or(b'p');
                self.print(start, end, how, out)?;
            }
            _ => {
                self.detail = line.trim_ascii().to_vec();
                return Err(UNKNOWN);
            }
        }
        if let Some(how) = print {
            let n = self.buffer.dot;
            self.print(n, n, how, out)?
        }
        Ok(())
    }
}
