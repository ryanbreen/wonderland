//! The line that a user edits at a terminal, its history, and the names that Tab completes.
use crate::{
    session::{Session, COMMANDS},
    words::split,
};
use bu_glob::Text;
use bu_prompt::{
    complete::{Kind, Matches},
    editor::Host,
    reader::{Reader, Signals, Typed},
    settings::{Settings, Switch},
    words::{self, file_names, kind_of, slash_of, starts, Place},
};
use bu_sftp::{paths, stop};
use std::{collections::BTreeSet, io};

const PROMPT: &[u8] = b"sftp> ";

/// The signals that end sftp, and the interrupt key.
struct Stop;
impl Signals for Stop {
    fn ends(&self) -> bool {
        stop::ends()
    }
    fn interrupted(&self) -> bool {
        stop::interrupted()
    }
    fn clear(&self) {
        stop::clear()
    }
}

pub struct Typing(Reader);
impl Typing {
    pub fn new() -> Self {
        let mut reader = Reader::default();
        // One Tab shows what there is.
        reader
            .editor
            .settings
            .turn(Switch::ShowAllIfAmbiguous, true);
        Self(reader)
    }
    /// The next line, or nothing at the end. The interrupt key gives an empty one.
    pub fn line(&mut self, session: &mut Session) -> io::Result<Option<Vec<u8>>> {
        let mut names = Names {
            session,
            folders: BTreeSet::new(),
            here: true,
            shell: false,
            lists: false,
        };
        Ok(match self.0.read(PROMPT, &mut names, &Stop)? {
            Typed::Line(line) => Some(line),
            Typed::Interrupted => Some(Vec::new()),
            Typed::End => None,
        })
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
