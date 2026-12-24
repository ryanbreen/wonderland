//! What ex and vi read when they start: Vim's reference manual, starting.txt, and POSIX's
//! Initialization in ex and vi. A line that this editor cannot use gives one warning, and
//! the lines after it still run.
use super::{recovery, seen, Editor, Result, WRITE};
use std::{
    env,
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

const UNSAFE: &str = "Not read, because another user can write to it or it cannot be opened";
/// How deep a startup file can read others.
const DEPTH: usize = 16;

/// The commands of Vim's script language that take the lines up to another command.
const BLOCKS: &[(&[&str], &[&str])] = &[
    (&["if"], &["en", "end", "endi", "endif"]),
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

/// A file's lines, where one that starts with a backslash goes on with the one before it.
/// Each comes with its number.
fn logical_lines(text: &[u8]) -> Vec<(usize, Vec<u8>)> {
    let mut lines: Vec<(usize, Vec<u8>)> = Vec::new();
    for (i, line) in text
        .strip_suffix(b"\n")
        .unwrap_or(text)
        .split(|&b| b == b'\n')
        .enumerate()
    {
        let start = line.trim_ascii_start();
        match lines.last_mut() {
            Some((_, last)) if start.starts_with(b"\\") => last.extend_from_slice(&start[1..]),
            Some(_) if start.starts_with(b"\"\\ ") => {}
            _ => lines.push((i + 1, line.to_vec())),
        }
    }
    lines
}

/// How many lines the block that starts here has, or 1 for a line that starts none.
fn block(lines: &[(usize, Vec<u8>)]) -> usize {
    let first = &lines[0].1;
    if is(first, &["aug", "augr", "augro", "augrou", "augroup"]) {
        let end = |line: &[u8]| {
            is(line, &["aug", "augr", "augro", "augrou", "augroup"])
                && line
                    .trim_ascii_end()
                    .to_ascii_lowercase()
                    .ends_with(b" end")
        };
        let rest = lines[1..].iter().position(|(_, line)| end(line));
        return if end(first) {
            1
        } else {
            rest.map_or(1, |n| n + 2)
        };
    }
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
        } else if let Some((names, ends)) = BLOCKS.iter().find(|(names, _)| is(line, names)) {
            let closed = |name: &&str| {
                let bar = [b"| ", name.as_bytes()].concat();
                names.contains(&"if") && line.ends_with(&bar)
            };
            if !ends.iter().any(closed) {
                open.push(ends);
            }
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
        if !self.options.ex || self.options.script {
            return Ok(());
        }
        let mut wrong = Vec::new();
        self.starting = Some(0);
        let result = self.startup_files(&mut wrong, out);
        self.starting = None;
        self.buffer.forget_changes();
        for line in &wrong {
            if visual {
                self.messages.push(line.clone());
            } else {
                let mut line = seen(line).into_owned();
                line.push(b'\n');
                io::stderr().write_all(&line).map_err(|_| WRITE)?;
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
            if file != "NONE" {
                let text = fs::read(&file).map_err(|_| self.blame(file.as_bytes(), NO_FILE))?;
                self.run_file(file.as_bytes(), &text, wrong, out)?;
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
            editor.run_file(name.as_bytes(), commands.as_bytes(), wrong, out)?;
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
            // Vim starts a user who has no file of his own with these.
            let defaults = b"set incsearch nrformats=bin,hex scrolloff=5 showcmd\nnnoremap Q gq";
            self.run_file(b"", defaults, wrong, out)?;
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
            Ok(text) => self.run_file(name.as_bytes(), &text, wrong, out)?,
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
            Ok(text) => self.run_file(b".exrc", &text, wrong, out),
            Err(_) => {
                wrong.push(format!(".exrc: {UNSAFE}").into_bytes());
                Ok(())
            }
        }
    }

    /// Run the commands of a file, and collect what is wrong with it.
    fn run_file(
        &mut self,
        name: &[u8],
        text: &[u8],
        wrong: &mut Vec<Vec<u8>>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let lines = logical_lines(text);
        let mut at = 0;
        while at < lines.len() && !self.done() {
            let (number, line) = &lines[at];
            let mut count = block(&lines[at..]);
            if is(line, &["fini", "finis", "finish"]) {
                break;
            }
            // Text for :append and the like is on the lines that follow.
            let rest = lines[at + 1..].iter().map(|(_, line)| line.as_slice());
            let rest: Vec<u8> = rest.collect::<Vec<_>>().join(&b'\n');
            let mut input = &rest[..];
            let result = match self.sourced(line) {
                Some(path) => self.source_startup(&path, wrong, out),
                None => self.command(line, &mut input, out),
            };
            let taken = &rest[..rest.len() - input.len()];
            count = count.max(1 + taken.iter().filter(|&&b| b == b'\n').count());
            if let Err(error) = result {
                self.checkpoint()?;
                let place = format!(" line {number}: ");
                wrong.push([name, place.as_bytes(), &self.explain(error)].concat());
            }
            at += count;
        }
        Ok(())
    }

    /// The file that a :source command names.
    fn sourced(&self, line: &[u8]) -> Option<Vec<u8>> {
        let names = ["so", "sou", "sour", "sourc", "source"];
        if !is(line, &names) {
            return None;
        }
        let at = line.iter().position(u8::is_ascii_alphabetic)? + word(line).len();
        let path = line[at..].trim_ascii();
        self.filename(path.strip_prefix(b"!").unwrap_or(path).trim_ascii())
            .ok()
    }

    fn source_startup(
        &mut self,
        path: &[u8],
        wrong: &mut Vec<Vec<u8>>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let depth = self.starting.unwrap_or(0);
        if depth >= DEPTH {
            return Err("Files read each other too deeply");
        }
        let text = fs::read(OsStr::from_bytes(path)).map_err(|_| self.blame(path, NO_FILE))?;
        self.starting = Some(depth + 1);
        let result = self.run_file(path, &text, wrong, out);
        self.starting = Some(depth);
        result
    }
}

const NO_FILE: &str = "Cannot open command file";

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
        editor
            .run_file(b"rc", text, &mut wrong, &mut io::sink())
            .unwrap();
        let wrong = wrong
            .iter()
            .map(|line| String::from_utf8_lossy(line).into());
        let wrong = wrong.collect();
        (editor, wrong)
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
        let text = b"if has('x')\n  if 1\n set ts=2\n  endif\nelse\n set ts=4\nendif\nset sw=2\n\
            if 1 | set ts=6 | endif\nfunction! F()\n  set ts=7\nendfunction\n\
            augroup a\n  autocmd!\n  autocmd BufRead * set ts=9\naugroup END\n\
            let x =<< EOF\nset ts=10\nEOF\nset et\nfinish\nset ts=5\n";
        let (editor, wrong) = run(text);
        let lines: Vec<_> = wrong.iter().map(|line| line.split(':').next()).collect();
        assert_eq!(
            lines,
            [1, 9, 10, 13, 17]
                .map(|n| format!("rc line {n}"))
                .iter()
                .map(|s| Some(s.as_str()))
                .collect::<Vec<_>>()
        );
        assert_eq!((editor.num("tabstop"), editor.num("shiftwidth")), (8, 2));
        assert!(editor.flag("expandtab"));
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
