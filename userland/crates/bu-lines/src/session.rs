//! What stays from one session to the next: histories, registers, marks, and patterns. The
//! file is the one of Vim, whose reference manual, viminfo, says what it has, so that what it
//! knows is there. Measured on what Vim 9.1 writes; the lines that start with | say the same
//! again with times, and are left out.
use super::{
    buffer::Text, files::expanded, recovery::key, status::ILLEGAL, substitute::Substitution,
    Editor, RegisterShape,
};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::{self, OpenOptions, Permissions},
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    rc::Rc,
};

/// A key and a place in some file.
type Mark = (u8, usize, usize);
/// A named file and a place in it.
type Place = (Vec<u8>, usize, usize);
type Register = (Rc<Vec<Text>>, RegisterShape);

/// The places that a file keeps, besides those that have a letter.
const PLACES: &[u8] = b"\"^.";
/// How many jumps the list has.
const JUMPS: usize = 100;
/// A line that is longer goes on in the next one, which Vim says with its length.
const LONG: usize = 500;

/// How a search goes from its match: whole lines or characters, from its end or not, and how
/// many.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Way {
    pub lines: bool,
    pub end: bool,
    pub count: isize,
}

/// What the file has.
#[derive(Clone, Default)]
struct Memory {
    /// Lines of colons and searches, the newest first.
    lines: [Vec<Vec<u8>>; 2],
    search: Option<(Vec<u8>, Way)>,
    substitute: Option<Vec<u8>>,
    /// The pattern of the last substitution was the last one of all.
    substituted: bool,
    replacement: Option<Vec<u8>>,
    dark: bool,
    registers: BTreeMap<u8, Register>,
    /// The register that is meant without a name, and the one that ran last.
    unnamed: Option<u8>,
    ran: Option<u8>,
    marks: BTreeMap<u8, Place>,
    /// The newest first.
    jumps: Vec<Place>,
    files: Vec<(Vec<u8>, Vec<Mark>)>,
    /// Lines for what only Vim has: variables, and the histories of expressions and of input.
    others: Vec<Vec<u8>>,
}

/// The parts of the option viminfo.
struct Wanted {
    files: usize,
    marks: bool,
    lines: Option<usize>,
    size: Option<usize>,
    commands: Option<usize>,
    searches: Option<usize>,
    dark: bool,
    /// Files in these folders keep no marks.
    without: Vec<Vec<u8>>,
    name: Option<Vec<u8>>,
}

/// The state of the session that comes from the file, or goes there.
#[derive(Default)]
pub struct Session {
    /// The lines of colons, and those of searches, the newest first.
    pub lines: [Vec<Vec<u8>>; 2],
    pub way: Way,
    /// The matches of the last search do not show.
    pub dark: bool,
    /// What the file had, and where it is.
    start: Memory,
    path: Option<PathBuf>,
    /// The files that its marks and jumps are in.
    pub(crate) files: Vec<Vec<u8>>,
    /// The marks of uppercase letters and digits that are no longer there.
    forgotten: Vec<u8>,
}

/// Check a value of the option viminfo.
pub(crate) fn check(value: &[u8]) -> Result<(), (&'static str, u8)> {
    wanted(value).map(drop)
}

pub(crate) const NO_NUMBER: &str = "Missing number";
pub(crate) const NO_FILES: &str = "Must specify a ' value";

fn wanted(value: &[u8]) -> Result<Wanted, (&'static str, u8)> {
    let mut wanted = Wanted {
        files: 0,
        marks: true,
        lines: None,
        size: None,
        commands: None,
        searches: None,
        dark: false,
        without: Vec::new(),
        name: None,
    };
    let mut counted = false;
    let mut rest = value;
    while let Some((&kind, tail)) = rest.split_first() {
        // The name of the file is all that follows.
        if kind == b'n' {
            wanted.name = Some(tail.to_vec());
            break;
        }
        let end = tail.iter().position(|&b| b == b',').unwrap_or(tail.len());
        let (part, after) = tail.split_at(end);
        rest = after.strip_prefix(b",").unwrap_or(after);
        if kind == b'r' {
            wanted.without.push(expanded(part));
            continue;
        }
        let number = || {
            let number = std::str::from_utf8(part).ok();
            number.and_then(|n| n.parse().ok()).ok_or((NO_NUMBER, kind))
        };
        match kind {
            b'\'' => (wanted.files, counted) = (number()?, true),
            b'<' | b'"' => wanted.lines = Some(number()?),
            b's' => wanted.size = Some(number()?.saturating_mul(1024)),
            b':' => wanted.commands = Some(number()?),
            b'/' => wanted.searches = Some(number()?),
            b'f' => wanted.marks = number()? != 0,
            // The lines of input that nothing here asks for.
            b'@' => drop(number()?),
            b'h' if part.is_empty() => wanted.dark = true,
            // The file is in UTF-8, and so is the text.
            b'c' if part.is_empty() => {}
            b',' => rest = tail,
            _ => return Err((ILLEGAL, kind)),
        }
    }
    if !counted && !value.is_empty() {
        return Err((NO_FILES, 0));
    }
    Ok(wanted)
}

fn unescaped(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.iter();
    while let Some(&b) = rest.next() {
        out.push(match b {
            22 => match rest.next() {
                Some(b'n') => b'\n',
                Some(22) | None => 22,
                Some(&other) => other,
            },
            _ => b,
        });
    }
    out
}

/// Write a text as a line that starts in a certain way.
fn put(out: &mut Vec<u8>, start: &[u8], text: &[u8]) {
    let mut line = Vec::with_capacity(text.len());
    for &b in text {
        match b {
            b'\n' => line.extend(b"\x16n"),
            22 => line.extend(b"\x16\x16"),
            _ => line.push(b),
        }
    }
    out.extend_from_slice(start);
    if line.len() > LONG {
        out.extend(format!("\x16{}\n<", line.len() + 3).bytes());
    }
    out.extend(line);
    out.push(b'\n');
}

/// A name from the file, and a place before it in the same line.
fn place(text: &[u8]) -> Option<Place> {
    let mut rest = text;
    let mut number = || {
        rest = rest.trim_ascii_start();
        let count = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let number = std::str::from_utf8(&rest[..count]).ok()?.parse().ok()?;
        rest = &rest[count..];
        Some(number)
    };
    let (row, col): (usize, usize) = (number()?, number()?);
    Some((whole_name(rest.trim_ascii_start()), row.max(1), col))
}

fn whole_name(name: &[u8]) -> Vec<u8> {
    let name = unescaped(name);
    match name.starts_with(b"~/") {
        true => expanded(&name),
        false => name,
    }
}
fn short_name(name: &[u8]) -> Vec<u8> {
    let home = std::env::var_os("HOME").filter(|home| home.len() > 1);
    let inside = home.and_then(|home| {
        let rest = name.strip_prefix(home.as_bytes())?;
        rest.starts_with(b"/").then(|| [b"~", rest].concat())
    });
    inside.unwrap_or_else(|| name.to_vec())
}

impl Memory {
    fn read(data: &[u8]) -> Self {
        let mut memory = Self::default();
        let mut lines = data.split(|&b| b == b'\n').peekable();
        let mut register = None;
        while let Some(line) = lines.next() {
            let Some((&kind, rest)) = line.split_first() else {
                continue;
            };
            // The rest of a long line is in the next one.
            let long = rest.iter().rposition(|&b| b == 22).filter(|&at| {
                let digits = &rest[at + 1..];
                !digits.is_empty() && digits.iter().all(u8::is_ascii_digit)
            });
            let next = lines.next_if(|line| long.is_some() && line.starts_with(b"<"));
            let mut whole = rest;
            let joined;
            if let Some((at, next)) = long.zip(next) {
                joined = [&rest[..at], &next[1..]].concat();
                whole = &joined;
            }
            if kind != b'\t' {
                register = None;
            }
            match kind {
                b':' => memory.lines[0].push(unescaped(whole)),
                // Before a pattern comes the sign that ended it.
                b'?' | b'/' if !whole.is_empty() => memory.lines[1].push(unescaped(&whole[1..])),
                b'~' if whole == b"h" => memory.dark = true,
                b'~' if whole == b"H" => {}
                b'~' | b' ' => memory.pattern(whole),
                b'$' => memory.replacement = Some(unescaped(whole)),
                b'"' => {
                    let mut parts = whole.split(|&b| b == b'\t');
                    let name = parts.next().unwrap_or_default();
                    let (first, name) = match name.strip_prefix(b"\"") {
                        Some(name) => (true, name),
                        None => (false, name),
                    };
                    let Some(&key) = name.first() else { continue };
                    let shape = match parts.next() {
                        Some(b"CHAR") => RegisterShape::Chars,
                        Some(b"BLOCK") => {
                            let width = std::str::from_utf8(parts.next().unwrap_or_default());
                            let width = width.ok().and_then(|width| width.parse().ok());
                            RegisterShape::Block(width.map_or(0, |width: usize| width + 1))
                        }
                        _ => RegisterShape::Lines,
                    };
                    if first {
                        memory.unnamed = Some(key);
                    }
                    if name[1..].starts_with(b"@") {
                        memory.ran = Some(key);
                    }
                    memory.registers.insert(key, (Rc::new(Vec::new()), shape));
                    register = Some(key);
                }
                b'\t' => match (register, memory.files.last_mut()) {
                    (Some(key), _) => {
                        if let Some((text, _)) = memory.registers.get_mut(&key) {
                            Rc::make_mut(text).push(unescaped(whole).into());
                        }
                    }
                    (None, Some((_, marks))) => {
                        if let Some((&key, rest)) = whole.split_first() {
                            let found = place(rest).filter(|_| key != b'*');
                            marks.extend(found.map(|(_, row, col)| (key, row, col)));
                        }
                    }
                    _ => {}
                },
                b'\'' => {
                    if let Some((&key, rest)) = whole.split_first() {
                        memory.marks.extend(place(rest).map(|place| (key, place)));
                    }
                }
                b'-' if whole.starts_with(b"'") => memory.jumps.extend(place(&whole[1..])),
                b'>' if whole.starts_with(b" ") => {
                    memory.files.push((whole_name(&whole[1..]), Vec::new()));
                }
                b'=' | b'@' | b'!' => {
                    memory.others.push(line.to_vec());
                    memory.others.extend(next.map(<[u8]>::to_vec));
                }
                _ => {}
            }
        }
        memory
    }
    /// A line like MSle0~/pattern: whether magic is on, whether case counts, whether an offset
    /// is of lines and whether it is from the end, its number, and whether this pattern is the
    /// last one.
    fn pattern(&mut self, line: &[u8]) {
        let Some((head, rest)) = line.split_at_checked(4) else {
            return;
        };
        let count = rest
            .iter()
            .take_while(|b| b.is_ascii_digit() || **b == b'-');
        let (count, rest) = rest.split_at(count.count());
        let last = rest.starts_with(b"~");
        let count = std::str::from_utf8(count).ok().and_then(|n| n.parse().ok());
        let way = Way {
            lines: head[2] == b'L',
            end: head[3] == b'E',
            count: count.unwrap_or(0),
        };
        match rest.strip_prefix(b"~").unwrap_or(rest) {
            [b'/', text @ ..] => self.search = Some((unescaped(text), way)),
            [b'&', text @ ..] => {
                self.substitute = Some(unescaped(text));
                self.substituted = last;
            }
            _ => {}
        }
    }
    fn write(&self) -> Vec<u8> {
        let mut out = b"# This viminfo file was generated by vi.\n\
            # You may edit it if you're careful!\n\n\
            # Value of 'encoding' when this file was written\n*encoding=utf-8\n\n\n\
            # hlsearch on (H) or off (h):\n"
            .to_vec();
        out.extend(if self.dark { b"~h\n" } else { b"~H\n" });
        if let Some((text, way)) = &self.search {
            out.extend(b"# Last Search Pattern:\n");
            let lines = if way.lines { 'L' } else { 'l' };
            let end = if way.end { 'E' } else { 'e' };
            let last = if self.substituted { "" } else { "~" };
            let start = format!("~MS{lines}{end}{}{last}/", way.count);
            put(&mut out, start.as_bytes(), text);
        }
        if let Some(text) = &self.substitute {
            out.extend(b"\n# Last Substitute Search Pattern:\n");
            let last = if self.substituted { "~" } else { "" };
            put(&mut out, format!("~MSle0{last}&").as_bytes(), text);
        }
        if let Some(text) = &self.replacement {
            out.extend(b"\n# Last Substitute String:\n");
            put(&mut out, b"$", text);
        }
        out.extend(b"\n# Command Line History (newest to oldest):\n");
        for line in &self.lines[0] {
            put(&mut out, b":", line);
        }
        out.extend(b"\n# Search String History (newest to oldest):\n");
        for line in &self.lines[1] {
            put(&mut out, b"?/", line);
        }
        for line in &self.others {
            out.extend_from_slice(line);
            out.push(b'\n');
        }
        out.extend(b"\n# Registers:\n");
        for (key, (text, shape)) in &self.registers {
            let (shape, width) = match shape {
                RegisterShape::Chars => ("CHAR", 0),
                RegisterShape::Lines => ("LINE", 0),
                RegisterShape::Block(width) => ("BLOCK", width.saturating_sub(1)),
            };
            let first = ["", "\""][usize::from(self.unnamed == Some(*key))];
            let ran = ["", "@"][usize::from(self.ran == Some(*key))];
            let key = char::from(*key);
            out.extend(format!("\"{first}{key}{ran}\t{shape}\t{width}\n").bytes());
            text.iter().for_each(|line| put(&mut out, b"\t", line));
        }
        let add = |out: &mut Vec<u8>, key: &str, (name, row, col): &Place| {
            put(
                out,
                format!("{key}  {row}  {col}  ").as_bytes(),
                &short_name(name),
            );
        };
        out.extend(b"\n# File marks:\n");
        for (key, place) in &self.marks {
            add(&mut out, &format!("'{}", char::from(*key)), place);
        }
        out.extend(b"\n# Jumplist (newest first):\n");
        for place in &self.jumps {
            add(&mut out, "-'", place);
        }
        out.extend(b"\n# History of marks within files (newest to oldest):\n");
        for (name, marks) in &self.files {
            out.push(b'\n');
            put(&mut out, b"> ", &short_name(name));
            for (key, row, col) in marks {
                out.extend(format!("\t{}\t{row}\t{col}\n", char::from(*key)).bytes());
            }
        }
        out
    }
}

/// Add what is not there yet, up to some number.
fn join<T: PartialEq + Clone>(new: &mut Vec<T>, old: &[T], most: usize) {
    for item in old {
        if new.len() < most && !new.contains(item) {
            new.push(item.clone());
        }
    }
    new.truncate(most);
}

/// Put a file for its owner alone in the place of another one, whose owner and mode stay.
fn replace(path: &Path, data: &[u8]) -> std::io::Result<()> {
    // A link stays one.
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let refused = || std::io::Error::from(std::io::ErrorKind::PermissionDenied);
    let old = fs::symlink_metadata(&path).ok();
    if old
        .as_ref()
        .is_some_and(|old| !old.is_file() || old.mode() & 0o200 == 0)
    {
        return Err(refused());
    }
    let own = bu_sys::user_ids().1;
    if old.is_none() && own == 0 {
        // The folder of somebody who became root for a while gets no file of root.
        let folder = path.parent().map(fs::metadata);
        if folder.is_some_and(|folder| folder.is_ok_and(|folder| folder.uid() != 0)) {
            return Err(refused());
        }
    }
    let new = path.with_file_name(format!(".vi-session-{}", std::process::id()));
    let mut options = OpenOptions::new();
    let mut file = options
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&new)?;
    let result = file.write_all(data).and_then(|()| {
        if let Some(old) = old {
            if old.uid() != own {
                fchown(&file, Some(old.uid()), Some(old.gid()))?;
            }
            file.set_permissions(Permissions::from_mode(old.mode() & 0o700))?;
        }
        fs::rename(&new, &path)
    });
    if result.is_err() {
        let _ = fs::remove_file(&new);
    }
    result
}

impl Editor {
    /// Read what the last sessions left, once the startup files have said what is wanted.
    /// The option -i gives the name of the file, which counts more than the options do.
    pub fn recall(&mut self, given: Option<&OsStr>) {
        if let Some(name) = given {
            self.set_text("viminfofile", name.as_bytes().to_vec());
        }
        let value = self.value("viminfo").to_vec();
        // Measured: with -u the option is empty until something sets it.
        let unset = self.compatible && !self.has_text("viminfo");
        let Ok(wanted) = wanted(&value) else { return };
        if value.is_empty() || unset {
            return;
        }
        let name = match self.value("viminfofile") {
            b"NONE" => return,
            b"" => wanted.name.as_deref().unwrap_or(b"~/.viminfo"),
            name => name,
        };
        let path = PathBuf::from(OsStr::from_bytes(&expanded(name)));
        if path.is_relative() && name.starts_with(b"~") {
            // There is no home folder.
            return;
        }
        let path = std::path::absolute(&path).unwrap_or(path);
        let is_file = fs::metadata(&path).is_ok_and(|data| data.is_file());
        let data = is_file.then(|| fs::read(&path).ok()).flatten();
        let memory = Memory::read(&data.unwrap_or_default());
        self.session.path = Some(path);
        self.session.lines = memory.lines.clone();
        self.session.dark = wanted.dark || memory.dark;
        for (key, register) in &memory.registers {
            self.buffer.registers.insert(*key, register.clone());
        }
        let unnamed = memory.unnamed.and_then(|key| memory.registers.get(&key));
        if let Some(register) = unnamed {
            self.buffer.registers.insert(b'"', register.clone());
        }
        self.last_macro = memory.ran.or(self.last_macro);
        let last = match (&memory.search, &memory.substitute) {
            (Some((text, _)), None) => Some(text),
            (Some((text, _)), Some(_)) if !memory.substituted => Some(text),
            (_, substitute) => substitute.as_ref(),
        };
        if let Some(last) = last {
            self.last_pattern = last.clone();
        }
        if let Some((_, way)) = &memory.search {
            self.session.way = *way;
        }
        if let Some((pattern, replacement)) =
            memory.substitute.as_ref().zip(memory.replacement.as_ref())
        {
            let charset = self.options.charset;
            self.last_sub = Some(Substitution::again(pattern, replacement, charset));
        }
        for place in memory.jumps.iter().rev().chain(memory.marks.values()) {
            if !self.session.files.contains(&place.0) {
                self.session.files.push(place.0.clone());
            }
        }
        self.start_jumps(memory.jumps.iter().rev());
        self.session.start = memory;
    }
    /// The marks of a file that another session had open.
    pub(crate) fn known_marks(&self, name: &[u8]) -> Vec<Mark> {
        let files = &self.session.start.files;
        let Some(name) = key(name).ok().filter(|_| !files.is_empty()) else {
            return Vec::new();
        };
        let own = files.iter().find(|file| file.0 == name);
        let far = self.session.start.marks.iter();
        let far = far.filter(|(key, place)| key.is_ascii_uppercase() && place.0 == name);
        let mut marks: Vec<Mark> = far.map(|(key, place)| (*key, place.1, place.2)).collect();
        marks.extend(
            own.into_iter()
                .flat_map(|file| &file.1)
                .filter(|mark| mark.0 != b'+'),
        );
        marks
    }
    /// The file and the place of a mark that another session left in a file that is not here.
    pub(crate) fn known_mark(&self, key: u8) -> Option<&Place> {
        let session = &self.session;
        let mark = session.start.marks.get(&key);
        mark.filter(|_| !session.forgotten.contains(&key))
    }
    pub(crate) fn forget_known_marks(&mut self, which: impl Fn(u8) -> bool) {
        let session = &mut self.session;
        let keys = session.start.marks.keys().copied();
        session.forgotten.extend(keys.filter(|&key| which(key)));
    }
    /// The files that have marks, the newest first: Vim's reference manual, :oldfiles.
    pub(crate) fn old_files(&self) -> impl Iterator<Item = &[u8]> {
        self.session.start.files.iter().map(|file| &file.0[..])
    }
    /// Write what the next session gets. Another one can have written the file since this one
    /// started, so what is new here comes before what is there, and does not take its place.
    pub fn remember(&mut self) {
        let Some(path) = self.session.path.take() else {
            return;
        };
        let value = self.value("viminfo").to_vec();
        let Ok(wanted) = wanted(&value) else { return };
        if value.is_empty() {
            return;
        }
        let data = fs::metadata(&path).is_ok_and(|data| data.is_file());
        let data = data.then(|| fs::read(&path).ok()).flatten();
        let mut now = Memory::read(&data.unwrap_or_default());
        let start = std::mem::take(&mut self.session.start);
        let most = self.num("history");
        let counts =
            [wanted.commands, wanted.searches].map(|count| count.unwrap_or(most).min(most));
        for (kind, most) in counts.into_iter().enumerate() {
            let mut lines = std::mem::take(&mut self.session.lines[kind]);
            let old = &start.lines[kind];
            let new = lines
                .iter()
                .take_while(|line| old.first() != Some(line))
                .count();
            let rest = lines.split_off(new);
            join(&mut lines, &now.lines[kind], most);
            join(&mut lines, &rest, most);
            now.lines[kind] = lines;
        }
        now.dark = self.session.dark;
        // A pattern that this session did not change can be another one by now.
        let sub = self.last_sub.as_ref();
        let sub = sub.map(|sub| (sub.pattern.clone(), sub.replacement.clone()));
        let before = start.substitute.clone().zip(start.replacement.clone());
        let last = self.last_pattern.clone();
        let changed = sub != before;
        if let Some((pattern, replacement)) = sub.filter(|_| changed) {
            now.substituted = pattern == last;
            (now.substitute, now.replacement) = (Some(pattern), Some(replacement));
        }
        let old = match start.substituted {
            true => start.substitute.as_ref(),
            false => start.search.as_ref().map(|search| &search.0),
        };
        if !last.is_empty() && (changed || old != Some(&last)) && !(changed && now.substituted) {
            now.search = Some((last, self.session.way));
            now.substituted = false;
        }
        self.remember_registers(&mut now, &start, &wanted);
        self.remember_places(&mut now, &wanted);
        // Nobody can do anything about a failure here, and the text is saved.
        let _ = replace(&path, &now.write());
    }
    fn remember_registers(&mut self, now: &mut Memory, start: &Memory, wanted: &Wanted) {
        let own = &self.buffer.registers;
        let same = |a: &Register, b: &Register| Rc::ptr_eq(&a.0, &b.0) && a.1 == b.1;
        for key in (b'0'..=b'9').chain(b'a'..=b'z').chain([b'-']) {
            match (own.get(&key), start.registers.get(&key)) {
                (Some(new), Some(old)) if same(new, old) => {}
                (Some(new), _) => drop(now.registers.insert(key, new.clone())),
                (None, Some(_)) => drop(now.registers.remove(&key)),
                (None, None) => {}
            }
        }
        let unnamed = own.get(&b'"').and_then(|unnamed| {
            let found = own
                .iter()
                .find(|(key, own)| **key != b'"' && same(own, unnamed));
            found.map(|(key, _)| *key)
        });
        now.unnamed = unnamed.or(now.unnamed);
        now.ran = self.last_macro.or(now.ran);
        now.registers.retain(|_, (text, _)| {
            // One byte more for the end of each line.
            let size = text.iter().map(|line| line.len() + 1).sum::<usize>();
            !text.is_empty()
                && wanted.lines.is_none_or(|most| text.len() <= most)
                && wanted.size.is_none_or(|most| size <= most)
        });
    }
    fn remember_places(&mut self, now: &mut Memory, wanted: &Wanted) {
        let mut files = self.places_of_files();
        files.retain(|(name, _)| !wanted.without.iter().any(|folder| name.starts_with(folder)));
        for key in b'A'..=b'Z' {
            let own = files.iter().find_map(|(name, marks)| {
                let mark = marks.iter().find(|mark| mark.0 == key)?;
                Some((name.clone(), mark.1, mark.2))
            });
            match own {
                Some(place) => drop(now.marks.insert(key, place)),
                None if self.session.forgotten.contains(&key) => drop(now.marks.remove(&key)),
                // One in a file whose text was not read here stays as it is.
                None => {}
            }
        }
        let here = files.first().and_then(|(name, marks)| {
            let mark = marks.iter().find(|mark| mark.0 == b'"')?;
            Some((name.clone(), mark.1, mark.2))
        });
        if let Some(here) = here {
            let mut places = vec![here];
            let old: Vec<Place> = (b'0'..=b'9')
                .filter_map(|key| now.marks.remove(&key))
                .collect();
            join(&mut places, &old, 10);
            now.marks.extend((b'0'..).zip(places.clone()));
            let mut jumps = vec![places.swap_remove(0)];
            join(&mut jumps, &self.places_of_jumps(), JUMPS);
            join(&mut jumps, &now.jumps, JUMPS);
            now.jumps = jumps;
        }
        if !wanted.marks {
            now.marks.clear();
        }
        for (_, marks) in &mut files {
            marks.retain(|mark| mark.0.is_ascii_lowercase() || PLACES.contains(&mark.0));
        }
        let old = std::mem::take(&mut now.files);
        let known = |name: &[u8]| files.iter().any(|file| file.0 == name);
        let old: Vec<_> = old.into_iter().filter(|file| !known(&file.0)).collect();
        files.extend(old);
        files.truncate(wanted.files);
        now.files = files;
    }
}
