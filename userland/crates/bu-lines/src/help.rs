//! :help, for the help that the editor has in it and for the files that the user's own folders
//! hold in doc/, and :helptags, which finds the names in those. Vim's reference manual,
//! helphelp.txt.
use super::{
    buffers::{Leaving, ELSEWHERE},
    file,
    maps::{Side, WindowCommand},
    plugins::Part,
    settings::Scope,
    tags::Definition,
    Editor, Result,
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    rc::Rc,
};

/// The folder that the names of the editor's own help files start with. It is on no disk.
pub(crate) const OWN: &[u8] = b"$VIMRUNTIME/doc/";
const NONE: &str = "E149: Sorry, no help for %s";
/// How many names Tab offers: Vim's reference manual, :help.
const MOST: usize = 300;
/// Local bound for the length of what is looked for.
const LONGEST: usize = 200;

/// What a command does with the help.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Help {
    Show,
    /// The same for one of its names.
    About(&'static str),
    Close,
    Tags,
}

/// The names in a text, each with its line and the column of its star, both from 0: `*name*`
/// between blanks.
fn names_in(text: &[u8]) -> impl Iterator<Item = (&[u8], usize, usize)> {
    let lines = text.split(|&b| b == b'\n').enumerate();
    lines.flat_map(|(row, line)| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let mut names = Vec::new();
        let star = |from: usize| Some(from + line[from..].iter().position(|b| *b == b'*')?);
        let mut start = star(0);
        while let Some(at) = start {
            let Some(end) = star(at + 1) else { break };
            let name = &line[at + 1..end];
            let blank = |b: Option<&u8>| b.is_none_or(|b| matches!(b, b' ' | b'\t'));
            let alone = blank(at.checked_sub(1).and_then(|at| line.get(at)));
            let whole = !name.is_empty() && !name.iter().any(|b| matches!(b, b' ' | b'\t' | b'|'));
            start = Some(end);
            if alone && whole && blank(line.get(end + 1)) {
                names.push((name, row, at));
                start = star(end + 1);
            }
        }
        names
    })
}

/// A name of the help, and where it is.
#[derive(Clone)]
struct Name {
    text: Vec<u8>,
    file: Vec<u8>,
}

/// What :help is asked about, as the names have it. Measured.
fn subject(asked: &[u8]) -> Vec<u8> {
    let asked = match asked {
        // The marks around a command in the text of the help.
        [b'`', inner @ .., b'`'] if !inner.is_empty() => inner,
        asked => asked,
    };
    match asked {
        b"*" | b"g*" | b"[*" | b"]*" | b":*" | b"/*" | b"/\\*" | b"\"*" => {
            let start = &asked[..asked.len() - 1];
            return [&subject(start)[..], b"star"].concat();
        }
        b"**" => return b"starstar".to_vec(),
        b"||" => return b"expr-barbar".to_vec(),
        _ => {}
    }
    let mut name = Vec::new();
    if asked.starts_with(b"\\") {
        name.push(b'/');
    }
    let mut rest = asked;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        match (b, tail) {
            (b'"', _) => name.extend(b"quote"),
            (b'|', _) => name.extend(b"bar"),
            (b'^', [key, after @ ..]) if key.is_ascii_graphic() => {
                // CTRL-V in a mode is i_CTRL-V, and a key after another one is CTRL-W_s.
                if name.last().is_some_and(|b| *b != b'_') {
                    name.push(b'_');
                }
                name.extend(b"CTRL-");
                name.push(key.to_ascii_uppercase());
                if !matches!(after.first(), None | Some(b'_')) {
                    name.push(b'_');
                }
                rest = after;
            }
            _ => name.push(b),
        }
    }
    name
}

/// A part of what is looked for.
enum Piece {
    Byte(u8),
    /// Any character, and any text.
    Any,
    Many,
    Class(Vec<(u8, u8)>, bool),
}
fn pieces(asked: &[u8]) -> Vec<Piece> {
    // Measured: a question mark for a command or a key of that name is none.
    let plain = matches!(asked, b"?" | b":?" | b"-?" | b"starstar");
    let mut all = Vec::new();
    let mut rest = asked;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        all.push(match b {
            b'?' if !plain => Piece::Any,
            b'*' => Piece::Many,
            b'[' => {
                let not = tail.starts_with(b"^");
                let inner = &tail[usize::from(not)..];
                let end = inner.iter().skip(1).position(|b| *b == b']');
                match end.map(|end| end + 1) {
                    None => Piece::Byte(b),
                    Some(end) => {
                        let (mut text, mut parts) = (&inner[..end], Vec::new());
                        while let Some((&from, next)) = text.split_first() {
                            text = next;
                            let mut to = from;
                            if let [b'-', last, next @ ..] = text {
                                (to, text) = (*last, next);
                            }
                            parts.push((from, to));
                        }
                        rest = &inner[end + 1..];
                        Piece::Class(parts, not)
                    }
                }
            }
            b => Piece::Byte(b),
        });
    }
    all
}
/// Whether the pieces are in a name from a place on.
fn is_at(pieces: &[Piece], name: &[u8], any_case: bool) -> bool {
    let same = |a: u8, b: u8| a == b || any_case && a.eq_ignore_ascii_case(&b);
    let fits = |piece: &Piece, b: u8| match piece {
        Piece::Byte(own) => same(*own, b),
        Piece::Any | Piece::Many => true,
        Piece::Class(parts, not) => {
            let inside = |b: u8| parts.iter().any(|&(from, to)| (from..=to).contains(&b));
            let other = |b: u8| match b.is_ascii_uppercase() {
                true => b.to_ascii_lowercase(),
                false => b.to_ascii_uppercase(),
            };
            (inside(b) || any_case && inside(other(b))) != *not
        }
    };
    // What comes after the last piece for any text can start later.
    let (mut at, mut here, mut again) = (0, 0, None);
    while at < pieces.len() {
        if matches!(pieces[at], Piece::Many) {
            at += 1;
            again = Some((at, here));
        } else if name.get(here).is_some_and(|&b| fits(&pieces[at], b)) {
            (at, here) = (at + 1, here + 1);
        } else if let Some((from, start)) = again.filter(|(_, start)| *start < name.len()) {
            again = Some((from, start + 1));
            (at, here) = (from, start + 1);
        } else {
            return false;
        }
    }
    true
}
/// How well a name fits, where less is better. Vim's reference manual tells what counts, and
/// how much was measured.
fn rank(pieces: &[Piece], name: &[u8]) -> Option<usize> {
    let at = (0..name.len()).find(|&at| is_at(pieces, &name[at..], true))?;
    let within = at > 0 && name[at - 1].is_ascii_alphanumeric() && name[at].is_ascii_alphanumeric();
    let letters = name.iter().filter(|b| b.is_ascii_alphanumeric()).count();
    let far = if at > 2 && !within { at * 200 } else { at };
    let other_case = !is_at(pieces, &name[at..], false);
    let score = letters * 100 + name.len() + far;
    let score = score + usize::from(other_case) * 5000 + usize::from(within) * 10_000;
    Some(score + usize::from(name.starts_with(b"+")) * 100)
}

impl Editor {
    /// The text of one of the editor's own help files.
    pub(crate) fn own_help(&self, name: &[u8]) -> Option<&'static str> {
        let name = name.strip_prefix(OWN)?;
        let mut all = self.manual.iter();
        Some(all.find(|(own, _)| own.as_bytes() == name)?.1)
    }
    /// The names of the help in a language, with those of the editor's own files.
    fn help_names(&self, language: &[u8]) -> Vec<Name> {
        let own = self.manual.iter().filter(|_| language == b"en");
        let own = own.flat_map(|(file, text)| {
            names_in(text.as_bytes()).map(move |(name, ..)| Name {
                text: name.to_vec(),
                file: [OWN, file.as_bytes()].concat(),
            })
        });
        let mut all: Vec<Name> = own.collect();
        let tags = match language {
            b"en" => "doc/tags".to_owned(),
            other => format!("doc/tags-{}", String::from_utf8_lossy(other)),
        };
        for path in self.own_files(&[&tags], Part::All) {
            let folder = path.parent().unwrap_or(Path::new("")).as_os_str();
            for line in fs::read(&path).unwrap_or_default().split(|&b| b == b'\n') {
                let mut parts = line.split(|&b| b == b'\t');
                if let (Some(name), Some(file)) = (parts.next(), parts.next()) {
                    if !name.is_empty() && !name.starts_with(b"!_TAG_") {
                        all.push(Name {
                            text: name.to_vec(),
                            file: [folder.as_bytes(), b"/", file].concat(),
                        });
                    }
                }
            }
        }
        all
    }
    /// What fits best for :help, the best one first.
    fn help_for(&self, asked: &[u8], language: &[u8]) -> Vec<Name> {
        let asked = subject(&asked[..asked.len().min(LONGEST)]);
        let all = self.help_names(language);
        let pieces = pieces(&asked);
        // Measured: a name that is there is taken as it is, though others would fit.
        let plain = !pieces.iter().any(|piece| matches!(piece, Piece::Any));
        let mut ranked: Vec<(usize, Name)> = Vec::new();
        for name in all {
            if super::interrupted() {
                return Vec::new();
            }
            let score = match plain && name.text == asked {
                true => Some(0),
                false => rank(&pieces, &name.text),
            };
            ranked.extend(score.map(|score| (score, name)));
        }
        ranked.sort_by(|a, b| (a.0, &a.1.text).cmp(&(b.0, &b.1.text)));
        ranked.into_iter().map(|(_, name)| name).collect()
    }
    /// The names that Tab offers after :help.
    pub(crate) fn help_offers(&self, word: &[u8]) -> Vec<Vec<u8>> {
        let word = if word.is_empty() { b"help" } else { word };
        let mut names: Vec<Vec<u8>> = Vec::new();
        for name in self.help_for(word, b"en") {
            if names.len() == MOST {
                break;
            }
            if !names.contains(&name.text) {
                names.push(name.text);
            }
        }
        names
    }
    /// The definitions of a name for Ctrl-] and :tag in a window with help.
    pub(crate) fn help_definitions(&self, fits: impl Fn(&[u8]) -> Option<u8>) -> Vec<Definition> {
        let mut found: Vec<_> = self
            .help_names(b"en")
            .into_iter()
            .filter_map(|name| {
                Some((
                    fits(&name.text)?,
                    Definition::of_help(&name.text, name.file),
                ))
            })
            .collect();
        found.sort_by_key(|(rank, _)| *rank);
        found.into_iter().map(|(_, one)| one).collect()
    }

    pub(crate) fn help(
        &mut self,
        what: Help,
        args: &[u8],
        bang: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        match what {
            Help::Show | Help::About(_) if bang => Err("E478: Don't panic!"),
            Help::Show => self.show_help(args.trim_ascii(), out),
            Help::About(name) => self.show_help(name.as_bytes(), out),
            Help::Close => self.close_help(out),
            Help::Tags => self.write_help_tags(args.trim_ascii()),
        }
    }
    fn show_help(&mut self, asked: &[u8], out: &mut dyn Write) -> Result<()> {
        self.can_leave()?;
        let (name, language) = match asked {
            [name @ .., b'@', a, b] if a.is_ascii_alphabetic() && b.is_ascii_alphabetic() => {
                (name, Some([*a, *b].to_ascii_lowercase()))
            }
            name => (name, None),
        };
        let main = Path::new(OsStr::from_bytes(self.value("helpfile")));
        let to = if name.is_empty() && main.is_file() {
            Definition::of_help(b"", main.as_os_str().as_bytes().to_vec())
        } else {
            let name = if name.is_empty() { b"help.txt" } else { name };
            let languages: Vec<Vec<u8>> = match &language {
                Some(language) => vec![language.clone()],
                None => {
                    let own = self.value("helplang").split(|&b| b == b',');
                    let own = own.filter(|own| own.len() >= 2 && *own != b"en");
                    let own = own.map(|own| own[..2].to_vec());
                    own.chain([b"en".to_vec()]).collect()
                }
            };
            let mut found = languages.iter().flat_map(|own| self.help_for(name, own));
            let Some(found) = found.next() else {
                return Err(match &language {
                    Some(language) => {
                        let language = String::from_utf8_lossy(language);
                        let name = String::from_utf8_lossy(name);
                        let error = format!("E661: Sorry, no '{language}' help for {name}");
                        self.blame(error.as_bytes(), "%s")
                    }
                    None => self.blame(name, NONE),
                });
            };
            Definition::of_help(&found.text, found.file)
        };
        self.show_help_at(&to, out)
    }
    /// The names of the files with help, those in a language alone or all.
    pub(crate) fn help_texts(&self, language: Option<&[u8]>) -> Vec<Vec<u8>> {
        let own = self
            .manual
            .iter()
            .filter(|_| language.is_none_or(|own| own == b"en"));
        let mut all: Vec<_> = own
            .map(|(file, _)| [OWN, file.as_bytes()].concat())
            .collect();
        for path in self.own_files(&["doc/*.txt", "doc/*.??x"], Part::All) {
            let name = path.as_os_str().as_bytes();
            let end = &name[name.len().saturating_sub(3)..];
            let own = if end == b"txt" { b"en" } else { &end[..2] };
            if language.is_none_or(|language| language == own) && !all.iter().any(|one| one == name)
            {
                all.push(name.to_vec());
            }
        }
        all
    }
    /// Show a place in the help, in the window that has help already or in a new one.
    pub(crate) fn show_help_at(&mut self, to: &Definition, out: &mut dyn Write) -> Result<()> {
        let from = self.number;
        let (side, across) = self.shape;
        let new = matches!(side, Side::Page(_));
        let opened = self.value("buftype") != b"help" && (new || !self.go_to_help(out)?);
        if opened {
            let side = match side {
                Side::Usual => self.place_for_help(out)?,
                side => side,
            };
            let size = self.height_for_help(across, out)?;
            self.window_command(WindowCommand::Split { across, side, size }, out)?;
            if self.window_id != self.split {
                return Err(ELSEWHERE);
            }
        }
        // The commands of events can go to another window, or close this one.
        let window = self.window_id;
        let result = self.go_to_help_name(to, opened, out);
        let opened = opened && self.window_id == window;
        if let Err(error) = result {
            if opened && self.number == from {
                let (force, hide) = (true, false);
                self.window_command(WindowCommand::Close { force, hide }, out)?;
            }
            return Err(error);
        }
        if opened {
            self.window_command(WindowCommand::Alternate(from), out)?;
        }
        Ok(())
    }
    /// The window of this page that shows help.
    fn help_window(&mut self, out: &mut dyn Write) -> Result<Option<super::Shape>> {
        let shapes = self.windows_now(out)?;
        let page = shapes
            .iter()
            .find(|shape| shape.current)
            .map(|shape| shape.page);
        let help = shapes.into_iter().find(|shape| {
            Some(shape.page) == page && self.kind_of(shape.file, "buftype") == b"help"
        });
        Ok(help)
    }
    /// Go there, if there is one.
    fn go_to_help(&mut self, out: &mut dyn Write) -> Result<bool> {
        match self.help_window(out)? {
            Some(shape) => {
                let went = self.window_command(WindowCommand::Go(shape.number), out)?;
                match went && self.window_id != shape.id {
                    true => Err(ELSEWHERE),
                    false => Ok(went),
                }
            }
            None => Ok(false),
        }
    }
    /// Vim's reference manual, :help: above the window, or above all of them if that is narrow.
    fn place_for_help(&mut self, out: &mut dyn Write) -> Result<Side> {
        let shapes = self.windows_now(out)?;
        let here = shapes.iter().find(|shape| shape.current);
        let wide = here.is_none_or(|here| {
            let beside =
                |other: &super::Shape| other.page == here.page && other.corner.1 != here.corner.1;
            here.width >= 80 || !shapes.iter().any(beside)
        });
        Ok(if wide { Side::Before } else { Side::First })
    }
    /// How many rows the window gets, where half of them is less than helpheight.
    fn height_for_help(&mut self, across: bool, out: &mut dyn Write) -> Result<Option<usize>> {
        let least = self.num("helpheight");
        let shapes = self.windows_now(out)?;
        let height = shapes.iter().find(|shape| shape.current);
        let height = height.map_or(0, |shape| shape.height);
        let room = height.saturating_sub(2);
        let small = !across && room > 0 && height / 2 < least;
        Ok(small.then(|| least.min(room)))
    }
    fn go_to_help_name(
        &mut self,
        to: &Definition,
        opened: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let name = to.name.clone();
        match opened || name.is_empty() {
            // The window has just come, so that nothing leads back from it.
            true => self.open_help(to, out),
            false => self.go_to_definition(&name, Rc::new([to.clone()]), None, 1, false, out),
        }
    }
    /// Show a help file, with the options that such a text has, and go to a name in it.
    pub(crate) fn open_help(&mut self, to: &Definition, out: &mut dyn Write) -> Result<()> {
        let path = &to.path;
        let there = self.own_help(path).is_some() || Path::new(OsStr::from_bytes(path)).is_file();
        if !there {
            let name = path.rsplit(|b| *b == b'/').next().unwrap_or(path);
            let error = [b"E433: No such help file: ", name].concat();
            return Err(self.blame(&error, "%s"));
        }
        let number = match self.number_of(path) {
            Some(number) => number,
            None => self.new_file(path),
        };
        if number != self.number || self.value("buftype") != b"help" {
            // Known before the file is read: it has no modelines, and no copy of it is kept.
            let set = |editor: &mut Self| {
                let how = &b"noswapfile buftype=help tabstop=8"[..];
                editor.set_options(Scope::Local, how, &mut std::io::sink())
            };
            if number == self.number {
                set(self)?;
            } else {
                self.with_options_of(number, set).unwrap_or(Ok(()))?;
                let how = Leaving {
                    write: true,
                    ..Leaving::default()
                };
                self.visit(path, how, out)?;
                self.went = None;
                if self.number != number {
                    // A command of an event went to another file, which keeps its options.
                    return Ok(());
                }
            }
            let rest = b"noarabic nobinary nobuflisted nocursorbind nodiff nofoldenable nolist \
                nomodifiable nonumber norelativenumber norightleft noscrollbind nospell readonly \
                foldmethod=manual iskeyword=!-~,^*,^|,^\",192-255";
            self.set_options(Scope::Local, rest, out)?;
            if self.value("filetype") != b"help" {
                self.set_options(Scope::Local, b"filetype=help", out)?;
                if self.number != number {
                    return Ok(());
                }
            }
            self.unlisted = true;
        }
        let mut place = (1, 0);
        for row in 1..=self.buffer.len() {
            let line = self.buffer.line(row).unwrap_or_default();
            if let Some((.., col)) = names_in(line).find(|(name, ..)| *name == to.name) {
                place = (row, col);
                break;
            }
        }
        self.arrive_at(place);
        self.jumped = true;
        Ok(())
    }
    /// Close the window with help, if there is one.
    fn close_help(&mut self, out: &mut dyn Write) -> Result<()> {
        let (force, hide) = (false, false);
        let command = match self.help_window(out)? {
            _ if self.value("buftype") == b"help" => WindowCommand::Close { force, hide },
            Some(shape) => WindowCommand::Shut {
                id: shape.id,
                force,
                hide,
            },
            None => return Ok(()),
        };
        self.window_command(command, out).map(drop)
    }

    /// Write the files that :help finds its names in.
    fn write_help_tags(&mut self, args: &[u8]) -> Result<()> {
        self.unrestricted()?;
        let (itself, folder) = match args.strip_prefix(b"++t") {
            Some(rest) if rest.starts_with(b" ") => (true, rest.trim_ascii()),
            _ => (false, args),
        };
        if folder.is_empty() {
            return Err(self.blame(b"helptags", "Argument required"));
        }
        if folder == b"ALL" {
            for folder in self.runtime_folders() {
                let folder = folder.join("doc");
                // Measured: those that cannot be written are of somebody else.
                if folder.is_dir() && !read_only(&folder) {
                    self.write_tags_of(&folder, itself)?;
                }
            }
            return Ok(());
        }
        let folder = self.filename(folder)?;
        let path = PathBuf::from(OsStr::from_bytes(&folder));
        if !path.is_dir() {
            return Err(self.blame(&folder, "E150: Not a directory: %s"));
        }
        self.write_tags_of(&path, itself)
    }
    fn write_tags_of(&mut self, folder: &Path, itself: bool) -> Result<()> {
        let entries = fs::read_dir(folder).map_err(|_| "E150: Not a directory")?;
        let main = Path::new(OsStr::from_bytes(self.value("helpfile")));
        let whole = |path: &Path| fs::canonicalize(path).ok();
        let main = main.parent().and_then(whole);
        let own = main.is_some() && whole(folder) == main;
        let mut files: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        files.sort();
        // The files of each language: name.txt, or name.abx for the language ab.
        let mut languages: BTreeMap<Vec<u8>, Vec<PathBuf>> = BTreeMap::new();
        for file in files {
            let end = file
                .extension()
                .map(|end| end.as_bytes().to_ascii_lowercase());
            let language = match end.as_deref() {
                Some(b"txt") => b"en".to_vec(),
                Some([a, b, b'x']) if a.is_ascii_alphabetic() && b.is_ascii_alphabetic() => {
                    vec![*a, *b]
                }
                _ => continue,
            };
            if file.is_file() {
                languages.entry(language).or_default().push(file);
            }
        }
        languages.entry(b"en".to_vec()).or_default();
        let mut twofold = None;
        for (language, files) in languages {
            let mut lines: Vec<Vec<u8>> = Vec::new();
            for file in &files {
                let own = file.file_name().unwrap_or_default().as_bytes();
                for (name, ..) in names_in(&fs::read(file).unwrap_or_default()) {
                    let mut pattern = Vec::new();
                    for &b in name {
                        if matches!(b, b'\\' | b'/') {
                            pattern.push(b'\\');
                        }
                        pattern.push(b);
                    }
                    lines.push([name, b"\t", own, b"\t/*", &pattern[..], b"*"].concat());
                }
            }
            let ends = match &language[..] {
                b"en" => String::from("tags"),
                other => format!("tags-{}", String::from_utf8_lossy(other)),
            };
            // Measured: the folder of the editor itself gets this name too.
            if itself || own {
                lines.push(format!("help-tags\t{ends}\t1").into_bytes());
            }
            lines.sort();
            let name = |line: &[u8]| line.split(|&b| b == b'\t').next().unwrap_or(b"").to_vec();
            let twice = lines.windows(2).find(|two| name(&two[0]) == name(&two[1]));
            let error = twice.map(|two| {
                let file = two[1].split(|&b| b == b'\t').nth(1).unwrap_or_default();
                let place = folder.join(OsStr::from_bytes(file));
                [
                    b"E154: Duplicate tag \"",
                    &name(&two[0])[..],
                    b"\" in file ",
                    place.as_os_str().as_bytes(),
                ]
                .concat()
            });
            let path = folder.join(&ends);
            let written = file::replace(&path, &file::Way::default(), |file| {
                lines
                    .iter()
                    .try_for_each(|line| file.write_all(&[line, &b"\n"[..]].concat()))
            });
            if written.is_err() {
                let path = path.as_os_str().as_bytes().to_vec();
                return Err(self.blame(&path, "E152: Cannot open %s for writing"));
            }
            if let Some(error) = error {
                twofold.get_or_insert(error);
            }
        }
        // The names are there all the same.
        twofold.map_or(Ok(()), |error| Err(self.blame(&error, "%s")))
    }
}

fn read_only(folder: &Path) -> bool {
    let entry = bu_sys::Entry {
        parent: None,
        name: folder,
    };
    !entry.is_writable()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_between_stars_and_blanks() {
        let text = b"*a* b*c* *d*\t*e-*\n *f g* *h|* **\r\n\t*'i'*\r\n*j**k* *l";
        let found: Vec<_> = names_in(text).collect();
        let known: [(&[u8], usize, usize); 4] =
            [(b"a", 0, 0), (b"d", 0, 9), (b"e-", 0, 13), (b"'i'", 2, 1)];
        assert_eq!(found, known);
    }

    #[test]
    fn nothing_that_is_asked_or_read_is_too_much() {
        let mut state = 7_u32;
        let mut next = |below: usize| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as usize % below
        };
        let letters = b"*?[]^-\\|\"'`a_CTRL-:( \t\r\n\xc3\xa9\0";
        for _ in 0..20_000 {
            let mut some = |most: usize| -> Vec<u8> {
                let length = next(most);
                (0..length).map(|_| letters[next(letters.len())]).collect()
            };
            let (asked, name) = (some(12), some(24));
            rank(&pieces(&subject(&asked)), &name);
            for (name, row, col) in names_in(&name.clone()) {
                assert!(!name.is_empty() && row < 24 && col < 24);
            }
        }
        // Many places for any text do not take long.
        let asked = b"*a".repeat(LONGEST / 2);
        assert_eq!(rank(&pieces(&asked), &b"a".repeat(4000)[..99]), None);
    }
}
