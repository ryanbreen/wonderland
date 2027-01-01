//! Tags: the places where names are defined, from the files that ctags writes, and the way
//! back from them. Vim's reference manual, tagsrch.txt.
mod given;

use super::{
    address::{number, Matcher},
    buffers::Leaving,
    find,
    recovery::same,
    seen,
    value::Value,
    Editor, Pattern, Result, ADDRESS, WRITE,
};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ffi::OsStr,
    fs,
    io::Write,
    os::unix::ffi::OsStrExt,
    path::Path,
    rc::Rc,
};

const EMPTY: &str = "Tag stack empty";
const FIRST: &str = "At the first matching tag";
const NO_PATTERN: &str = "Cannot find tag pattern";
/// What is said when only the case of a tag's pattern was wrong.
const GUESSING: &str = "E435: Couldn't find tag, just guessing!";

/// What a command does with the tags.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tags {
    Go,
    /// List the definitions, and ask which of them to go to.
    Select,
    /// The same if there is more than one.
    Jump,
    Back,
    Next,
    Previous,
    First,
    Last,
    List,
}

impl Tags {
    /// Which definition the commands among them go to.
    pub(crate) fn step(self, which: usize, n: usize, last: usize) -> Result<usize> {
        let to = match self {
            Tags::First => n,
            Tags::Last => last,
            _ if last < 2 => return Err("Only one matching tag"),
            Tags::Next => which + n,
            _ => which.checked_sub(n).filter(|&to| to > 0).ok_or(FIRST)?,
        };
        match to > last {
            true => Err("At the last matching tag"),
            false => Ok(to),
        }
    }
}

/// A place where a name is defined.
#[derive(Clone, Default)]
pub(crate) struct Definition {
    pub(crate) name: Vec<u8>,
    pub(crate) path: Vec<u8>,
    /// A line's number or a pattern.
    address: Vec<u8>,
    /// Only for the file that it is in.
    pub(crate) own: bool,
    pub(crate) kind: Vec<u8>,
    /// What else the file says of it.
    pub(crate) fields: Vec<Vec<u8>>,
    /// Whether it is in the file that is edited, and has the name as it was given.
    pub(crate) here: bool,
    pub(crate) exact: bool,
    /// Whether it is a name of the help.
    help: bool,
}

impl Definition {
    /// From what a line has after the name and the file: Vim's reference manual,
    /// tags-file-format.
    fn new(name: &[u8], path: Vec<u8>, rest: &[u8]) -> Self {
        let start = match rest.split_first() {
            Some((mark @ (b'/' | b'?'), rest)) => 1 + super::pattern::end(rest, *mark, false),
            _ => 0,
        };
        let more = rest[start..].windows(2).position(|two| two == b";\"");
        let (address, more) = rest.split_at(more.map_or(rest.len(), |at| start + at));
        let mut one = Self {
            name: name.to_vec(),
            path,
            address: address.to_vec(),
            ..Self::default()
        };
        let fields = more.strip_prefix(b";\"").unwrap_or_default();
        for field in fields
            .split(|&b| b == b'\t')
            .filter(|field| !field.is_empty())
        {
            match field.strip_prefix(b"kind:") {
                Some(kind) => one.kind = kind.to_vec(),
                None if !field.contains(&b':') => one.kind = field.to_vec(),
                None if field.starts_with(b"file:") => one.own = true,
                None => one.fields.push(field.to_vec()),
            }
        }
        one
    }

    /// A name of the help.
    pub(crate) fn of_help(name: &[u8], path: Vec<u8>) -> Self {
        Self {
            name: name.to_vec(),
            path,
            address: [b"/*", name, b"*"].concat(),
            exact: true,
            help: true,
            ..Self::default()
        }
    }

    /// The whole line that its pattern is for. Measured: backslashes in it stay.
    fn line(&self) -> Option<Vec<u8>> {
        let line = self.address.strip_prefix(b"/^")?;
        let line = line.strip_suffix(b"/").unwrap_or(line);
        let line = line.strip_suffix(b"$").unwrap_or(line);
        (!line.is_empty()).then(|| line.to_vec())
    }

    /// Its line, or a pattern for that, as a list of places has them.
    pub(crate) fn place(&self) -> (Option<usize>, Vec<u8>) {
        let address = &self.address[..];
        if let Ok(Some(row)) = number(&mut &address[..]) {
            return (Some(row), Vec::new());
        }
        let mut text = address.get(1..).unwrap_or_default();
        text = text
            .strip_suffix(address.get(..1).unwrap_or_default())
            .unwrap_or(text);
        let (from, to) = (text.strip_prefix(b"^"), text.ends_with(b"$"));
        let start = if from.is_some() { "^\\V" } else { "\\V" };
        text = from.unwrap_or(text);
        text = text.strip_suffix(b"$").unwrap_or(text);
        let end = if to { "\\$" } else { "" };
        (None, [start.as_bytes(), text, end.as_bytes()].concat())
    }
    /// What taglist() says of it.
    pub(crate) fn described(&self) -> Value {
        let text = |text: &[u8]| Value::Text(text.to_vec());
        let mut items = std::collections::BTreeMap::new();
        for field in &self.fields {
            let at = field.iter().position(|&b| b == b':').unwrap_or(field.len());
            let value = field.get(at + 1..).unwrap_or_default();
            items.insert(field[..at].to_vec(), text(value));
        }
        for (name, value) in [
            ("name", text(&self.name)),
            ("filename", text(&self.path)),
            ("cmd", text(&self.address)),
            ("kind", text(&self.kind)),
            ("static", Value::Number(self.own.into())),
        ] {
            items.insert(name.as_bytes().to_vec(), value);
        }
        items.into()
    }
    /// The text of its line as the pattern has it, or its address.
    pub(crate) fn shown(&self) -> Vec<u8> {
        let mut text = &self.address[..];
        let mark = text.first().filter(|b| b"/?".contains(b));
        if mark.is_some() {
            text = &text[1..];
            text = text.strip_prefix(b"^").unwrap_or(text);
            text = text
                .strip_suffix(b"/")
                .or(text.strip_suffix(b"?"))
                .unwrap_or(text);
            text = text.strip_suffix(b"$").unwrap_or(text);
        }
        let text = text.trim_ascii_start();
        let mut shown = Vec::new();
        for (at, &b) in text.iter().enumerate() {
            let next = text.get(at + 1);
            match b {
                b'\\' if matches!(next, Some(b'\\' | b'/')) && shown.last() != Some(&b'\\') => {}
                b'\t' => shown.push(b' '),
                _ => shown.push(b),
            }
        }
        shown
    }
}

/// The names of tags that a command means.
struct Wanted<'a> {
    name: Option<&'a [u8]>,
    any_case: bool,
    /// As its case is, and for any case.
    pattern: Option<[Pattern; 2]>,
    /// How many bytes of a name count.
    limit: usize,
}

/// A part of the rank of a tag that has the name but for its case.
const ANY_CASE: u8 = 1;

impl Wanted<'_> {
    /// How well a name fits, where 0 is best. None if it does not.
    fn rank(&self, key: &[u8]) -> Option<u8> {
        let part = |name: &[u8]| name[..name.len().min(self.limit)].to_vec();
        if let Some(name) = self.name {
            let same = match key.len() == name.len() || self.limit < usize::MAX {
                true => (part(key), part(name)),
                false => (Vec::new(), vec![0]),
            };
            if same.0 == same.1 {
                return Some(0);
            }
            if self.any_case && same.0.eq_ignore_ascii_case(&same.1) {
                return Some(ANY_CASE);
            }
        }
        let [exact, any] = self.pattern.as_ref()?;
        let fits = |pattern: &Pattern| matches!(pattern.find_in(key, 1), Ok(Some(_)));
        match () {
            () if fits(exact) => Some(2),
            () => fits(any).then_some(2 | ANY_CASE),
        }
    }
}

/// A tag that was gone to, and the place that this was from.
#[derive(Clone)]
struct Visit {
    name: Vec<u8>,
    /// Its definitions, and which of them, from 1 on.
    all: Rc<[Definition]>,
    which: usize,
    file: usize,
    row: usize,
    line: Option<u64>,
    col: usize,
    /// The file that the tag was in, and what a script keeps with it.
    shows: usize,
    data: Option<Value>,
}

/// The tags that were gone to in a window, and how many of them the way back has yet to undo.
#[derive(Clone, Default)]
pub struct TagStack {
    visits: Vec<Visit>,
    at: usize,
}

impl Editor {
    pub(crate) fn tags(
        &mut self,
        what: Tags,
        args: &[u8],
        count: Option<usize>,
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        // Measured: a number after a name counts too.
        let (mut name, mut count) = (args, count);
        if what != Tags::Go {
            count = number(&mut &args[..])?.or(count);
        } else if let Some(at) = args.iter().rposition(|&b| b == b' ') {
            if let Ok(Some(after)) = number(&mut &args[at + 1..]) {
                (name, count) = (args[..at].trim_ascii_end(), Some(after));
            }
        }
        let n = count.unwrap_or(1).max(1);
        if what != Tags::List && !force && self.flag("winfixbuf") {
            return Err(crate::buffers::FIXED);
        }
        let place = self.tag_stack.at;
        match what {
            Tags::List | Tags::Select | Tags::Jump => return self.list_tags(out),
            Tags::Go if !name.is_empty() => return self.go_to_tag(name, n, force, out),
            _ if self.tag_stack.visits.is_empty() => return Err(EMPTY),
            Tags::Go | Tags::Back => {}
            _ => {
                // Measured: after the way back these start from the tag that comes next.
                let at = place.saturating_sub(1);
                let (all, which) = self.visited(at)?;
                let last = all.len();
                let to = what.step(which, n, last)?;
                self.open_tag(&all[to - 1], force, out)?;
                self.tag_stack.visits[at].which = to;
                if self.note.is_empty() {
                    self.note = format!("tag {to} of {last}");
                }
                return Ok(());
            }
        }
        if what == Tags::Go {
            // Forward again, through the tags that the way back came past.
            let to = place.saturating_add(n);
            if to > self.tag_stack.visits.len() {
                return Err("At top of tag stack");
            }
            let (all, which) = self.visited(to - 1)?;
            self.open_tag(&all[which - 1], force, out)?;
            self.tag_stack.at = to;
            return Ok(());
        }
        let to = place.checked_sub(n).ok_or("At bottom of tag stack")?;
        let visit = &self.tag_stack.visits[to];
        let (file, row, line, col) = (visit.file, visit.row, visit.line, visit.col);
        if file != self.number {
            let how = Leaving {
                force,
                write: true,
                ..Default::default()
            };
            self.go_to_buffer(file, how, out)?;
        }
        let here = line.and_then(|line| self.buffer.position(line));
        self.arrive_at((here.unwrap_or(row.min(self.buffer.len())), col));
        self.jumped = true;
        self.tag_stack.at = to;
        Ok(())
    }

    /// Go to a definition of a name, and remember where from.
    pub fn go_to_tag(
        &mut self,
        name: &[u8],
        which: usize,
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let (_, all, ..) = self.definitions_of(name)?;
        let which = which.clamp(1, all.len());
        self.go_to_definition(name, all, None, which, force, out)
    }

    /// The definitions of a name, or of the last tag that was gone to: with the name, the
    /// place on the tag stack, and the number of the one that is current there.
    #[allow(clippy::type_complexity)]
    pub(crate) fn definitions_of(
        &mut self,
        name: &[u8],
    ) -> Result<(Vec<u8>, Rc<[Definition]>, Option<usize>, usize)> {
        // A bar in a pattern has a backslash, as one that is no end of the command.
        let mut plain = Vec::new();
        for &b in name {
            if b == b'|' && plain.last() == Some(&b'\\') {
                plain.pop();
            }
            plain.push(b);
        }
        let name = &plain[..];
        if name.is_empty() {
            let at = self.tag_stack.at.saturating_sub(1);
            let (all, which) = self.visited(at)?;
            let name = self.tag_stack.visits[at].name.clone();
            return Ok((name, all, Some(at), which));
        }
        let all: Rc<[Definition]> = self.definitions(name).into();
        match all.is_empty() {
            true if self.value("buftype") != b"help" && self.tag_files_there().is_empty() => {
                Err("E433: No tags file")
            }
            true => Err(self.blame(name.strip_prefix(b"/").unwrap_or(name), "Tag not found")),
            false => Ok((name.to_vec(), all, None, 0)),
        }
    }

    /// Go to one of some definitions, by its number, and keep that at a place of the tag
    /// stack or on top of it.
    pub(crate) fn go_to_definition(
        &mut self,
        name: &[u8],
        all: Rc<[Definition]>,
        visit: Option<usize>,
        which: usize,
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        if let Some(at) = visit {
            self.open_tag(&all[which - 1], force, out)?;
            if let Some(visit) = self.tag_stack.visits.get_mut(at) {
                visit.which = which;
            }
            return Ok(());
        }
        let row = self.buffer.dot.max(1);
        let mut visit = Visit {
            name: name.to_vec(),
            all: all.clone(),
            which,
            file: self.number,
            row,
            line: self.buffer.line_id(row),
            col: self.cursor,
            shows: 0,
            data: None,
        };
        self.open_tag(&all[which - 1], force, out)?;
        visit.shows = self.number;
        let stack = &mut self.tag_stack;
        stack.visits.truncate(stack.at);
        stack.visits.push(visit);
        // Vim's reference manual, tagstack: it keeps 20.
        let extra = stack.visits.len().saturating_sub(20);
        stack.visits.drain(..extra);
        stack.at = stack.visits.len();
        Ok(())
    }

    /// Open the file of a definition, and go to its line.
    pub(crate) fn open_tag(
        &mut self,
        to: &Definition,
        force: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        if to.help {
            return self.open_help(to, out);
        }
        let Definition { path, address, .. } = to;
        if !self.is_here(path) {
            if self.number_of(path).is_none() && !Path::new(OsStr::from_bytes(path)).exists() {
                return Err(self.blame(path, "No such file for a tag"));
            }
            let how = Leaving {
                force,
                write: true,
                ..Default::default()
            };
            self.visit(path, how, out)?;
            self.went = None;
        }
        let mut rest = &address[..];
        if let Some(row) = number(&mut rest)? {
            if row > self.buffer.len() {
                return Err(ADDRESS);
            }
            self.buffer.focus(row);
            self.moved = true;
        } else {
            let row = self.tag_row(address)?;
            self.arrive_at((row, 0));
        }
        self.jumped = true;
        Ok(())
    }

    /// The files with tags that are there.
    pub(crate) fn tag_files_there(&self) -> Vec<Vec<u8>> {
        let mut files = find::tag_files(self.value("tags"), &self.name);
        files.retain(|file| Path::new(OsStr::from_bytes(file)).exists());
        files
    }
    /// Whether a name is one of the file that is edited, however it is written.
    pub(crate) fn is_here(&self, path: &[u8]) -> bool {
        let about = |name: &[u8]| fs::metadata(OsStr::from_bytes(name));
        self.number_of(path) == Some(self.number)
            || matches!((about(path), about(&self.name)), (Ok(a), Ok(b)) if same(&a, &b))
    }

    /// The line that the pattern of a tag matches, where only ^, $, and a backslash are special.
    fn tag_row(&mut self, address: &[u8]) -> Result<usize> {
        let (&mark, rest) = address.split_first().ok_or(ADDRESS)?;
        if !matches!(mark, b'/' | b'?') {
            return Err(ADDRESS);
        }
        let end = super::pattern::end(rest, mark, false);
        let pattern = [b"\\M", &rest[..end]].concat();
        let ignores = std::mem::replace(&mut self.ignore_case, false);
        let found = self.tag_match(&pattern, mark == b'?');
        self.ignore_case = ignores;
        found?.ok_or(NO_PATTERN)
    }

    /// The first line that a pattern matches, or the last one, as a search with ? finds it.
    fn tag_match(&mut self, pattern: &[u8], last: bool) -> Result<Option<usize>> {
        for icase in [false, true] {
            let re = self.compile(pattern, Some(icase));
            let Ok(re) = re.map(Rc::new).map(Matcher::Vim) else {
                break;
            };
            let end = self.buffer.len();
            for at in 1..=end {
                self.checkpoint()?;
                let row = if last { end + 1 - at } else { at };
                if re.matches(&self.buffer, row)? {
                    if icase {
                        self.note = GUESSING.into();
                    }
                    return Ok(Some(row));
                }
            }
        }
        Ok(None)
    }

    /// The definitions of a name, or with a / in front of it of all names that a pattern
    /// matches: those in this file come first, and of the others those that all files can use.
    /// Vim's reference manual, tag-priority and tag-regexp.
    fn definitions(&self, tag: &[u8]) -> Vec<Definition> {
        let Some(wanted) = self.wanted_tags(tag) else {
            return Vec::new();
        };
        if self.value("buftype") == b"help" {
            let mut found = self.help_definitions(|name| wanted.rank(name));
            if found.is_empty() && !tag.starts_with(b"/") {
                // The name can be at the end of a sentence.
                let end = tag.iter().rposition(|b| !b".,:;!?)'\"".contains(b));
                let name = &tag[..end.map_or(0, |end| end + 1)];
                let ends = |own: &[u8]| (own == name && !name.is_empty()).then_some(0);
                found = self.help_definitions(ends);
            }
            return found;
        }
        let mut found: Vec<(u8, Definition)> = Vec::new();
        let mut known = HashSet::new();
        let mut here = HashMap::new();
        for file in find::tag_files(self.value("tags"), &self.name) {
            let Ok(data) = std::fs::read(OsStr::from_bytes(&file)) else {
                continue;
            };
            let folder = find::folder(&file);
            for line in data.split(|&b| b == b'\n') {
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                let mut parts = line.splitn(3, |&b| b == b'\t');
                let (Some(key), Some(path), Some(rest)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                if key.starts_with(b"!_TAG_") {
                    continue;
                }
                let Some(rank) = wanted.rank(key) else {
                    continue;
                };
                if super::interrupted() {
                    return Vec::new();
                }
                let path = find::plain(&match path.starts_with(b"/") {
                    true => path.to_vec(),
                    false => [folder, path].concat(),
                });
                let mut one = Definition::new(key, path, rest);
                if known.insert((key.to_vec(), one.path.clone(), one.address.clone())) {
                    let own = here.entry(one.path.clone());
                    one.here = *own.or_insert_with(|| self.is_here(&one.path));
                    one.exact = rank & ANY_CASE == 0;
                    found.push((rank, one));
                }
            }
        }
        found.sort_by_key(|(rank, one)| match (one.here, one.own) {
            (true, own) => (*rank, u8::from(!own)),
            (false, own) => (*rank, 2 + u8::from(own)),
        });
        found.into_iter().map(|(_, one)| one).collect()
    }

    /// What names a command means. None if its pattern is none.
    fn wanted_tags<'a>(&self, tag: &'a [u8]) -> Option<Wanted<'a>> {
        let limit = match self.num("taglength") {
            0 => usize::MAX,
            limit => limit,
        };
        let Some(pattern) = tag.strip_prefix(b"/") else {
            let small = !tag.iter().any(u8::is_ascii_uppercase);
            let case = (self.value("tagcase"), self.ignore_case);
            let any_case = match case {
                (b"ignore", _) => true,
                (b"match", _) => false,
                (b"smart", _) => small,
                (b"followscs", true) if self.flag("smartcase") => small,
                (_, ignores) => ignores,
            };
            return Some(Wanted {
                name: Some(tag),
                any_case,
                pattern: None,
                limit,
            });
        };
        // Measured: a pattern of only letters is a name too, and any case will do.
        let name = pattern.strip_prefix(b"^").unwrap_or(pattern);
        let name = name.strip_suffix(b"$").unwrap_or(name);
        let plain = !name.iter().any(|b| b"\\.*[~^$".contains(b));
        let text = if pattern.is_empty() { b"^" } else { pattern };
        Some(Wanted {
            name: Some(name).filter(|_| plain),
            any_case: true,
            pattern: Some([
                self.compile(text, Some(false)).ok()?,
                self.compile(text, Some(true)).ok()?,
            ]),
            limit,
        })
    }

    /// The names of tags that start with a text, or that its pattern matches, for Tab.
    pub(crate) fn tag_names(&self, start: &[u8]) -> Vec<Vec<u8>> {
        let pattern = match start.strip_prefix(b"/") {
            Some(pattern) => pattern.to_vec(),
            None => {
                let special = |&b: &u8| match b"\\.*[~^$".contains(&b) {
                    true => vec![b'\\', b],
                    false => vec![b],
                };
                let start: Vec<_> = start.iter().flat_map(special).collect();
                [b"^", &start[..], b"\\C"].concat()
            }
        };
        let all = self.definitions(&[b"/", &pattern[..]].concat());
        let names: BTreeSet<_> = all.into_iter().map(|one| one.name).collect();
        names.into_iter().collect()
    }

    /// The names of tags that start with a text, for completion, each with whether it does.
    /// With showfulltag the lines of their files come too: Vim's reference manual, compl-tag.
    pub fn tags_like(&self, start: &[u8]) -> Vec<(Vec<u8>, bool)> {
        let special = |&b: &u8| match b"\\.*[~^$".contains(&b) {
            true => vec![b'\\', b],
            false => vec![b],
        };
        let start: Vec<_> = start.iter().flat_map(special).collect();
        let mut all = self.definitions(&[b"/^", &start[..]].concat());
        let any = self.flag("ignorecase");
        all.retain(|one| one.exact || any);
        let full = self.flag("showfulltag");
        let mut names: Vec<(Vec<u8>, bool)> = Vec::new();
        let mut known = HashSet::new();
        for one in &all {
            if !known.insert(&one.name) {
                continue;
            }
            names.push((one.name.clone(), true));
            if full {
                let same = all.iter().filter(|other| other.name == one.name);
                names.extend(same.filter_map(Definition::line).map(|line| (line, false)));
            }
        }
        names
    }

    fn list_tags(&mut self, out: &mut dyn Write) -> Result<()> {
        let mut text = b"  # TO tag         FROM line  in file/text\n".to_vec();
        for (at, visit) in self.tag_stack.visits.iter().enumerate() {
            let mark = if at == self.tag_stack.at { '>' } else { ' ' };
            let row = visit.line.and_then(|line| self.buffer.position(line));
            let row = row.unwrap_or(visit.row.min(self.buffer.len()));
            let row = (visit.file == self.number).then_some(row);
            let place = match row {
                Some(row) => self.buffer.line(row).unwrap_or_default().trim_ascii_start(),
                None => self.name_of(visit.file).unwrap_or_default(),
            };
            let name = String::from_utf8_lossy(&visit.name);
            let row = row.unwrap_or(visit.row);
            let number = at + 1;
            let start = format!("{mark}{number:2} {:2} {name:<15} {row:5}  ", visit.which);
            text.extend(start.bytes());
            text.extend(place);
            text.push(b'\n');
        }
        let stack = &self.tag_stack;
        if stack.at == stack.visits.len() {
            text.extend(b">\n");
        }
        self.table = true;
        out.write_all(&seen(&text)).map_err(|_| WRITE)
    }
}
