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
    collections::BTreeSet,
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
    /// The lines of a paste that have not run yet, and its last one if that had no end.
    rest: Vec<u8>,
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
            rest: Vec::new(),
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
        let mut rest = std::mem::take(&mut self.rest);
        if stop::interrupted() {
            // The key that ended a command ends those that were pasted with it.
            rest.clear();
        }
        self.editor.start(&rest, &mut self.history);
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
        let mut names = Names {
            session,
            folders: BTreeSet::new(),
            here: true,
            shell: false,
        };
        let line = loop {
            let step = drawing.editor.step(&mut self.history, &mut names);
            // Each line of a paste is a command of its own, as if it was typed.
            let line = &mut drawing.editor.line;
            if let Some(end) = line.iter().position(|b| *b == b'\n') {
                self.rest = line.split_off(end + 1);
                line.truncate(end);
                let line = line.clone();
                if matches!(step, Step::Accept) {
                    self.rest.push(b'\n');
                }
                drawing.editor.point = end;
                drawing.editor.region = Default::default();
                drawing.finish();
                break Some(line);
            }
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
            if !ready(Duration::ZERO)? {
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
                drawing.editor.queue_all(&rest);
                drawing.out.extend(b"\r\n");
                break Some(Vec::new());
            }
            if window() != drawing.editor.size {
                drawing.editor.size = window();
                drawing.erase();
                continue;
            }
            if let Some(time) = drawing.editor.waits() {
                if !ready(Duration::from_millis(u64::try_from(time).unwrap_or(0)))? {
                    drawing.editor.expire();
                    continue;
                }
            }
            let mut byte = [0];
            match bu_sys::shell::read(0, &mut byte) {
                Ok(0) => break None,
                // The terminal makes a newline of Enter.
                Ok(_) if byte[0] == b'\n' => drawing.editor.push(b'\r'),
                // It can be from a paste that came without marks, where it is no key.
                Ok(_) if byte[0] == b'\t' && !marks => {
                    drawing
                        .editor
                        .queue_all(&[PASTE, b"\t", PASTE_END].concat());
                }
                Ok(_) => drawing.editor.push(byte[0]),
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
        let names = match self.here {
            true => file_names(&directory, &typed, settings),
            false => self.there(&directory, &typed, settings),
        };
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
