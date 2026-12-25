//! Tags: the places where names are defined, from the files that ctags writes, and the way
//! back from them. Vim's reference manual, tagsrch.txt.
use super::{
    address::{number, Matcher},
    buffers::Leaving,
    find,
    recovery::same,
    seen, Editor, Result, ADDRESS, WRITE,
};
use std::{ffi::OsStr, fs, io::Write, os::unix::ffi::OsStrExt, path::Path, rc::Rc};

const EMPTY: &str = "Tag stack empty";
const FIRST: &str = "At the first matching tag";
const NO_PATTERN: &str = "Cannot find tag pattern";
/// What is said when only the case of a tag's pattern was wrong.
const GUESSING: &str = "E435: Couldn't find tag, just guessing!";

/// What a command does with the tags.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Tags {
    Go,
    Back,
    Next,
    Previous,
    First,
    Last,
    List,
}

/// A place where a name is defined.
#[derive(Clone)]
struct Definition {
    path: Vec<u8>,
    /// A line's number or a pattern.
    address: Vec<u8>,
    /// Only for the file that it is in.
    own: bool,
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
        let stack = &self.tag_stack;
        match what {
            Tags::List => return self.list_tags(out),
            Tags::Go if !name.is_empty() => return self.go_to_tag(name, n, force, out),
            _ if stack.visits.is_empty() => return Err(EMPTY),
            Tags::Go | Tags::Back => {}
            _ => {
                // Measured: after the way back these start from the tag that comes next.
                let at = stack.at.saturating_sub(1);
                let visit = &stack.visits[at];
                let (all, which) = (visit.all.clone(), visit.which);
                let last = all.len();
                let to = match what {
                    Tags::First => n,
                    Tags::Last => last,
                    _ if last < 2 => return Err("Only one matching tag"),
                    Tags::Next => which + n,
                    _ => which.checked_sub(n).filter(|&to| to > 0).ok_or(FIRST)?,
                };
                if to > last {
                    return Err("At the last matching tag");
                }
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
            let to = stack.at + n;
            let visit = stack.visits.get(to - 1).ok_or("At top of tag stack")?;
            let (all, which) = (visit.all.clone(), visit.which);
            self.open_tag(&all[which - 1], force, out)?;
            self.tag_stack.at = to;
            return Ok(());
        }
        let to = stack.at.checked_sub(n).ok_or("At bottom of tag stack")?;
        let visit = &stack.visits[to];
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
        let all: Rc<[Definition]> = self.definitions(name).into();
        if all.is_empty() {
            return Err(self.blame(name, "Tag not found"));
        }
        let row = self.buffer.dot.max(1);
        let which = which.clamp(1, all.len());
        let visit = Visit {
            name: name.to_vec(),
            all: all.clone(),
            which,
            file: self.number,
            row,
            line: self.buffer.line_id(row),
            col: self.cursor,
        };
        self.open_tag(&all[which - 1], force, out)?;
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
    fn open_tag(&mut self, to: &Definition, force: bool, out: &mut dyn Write) -> Result<()> {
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

    /// Whether a name is one of the file that is edited, however it is written.
    fn is_here(&self, path: &[u8]) -> bool {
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

    /// The definitions of a name: those in this file come first, and of the others those that
    /// all files can use. Vim's reference manual, tag-priority.
    fn definitions(&self, tag: &[u8]) -> Vec<Definition> {
        let limit = self.num("taglength");
        let same = |key: &[u8]| {
            key == tag
                || limit > 0
                    && key.len() >= limit
                    && tag.len() >= limit
                    && key[..limit] == tag[..limit]
        };
        let mut found: Vec<Definition> = Vec::new();
        for file in find::tag_files(self.value("tags"), &self.name) {
            let Ok(data) = std::fs::read(OsStr::from_bytes(&file)) else {
                continue;
            };
            let folder = find::folder(&file);
            for line in data.split(|&b| b == b'\n') {
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                let mut parts = line.splitn(3, |&b| b == b'\t');
                let (Some(key), Some(path), Some(address)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    continue;
                };
                if key.starts_with(b"!_TAG_") || !same(key) {
                    continue;
                }
                let path = find::plain(&match path.starts_with(b"/") {
                    true => path.to_vec(),
                    false => [folder, path].concat(),
                });
                let own = address.windows(6).any(|part| part == b"\tfile:");
                let known = found
                    .iter()
                    .any(|other| other.path == path && other.address == address);
                if !known {
                    let address = address.to_vec();
                    found.push(Definition { path, address, own });
                }
            }
        }
        found.sort_by_cached_key(|one| match (self.is_here(&one.path), one.own) {
            (true, own) => usize::from(!own),
            (false, own) => 2 + usize::from(own),
        });
        found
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
        if self.tag_stack.at == self.tag_stack.visits.len() {
            text.extend(b">\n");
        }
        self.table = true;
        out.write_all(&seen(&text)).map_err(|_| WRITE)
    }
}
