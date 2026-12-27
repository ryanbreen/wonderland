//! The line that a user edits at a terminal, its history, and the names that Tab completes.
use crate::{
    session::{Session, COMMANDS},
    words::split,
};
use bu_glob::Text;
use bu_prompt::{
    complete::{Kind, Matches},
    editor::{Editor, Host, Step},
    history::{Entry, History},
    keys::{PASTE, PASTE_END},
    screen::Screen,
    settings::{Settings, Switch},
    terminal::{after_signal, ready, window, Drawing, Output, Raw},
    words::{self, file_names, kind_of, slash_of, starts, Place},
};
use bu_sftp::{paths, stop};
use bu_sys::{screen::DISABLED, terminal::cc, terminal_attributes};
use std::{
    collections::{BTreeSet, VecDeque},
    env,
    io::{self, Write},
    os::{fd::AsFd, unix::ffi::OsStringExt},
    time::Duration,
};

/// The most lines that the history keeps.
const MOST: usize = 1000;
const PROMPT: &[u8] = b"sftp> ";

struct Screenful;
impl Output for Screenful {
    fn show(&self, text: &[u8]) {
        let mut out = io::stdout();
        let _ = out.write_all(text).and_then(|()| out.flush());
    }
    fn terminal(&self) -> Option<Vec<u8>> {
        env::var_os("TERM").map(OsStringExt::into_vec)
    }
}

pub struct Typing {
    editor: Editor,
    history: History,
    /// What came with the interrupt key, and no one has looked at yet.
    ahead: VecDeque<u8>,
}
/// Give the editor a byte that came. A paste goes there once all of it is here, and each of its
/// lines is a command of its own, as if it was typed. No other newline ends a line: in a name, it
/// would be text. In a search, all of it is text to look for, and only Enter runs what was found.
fn take(editor: &mut Editor, paste: &mut Vec<u8>, byte: u8, marks: bool) {
    // The terminal makes a newline of Enter.
    let byte = if byte == b'\n' { b'\r' } else { byte };
    if editor.is_pasting() {
        paste.push(byte);
        if paste.ends_with(PASTE_END) {
            let mut paste = std::mem::take(paste);
            if editor.is_searching() {
                paste.truncate(paste.len() - PASTE_END.len());
                while paste.pop_if(|last| *last == b'\r').is_some() {}
                let blank = |byte| if byte == b'\r' { b' ' } else { byte };
                let text: Vec<u8> = paste.into_iter().map(blank).collect();
                editor.queue_all(&[&text[..], PASTE_END].concat());
                return;
            }
            let lines: Vec<&[u8]> = paste.split(|b| *b == b'\r').collect();
            // The editor keeps the lines after the first for the next prompts.
            editor.queue_all(&lines.join(&[PASTE_END, b"\r", PASTE].concat()[..]));
        }
    } else if byte == b'\t' && !marks {
        // It can be from a paste that came without marks, where it is no key.
        let tab = [PASTE, b"\t", PASTE_END].concat();
        tab.into_iter().for_each(|byte| editor.push(byte));
    } else {
        editor.push(byte);
    }
}
impl Typing {
    pub fn new() -> Self {
        let mut editor = Editor::default();
        editor.prepare();
        editor.follow_locale(false);
        // One Tab shows what there is.
        editor.settings.turn(Switch::ShowAllIfAmbiguous, true);
        let mut history = History::default();
        history.set_limit(Some(MOST));
        Self {
            editor,
            history,
            ahead: VecDeque::new(),
        }
    }
    /// The next line, or nothing at the end. The interrupt key gives an empty one.
    pub fn line(&mut self, session: &mut Session) -> io::Result<Option<Vec<u8>>> {
        let line = self.edit(session)?;
        if let Some(line) = line.as_ref().filter(|line| !line.trim_ascii().is_empty()) {
            self.history.push(Entry::new(line, None));
        }
        Ok(line)
    }
    fn edit(&mut self, session: &mut Session) -> io::Result<Option<Vec<u8>>> {
        let normal = terminal_attributes(io::stdin().as_fd())?;
        let special = |index: usize| Some(normal.c_cc[index]).filter(|&b| b != DISABLED);
        let specials = [cc::VERASE, cc::VKILL, cc::VLNEXT, cc::VWERASE].map(special);
        self.editor.bind_specials(specials);
        self.editor.size = window();
        self.editor.prompt = PROMPT.to_vec();
        self.history.forget();
        if stop::interrupted() {
            // The key that ended a command ends those that were pasted with it.
            self.editor.take_queue();
            self.ahead.clear();
        }
        self.editor.start(b"", &mut self.history);
        let plain = matches!(Screenful.terminal().as_deref(), None | Some(b"" | b"dumb"));
        let raw = Raw::new(normal, false, false)?;
        let mut drawing = Drawing {
            paste: !plain,
            editor: &mut self.editor,
            screen: Screen::default(),
            out: Vec::new(),
            below: false,
            plain,
            hidden: false,
        };
        drawing.mark_pastes(true);
        drawing.start();
        // Whether the terminal knows that it has to mark a paste.
        let mut marks = false;
        let mut paste = Vec::new();
        let mut names = Names {
            session,
            folders: BTreeSet::new(),
            here: true,
            shell: false,
            lists: false,
        };
        let line = loop {
            let step = drawing.editor.step(&mut self.history, &mut names);
            match step {
                Step::Accept => {
                    let line = drawing.editor.line.clone();
                    drawing.editor.region = Default::default();
                    drawing.finish();
                    break Some(line);
                }
                Step::End => {
                    drawing.finish();
                    break None;
                }
                Step::Show(text) => {
                    drawing.finish();
                    drawing.out.extend(text);
                    drawing.start();
                    continue;
                }
                Step::Print(text) => {
                    drawing.finish();
                    drawing.below = true;
                    drawing.out.extend(text);
                    continue;
                }
                Step::Clear(all) => {
                    drawing.out.extend(b"\x1b[H\x1b[2J");
                    if all {
                        drawing.out.extend(b"\x1b[3J");
                    }
                    drawing.start();
                    continue;
                }
                Step::Redraw => {
                    drawing.erase();
                    continue;
                }
                // The others are for shells.
                _ => {}
            }
            // Text that arrives at once is drawn at once.
            if self.ahead.is_empty() && !ready(Duration::ZERO)? {
                drawing.draw();
                drawing.write(&Screenful);
                marks = !plain;
            }
            if stop::ends() {
                break None;
            }
            if stop::interrupted() {
                let mut seen = false;
                let pastes = drawing.editor.is_pasting();
                let rest = after_signal(None, pastes, || std::mem::replace(&mut seen, true))?;
                stop::clear();
                drawing.editor.drop_paste();
                self.ahead = rest.into();
                drawing.out.extend(b"\r\n");
                break Some(Vec::new());
            }
            if window() != drawing.editor.size {
                drawing.editor.size = window();
                drawing.erase();
                continue;
            }
            let time = drawing.editor.waits();
            if let Some(time) = time.filter(|_| self.ahead.is_empty()) {
                if !ready(Duration::from_millis(u64::try_from(time).unwrap_or(0)))? {
                    drawing.editor.expire();
                    continue;
                }
            }
            if let Some(byte) = self.ahead.pop_front() {
                take(drawing.editor, &mut paste, byte, marks);
                continue;
            }
            let mut byte = [0];
            match bu_sys::shell::read(0, &mut byte) {
                Ok(0) => break None,
                Ok(_) => take(drawing.editor, &mut paste, byte[0], marks),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        };
        drawing.mark_pastes(false);
        drawing.write(&Screenful);
        drop(raw);
        Ok(line)
    }
}

/// Where the names for a word are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Here,
    There,
}
/// The side of a path, by its place behind the command.
fn side(command: &[u8], at: usize) -> Option<Side> {
    use Side::{Here, There};
    let sides: &[Side] = match command {
        b"get" | b"mget" | b"reget" => &[There, Here],
        b"put" | b"mput" | b"reput" => &[Here, There],
        b"ls" | b"dir" | b"cd" | b"chdir" | b"df" | b"rm" | b"rmdir" | b"mkdir" => &[There],
        b"rename" | b"copy" | b"cp" | b"ln" | b"symlink" => &[There, There],
        // A number comes first.
        b"chmod" | b"chown" | b"chgrp" => return (at == 1).then_some(There),
        b"lcd" | b"lchdir" | b"lmkdir" => &[Here],
        b"lls" => return Some(Here),
        _ => &[],
    };
    sides.get(at).copied()
}

struct Names<'a> {
    session: &'a mut Session,
    /// The folders among the last names of the server, with their paths as they were typed.
    folders: BTreeSet<Vec<u8>>,
    /// Whether the last names are those of this computer.
    here: bool,
    /// Whether a shell reads the line, and not this program.
    shell: bool,
    /// Whether braces in the last word stand for several names.
    lists: bool,
}
impl Names<'_> {
    /// The names in a folder of the server that begin as typed. One that cannot be read has none.
    fn there(&mut self, folder: &[u8], typed: &[u8], settings: &Settings) -> Vec<Vec<u8>> {
        let path = paths::join(&self.session.here, folder);
        // What ends the session shows at the next command.
        let Ok(Ok(entries)) = paths::entries(&mut self.session.server, &path) else {
            return Vec::new();
        };
        let mut names = Vec::new();
        for entry in entries {
            let shown = typed.starts_with(b".") || !entry.name.starts_with(b".");
            if entry.name.contains(&b'/') || !shown || !starts(&entry.name, typed, settings) {
                continue;
            }
            let mut known = entry.attributes;
            let whole = paths::join(&path, &entry.name);
            if known.is_link() {
                // A link to a folder leads on.
                if let Ok(Some(target)) = paths::known(&mut self.session.server, &whole, true) {
                    known = target;
                }
            }
            if known.is_dir() {
                self.folders.insert([folder, &entry.name].concat());
            }
            names.push(entry.name);
        }
        names.sort_unstable();
        names
    }
}
/// What a word means that ends where the user types.
fn meaning(word: &[u8], quote: Option<u8>, shell: bool) -> Vec<u8> {
    if shell {
        return words::unquoted(word);
    }
    let words = split(&[word, quote.as_slice()].concat());
    let word = words.and_then(|words| words.into_iter().next());
    word.map(|word| word.bytes().to_vec()).unwrap_or_default()
}
impl Host for Names<'_> {
    fn matches(
        &mut self,
        line: &[u8],
        point: usize,
        _kind: Kind,
        settings: &Settings,
    ) -> Option<Matches> {
        self.lists = false;
        let line = &line[..point];
        // The marks before a command are no part of it.
        let marks = line.iter().take_while(|b| b"-@ \t".contains(b)).count();
        let mut place = Place::find(&line[marks..], b" \t");
        place.start += marks;
        place.tail += marks;
        place.quote = place.quote.map(|(quote, at)| (quote, at + marks));
        let quote = place.quote.map(|(quote, _)| quote);
        let before = split(&line[marks..place.start])?;
        let Some((command, before)) = before.split_first() else {
            let typed = &line[place.start..];
            let names = COMMANDS.iter().map(|name| name.as_bytes());
            let names = names.filter(|name| name.starts_with(typed));
            return Some(Matches {
                start: place.start,
                typed: typed.len(),
                names: names.map(<[u8]>::to_vec).collect(),
                ready: true,
                suffix: b" ".to_vec(),
                ..Matches::default()
            });
        };
        let is_option = |word: &Text| word.bytes().starts_with(b"-") && !word.is_quoted(0);
        let paths = before.iter().filter(|word| !is_option(word));
        let command = command.bytes().to_ascii_lowercase();
        let side = side(&command, paths.count())?;
        self.shell = command == b"lls";
        self.lists = matches!(&command[..], b"ls" | b"dir") && quote.is_none();
        let head = line[place.start..place.tail].to_vec();
        let inside = place.quote.filter(|(_, at)| *at < place.tail);
        let inside = inside.map(|(quote, _)| quote);
        let directory = meaning(&head, inside, self.shell);
        let typed = match inside {
            Some(open) => meaning(&[&[open], &line[place.tail..]].concat(), quote, self.shell),
            None => meaning(&line[place.tail..], quote, self.shell),
        };
        self.here = side == Side::Here;
        self.folders.clear();
        let mut names = match self.here {
            true => file_names(&directory, &typed, settings),
            false => self.there(&directory, &typed, settings),
        };
        // What a name does to the line or to the terminal is not up to a server.
        names.retain(|name| !name.iter().any(u8::is_ascii_control));
        let suffix = match &names[..] {
            [name] => {
                let path = [&directory[..], name].concat();
                self.slash(&path, *name == typed, settings).unwrap_or(b" ")
            }
            _ => b" ",
        };
        Some(Matches {
            start: place.start,
            head,
            directory,
            typed: typed.len(),
            quote,
            opens: place.quote.is_some_and(|(_, at)| at >= place.tail),
            names,
            files: true,
            suffix: suffix.to_vec(),
            ..Matches::default()
        })
    }
    fn quote(&mut self, text: &[u8], quote: Option<u8>, starts: bool) -> Vec<u8> {
        if self.shell {
            return words::quoted(text, quote, starts, b"");
        }
        let mut out = Vec::with_capacity(text.len());
        for (at, b) in text.iter().enumerate() {
            let special = match quote {
                Some(quote) => *b == quote || *b == b'\\',
                // A - in front would make an option of the name.
                None => b" \t\r\n\"'\\#*?[]{".contains(b) || starts && at == 0 && *b == b'-',
            };
            out.extend(special.then_some(b'\\'));
            out.push(*b);
        }
        out
    }
    fn has_braces(&self) -> bool {
        self.lists
    }
    fn needs_quotes(&mut self, name: &[u8]) -> bool {
        self.quote(name, None, true) != name
    }
    fn slash(&mut self, path: &[u8], typed: bool, settings: &Settings) -> Option<&'static [u8]> {
        match self.here {
            true => slash_of(path, typed, settings),
            false => self.folders.contains(path).then_some(b"/"),
        }
    }
    fn kind_of(&mut self, path: &[u8]) -> Option<u8> {
        match self.here {
            true => kind_of(path, false),
            false => self.folders.contains(path).then_some(b'/'),
        }
    }
}
