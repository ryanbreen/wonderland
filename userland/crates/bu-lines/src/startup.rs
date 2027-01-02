//! What ex and vi read when they start: Vim's reference manual, starting.txt, and POSIX's
//! Initialization in ex and vi. A line that this editor cannot use gives one warning, and
//! the lines after it still run.
use super::{
    commands::{trimmed, Later},
    functions::Lines,
    interrupt::INTERRUPTED,
    recovery,
    redirect::Written,
    script::{ends_there, heredoc, marker_of, Branch, Thrown, SAID, THROWN},
    seen,
    vim9::ALREADY,
    Editor, Input, Result, REFUSED, WRITE,
};
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, BufRead, Read, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    rc::Rc,
};

const UNSAFE: &str = "Not read, because another user can write to it or it cannot be opened";
/// How deep a startup file can read others.
const DEPTH: usize = 16;

/// Give $MYVIMRC and $MYVIMDIR the file that is the user's own, and the folder for the rest of them.
fn name_own_files(path: &Path, home: &Path) {
    let folder = match path.file_name() {
        Some(name) if name == ".vimrc" => home.join(".vim"),
        _ => path.parent().unwrap_or(home).to_path_buf(),
    };
    if env::var_os("MYVIMRC").is_none() {
        env::set_var("MYVIMRC", path);
        // It ends with a slash.
        env::set_var("MYVIMDIR", folder.join(""));
    }
}

/// How the names of the commands start that have a program of another language.
const LANGUAGES: [&[u8]; 6] = [b"py", b"lua", b"pe", b"rub", b"tcl", b"mz"];

/// The name of a line's command.
fn word(line: &[u8]) -> &[u8] {
    let blank = |b: &&u8| matches!(b, b' ' | b'\t' | b':');
    let line = &line[line.iter().take_while(blank).count()..];
    &line[..line.iter().take_while(|b| b.is_ascii_alphabetic()).count()]
}

fn is(line: &[u8], names: &[&str]) -> bool {
    let word = word(line);
    names.iter().any(|name| name.as_bytes() == word)
}

/// Where the commands of a file print. What the last one said of a file waits here, and is
/// lost when the next has something to say of one.
struct Output<'a> {
    kept: String,
    /// Whether something came before that.
    wrote: bool,
    /// Whether the screen was drawn again since, so that what comes next takes its place.
    loose: bool,
    out: &'a mut dyn Write,
    /// :redir has it already.
    written: Rc<Written>,
}

impl Output<'_> {
    /// Write what waits, whatever comes next.
    fn finish(&mut self) -> Result<()> {
        self.loose = false;
        self.release()
    }
    fn release(&mut self) -> Result<()> {
        self.write_all(b"").map_err(|_| WRITE)
    }
}

impl Write for Output<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.write_all(bytes)?;
        Ok(bytes.len())
    }
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes == super::REDRAWN {
            (self.wrote, self.loose) = (false, true);
            return self.out.write_all(bytes);
        }
        let mut kept = std::mem::take(&mut self.kept);
        if std::mem::take(&mut self.loose) {
            kept.clear();
        }
        self.wrote |= !kept.is_empty() || !bytes.is_empty();
        if !kept.is_empty() {
            self.written.again(|| writeln!(self.out, "{kept}"))?;
        }
        self.out.write_all(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.write_all(b"")?;
        self.out.flush()
    }
}

/// A file's lines from one of them on, each with its number. If `joined` is set, one that
/// starts with a backslash goes on with the one before it, but not in the text of a :let.
fn logical_lines(text: &[u8], first: usize, joined: bool) -> Lines {
    let mut lines = Lines::new();
    let mut marker: Option<(Vec<u8>, bool)> = None;
    let mut loads = false;
    let text = text.strip_suffix(b"\n").unwrap_or(text);
    let numbered = (1..).zip(text.split(|&b| b == b'\n'));
    for (number, line) in numbered.skip(first - 1) {
        if let Some((end, trims)) = &marker {
            if ends_there(line, end, *trims) {
                marker = None;
            }
            lines.push((number, line.to_vec()));
            continue;
        }
        let start = line.trim_ascii_start();
        match lines.last_mut().filter(|_| joined && !loads) {
            Some((_, last)) if start.starts_with(b"\\") => last.extend_from_slice(&start[1..]),
            Some(_) if start.starts_with(b"\"\\ ") => {}
            _ => lines.push((number, line.to_vec())),
        }
        // The lines after :loadkeymap are no commands.
        let name = word(line);
        loads |= name.len() >= 5 && b"loadkeymap".starts_with(name);
        if line.contains(&b'<') && is(line, &["let", "cons", "const"]) {
            let mark = heredoc(line).and_then(|at| marker_of(&line[at..]).ok());
            marker = mark.map(|(end, _, trims)| (end, trims));
        }
    }
    lines
}

/// How many lines the program of another language has that starts here, or a function of the
/// newer script language, and 1 for any other line.
fn block(lines: &[(usize, Vec<u8>)]) -> usize {
    let first = &lines[0].1;
    let name = word(first);
    if is(first, &["def"]) {
        let ends = |(_, line): &(usize, Vec<u8>)| is(line, &["enddef"]);
        return lines.iter().position(ends).map_or(lines.len(), |n| n + 1);
    }
    if !LANGUAGES.iter().any(|start| name.starts_with(start)) {
        return 1;
    }
    // The text after << goes up to a line that has only the word after it.
    let Some(at) = first.windows(2).position(|w| w == b"<<") else {
        return 1;
    };
    let end = first[at + 2..]
        .split(|b| *b == b' ')
        .rfind(|word| !word.is_empty());
    let end = end.unwrap_or(b".").trim_ascii();
    let same = |(_, line): &(usize, Vec<u8>)| line.trim_ascii() == end;
    lines[1..].iter().position(same).map_or(1, |n| n + 2)
}

/// The lines after one that runs, for a command that reads them.
struct Following<'a> {
    lines: &'a Lines,
    /// The next line, and how much of it was read.
    at: usize,
    read: usize,
}

impl Read for Following<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.fill_buf()?.read(buf)?;
        self.consume(count);
        Ok(count)
    }
}

impl BufRead for Following<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Ok(match self.lines.get(self.at) {
            Some((_, line)) if self.read < line.len() => &line[self.read..],
            Some(_) => b"\n",
            None => b"",
        })
    }
    fn consume(&mut self, count: usize) {
        let length = self.lines.get(self.at).map_or(0, |(_, line)| line.len());
        self.read += count;
        if count > 0 && self.read > length {
            (self.at, self.read) = (self.at + 1, 0);
        }
    }
}

/// How the lines of a file or a function came to an end.
pub(crate) enum End {
    Done,
    /// A function that ends at its first error had one.
    Aborted,
    /// A command waits for an answer. The line with this number is the next one, if there is
    /// one.
    Waits(Option<usize>),
    /// Whether a backslash goes on with a line is another matter from this line on, or from
    /// some bytes at its end.
    Changed(usize, Option<usize>),
}

impl Editor {
    /// Run the startup files. `visual` keeps what is wrong with them for the screen, which
    /// has it in one line and in :messages.
    pub fn initialize(&mut self, visual: bool, out: &mut dyn Write) -> Result<()> {
        let chosen = self.options.startup.as_deref();
        let bare = match chosen {
            Some(file) => file != "DEFAULTS",
            None => self.options.script,
        };
        self.compatible = bare && !self.options.usual;
        let before = std::mem::take(&mut self.options.before);
        // A script reads only the file that it names.
        let reads = !self.options.script || chosen.is_some();
        if !self.options.ex || !(reads || !before.is_empty()) {
            return Ok(());
        }
        let plugins = chosen.is_none_or(|file| file != "NONE") && reads;
        self.starting = true;
        if self.options.clean {
            // Nothing of the user's own counts, if it is not named.
            self.set_text("runtimepath", Vec::new());
            self.set_text("packpath", Vec::new());
        }
        let mut result = Ok(());
        for command in &before {
            result = result.and_then(|()| self.run_file(Source::other(BEFORE), command, out));
        }
        if reads && !self.done() {
            result = result.and_then(|()| self.startup_files(out));
        }
        if plugins {
            result = result.and_then(|()| self.load_plugins(out));
        }
        self.starting = false;
        let plugins = plugins && self.flag("loadplugins");
        self.colors.brackets = plugins && self.variable(b"g:loaded_matchparen").is_none();
        if self.colors.brackets {
            // Vim's reference manual, matchparen: a plug-in that does the same asks for this.
            self.set_variable(b"g:loaded_matchparen", crate::value::Value::Number(1))?;
        }
        self.sources.clear();
        self.buffer.forget_changes();
        self.buffer.keep_form();
        let wrong = std::mem::take(&mut self.wrong);
        for line in &wrong {
            if visual {
                self.messages.push(line.clone());
            } else {
                let mut line = seen(line).into_owned();
                line.push(b'\n');
                bu_sys::messages().write_all(&line).map_err(|_| WRITE)?;
                self.failed = true;
            }
        }
        self.note = match &wrong[..] {
            [] => String::new(),
            [one] => String::from_utf8_lossy(&seen(one)).into_owned(),
            [first, ..] => format!(
                "{} startup lines did not run (:messages has them): {}",
                wrong.len(),
                String::from_utf8_lossy(&seen(first))
            ),
        };
        result
    }

    fn startup_files(&mut self, out: &mut dyn Write) -> Result<()> {
        if let Some(file) = self.options.startup.take() {
            if file == "DEFAULTS" {
                self.defaults(out)?;
            } else if file != "NONE" && file != "NORC" {
                let text = fs::read(&file).map_err(|_| self.blame(file.as_bytes(), NO_FILE))?;
                let source = Source::file(file.as_bytes(), Path::new(&file));
                self.run_file(source, &text, out)?;
            }
            return Ok(());
        }
        // Debian's own files are Vim's scripts. What this editor lacks there is not the
        // user's to change, so that only :messages has it.
        for file in ["/etc/vim/vimrc", "/etc/vim/vimrc.local"] {
            let before = self.wrong.len();
            self.startup_file(Path::new(file), file, out)?;
            self.messages.extend(self.wrong.drain(before..));
        }
        let home = env::var_os("HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let run = |editor: &mut Self, name: &str, out: &mut dyn Write| {
            let Some(commands) = env::var_os(name) else {
                return Ok(false);
            };
            let source = Source::other(name.as_bytes());
            editor.run_file(source, commands.as_bytes(), out)?;
            Ok::<_, &'static str>(true)
        };
        let config = match env::var_os("XDG_CONFIG_HOME").filter(|s| !s.is_empty()) {
            Some(dir) => Some(PathBuf::from(dir)),
            None => home.as_ref().map(|home| home.join(".config")),
        };
        let mut found = run(self, "VIMINIT", out)?;
        if let Some(home) = &home {
            let places = [
                (home.join(".vimrc"), "~/.vimrc"),
                (home.join(".vim/vimrc"), "~/.vim/vimrc"),
            ];
            let config = config.map(|dir| (dir.join("vim/vimrc"), "vim/vimrc"));
            for (path, name) in places.into_iter().chain(config) {
                if !found && fs::symlink_metadata(&path).is_ok() {
                    name_own_files(&path, home);
                }
                found = found || self.startup_file(&path, name, out)?;
            }
        }
        found = found || run(self, "EXINIT", out)?;
        if let Some(home) = &home {
            found = found || self.startup_file(&home.join(".exrc"), "~/.exrc", out)?;
        }
        if !found {
            self.defaults(out)?;
        }
        if !self.done() && self.flag("exrc") {
            let here = fs::metadata(".").map_err(|_| "Cannot read the current directory")?;
            let at_home = home
                .and_then(|dir| fs::metadata(dir).ok())
                .is_some_and(|dir| recovery::same(&here, &dir));
            if !at_home {
                self.local_file(Path::new(".exrc"), out)?;
            }
        }
        Ok(())
    }

    /// Vim starts a user who has no file of his own with these.
    fn defaults(&mut self, out: &mut dyn Write) -> Result<()> {
        let text = b"set display=truncate incsearch nrformats=bin,hex scrolloff=5 showcmd wildmenu history=200\nnoremap Q gq\ninoremap <C-U> <C-G>u<C-U>";
        self.run_file(Source::default(), text, out)?;
        let term = self.value("term");
        let is_xterm = term.windows(5).any(|word| word == b"xterm");
        self.set_text(
            "mouse",
            if is_xterm {
                b"a".to_vec()
            } else {
                b"nvi".to_vec()
            },
        );
        self.filetype(b"plugin indent on", out)?;
        self.syntax(b"on", out)?;
        self.explains = true;
        Ok(())
    }

    /// Run a startup file of the user or of the system, if there is one. Returns whether.
    fn startup_file(&mut self, path: &Path, name: &str, out: &mut dyn Write) -> Result<bool> {
        if fs::symlink_metadata(path).is_err() {
            return Ok(false);
        }
        // A link in the user's own directory leads where the user wants.
        match path
            .canonicalize()
            .and_then(|path| recovery::startup(&path))
        {
            Ok(text) => self.run_file(Source::file(name.as_bytes(), path), &text, out)?,
            Err(_) => self.wrong.push(format!("{name}: {UNSAFE}").into_bytes()),
        }
        Ok(true)
    }

    /// Run the .exrc of the current directory, which has to be the user's own file.
    fn local_file(&mut self, path: &Path, out: &mut dyn Write) -> Result<()> {
        if fs::symlink_metadata(path).is_err() {
            return Ok(());
        }
        match recovery::startup(path) {
            Ok(text) => self.run_file(Source::file(b".exrc", path), &text, out),
            Err(_) => {
                self.wrong.push(format!(".exrc: {UNSAFE}").into_bytes());
                Ok(())
            }
        }
    }

    /// Run the commands of a startup file. Nobody is there yet to answer questions.
    fn run_file(&mut self, source: Source, text: &[u8], out: &mut dyn Write) -> Result<()> {
        let mut nobody = io::empty();
        let input = &mut Input::typed(&mut nobody);
        match self.run_lines(source, text, 1, input, out) {
            Err(THROWN) => self.report_thrown(out)?,
            result => result?,
        }
        self.say_pending(out)
    }

    /// Run the commands of a file from a line on, and say what is wrong with it, or collect
    /// that at the start.
    pub(crate) fn run_lines(
        &mut self,
        source: Source,
        text: &[u8],
        first: usize,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let script = match &source.file {
            Some(file) => self.number_of_script(file),
            None => 0,
        };
        let script = std::mem::replace(&mut self.script, script);
        let new = self.speak(None);
        self.readings += 1;
        let reading = std::mem::replace(&mut self.reading, self.readings);
        let branches = std::mem::take(&mut self.branches);
        let frames = std::mem::take(&mut self.frames);
        self.sources.push(source.clone());
        let mut joined = !self.compatible;
        let mut lines = Rc::new(logical_lines(text, first, joined));
        let mut from = (0, None);
        let result = loop {
            match self.run_all(&lines, from, Some(joined), false, input, out) {
                Ok(End::Changed(at, left)) => {
                    joined = !joined;
                    // Those that ran keep their places, because a loop can go back to them.
                    let mut all = lines[..at].to_vec();
                    all.extend(logical_lines(text, lines[at].0, joined));
                    (lines, from) = (Rc::new(all), (at, left));
                }
                result => break result,
            }
        };
        // Measured: an :if may stay open where :finish or :q ends the file.
        let ended = std::mem::take(&mut self.ended) || self.done();
        let mut said = Ok(());
        if let Ok(End::Waits(next)) = result {
            if let Some(next) = next {
                let sources = self.sources.pop();
                self.wait(Later::Script(source, text.to_vec(), next));
                self.sources.extend(sources);
            }
        } else if let Some(missing) = self.branches.last().map(Branch::missing) {
            if !ended && result.is_ok() {
                said = self.wrong_line(missing, out);
            }
        }
        // However it ended, what comes next is not in this file.
        self.speak(new);
        self.sources.pop();
        (self.script, self.reading) = (script, reading);
        (self.branches, self.frames) = (branches, frames);
        result?;
        said
    }
    /// Run the lines of a file or a function, or those of a loop that a person typed. Whatever
    /// is wrong with one is said, and the next ones run, unless `aborts` is set. It starts with
    /// the line `from`, or with some bytes at the end of it.
    pub(crate) fn run_all(
        &mut self,
        lines: &Rc<Lines>,
        from: (usize, Option<usize>),
        joined: Option<bool>,
        aborts: bool,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<End> {
        let out = &mut Output {
            kept: String::new(),
            wrote: false,
            loose: false,
            out,
            written: self.written.clone(),
        };
        let (here, jump) = (self.here.take(), self.jump.take());
        let result = self.run_each(lines, from, joined, aborts, input, out);
        (self.here, self.jump) = (here, jump);
        let result = result?;
        if out.loose && self.echoing.is_some() {
            out.kept.clear();
        }
        out.finish()?;
        Ok(result)
    }
    fn run_each(
        &mut self,
        lines: &Rc<Lines>,
        // The next line, and how much of its end is left, where a loop goes back to it.
        (mut at, mut left): (usize, Option<usize>),
        joined: Option<bool>,
        aborts: bool,
        input: &mut Input<'_>,
        out: &mut Output<'_>,
    ) -> Result<End> {
        while at < lines.len() && !self.done() {
            super::cycles::tidy();
            let (number, line) = &lines[at];
            if joined.is_some_and(|joined| joined == self.compatible) {
                // :set nocompatible counts from the next line on.
                return Ok(End::Changed(at, left));
            }
            let line = &line[line.len() - left.take().unwrap_or(line.len())..];
            // Text for :append and the like is on the lines that follow.
            let mut after = Following {
                lines,
                at: at + 1,
                read: 0,
            };
            if let Some(source) = self.sources.last_mut() {
                source.row = *number;
            }
            self.here = Some((lines.clone(), at));
            self.gave_up = false;
            let went = self.went;
            let result = match self.sourced(line).filter(|_| !self.skips()) {
                Some(path) => {
                    let result = self.source_file(&path, input, out);
                    let result = result.and_then(|()| self.went_well(&path));
                    result.or_else(|error| self.mind(error, line))
                }
                None => self.command_from(line, &mut input.within(&mut after), out),
            };
            let result = match self.has_coming() {
                true => result.and(self.run_coming(out)),
                false => result,
            };
            let place = self.went.filter(|_| self.ask);
            if let Some((row, col)) = place.filter(|_| !self.loaded || place != went) {
                // The next line starts where this one has moved the cursor.
                self.buffer.focus(row);
                let col = col.unwrap_or_else(|| self.first_text());
                self.stand_at(row, col);
                self.went = place.filter(|_| self.loaded);
            }
            let next = (after.at + usize::from(after.read > 0)).max(at + block(&lines[at..]));
            let mut gave_up = std::mem::take(&mut self.gave_up);
            match result {
                Err(THROWN) => return Err(THROWN),
                Err(error) => {
                    self.checkpoint()?;
                    self.wrong_line(error, out)?;
                    // Behind :silent! an error is nothing.
                    if aborts && self.muted.is_none() {
                        return Ok(End::Aborted);
                    }
                    gave_up |= error != SAID;
                }
                Ok(()) if !self.starting => {
                    // Measured: what is said of a file takes the place of what the last
                    // command said of one.
                    let by_keys = std::mem::take(&mut self.noted_by_keys);
                    let note = self.take_note();
                    if self.keeping && !note.is_empty() {
                        // :redir gets each as it comes.
                        self.keep_message(note.as_bytes());
                    }
                    let counts = [" more line", " more lines", " fewer lines", "1 line less"];
                    let more = [" substitution", " written"];
                    let least = !out.wrote && more.iter().any(|said| out.kept.contains(said));
                    if self.options.script || note.is_empty() {
                        // Nobody sees it.
                    } else if least && counts.iter().any(|end| note.ends_with(end)) {
                        // Measured: that says less than what is there already.
                    } else if self.ask {
                        self.answered = None;
                        // Measured: what keys say takes the place of one line, and what is said
                        // of a file that of another file, but what :f says that of nothing.
                        let of_file =
                            |note: &str| note.starts_with('"') || note.ends_with(" yanked");
                        let name = note.contains("\" ") && note.contains(" --");
                        if !by_keys && (name || !of_file(&note) || !of_file(&out.kept)) {
                            out.release()?;
                        }
                        out.kept = note;
                    } else {
                        let shown = self.written.clone().again(|| writeln!(out, "{note}"));
                        shown.map_err(|_| WRITE)?;
                    }
                }
                Ok(()) => (),
            }
            // Measured: a function with `abort` ends with one that it called. Else two that call
            // each other twice would double the calls at each step.
            if gave_up && aborts && self.muted.is_none() {
                return Ok(End::Aborted);
            }
            if gave_up && self.muted.is_none() && self.frames.is_empty() {
                self.leave_loops(joined.is_none());
            }
            at = next;
            if self.ended {
                break;
            }
            if self.waits() {
                return Ok(End::Waits(lines.get(at).map(|(next, _)| *next)));
            }
            if let Some((back, rest)) = self.jump.take() {
                (at, left) = (back, Some(rest));
            }
        }
        Ok(End::Done)
    }
    /// Run the lines of a list in the function, or the file, that has it.
    pub(crate) fn run_items(
        &mut self,
        text: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let lines = Rc::new(logical_lines(text, 1, !self.compatible));
        self.sources
            .push(self.sources.last().cloned().unwrap_or_default());
        let result = self.apart(|editor| {
            let result = editor.run_all(&lines, (0, None), None, false, input, out);
            result.map(drop)
        });
        self.sources.pop();
        result
    }
    /// Run a loop that a person typed on some lines, or that a script of ex has.
    pub(crate) fn run_typed(
        &mut self,
        lines: Lines,
        input: &mut dyn BufRead,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.forget_modifiers();
        let lines = Rc::new(lines);
        self.grouped(|editor| {
            let input = &mut Input::typed(input);
            let result = editor.run_all(&lines, (0, None), None, false, input, out);
            let said = editor.say_pending(out);
            editor.branches.clear();
            editor.trying = 0;
            result.map(drop).and(said)
        })
    }

    /// What :silent! does with an error. Measured: an exception that nothing caught is said, and
    /// what comes after the command runs.
    pub(crate) fn pass_over(&mut self, error: &'static str, out: &mut dyn Write) -> Result<()> {
        if error == ALREADY {
            return Ok(());
        }
        let thrown = error == THROWN && self.thrown.is_some();
        let mut text = self.explain(error);
        if thrown {
            self.keep_message(&text);
            text.push(b'\n');
            out.write_all(&text).map_err(|_| WRITE)?;
        } else if self.redirect.is_some() || self.capturing && !self.unheard {
            // Measured: :redir and execute() get it all the same.
            let row = self.sources.last().map_or(0, |source| source.row);
            let place = self.chain();
            let mut lines = Vec::new();
            if !place.is_empty() {
                // It is said each time.
                let known = self.reported.take();
                lines = self.place_of_error(place, row);
                self.reported = known;
            }
            lines.push(text);
            for mut line in lines {
                if self.redirect.is_some() {
                    self.keep_message(&line);
                } else {
                    line.push(b'\n');
                    out.write_all(&line).map_err(|_| WRITE)?;
                }
            }
        }
        Ok(())
    }

    /// Say what is wrong with the line of a file that runs, or keep it for the screen.
    pub(crate) fn wrong_line(&mut self, error: &'static str, out: &mut dyn Write) -> Result<()> {
        if error == ALREADY {
            return Ok(());
        }
        if self.muted.is_some() {
            return self.pass_over(error, out);
        }
        if !self.starting {
            return self.report(error, out);
        }
        self.say_pending(out)?;
        let line = self.sources.last().map_or(0, |source| source.row);
        let place = format!(" line {line}: ");
        let place = [&self.chain()[..], place.as_bytes()].concat();
        let error = self.explain(error);
        self.wrong.push([place, error].concat());
        Ok(())
    }
    /// Say which exception nothing caught, and where it comes from. One of a command that a
    /// person types is an error like others.
    pub(crate) fn report_thrown(&mut self, out: &mut dyn Write) -> Result<()> {
        self.trying = 0;
        let Some(Thrown {
            place,
            chain,
            error,
            ..
        }) = self.thrown.clone()
        else {
            return Err(THROWN);
        };
        if error == Some(INTERRUPTED) {
            return Err(INTERRUPTED);
        }
        let at = place.windows(7).rposition(|part| part == b", line ");
        let Some(at) = at else {
            return Err(THROWN);
        };
        let row = super::value::number_of(&place[at + 7..]).unsigned_abs() as usize;
        let place = chain;
        if self.starting {
            let error = self.explain(THROWN);
            let place = [&place, format!(" line {row}: ").as_bytes()].concat();
            self.wrong.push([place, error].concat());
            return Ok(());
        }
        if !self.ask {
            return Err(THROWN);
        }
        self.report_at(THROWN, place, row, out)
    }

    /// Say what is wrong with a command that others come after, and where it is in a file
    /// whose commands run.
    pub(crate) fn report(&mut self, error: &'static str, out: &mut dyn Write) -> Result<()> {
        if error == ALREADY {
            return Ok(());
        }
        if error == THROWN && self.ask {
            match self.report_thrown(out) {
                Err(THROWN) => {}
                result => return result,
            }
        }
        self.say_pending(out)?;
        let place = self.chain();
        let row = self.sources.last().map_or(0, |source| source.row);
        self.report_at(error, place, row, out)
    }
    fn report_at(
        &mut self,
        error: &'static str,
        place: Vec<u8>,
        row: usize,
        out: &mut dyn Write,
    ) -> Result<()> {
        if !self.ask || error == REFUSED {
            if error != REFUSED && self.redirect.is_some() && !self.sources.is_empty() {
                for line in self.place_of_error(place, row) {
                    self.keep_message(&line);
                }
            }
            return self.diagnose(error, out);
        }
        self.say_pending(out)?;
        let error = self.explain(error);
        if place.is_empty() {
            let mut text = seen(&error).into_owned();
            self.messages.push(error);
            text.push(b'\n');
            return out.write_all(&text).map_err(|_| WRITE);
        }
        let mut lines = self.place_of_error(place, row);
        lines.push(error);
        for line in lines {
            if !self.keeping {
                self.keep_message(&line);
            }
            let mut text = seen(&line).into_owned();
            self.messages.push(line);
            text.push(b'\n');
            out.write_all(&text).map_err(|_| WRITE)?;
        }
        Ok(())
    }

    /// Where the error is that a command of a file has, in lines above it. Those that the last
    /// error had are not said again.
    fn place_of_error(&mut self, place: Vec<u8>, line: usize) -> Vec<Vec<u8>> {
        let mut lines = Vec::new();
        let known = self.reported.as_ref().filter(|(old, _)| *old == place);
        if known.is_none() {
            let first = self.sources.first().is_some_and(|source| !source.function);
            let start = match self.caller {
                Some(_) if first => "command line..script ",
                Some(_) => "command line..",
                None => "",
            };
            let what = match self.nine.compiling {
                true => &b"Error detected while compiling "[..],
                false => b"Error detected while processing ",
            };
            lines.push(
                [
                    what,
                    start.as_bytes(),
                    &place,
                    b":",
                ]
                .concat(),
            );
        }
        // The commands of an event have no lines.
        if line > 0 && known.is_none_or(|(_, old)| *old != line) {
            lines.push(format!("line {line:4}:").into_bytes());
        }
        self.reported = Some((place, line));
        lines
    }

    /// The file that a :source command names.
    fn sourced(&self, line: &[u8]) -> Option<Vec<u8>> {
        let names = ["so", "sou", "sour", "sourc", "source"];
        if !is(line, &names) {
            return None;
        }
        let at = line.iter().position(u8::is_ascii_alphabetic)? + word(line).len();
        let path = trimmed(&line[at..]);
        self.filename(trimmed(path.strip_prefix(b"!").unwrap_or(path)))
            .ok()
    }

    pub(crate) fn source_file(
        &mut self,
        path: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if path == b"$VIMRUNTIME/defaults.vim" {
            let explains = self.explains;
            let result = self.defaults(out);
            self.explains = explains;
            return result;
        }
        if self.awaits_for("SourceCmd", path) {
            self.run_coming(out)?;
            return self.fire("SourceCmd", path, out);
        }
        let text = fs::read(OsStr::from_bytes(path)).map_err(|_| self.blame(path, NO_FILE))?;
        self.source_text(path, &text, input, out)
    }
    /// Run a file below ~/.vim, which nobody named. It has to be safe as ~/.vimrc has: root
    /// can have the home folder of another user.
    pub(crate) fn source_own(
        &mut self,
        path: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let file = Path::new(OsStr::from_bytes(path));
        match file
            .canonicalize()
            .and_then(|file| recovery::startup(&file))
        {
            Ok(text) => self.source_text(path, &text, input, out),
            Err(_) => {
                self.sources.push(Source::file(path, file));
                let result = self.report(UNSAFE, out);
                self.sources.pop();
                result
            }
        }
    }
    fn source_text(
        &mut self,
        path: &[u8],
        text: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let files = self.sources.iter().filter(|source| !source.function);
        if files.count() >= DEPTH {
            return Err("Files read each other too deeply");
        }
        if self.sources.is_empty() {
            self.reported = None;
        }
        self.fire("SourcePre", path, out)?;
        let mut source = Source::file(path, Path::new(OsStr::from_bytes(path)));
        if let Some(whole) = source.file.as_ref().filter(|_| !self.starting) {
            source.name = whole[..].into();
        }
        self.run_lines(source, text, 1, input, out)?;
        self.fire("SourcePost", path, out)
    }
}

/// Where commands come from that nobody types.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Source {
    /// What errors call it.
    pub name: Rc<[u8]>,
    /// Its whole name, if it is a file. That of an event's command is the file that has it.
    pub file: Option<Vec<u8>>,
    /// The line that runs.
    pub row: usize,
    /// It is a function.
    pub function: bool,
    /// The number of its script, and the line before its own first one there, for getstacktrace().
    pub from: (usize, usize),
}

impl Source {
    pub(crate) fn file(name: &[u8], path: &Path) -> Self {
        let whole = std::path::absolute(path).ok();
        Self {
            file: whole.map(|whole| whole.into_os_string().into_vec()),
            ..Self::other(name)
        }
    }
    /// One that is no file.
    pub(crate) fn other(name: &[u8]) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }
}

const NO_FILE: &str = "Cannot open command file";
/// Where the commands of the option --cmd are, for their errors.
pub(crate) const BEFORE: &[u8] = b"--cmd argument";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Options;

    fn run(text: &[u8]) -> (Editor, Vec<String>) {
        let mut editor = Editor::new(Options {
            ex: true,
            ..Default::default()
        });
        editor.starting = true;
        editor
            .run_file(Source::other(b"rc"), text, &mut io::sink())
            .unwrap();
        let wrong = std::mem::take(&mut editor.wrong).into_iter();
        let wrong = wrong.map(|line| String::from_utf8_lossy(&line).into());
        let wrong = wrong.collect();
        (editor, wrong)
    }

    #[test]
    fn a_startup_file_knows_its_whole_name() {
        let path = env::temp_dir().join(format!("vi-startup-{}", std::process::id()));
        let text =
            "let a = expand('<sfile>:p')\nau BufEnter * let b = expand('<sfile>')\nfoo bar\n";
        fs::write(&path, text).unwrap();
        let mut editor = Editor::new(Options {
            ex: true,
            ..Default::default()
        });
        let mut out = Vec::new();
        editor.starting = true;
        let done = editor.startup_file(&path, "~/.vimrc", &mut out);
        assert_eq!(done, Ok(true));
        // An error has the short name.
        assert!(editor.wrong[0].starts_with(b"~/.vimrc line 3: "));
        (editor.starting, editor.sources) = (false, Vec::new());
        editor.fire("BufEnter", b"doc", &mut out).unwrap();
        let mut nothing = io::empty();
        editor.command(b"echo a b", &mut nothing, &mut out).unwrap();
        let name = path.display();
        assert_eq!(String::from_utf8_lossy(&out), format!("{name} {name}\n"));
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_startup_file_that_only_the_users_own_group_can_write_is_read() {
        use std::os::unix::fs::PermissionsExt;
        let path = env::temp_dir().join(format!("vi-startup-group-{}", std::process::id()));
        fs::write(&path, "set ts=3\n").unwrap();
        for (mode, read) in [(0o644, true), (0o664, true), (0o666, false)] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            // Where others are in the user's group, as in macOS, it is refused.
            let read = read && bu_sys::tight(&path, &fs::metadata(&path).unwrap());
            let mut editor = Editor::new(Options {
                ex: true,
                ..Default::default()
            });
            let done = editor.startup_file(&path, "~/.vimrc", &mut io::sink());
            assert_eq!(done, Ok(true));
            assert_eq!(
                (editor.num("tabstop") == 3, editor.wrong.is_empty()),
                (read, read)
            );
        }
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_line_that_is_not_known_gives_one_warning_and_the_rest_run() {
        let (editor, wrong) = run(b"set ts=3\nfoo bar\nset sw=5\nset zz et\nset ai\n");
        assert_eq!(
            wrong,
            [
                "rc line 2: E492: Not an editor command: foo bar",
                "rc line 4: E518: Unknown option: zz"
            ]
        );
        assert_eq!((editor.num("tabstop"), editor.num("shiftwidth")), (3, 5));
        assert!(editor.flag("autoindent") && !editor.flag("expandtab"));
    }

    #[test]
    fn a_function_a_text_and_a_program_of_another_language_are_no_commands() {
        let text = b"function! F()\n  if 1\n  set ts=7\n endif\nendfunction\n\
            let x =<< EOF\nset ts=10\n  \\ a\nEOF\npython3 << END\nset ts=11\nEND\nset et\nfinish\nset ts=5\n";
        let (editor, wrong) = run(text);
        let lines: Vec<_> = wrong
            .iter()
            .filter_map(|line| line.split(':').next())
            .collect();
        assert_eq!(lines, ["rc line 10"]);
        assert_eq!(editor.num("tabstop"), 8);
        assert!(editor.flag("expandtab"));
    }

    #[test]
    fn an_if_runs_the_part_whose_condition_holds() {
        let text = b"if has('x')\n  if 1\n set ts=2\n  endif\n finish\nelse\n set ts=4\nendif\n\
            if &ts > 3 && !exists('g:no') | set sw=2 | else | set sw=3 | endif\n\
            let s:tw = 70 + 2\nlet &tw = s:tw\n\
            if 0 | set et | elseif 'aB' ==? 'Ab' | set sts=5 | else | set sts=6 | endif\n\
            if foo#bar()\n set et\nelse\n set et\nendif\n\
            exe 'set wm=' . (1 ? \"4\" : 'x|y') | \"done\nif 1\nset ai\n";
        let (editor, wrong) = run(text);
        let lines: Vec<_> = wrong
            .iter()
            .filter_map(|line| line.split(':').next())
            .collect();
        assert_eq!(lines, ["rc line 13", "rc line 20"]);
        let numbers = [
            "tabstop",
            "shiftwidth",
            "textwidth",
            "softtabstop",
            "wrapmargin",
        ];
        assert_eq!(numbers.map(|name| editor.num(name)), [4, 2, 72, 5, 4]);
        assert!(!editor.flag("expandtab") && editor.flag("autoindent"));
    }

    #[test]
    fn finish_ends_a_file_where_an_if_is_open_or_in_a_part_that_does_not_run() {
        let ends = b"if 1\nif 1 | finish | endif\nset ts=3\n";
        let skips = b"if 0 | finish | endif\nset ts=3\n";
        for (text, stop) in [(&ends[..], 8), (skips, 3)] {
            let (editor, wrong) = run(text);
            assert_eq!((wrong.len(), editor.num("tabstop")), (0, stop));
        }
    }

    #[test]
    fn a_line_goes_on_where_the_next_starts_with_a_backslash() {
        let (editor, wrong) =
            run(b"set ts=3\n\"\\ about sw\n  \\ sw=5\nlet mapleader = \"\\\\\"\nset sts=2\n");
        assert_eq!(wrong, [""; 0]);
        assert_eq!(
            (editor.num("shiftwidth"), editor.num("softtabstop")),
            (5, 2)
        );
    }
}
