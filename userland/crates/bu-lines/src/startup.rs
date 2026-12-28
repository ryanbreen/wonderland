//! What ex and vi read when they start: Vim's reference manual, starting.txt, and POSIX's
//! Initialization in ex and vi. A line that this editor cannot use gives one warning, and
//! the lines after it still run.
use super::{
    commands::{trimmed, Later},
    recovery,
    redirect::Written,
    script::OPEN_IF,
    seen, Editor, Input, Result, REFUSED, WRITE,
};
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    rc::Rc,
};

const UNSAFE: &str = "Not read, because another user can write to it or it cannot be opened";
/// How deep a startup file can read others.
const DEPTH: usize = 16;

/// The commands of Vim's script language that take the lines up to another command.
const BLOCKS: &[(&[&str], &[&str])] = &[
    (&["for"], &["endfo", "endfor"]),
    (
        &["wh", "whi", "whil", "while"],
        &["endw", "endwh", "endwhi", "endwhil", "endwhile"],
    ),
    (&["try"], &["endt", "endtr", "endtry"]),
    (
        &[
            "fu", "fun", "func", "funct", "functi", "functio", "function",
        ],
        &[
            "endf",
            "endfu",
            "endfun",
            "endfunc",
            "endfunct",
            "endfuncti",
            "endfunctio",
            "endfunction",
        ],
    ),
    (&["def"], &["enddef"]),
];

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
    out: &'a mut dyn Write,
    /// :redir has it already.
    written: Rc<Written>,
}

impl Output<'_> {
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
        let kept = std::mem::take(&mut self.kept);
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
/// starts with a backslash goes on with the one before it.
fn logical_lines(text: &[u8], first: usize, joined: bool) -> Vec<(usize, Vec<u8>)> {
    let mut lines: Vec<(usize, Vec<u8>)> = Vec::new();
    let text = text.strip_suffix(b"\n").unwrap_or(text);
    let numbered = (1..).zip(text.split(|&b| b == b'\n'));
    for (number, line) in numbered.skip(first - 1) {
        let start = line.trim_ascii_start();
        match lines.last_mut().filter(|_| joined) {
            Some((_, last)) if start.starts_with(b"\\") => last.extend_from_slice(&start[1..]),
            Some(_) if start.starts_with(b"\"\\ ") => {}
            _ => lines.push((number, line.to_vec())),
        }
    }
    lines
}

/// How many lines the block that starts here has, or 1 for a line that starts none.
fn block(lines: &[(usize, Vec<u8>)]) -> usize {
    let first = &lines[0].1;
    // The text after << goes up to a line that has only the word after it.
    if let Some(at) = first.windows(2).position(|w| w == b"<<") {
        let end = first[at + 2..]
            .split(|b| *b == b' ')
            .rfind(|word| !word.is_empty());
        let end = end.unwrap_or(b".").trim_ascii();
        let same = |(_, line): &(usize, Vec<u8>)| line.trim_ascii() == end;
        return lines[1..].iter().position(same).map_or(1, |n| n + 2);
    }
    let mut open: Vec<&[&str]> = Vec::new();
    for (i, (_, line)) in lines.iter().enumerate() {
        if open.last().is_some_and(|ends| is(line, ends)) {
            open.pop();
        } else if let Some((_, ends)) = BLOCKS.iter().find(|(names, _)| is(line, names)) {
            open.push(ends);
        }
        if open.is_empty() {
            return i + 1;
        }
    }
    lines.len()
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
        let mut wrong = Vec::new();
        self.starting = true;
        let mut result = Ok(());
        for command in &before {
            result = result
                .and_then(|()| self.run_file(Source::other(BEFORE), command, &mut wrong, out));
        }
        if reads && !self.done() {
            result = result.and_then(|()| self.startup_files(&mut wrong, out));
        }
        self.starting = false;
        self.colors.brackets = plugins && self.variable(b"g:loaded_matchparen").is_none();
        self.sources.clear();
        self.buffer.forget_changes();
        self.buffer.keep_form();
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

    fn startup_files(&mut self, wrong: &mut Vec<Vec<u8>>, out: &mut dyn Write) -> Result<()> {
        if let Some(file) = self.options.startup.take() {
            if file == "DEFAULTS" {
                self.defaults(wrong, out)?;
            } else if file != "NONE" && file != "NORC" {
                let text = fs::read(&file).map_err(|_| self.blame(file.as_bytes(), NO_FILE))?;
                let source = Source::file(file.as_bytes(), Path::new(&file));
                self.run_file(source, &text, wrong, out)?;
            }
            return Ok(());
        }
        // Debian's own files are Vim's scripts. What this editor lacks there is not the
        // user's to change, so that only :messages has it.
        for file in ["/etc/vim/vimrc", "/etc/vim/vimrc.local"] {
            let mut quiet = Vec::new();
            self.startup_file(Path::new(file), file, &mut quiet, out)?;
            self.messages.append(&mut quiet);
        }
        let home = env::var_os("HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let run = |editor: &mut Self, name: &str, wrong: &mut Vec<_>, out: &mut dyn Write| {
            let Some(commands) = env::var_os(name) else {
                return Ok(false);
            };
            let source = Source::other(name.as_bytes());
            editor.run_file(source, commands.as_bytes(), wrong, out)?;
            Ok::<_, &'static str>(true)
        };
        let config = match env::var_os("XDG_CONFIG_HOME").filter(|s| !s.is_empty()) {
            Some(dir) => Some(PathBuf::from(dir)),
            None => home.as_ref().map(|home| home.join(".config")),
        };
        let mut found = run(self, "VIMINIT", wrong, out)?;
        if let Some(home) = &home {
            let places = [
                (home.join(".vimrc"), "~/.vimrc"),
                (home.join(".vim/vimrc"), "~/.vim/vimrc"),
            ];
            let config = config.map(|dir| (dir.join("vim/vimrc"), "vim/vimrc"));
            for (path, name) in places.into_iter().chain(config) {
                found = found || self.startup_file(&path, name, wrong, out)?;
            }
        }
        found = found || run(self, "EXINIT", wrong, out)?;
        if let Some(home) = &home {
            found = found || self.startup_file(&home.join(".exrc"), "~/.exrc", wrong, out)?;
        }
        if !found {
            self.defaults(wrong, out)?;
        }
        if !self.done() && self.flag("exrc") {
            let here = fs::metadata(".").map_err(|_| "Cannot read the current directory")?;
            let at_home = home
                .and_then(|dir| fs::metadata(dir).ok())
                .is_some_and(|dir| recovery::same(&here, &dir));
            if !at_home {
                self.local_file(Path::new(".exrc"), wrong, out)?;
            }
        }
        Ok(())
    }

    /// Vim starts a user who has no file of his own with these.
    fn defaults(&mut self, wrong: &mut Vec<Vec<u8>>, out: &mut dyn Write) -> Result<()> {
        let text = b"set display=truncate incsearch nrformats=bin,hex scrolloff=5 showcmd wildmenu history=200\nnoremap Q gq\ninoremap <C-U> <C-G>u<C-U>";
        self.run_file(Source::default(), text, wrong, out)?;
        self.filetype(b"plugin indent on", out)?;
        self.syntax(b"on", out)?;
        self.explains = true;
        Ok(())
    }

    /// Run a startup file of the user or of the system, if there is one. Returns whether.
    fn startup_file(
        &mut self,
        path: &Path,
        name: &str,
        wrong: &mut Vec<Vec<u8>>,
        out: &mut dyn Write,
    ) -> Result<bool> {
        if fs::symlink_metadata(path).is_err() {
            return Ok(false);
        }
        // A link in the user's own directory leads where the user wants.
        match path
            .canonicalize()
            .and_then(|path| recovery::startup(&path))
        {
            Ok(text) => self.run_file(Source::file(name.as_bytes(), path), &text, wrong, out)?,
            Err(_) => wrong.push(format!("{name}: {UNSAFE}").into_bytes()),
        }
        Ok(true)
    }

    /// Run the .exrc of the current directory, which has to be the user's own file.
    fn local_file(
        &mut self,
        path: &Path,
        wrong: &mut Vec<Vec<u8>>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if fs::symlink_metadata(path).is_err() {
            return Ok(());
        }
        match recovery::startup(path) {
            Ok(text) => self.run_file(Source::file(b".exrc", path), &text, wrong, out),
            Err(_) => {
                wrong.push(format!(".exrc: {UNSAFE}").into_bytes());
                Ok(())
            }
        }
    }

    /// Run the commands of a startup file. Nobody is there yet to answer questions.
    fn run_file(
        &mut self,
        source: Source,
        text: &[u8],
        wrong: &mut Vec<Vec<u8>>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut nobody = io::empty();
        let input = &mut Input::typed(&mut nobody);
        self.run_lines(source, text, 1, wrong, input, out)
    }

    /// Run the commands of a file from a line on, and collect what is wrong with it.
    pub(crate) fn run_lines(
        &mut self,
        source: Source,
        text: &[u8],
        first: usize,
        wrong: &mut Vec<Vec<u8>>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let out = &mut Output {
            kept: String::new(),
            out,
            written: self.written.clone(),
        };
        let name = &source.name.clone()[..];
        self.sources.push(source.clone());
        let open = self.branches.len();
        let result = self.run_from(name, text, first, wrong, input, out);
        // Measured: an :if may stay open where :finish or :q ends the file.
        let ended = std::mem::take(&mut self.ended) || self.done();
        if let Ok(Some(next)) = result {
            let sources = self.sources.pop();
            self.wait(Later::Script(source, text.to_vec(), next));
            self.sources.extend(sources);
        } else if self.branches.len() > open && !ended && !self.waits() {
            self.wrong_line(name, OPEN_IF, wrong, out)?;
        }
        self.branches.truncate(open);
        // However it ended, what comes next is not in this file.
        self.sources.pop();
        result?;
        out.release()
    }
    /// The same inside the file. Returns the line where it goes on after an answer.
    fn run_from(
        &mut self,
        name: &[u8],
        text: &[u8],
        first: usize,
        wrong: &mut Vec<Vec<u8>>,
        input: &mut Input<'_>,
        out: &mut Output<'_>,
    ) -> Result<Option<usize>> {
        let mut joined = !self.compatible;
        let mut lines = logical_lines(text, first, joined);
        let mut at = 0;
        // Whether a command said something. How many lines came or went is only said first.
        let mut told = false;
        while at < lines.len() && !self.done() {
            if joined == self.compatible {
                // :set nocompatible counts from the next line on.
                joined = !joined;
                (lines, at) = (logical_lines(text, lines[at].0, joined), 0);
            }
            let (number, line) = &lines[at];
            let mut count = block(&lines[at..]);
            // Text for :append and the like is on the lines that follow.
            let rest = lines[at + 1..].iter().map(|(_, line)| line.as_slice());
            let rest: Vec<u8> = rest.flat_map(|line| [line, b"\n"].concat()).collect();
            let mut after = &rest[..];
            if let Some(source) = self.sources.last_mut() {
                source.row = *number;
            }
            let result = match self.sourced(line).filter(|_| !self.skips()) {
                Some(path) => self.source_file(&path, wrong, input, out),
                None => self.command_from(line, &mut input.within(&mut after), out),
            };
            let taken = &rest[..rest.len() - after.len()];
            count = count.max(1 + taken.iter().filter(|&&b| b == b'\n').count());
            match result {
                Err(error) => {
                    self.checkpoint()?;
                    self.wrong_line(name, error, wrong, out)?;
                }
                Ok(()) if !self.starting => {
                    // Measured: what is said of a file takes the place of what the last
                    // command said of one.
                    let note = self.take_note();
                    if self.keeping && !note.is_empty() {
                        // :redir gets each as it comes.
                        self.keep_message(note.as_bytes());
                    }
                    if self.options.script {
                        // Nobody sees it.
                    } else if self.ask && (note.starts_with('"') || note.ends_with(" yanked")) {
                        if note.contains("\" ") && note.contains(" --") {
                            // What :f says takes the place of nothing.
                            out.release()?;
                        }
                        out.kept = note;
                        told = true;
                    } else if self.ask && note.contains(" substitution") {
                        // Nothing is said of these, and what was said before stays.
                        out.release()?;
                        told = true;
                    } else if !note.is_empty() && !(self.ask && told) {
                        let shown = self.written.clone().again(|| writeln!(out, "{note}"));
                        shown.map_err(|_| WRITE)?;
                        told = true;
                    }
                }
                Ok(()) => (),
            }
            at += count;
            if self.ended {
                break;
            }
            if self.waits() {
                return Ok(lines.get(at).map(|(next, _)| *next));
            }
        }
        Ok(None)
    }

    /// Say what is wrong with the line of a file that runs, or keep it for the screen.
    fn wrong_line(
        &mut self,
        name: &[u8],
        error: &'static str,
        wrong: &mut Vec<Vec<u8>>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if !self.starting {
            return self.report(error, out);
        }
        let line = self.sources.last().map_or(0, |source| source.row);
        let place = format!(" line {line}: ");
        wrong.push([name, place.as_bytes(), &self.explain(error)].concat());
        Ok(())
    }

    /// Say what is wrong with a command that others come after, and where it is in a file
    /// whose commands run.
    pub(crate) fn report(&mut self, error: &'static str, out: &mut dyn Write) -> Result<()> {
        if !self.ask || error == REFUSED {
            if error != REFUSED && self.redirect.is_some() && !self.sources.is_empty() {
                for line in self.place_of_error() {
                    self.keep_message(&line);
                }
            }
            return self.diagnose(error, out);
        }
        let error = self.explain(error);
        if self.sources.is_empty() {
            let mut text = seen(&error).into_owned();
            self.messages.push(error);
            text.push(b'\n');
            return out.write_all(&text).map_err(|_| WRITE);
        }
        let mut lines = self.place_of_error();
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
    fn place_of_error(&mut self) -> Vec<Vec<u8>> {
        let line = self.sources.last().map_or(0, |source| source.row);
        let mut place = Vec::new();
        for (i, Source { name, row, .. }) in self.sources.iter().enumerate() {
            place.extend_from_slice(name);
            if i + 1 < self.sources.len() {
                place.extend(format!("[{row}]..").bytes());
            }
        }
        let mut lines = Vec::new();
        let known = self.reported.as_ref().filter(|(old, _)| *old == place);
        if known.is_none() {
            let start = if self.caller.is_some() {
                "command line..script "
            } else {
                ""
            };
            lines.push(
                [
                    b"Error detected while processing ",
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
        wrong: &mut Vec<Vec<u8>>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if self.sources.len() >= DEPTH {
            return Err("Files read each other too deeply");
        }
        if path == b"$VIMRUNTIME/defaults.vim" {
            let explains = self.explains;
            let result = self.defaults(wrong, out);
            self.explains = explains;
            return result;
        }
        let text = fs::read(OsStr::from_bytes(path)).map_err(|_| self.blame(path, NO_FILE))?;
        self.source_text(path, &text, wrong, input, out)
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
            Ok(text) => self.source_text(path, &text, &mut Vec::new(), input, out),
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
        wrong: &mut Vec<Vec<u8>>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if self.sources.len() >= DEPTH {
            return Err("Files read each other too deeply");
        }
        if self.sources.is_empty() {
            self.reported = None;
        }
        let mut source = Source::file(path, Path::new(OsStr::from_bytes(path)));
        if let Some(whole) = source.file.as_ref().filter(|_| !self.starting) {
            source.name.clone_from(whole);
        }
        self.run_lines(source, text, 1, wrong, input, out)
    }
}

/// Where commands come from that nobody types.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Source {
    /// What errors call it.
    pub name: Vec<u8>,
    /// Its whole name, if it is a file. That of an event's command is the file that has it.
    pub file: Option<Vec<u8>>,
    /// The line that runs.
    pub row: usize,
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
            name: name.to_vec(),
            ..Self::default()
        }
    }
}

const NO_FILE: &str = "Cannot open command file";
/// Where the commands of the option --cmd are, for their errors.
const BEFORE: &[u8] = b"--cmd argument";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Options;

    fn run(text: &[u8]) -> (Editor, Vec<String>) {
        let mut editor = Editor::new(Options {
            ex: true,
            ..Default::default()
        });
        let mut wrong = Vec::new();
        editor.starting = true;
        editor
            .run_file(Source::other(b"rc"), text, &mut wrong, &mut io::sink())
            .unwrap();
        let wrong = wrong
            .iter()
            .map(|line| String::from_utf8_lossy(line).into());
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
        let (mut wrong, mut out) = (Vec::new(), Vec::new());
        editor.starting = true;
        let done = editor.startup_file(&path, "~/.vimrc", &mut wrong, &mut out);
        assert_eq!(done, Ok(true));
        // An error has the short name.
        assert!(wrong[0].starts_with(b"~/.vimrc line 3: "));
        (editor.starting, editor.sources) = (false, Vec::new());
        editor.fire("BufEnter", b"doc", &mut out).unwrap();
        let mut nothing = io::empty();
        editor.command(b"echo a b", &mut nothing, &mut out).unwrap();
        let name = path.display();
        assert_eq!(String::from_utf8_lossy(&out), format!("{name} {name}\n"));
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
    fn a_block_of_the_script_language_is_one_line_that_did_not_run() {
        let text = b"function! F()\n  if 1\n  set ts=7\n endif\nendfunction\n\
            let x =<< EOF\nset ts=10\nEOF\nset et\nfinish\nset ts=5\n";
        let (editor, wrong) = run(text);
        let lines: Vec<_> = wrong
            .iter()
            .filter_map(|line| line.split(':').next())
            .collect();
        assert_eq!(lines, ["rc line 1", "rc line 6"]);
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
