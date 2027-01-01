//! Looking for a word or a definition in a text and in the files that it includes: Vim's
//! reference manual, include-search. Where that says nothing, this is measured.
use super::{
    address::number,
    buffers::Leaving,
    comments::Comments,
    find::folder,
    pattern::{self, Pattern},
    seen, Editor, Input, Result, WRITE,
};
use std::{
    ffi::OsStr,
    fs,
    io::Write,
    ops::Range,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    rc::Rc,
};

const NO_MACRO: &str = "E388: Couldn't find definition";
const NO_WORD: &str = "E389: Couldn't find pattern";
const SAME_LINE: &str = "E387: Match is on current line";
/// How deep files can include each other here.
const DEEPEST: usize = 1000;

/// What happens with the lines that match.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Matches {
    /// Say the first one, or list all.
    Show,
    List,
    /// Go to it, here, in a new window, or in the preview window.
    Go,
    Split,
    Preview,
}

/// What is looked for.
pub struct Wanted<'a> {
    pub text: &'a [u8],
    /// Whether that is a whole word, and whether it is a pattern.
    pub whole: bool,
    pub pattern: bool,
    /// Whether only the lines count that define it.
    pub defined: bool,
    /// Whether matches in comments count too.
    pub all: bool,
    /// Which match, from 1.
    pub which: usize,
    /// The lines of the text here where to look.
    pub rows: (usize, usize),
}

/// A line that matches: the file if it is not the text here, its place, and what it says.
pub struct Match {
    pub file: Option<Vec<u8>>,
    pub place: (usize, usize),
    text: Vec<u8>,
}

/// A line of the text here, or of a file that it includes, for completion.
pub struct Line {
    /// The file, if it is not the text here, and the line's number.
    pub file: Option<Rc<[u8]>>,
    pub row: usize,
    pub text: Vec<u8>,
    /// Where the name is that it defines, if it does.
    pub name: Option<Range<usize>>,
}

/// A file that was read. One that several names lead to is the same.
struct Known {
    id: Option<(u64, u64)>,
    name: Vec<u8>,
    /// Whether a match in it is on the list.
    listed: bool,
}
/// A text whose lines are read now. The one at the bottom is that of the editor.
struct Open {
    known: Option<usize>,
    text: Vec<u8>,
    at: usize,
    row: usize,
}
impl Open {
    fn next(&mut self) -> Option<Vec<u8>> {
        let rest = &self.text[self.at..];
        if rest.is_empty() {
            return None;
        }
        let end = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
        let line = &rest[..end];
        let line = line.strip_suffix(b"\r").unwrap_or(line).to_vec();
        self.at += (end + 1).min(rest.len());
        self.row += 1;
        Some(line)
    }
}

/// What a line that includes a file says of it.
struct Included {
    /// Its name, and how a list shows that.
    name: Vec<u8>,
    shown: Vec<u8>,
}

/// All that is read, from file to file.
struct Walk {
    include: Option<Pattern>,
    /// Whether the pattern says itself which part of the line is the name.
    named: bool,
    last: usize,
    open: Vec<Open>,
    known: Vec<Known>,
    /// The first error in includeexpr.
    wrong: Option<&'static str>,
}
/// What comes next.
enum Step {
    Line(Vec<u8>),
    /// A file starts, or one is not there, or it was read already.
    Starts,
    Lacks(Included),
    Again(usize, Included),
}

fn is_part(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || *b == b'_' || *b >= 192
}

impl Walk {
    fn included(&self, line: &[u8], row: usize) -> Result<Option<Included>> {
        let Some(include) = &self.include else {
            return Ok(None);
        };
        let Some(found) = include.find_in(line, row)? else {
            return Ok(None);
        };
        if self.named {
            let name = line[found].to_vec();
            let shown = name.clone();
            return Ok(Some(Included { name, shown }));
        }
        let rest = &line[found.end..];
        let from = rest.iter().take_while(|b| !super::in_name(b)).count();
        let count = rest[from..]
            .iter()
            .take_while(|b| super::in_name(b))
            .count();
        let to = from + count;
        let name = rest[from..to].to_vec();
        let shown = match count {
            0 => rest.to_vec(),
            _ => {
                let quote = |b: Option<&u8>| b.is_some_and(|b| b"\"<>".contains(b));
                let start = from - usize::from(from > 0 && quote(rest.get(from - 1)));
                rest[start..to + usize::from(quote(rest.get(to)))].to_vec()
            }
        };
        Ok(Some(Included { name, shown }))
    }
    /// How deep the file is whose lines are read, where the text of the editor is at 0.
    fn depth(&self) -> usize {
        self.open.len() - 1
    }
    fn file(&self) -> Option<usize> {
        self.open.last()?.known
    }
}

impl Editor {
    fn walk(&mut self, rows: (usize, usize)) -> Result<Walk> {
        let value = self.value("include").to_vec();
        let include = match value.is_empty() {
            true => None,
            false => Some(self.compile_with(&value, None, true)?),
        };
        Ok(Walk {
            include,
            named: value.windows(3).any(|part| part == br"\zs"),
            last: rows.1,
            open: vec![Open {
                known: None,
                text: Vec::new(),
                at: 0,
                row: rows.0.max(1) - 1,
            }],
            known: Vec::new(),
            wrong: None,
        })
    }
    /// The next line, or a file that one includes.
    fn walk_on(&mut self, walk: &mut Walk) -> Result<Option<Step>> {
        loop {
            if crate::interrupted() {
                return Err("Interrupted");
            }
            let base = walk.depth() == 0;
            let last = walk.last.min(self.buffer.len());
            let Some(open) = walk.open.last_mut() else {
                return Ok(None);
            };
            let line = match base {
                true if open.row >= last => return Ok(None),
                true => {
                    open.row += 1;
                    self.buffer.line(open.row).map(<[u8]>::to_vec)
                }
                false => open.next(),
            };
            let Some(line) = line else {
                if base {
                    return Ok(None);
                }
                walk.open.pop();
                continue;
            };
            let row = open.row;
            let Some(included) = walk.included(&line, row)? else {
                return Ok(Some(Step::Line(line)));
            };
            return self.open_included(walk, included).map(Some);
        }
    }
    fn open_included(&mut self, walk: &mut Walk, included: Included) -> Result<Step> {
        let from = match walk.file() {
            Some(file) => walk.known[file].name.clone(),
            None => self.name.clone(),
        };
        let mut name = included.name.clone();
        if !name.is_empty() {
            match self.include_asked(&name, true) {
                Ok(Some(other)) => name = other,
                Ok(None) => {}
                // Measured: an error is said at the end, and the name counts as it stands.
                Err(error) => {
                    walk.wrong.get_or_insert(error);
                }
            }
        }
        let Some(path) = self.path_from(&name, &from) else {
            return Ok(Step::Lacks(included));
        };
        let about = fs::metadata(OsStr::from_bytes(&path)).ok();
        let id = about.as_ref().map(|about| (about.dev(), about.ino()));
        let same = |known: &Known| match id {
            Some(_) => known.id == id,
            None => known.name == path,
        };
        if let Some(at) = walk.known.iter().position(same) {
            return Ok(Step::Again(at, included));
        }
        // Only the text of a file is read, so that nothing waits for a pipe or a terminal.
        let text = match about {
            Some(about) if about.is_file() && walk.open.len() < DEEPEST => {
                fs::read(OsStr::from_bytes(&path)).unwrap_or_default()
            }
            _ => Vec::new(),
        };
        walk.known.push(Known {
            id,
            name: path,
            listed: false,
        });
        walk.open.push(Open {
            known: Some(walk.known.len() - 1),
            text,
            at: 0,
            row: 0,
        });
        Ok(Step::Starts)
    }
    /// Where the option path leads from a file with a name.
    fn path_from(&self, name: &[u8], from: &[u8]) -> Option<Vec<u8>> {
        if name.is_empty() {
            return None;
        }
        let exists = |name: &[u8]| fs::metadata(OsStr::from_bytes(name)).is_ok();
        if name.starts_with(b"/") {
            return Some(name.to_vec()).filter(|name| exists(name));
        }
        let near = name.starts_with(b"./") || name.starts_with(b"../");
        let mut folders = self.path_folders(from);
        folders.retain(|start| !near || start.is_empty() || start == folder(from));
        let mut paths = folders.into_iter().map(|start| [&start, name].concat());
        paths.find(|path| exists(path))
    }

    /// Whether a match is in a comment. Measured: that is only so if the option comments or
    /// something on the line itself says that.
    fn in_comment(line: &[u8], at: usize, comments: &Comments) -> bool {
        let text = line.trim_ascii_start();
        let of_c = text.starts_with(b"/*") || text.starts_with(b"*/");
        if !of_c && comments.leader(line, false).is_some() {
            let hash = text.strip_prefix(b"#").map(<[u8]>::trim_ascii_start);
            if !hash.is_some_and(|rest| rest.starts_with(b"define")) {
                return true;
            }
        }
        let (mut from, before) = (0, &line[..at.min(line.len())]);
        while from < before.len() {
            match &before[from..] {
                [b'/', b'/', ..] => return true,
                [b'/', b'*', rest @ ..] => match rest.windows(2).position(|two| two == b"*/") {
                    Some(end) => from += end + 4,
                    None => return true,
                },
                _ => from += 1,
            }
        }
        false
    }

    /// Look for something. With a list to fill, all matches go there, and none comes back.
    fn seek(&mut self, wanted: &Wanted<'_>, list: Option<&mut Vec<u8>>) -> Result<Option<Match>> {
        let pattern = match (wanted.defined, wanted.pattern) {
            (true, _) if self.value("define").is_empty() => return Ok(None),
            (true, _) => self.compile_with(&self.value("define").to_vec(), None, true)?,
            (_, false) => {
                self.compile_with(&[br"\V\<", wanted.text, br"\>"].concat(), None, true)?
            }
            (_, true) if wanted.whole => {
                self.compile(&[br"\<", wanted.text, br"\>"].concat(), None)?
            }
            _ => self.compile(wanted.text, None)?,
        };
        let comments = self.comments();
        let mut walk = self.walk(wanted.rows)?;
        let mut left = wanted.which.max(1);
        let mut list = list;
        // The file whose name was listed last.
        let mut titled: Option<Option<usize>> = None;
        let mut count = 0;
        loop {
            let Some(step) = self.walk_on(&mut walk)? else {
                break;
            };
            let line = match step {
                Step::Line(line) => line,
                Step::Again(at, _) => {
                    if let Some(list) = list.as_mut().filter(|_| walk.known[at].listed) {
                        list.extend_from_slice(&seen(&walk.known[at].name));
                        list.extend_from_slice(b" (includes previously listed match)\n");
                        titled = None;
                    }
                    continue;
                }
                _ => continue,
            };
            let row = walk.open.last().map_or(0, |open| open.row);
            let Some(found) = pattern.find_in(&line, row)? else {
                continue;
            };
            let mut col = found.start;
            if wanted.defined {
                let rest = &line[found.end..];
                col = found.end + rest.iter().take_while(|b| !is_part(b)).count();
                let rest = &line[col..];
                let length = wanted.text.len();
                let same = rest
                    .get(..length)
                    .is_some_and(|start| match self.ignore_case {
                        true => start.eq_ignore_ascii_case(wanted.text),
                        false => start == wanted.text,
                    });
                if !same || rest.is_empty() || wanted.whole && rest.get(length).is_some_and(is_part)
                {
                    continue;
                }
            } else if !wanted.all && Self::in_comment(&line, col, &comments) {
                continue;
            }
            let file = walk.file();
            let mut lines = vec![line];
            let goes_on = wanted.defined && (list.is_some() || left == 1);
            while goes_on && lines.last().is_some_and(|line| line.ends_with(b"\\")) {
                let base = walk.depth() == 0;
                let last = walk.last.min(self.buffer.len());
                let Some(open) = walk.open.last_mut() else {
                    break;
                };
                let next = match base {
                    true if open.row >= last => None,
                    true => {
                        open.row += 1;
                        self.buffer.line(open.row).map(<[u8]>::to_vec)
                    }
                    false => open.next(),
                };
                match next {
                    Some(line) => lines.push(line),
                    None => break,
                }
            }
            if let Some(list) = list.as_mut() {
                for open in &walk.open {
                    if let Some(known) = open.known {
                        walk.known[known].listed = true;
                    }
                }
                if titled != Some(file) {
                    let name = file.map_or(&self.name, |file| &walk.known[file].name);
                    list.extend_from_slice(&seen(name));
                    list.push(b'\n');
                    titled = Some(file);
                }
                count += 1;
                for (at, line) in lines.iter().enumerate() {
                    list.extend(format!("{count:3}: {:4} ", row + at).bytes());
                    list.extend_from_slice(&self.with_stops(line));
                    list.push(b'\n');
                }
                continue;
            }
            left -= 1;
            if left == 0 {
                let shown: Vec<_> = lines.iter().map(|line| self.with_stops(line)).collect();
                return Ok(Some(Match {
                    file: file.map(|file| walk.known[file].name.clone()),
                    place: (row, col),
                    text: shown.join(&b'\n'),
                }));
            }
        }
        walk.wrong.map_or(Ok(None), Err)
    }
    /// The lines of the text here and of the files that it includes, in the order that they
    /// are read: Vim's reference manual, compl-keyword. With `defined` only those that define
    /// a name, and the ones after them.
    pub fn lines_included(&mut self, defined: bool) -> Result<Vec<Line>> {
        let define = self.value("define").to_vec();
        if defined && define.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = match defined {
            true => Some(self.compile_with(&define, None, true)?),
            false => None,
        };
        let mut walk = self.walk((1, self.buffer.len()))?;
        let mut lines = Vec::new();
        let mut names: Vec<Rc<[u8]>> = Vec::new();
        while let Some(step) = self.walk_on(&mut walk)? {
            let Step::Line(text) = step else {
                continue;
            };
            let file = walk.file().map(|at| {
                let more = walk.known[names.len()..].iter();
                names.extend(more.map(|known| Rc::from(&known.name[..])));
                names[at].clone()
            });
            let row = walk.open.last().map_or(0, |open| open.row);
            let mut name = None;
            if let Some(pattern) = &pattern {
                if let Some(found) = pattern.find_in(&text, row)? {
                    let rest = &text[found.end..];
                    let from = found.end + rest.iter().take_while(|b| !is_part(b)).count();
                    let rest = &text[from..];
                    let to = from + rest.iter().take_while(|b| is_part(b)).count();
                    name = (from < to).then_some(from..to);
                }
            }
            lines.push(Line {
                file,
                row,
                text,
                name,
            });
        }
        Ok(lines)
    }
    /// A line as a list shows it: a tab goes to every eighth column.
    fn with_stops(&self, line: &[u8]) -> Vec<u8> {
        let mut shown = Vec::new();
        let mut col = 0;
        for part in line.split_inclusive(|&b| b == b'\t') {
            let (text, tab) = match part.strip_suffix(b"\t") {
                Some(text) => (text, true),
                None => (part, false),
            };
            let text = seen(text);
            col += bu_screen::columns(&text);
            shown.extend_from_slice(&text);
            if tab {
                let gap = 8 - col % 8;
                shown.resize(shown.len() + gap, b' ');
                col += gap;
            }
        }
        shown
    }

    /// Look for something, and do with the matches what a command is for. Returns the place in
    /// the text here that it leads to, where only a key can go.
    pub fn seek_included(
        &mut self,
        what: Matches,
        wanted: &Wanted<'_>,
        force: bool,
        out: &mut dyn Write,
    ) -> Result<Option<(usize, usize)>> {
        let none = match wanted.defined {
            true => NO_MACRO,
            false => NO_WORD,
        };
        if wanted.text.is_empty() {
            return Err(none);
        }
        if what == Matches::List {
            let mut list = Vec::new();
            let result = self.seek(wanted, Some(&mut list));
            if !list.is_empty() {
                self.table = true;
                out.write_all(&list).map_err(|_| WRITE)?;
            }
            return match result {
                Ok(_) if list.is_empty() => Err(none),
                result => result.map(|_| None),
            };
        }
        let found = self.seek(wanted, None)?.ok_or(none)?;
        let here = self.buffer.dot.max(1);
        if found.file.is_none() && found.place.0 == here && what != Matches::Preview {
            return Err(SAME_LINE);
        }
        match what {
            Matches::Show if found.text.contains(&b'\n') => {
                self.table = true;
                out.write_all(&[&found.text[..], b"\n"].concat())
                    .map_err(|_| WRITE)?;
            }
            Matches::Show => self.note = String::from_utf8_lossy(&found.text).into_owned(),
            Matches::Go if found.file.is_none() => return Ok(Some(found.place)),
            Matches::Go => self.open_match(&found, force, out)?,
            Matches::Split => {
                let from = self.number;
                self.make_window(false, None, b"", out)?;
                let made = self.window_id;
                let result = self.open_match(&found, force, out);
                let mut nothing = std::io::empty();
                let mut input = Input::typed(&mut nothing);
                self.settle_window(from, made, result, None, &mut input, out)?;
            }
            Matches::Preview => {
                let found = Match {
                    file: found.file.or_else(|| Some(self.name.clone())),
                    ..found
                };
                let here = self.number;
                self.in_preview(out, |editor, out| {
                    let own = found.file.as_deref() == editor.name_of(here);
                    if own && editor.number != here {
                        let how = Leaving {
                            force,
                            write: true,
                            ..Leaving::default()
                        };
                        editor.go_to_buffer(here, how, out)?;
                        editor.arrive_at(found.place);
                        return Ok(());
                    }
                    editor.open_match(&found, force, out)
                })?;
            }
            Matches::List => {}
        }
        Ok(None)
    }
    fn open_match(&mut self, found: &Match, force: bool, out: &mut dyn Write) -> Result<()> {
        if let Some(file) = found.file.as_ref().filter(|file| !self.is_here(file)) {
            let how = Leaving {
                force,
                write: true,
                ..Leaving::default()
            };
            self.visit(file, how, out)?;
            self.went = None;
        }
        self.arrive_at(found.place);
        self.jumped = true;
        Ok(())
    }

    /// :isearch and its relatives, whose arguments are a number and a word, or a pattern.
    pub(crate) fn search_included(
        &mut self,
        (what, defined): (Matches, bool),
        bang: bool,
        range: Option<(usize, usize)>,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut rest = args;
        let which = match what {
            Matches::List => None,
            _ => number(&mut rest)?,
        };
        rest = rest.trim_ascii_start();
        let mut whole = true;
        if let Some(text) = rest.strip_prefix(b"/") {
            whole = false;
            let end = pattern::end(text, b'/', self.flag("magic"));
            rest = &text[..end];
            let after = text.get(end + 1..).unwrap_or_default().trim_ascii();
            if !after.is_empty() {
                return Err(self.blame(after, "Trailing characters"));
            }
        }
        let wanted = Wanted {
            text: rest,
            whole,
            pattern: true,
            defined,
            all: bang,
            which: which.unwrap_or(1).max(1),
            rows: range.unwrap_or((1, usize::MAX)),
        };
        if let Some(place) = self.seek_included(what, &wanted, bang, out)? {
            self.arrive_at(place);
            self.jumped = true;
        }
        Ok(())
    }

    /// :checkpath: the files that are included and not there, or all of them.
    pub(crate) fn check_path(&mut self, all: bool, out: &mut dyn Write) -> Result<()> {
        let mut walk = self.walk((1, usize::MAX))?;
        let title = match all {
            true => "--- Included files in path ---\n",
            false => "--- Included files not found in path ---\n",
        };
        let mut list = Vec::new();
        // The files whose names were listed with an arrow, for those in them.
        let mut arrows = 0;
        while let Some(step) = self.walk_on(&mut walk)? {
            let starts = matches!(step, Step::Starts);
            // A file that starts is one deeper than the line that includes it.
            let depth = walk.depth() - usize::from(starts);
            arrows = arrows.min(depth);
            let said = match &step {
                Step::Line(_) => continue,
                Step::Starts | Step::Again(..) if !all => continue,
                Step::Starts => {
                    let file = walk.file().map(|file| walk.known[file].name.clone());
                    seen(&file.unwrap_or_default()).into_owned()
                }
                Step::Lacks(one) => {
                    let end: &[u8] = if all { b"  NOT FOUND" } else { b"" };
                    [&seen(&one.shown), end].concat()
                }
                Step::Again(_, one) => [&seen(&one.shown), &b"  (Already listed)"[..]].concat(),
            };
            if list.is_empty() {
                list.extend_from_slice(title.as_bytes());
            }
            for at in arrows..depth {
                if let Some(file) = walk.open[at + 1].known {
                    list.resize(list.len() + 2 * at, b' ');
                    list.extend_from_slice(&seen(&walk.known[file].name));
                    list.extend_from_slice(b" -->\n");
                }
            }
            arrows = depth;
            list.resize(list.len() + 2 * depth, b' ');
            list.extend_from_slice(&said);
            list.push(b'\n');
        }
        if list.is_empty() {
            list = match all {
                true => b"No included files\n".to_vec(),
                false => b"All included files were found\n".to_vec(),
            };
        }
        self.table = true;
        out.write_all(&list).map_err(|_| WRITE)
    }
}
