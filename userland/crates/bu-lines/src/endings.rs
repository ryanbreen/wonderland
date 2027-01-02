//! What can end a command line that is being typed. Vim's reference manual, cmdline.txt:
//! cmdline-completion.
use super::{
    colors::SCHEME_NAMES,
    commands::{self, after_address},
    ends, kinds, maps, more, settings, Editor,
};
use std::{
    collections::BTreeSet, ffi::OsStr, fs, os::unix::ffi::OsStrExt, os::unix::fs::PermissionsExt,
};

/// One way to end the last word of a command line.
#[derive(Clone, Debug, PartialEq)]
pub struct Ending {
    /// The whole word as it goes on the line.
    pub text: Vec<u8>,
    /// Its name in a list.
    pub name: Vec<u8>,
}

/// What the arguments of a command are.
enum Kind {
    Files,
    Folders,
    Buffers,
    /// The names of the argument list.
    Arguments,
    Options,
    /// The types of files.
    Types,
    Tags,
    /// The sets of colors.
    Schemes,
    /// The groups that have a look, and what else `:highlight` takes.
    Looks,
    /// The groups alone.
    Groups,
    /// The arguments of `:sign`.
    Signs,
    /// The paths of menus.
    Menus,
    /// Another command.
    Command,
}

/// What a look is made of.
const PARTS_OF_LOOKS: [&str; 14] = [
    "term=",
    "start=",
    "stop=",
    "cterm=",
    "ctermfg=",
    "ctermbg=",
    "ctermul=",
    "ctermfont=",
    "gui=",
    "guifg=",
    "guibg=",
    "guisp=",
    "font=",
    "NONE",
];

impl Kind {
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "edit" | "ex" | "visual" | "view" | "next" | "read" | "write" | "update" | "wq"
            | "Explore" | "Sexplore" | "Vexplore" | "Texplore" | "xit" | "exit" | "saveas"
            | "split" | "vsplit" | "sview" | "new" | "vnew" | "tabnew" | "tabedit" | "source"
            | "recover" | "args" | "argadd" | "argedit" | "badd" | "balt" | "arglocal"
            | "argglobal" | "mksession" | "mkview" | "mkexrc" | "mkvimrc" | "file" | "wnext"
            | "diffsplit" | "diffpatch" => Self::Files,
            "argdelete" => Self::Arguments,
            "cd" | "chdir" => Self::Folders,
            "buffer" | "sbuffer" | "bdelete" | "bwipeout" | "bunload" | "diffget" | "diffput" => {
                Self::Buffers
            }
            "set" | "setlocal" | "setglobal" => Self::Options,
            "setfiletype" => Self::Types,
            "colorscheme" => Self::Schemes,
            "highlight" => Self::Looks,
            "match" | "2match" | "3match" => Self::Groups,
            "sign" => Self::Signs,
            "tag" | "stag" | "tselect" | "stselect" | "tjump" | "stjump" => Self::Tags,
            "emenu" | "popup" => Self::Menus,
            name if name.ends_with("menu") => Self::Menus,
            "vertical" | "aboveleft" | "leftabove" | "belowright" | "rightbelow" | "topleft"
            | "botright" | "tab" | "windo" | "tabdo" | "bufdo" | "argdo" => Self::Command,
            _ => return None,
        })
    }
}

fn plain(name: impl Into<Vec<u8>>) -> Ending {
    let name = name.into();
    Ending {
        text: name.clone(),
        name,
    }
}

/// Where a mark is that no \ is in front of, from the end.
fn last(line: &[u8], mark: impl Fn(u8) -> bool) -> Option<usize> {
    let bare = |at: usize| line[..at].iter().rev().take_while(|&&b| b == b'\\').count() % 2 == 0;
    (0..line.len()).rev().find(|&at| mark(line[at]) && bare(at))
}

fn first(line: &[u8], mark: u8) -> Option<usize> {
    let mut at = 0;
    while at < line.len() && line[at] != mark {
        at += 1 + usize::from(line[at] == b'\\');
    }
    (at < line.len()).then_some(at)
}

/// The names of all commands that do something here.
pub(crate) fn command_names() -> BTreeSet<&'static str> {
    let mut all: BTreeSet<_> = commands::names().chain(more::names()).collect();
    all.extend(maps::NAMES);
    all
}

/// The command that a name or a short form of it stands for.
pub(crate) fn command_named(name: &[u8]) -> Option<&'static str> {
    commands::name_of(name).or_else(|| more::name_of(name))
}

impl Editor {
    /// Where the last word of a command line starts, and what it can be. None where words
    /// have no names, as in a pattern.
    pub fn endings(&self, line: &[u8]) -> Option<(usize, Vec<Ending>)> {
        self.ends_of(line, &mut None)
    }
    /// Where the arguments of an own command start that a line ends with, and its name.
    pub(crate) fn own_arguments(&self, line: &[u8]) -> Option<(usize, Vec<u8>)> {
        let mut own = None;
        self.ends_of(line, &mut own);
        own
    }
    pub fn has_own_arguments(&self, line: &[u8]) -> bool {
        self.own_arguments(line).is_some()
    }
    fn ends_of(
        &self,
        line: &[u8],
        own: &mut Option<(usize, Vec<u8>)>,
    ) -> Option<(usize, Vec<Ending>)> {
        let mut rest = line;
        loop {
            rest = after_address(rest)?;
            let from = line.len() - rest.len();
            if let Some(shell) = rest.strip_prefix(b"!") {
                return self.shell_endings(line, line.len() - shell.len());
            }
            let letters = rest.iter().take_while(|b| b.is_ascii_alphabetic()).count();
            let (name, args) = rest.split_at(letters);
            if args.is_empty() {
                let all = command_names().into_iter().map(str::as_bytes);
                let mut all: Vec<_> = self.own_names().chain(all).collect();
                all.sort_unstable();
                let found = all.into_iter().filter(|full| full.starts_with(name));
                return Some((from, found.map(plain).collect()));
            }
            if self.has_command(name) > 0 {
                let after = args.strip_prefix(b"!").unwrap_or(args).trim_ascii_start();
                *own = Some((line.len() - after.len(), name.to_vec()));
            }
            // An own command that has no names of files as arguments has nothing to offer.
            let name = match self.has_command(name) > 0 {
                true if self
                    .own_completes(name)
                    .is_some_and(|(kind, _)| kind == b"file") =>
                {
                    "edit"
                }
                true => return None,
                false => command_named(name)?,
            };
            let args = args.strip_prefix(b"!").unwrap_or(args);
            let after = |at: usize| args.get(at + 1..).unwrap_or_default();
            if matches!(name, "global" | "vglobal") {
                let (&delim, fields) = args.trim_ascii_start().split_first()?;
                let end = first(fields, delim)?;
                rest = &fields[end + 1..];
                continue;
            }
            if name == "substitute" {
                rest = ends::of_letter(self, b's', args).next?;
                continue;
            }
            let kind = Kind::of(name);
            let words = args.trim_ascii_start();
            if matches!(name, "read" | "write") && words.starts_with(b"!") {
                return self.shell_endings(line, line.len() - words.len() + 1);
            }
            if name == "terminal" {
                // Options come first, and after them a command of the shell.
                let mut words = words;
                while let Some(option) = words.strip_prefix(b"++") {
                    let Some(end) = option.iter().position(u8::is_ascii_whitespace) else {
                        let all = super::terminal::OPTIONS.iter();
                        let found = all.filter(|name| name.as_bytes().starts_with(option));
                        return Some((
                            line.len() - option.len(),
                            found.map(|name| plain(*name)).collect(),
                        ));
                    };
                    words = option[end..].trim_ascii_start();
                }
                return self.shell_endings(line, line.len() - words.len());
            }
            if let Some(Kind::Command) = kind {
                rest = words;
                continue;
            }
            if let Some(at) = first(args, b'|').filter(|_| name != "normal") {
                rest = after(at);
                continue;
            }
            let Some(kind) = kind else {
                // What a command of the user can name works for these too.
                let (from, kind) = super::further::kind_of_word(self, line);
                let found = self.names_of_kind(&kind, &line[from..])?;
                return Some((from, found.into_iter().map(plain).collect()));
            };
            // Measured: a quotation mark starts a comment.
            if first(args, b'"').is_some() {
                return None;
            }
            if let Kind::Signs = kind {
                let (at, all) = self.sign_words(words);
                let from = line.len() - words.len() + at;
                return Some((from, all.into_iter().map(plain).collect()));
            }
            if let Kind::Menus = kind {
                let (at, all) = self.menu_endings(name, args)?;
                return Some((line.len() - args.len() + at, all));
            }
            let words = words.strip_prefix(b">>").unwrap_or(words);
            let word =
                last(words, |b| b == b' ' || b == b'\t').map_or(words, |at| &words[at + 1..]);
            let found = match kind {
                Kind::Files | Kind::Folders => {
                    let mut all = self.files(word);
                    if let Kind::Folders = kind {
                        all.names.retain(|name| name.ends_with(b"/"));
                    }
                    let typed = (!all.expanded).then(|| folder_of(word));
                    all.endings(typed, Self::escaped)
                }
                Kind::Buffers => self.buffer_endings(word),
                Kind::Arguments => {
                    let mut names = self.arguments.clone();
                    names.sort();
                    let found = names.iter().filter(|name| name.starts_with(word));
                    let text = |name: &Vec<u8>| Self::escaped(name);
                    let ending = |name: &Vec<u8>| Ending {
                        text: text(name),
                        name: name.clone(),
                    };
                    found.map(ending).collect()
                }
                Kind::Tags => self.tag_names(word).into_iter().map(plain).collect(),
                Kind::Types => {
                    let found = kinds::names().filter(|name| name.as_bytes().starts_with(word));
                    let found: BTreeSet<_> = found.collect();
                    found.into_iter().map(plain).collect()
                }
                Kind::Schemes => {
                    let all = SCHEME_NAMES.iter();
                    let found = all.filter(|name| name.as_bytes().starts_with(word));
                    found.map(|name| plain(*name)).collect()
                }
                Kind::Looks | Kind::Groups => {
                    let before = words[..words.len() - word.len()].trim_ascii();
                    let of = [&b""[..], b"clear", b"default", b"link", b"default link"];
                    let more: &[&str] = match kind {
                        Kind::Looks if before.is_empty() => &["clear", "default", "link"],
                        _ => &[],
                    };
                    let names = |all: &mut Vec<Vec<u8>>| {
                        all.extend(self.colors.names().map(Into::into));
                        all.extend(more.iter().map(|name| (*name).into()));
                        all.sort_by_key(|name: &Vec<u8>| name.to_ascii_lowercase());
                    };
                    let mut all = Vec::new();
                    match of.contains(&before) || before.starts_with(b"link ") {
                        true => names(&mut all),
                        false if matches!(kind, Kind::Looks) => {
                            all.extend(PARTS_OF_LOOKS.map(Vec::from));
                        }
                        false => {}
                    }
                    let same = |name: &Vec<u8>| {
                        let start = name.get(..word.len());
                        start.is_some_and(|start| start.eq_ignore_ascii_case(word))
                    };
                    all.into_iter().filter(same).map(plain).collect()
                }
                Kind::Options => return Some(self.option_endings(line, word)),
                Kind::Command | Kind::Signs | Kind::Menus => return None,
            };
            return Some((line.len() - word.len(), found));
        }
    }

    /// The files whose names start with a word, or match it when it is a pattern.
    pub(crate) fn files(&self, word: &[u8]) -> Files {
        let whole = |names: Vec<Vec<u8>>| Files {
            folder: Vec::new(),
            expanded: true,
            names,
        };
        let folder = folder_of(word);
        let start = &word[folder.len()..];
        let rules = self.file_rules();
        let Ok(mut pattern) = self.pattern_of(word) else {
            return whole(Vec::new());
        };
        if !pattern.wild.is_empty() {
            // More can come after the word.
            pattern.wild.push(pattern.text.len());
            pattern.text.push(b'*');
            return whole(pattern.files(&rules));
        }
        if last(start, |b| b"%#".contains(&b)).is_some() {
            return whole(vec![pattern.text]);
        }
        let expanded = last(folder, |b| b"%#".contains(&b)).is_some();
        let Ok(place) = self.pattern_of(folder) else {
            return whole(Vec::new());
        };
        let start = &pattern.text[place.text.len().min(pattern.text.len())..];
        let found = rules.names_in(&place.text, start);
        let (last, mut names): (Vec<_>, Vec<_>) =
            found.into_iter().partition(|name| rules.is_last(name));
        names.extend(last);
        Files {
            folder: place.text,
            expanded,
            names,
        }
    }

    /// The files of the list whose names have a word in them.
    pub(crate) fn buffer_endings(&self, word: &[u8]) -> Vec<Ending> {
        let names = self.listed().into_iter().filter_map(|n| self.name_of(n));
        let holds =
            |name: &[u8]| word.is_empty() || name.windows(word.len()).any(|part| part == word);
        let ending = |name: &[u8]| Ending {
            text: Self::escaped(name),
            name: name.to_vec(),
        };
        let found = names.filter(|name| !name.is_empty() && holds(name));
        found.map(ending).collect()
    }

    /// The names of options, or what one of them is set to.
    fn option_endings(&self, line: &[u8], word: &[u8]) -> (usize, Vec<Ending>) {
        if let Some(at) = word.iter().position(|b| b"=:".contains(b)) {
            let (name, typed) = (&word[..at], &word[at + 1..]);
            let name = name.strip_suffix(b"+").unwrap_or(name);
            let name = name.strip_suffix(b"-").unwrap_or(name);
            let name = name.strip_suffix(b"^").unwrap_or(name);
            let found = self.values_of(name).into_iter();
            let found = found.filter(|value| !value.is_empty() && value.starts_with(typed));
            return (line.len() - typed.len(), found.map(plain).collect());
        }
        let mut off = [&b"no"[..], b"inv"].into_iter();
        let off = off.find(|off| word.starts_with(off));
        let name = &word[off.map_or(0, <[u8]>::len)..];
        let mut found = settings::names(name, off.is_some());
        if off.is_none() && b"all".starts_with(name) {
            found.insert(0, "all");
        }
        let start = line.len() - name.len();
        (start, found.into_iter().map(plain).collect())
    }

    /// A command of the shell: a program at the start, and files after it.
    pub(crate) fn shell_endings(&self, line: &[u8], from: usize) -> Option<(usize, Vec<Ending>)> {
        let words = line[from..].trim_ascii_start();
        let (at, word) = shell_word(words)?;
        let typed = &words[at..];
        let start = line.len() - typed.len();
        // Vim breaks the command where a name has a newline.
        let whole = |name: &Vec<u8>| !name.contains(&b'\n');
        if at > 0 || word.contains(&b'/') {
            let mut all = self.files(&word);
            all.names.retain(|name| {
                let path = [&all.folder[..], name].concat();
                whole(&path) && (at > 0 || name.ends_with(b"/") || runs(&path))
            });
            // A quotation mark can start in the folder and end in the name.
            let quoted = typed.iter().any(|b| b"'\"".contains(b));
            let typed = (!all.expanded && !quoted).then(|| folder_of(typed));
            return Some((start, all.endings(typed, for_shell)));
        }
        let word = self.pattern_of(&word).unwrap_or_default().text;
        let mut found = Vec::new();
        for folder in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
            let folder = folder.as_os_str().as_bytes();
            for name in super::names_in(folder, &word, false) {
                let path = [folder, b"/", &name].concat();
                let ending = Ending {
                    text: for_shell(&name),
                    name,
                };
                let known = found.contains(&ending) || !whole(&ending.name);
                if !ending.name.ends_with(b"/") && !known && runs(&path) {
                    found.push(ending);
                }
            }
        }
        Some((start, found))
    }
}

/// The files that a word can be.
pub(crate) struct Files {
    /// The folder that all of them are in, or nothing if their names have it.
    pub(crate) folder: Vec<u8>,
    /// Whether the word has other text on the line than what was typed.
    expanded: bool,
    pub(crate) names: Vec<Vec<u8>>,
}

impl Files {
    /// The files as they go on the line, after the folder as it was typed if that stays.
    fn endings(self, typed: Option<&[u8]>, quoted: fn(&[u8]) -> Vec<u8>) -> Vec<Ending> {
        let ending = |name: Vec<u8>| {
            let text = match typed {
                None | Some(b"") => quoted(&[&self.folder[..], &name].concat()),
                // What is special at the start of a word is not after a folder.
                Some(folder) => {
                    let path = quoted(&[b"/", &name[..]].concat());
                    [folder, &path[1..]].concat()
                }
            };
            let end = name.len() - usize::from(name.ends_with(b"/"));
            let start = name[..end].iter().rposition(|&b| b == b'/');
            Ending {
                text,
                name: name[start.map_or(0, |at| at + 1)..].to_vec(),
            }
        };
        self.names.into_iter().map(ending).collect()
    }
}

/// The part of a word up to its last slash.
fn folder_of(word: &[u8]) -> &[u8] {
    let slash = word.iter().rposition(|&b| b == b'/');
    &word[..slash.map_or(0, |at| at + 1)]
}

/// The last word of a shell command: where it starts, and the text that the shell would make
/// of it, in the way that :e takes a name. None inside quotation marks, because what is
/// special there is not what is special here.
fn shell_word(words: &[u8]) -> Option<(usize, Vec<u8>)> {
    let (mut start, mut word) = (0, Vec::new());
    let mut quote = 0;
    let mut all = words.iter().enumerate();
    while let Some((at, &b)) = all.next() {
        match b {
            b'\\' if quote != b'\'' => match all.next() {
                Some((_, &next)) => word.extend([b, next]),
                None => word.extend([b, b]),
            },
            b'\'' | b'"' if quote == 0 => quote = b,
            _ if b == quote => quote = 0,
            // The names of files go into quotation marks too.
            b'%' | b'#' => word.push(b),
            _ if quote != 0 => word.extend([b'\\', b]),
            b' ' | b'\t' | b'<' | b'>' | b'|' | b';' | b'&' => {
                start = at + 1;
                word.clear();
            }
            _ => word.push(b),
        }
    }
    (quote == 0).then_some((start, word))
}

/// A name as one word of a shell command, in which :! has a use for some characters too.
fn for_shell(name: &[u8]) -> Vec<u8> {
    let mut text = Vec::new();
    for (at, &b) in name.iter().enumerate() {
        match b {
            // :! takes the backslash away, and then the shell would see a comment.
            b'#' if at == 0 => {
                text.extend(b"'\\#'");
                continue;
            }
            b'+' | b'=' | b'~' if at > 0 => {}
            _ if b.is_ascii_alphanumeric() || b >= 128 || b"_,-./:@]".contains(&b) => {}
            _ => text.push(b'\\'),
        }
        text.push(b);
    }
    text
}

/// Whether a file is a program.
fn runs(path: &[u8]) -> bool {
    fs::metadata(OsStr::from_bytes(path)).is_ok_and(|about| about.permissions().mode() & 0o111 != 0)
}
