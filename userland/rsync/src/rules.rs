//! The filter rules: how they are written, how they are sent, and what they match.
use crate::{attrs::Look, say::{Quit, Say, Shown}, trust::Want};
use std::{
    io::{self, Read},
    sync::Arc,
};

/// How a text is read: as a rule, or as a bare pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Filter,
    Exclude,
    Include,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Sender,
    Receiver,
}
/// What is said behind the first character of a rule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Marks {
    absolute: bool,
    not: bool,
    sender: bool,
    receiver: bool,
    perishable: bool,
    xattr: bool,
    /// The option -C made it. Protocols that lack a part of it go without.
    own: bool,
    /// Another option made it.
    made: bool,
    /// It was read from a file, which not everybody may read.
    file: bool,
}
/// Where a pattern with a slash at its beginning starts.
#[derive(Clone, Debug)]
enum Base {
    /// At a folder of the transfer, which has no name at its root.
    Transfer(Arc<[u8]>),
    /// At a folder of this computer.
    Here(Arc<[u8]>),
}
#[derive(Clone, Debug)]
struct Rule {
    include: bool,
    marks: Marks,
    pattern: Vec<u8>,
    kind: Kind,
}
#[derive(Clone, Debug)]
enum Kind {
    Match { base: Base, wild: bool, folder: bool, anchored: bool, parts: usize, deep: bool },
    PerFolder(Arc<Merge>),
    /// `-C` as a rule: the names that CVS leaves out.
    Cvs(Arc<[Rule]>),
}
/// A file with rules, which each folder can have.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Merge {
    /// The name in the folder, and the folder above the transfer where the search begins.
    name: Vec<u8>,
    from: Option<Vec<u8>>,
    how: How,
    /// --from0
    nul: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct How {
    /// `-` and `+`: only bare patterns.
    only: Option<bool>,
    cvs: bool,
    hidden: bool,
    alone: bool,
    words: bool,
    marks: Marks,
}
#[derive(Clone, Debug, Default)]
pub struct Rules {
    list: Vec<Rule>,
    /// They are a daemon's own, which reads its files whatever a module hides from its clients.
    own: bool,
}
/// The rules that the files in a folder of the transfer, and in those above it, gave.
#[derive(Debug, Default)]
pub struct Scope {
    up: Option<Arc<Scope>>,
    /// The files that are looked for below, too, because a rule of a file named them.
    more: Vec<Arc<Merge>>,
    lists: Vec<(Arc<Merge>, Vec<Rule>, bool)>,
    /// The files that are there and could not be read, each with the number of the error.
    unread: Vec<(Vec<u8>, i32)>,
}

const CVS: &[u8] = b"RCS SCCS CVS CVS.adm RCSLOG cvslog.* tags TAGS .make.state .nse_depinfo *~ #* .#* ,* _$* *$ \
*.old *.bak *.BAK *.orig *.rej .del-* *.a *.olb *.o *.obj *.so *.exe *.Z *.elc *.ln core .svn/ .git/ .hg/ .bzr/";

fn wrong(text: String) -> Quit {
    Quit::usage(text, "exclude.c(136)")
}

impl Rule {
    fn new(include: bool, marks: Marks, pattern: &[u8], base: &Base) -> Self {
        let mut text = pattern;
        // `name/***` is the folder and all in it.
        let whole = text.ends_with(b"/***");
        let folder = !whole && text.len() > 1 && text.ends_with(b"/");
        if folder {
            text = &text[..text.len() - 1];
        }
        let anchored = text.starts_with(b"/");
        let wild = text.iter().any(|b| b"*?[".contains(b));
        let parts = text.iter().filter(|b| **b == b'/').count();
        let deep = text.windows(2).any(|two| two == b"**");
        let kind = Kind::Match { base: base.clone(), wild, folder, anchored, parts, deep };
        Self { include, marks, pattern: pattern.to_vec(), kind }
    }
    /// Whether the rule says something of NAME, a path in the transfer below the folder ROOT.
    fn hits(&self, name: &[u8], folder: bool, root: &[u8]) -> bool {
        let Kind::Match { base, wild, folder: only, anchored, parts, deep } = &self.kind else {
            return false;
        };
        if *only && !folder {
            return self.marks.not;
        }
        let mut pattern = &self.pattern[..];
        if *only {
            pattern = &pattern[..pattern.len() - 1];
        }
        let root = root.strip_suffix(b"/").unwrap_or(root);
        let mut whole;
        let path = match base {
            _ if self.marks.absolute => {
                whole = root.to_vec();
                if name != b"." {
                    whole.push(b'/');
                    whole.extend_from_slice(name);
                }
                &whole[..]
            }
            Base::Transfer(at) if at.is_empty() => name,
            Base::Transfer(at) => match name.strip_prefix(&at[..]).and_then(|rest| rest.strip_prefix(b"/")) {
                Some(rest) => rest,
                None if !anchored => name,
                None => return self.marks.not,
            },
            Base::Here(at) => {
                whole = root.to_vec();
                whole.push(b'/');
                whole.extend_from_slice(name);
                let below = whole.strip_prefix(&at[..]).map(|rest| rest.strip_prefix(b"/").unwrap_or(rest));
                match below {
                    Some(rest) => rest,
                    None if !anchored => name,
                    None => return self.marks.not,
                }
            }
        };
        let path = path.strip_prefix(b"/").unwrap_or(path);
        let hit = match (anchored, pattern.strip_suffix(b"/***").filter(|text| !text.is_empty())) {
            (true, whole) => {
                let whole = whole.map(|text| &text[1..]);
                let rest = &pattern[1..];
                like(*wild, rest, path) || folder && whole.is_some_and(|text| like(*wild, text, path))
            }
            (false, Some(text)) if folder && tail(*wild, *deep, *parts - 1, text, path) => true,
            _ => tail(*wild, *deep, *parts, pattern, path),
        };
        hit != self.marks.not
    }
    fn counts(&self, side: Side, dying: bool, excluded: bool) -> bool {
        let both = !self.marks.sender && !self.marks.receiver;
        let mine = match side {
            Side::Sender => both || self.marks.sender,
            Side::Receiver => both && !excluded || self.marks.receiver,
        };
        mine && !(dying && self.marks.perishable) && !self.marks.xattr
    }
}
/// Compare with the last PARTS + 1 names of a path, or with any end of it if the pattern can match slashes.
fn tail(wild: bool, deep: bool, parts: usize, pattern: &[u8], path: &[u8]) -> bool {
    if deep {
        // `**/x` also matches x itself.
        if like(true, pattern, &[b"/", path].concat()) {
            return true;
        }
        let mut rest = path;
        loop {
            if like(true, pattern, rest) {
                return true;
            }
            match rest.iter().position(|b| *b == b'/') {
                Some(at) => rest = &rest[at + 1..],
                None => return false,
            }
        }
    }
    let mut slashes = path.iter().enumerate().rev().filter(|(_, b)| **b == b'/').map(|(at, _)| at);
    let start = match slashes.nth(parts) {
        Some(at) => at + 1,
        None if path.iter().filter(|b| **b == b'/').count() == parts => 0,
        None => return false,
    };
    like(wild, pattern, &path[start..])
}
fn like(wild: bool, pattern: &[u8], text: &[u8]) -> bool {
    if wild { matches(pattern, text) } else { pattern == text }
}

/// Whether TEXT is what PATTERN describes: `*` and `?` stop at a slash, and `**` does not.
pub fn matches(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    // Where to go on when what follows a star does not fit: the pattern behind it, and the text.
    let mut one: Option<(usize, usize)> = None;
    let mut two: Option<(usize, usize)> = None;
    loop {
        let fits = match pattern.get(p) {
            None => t == text.len(),
            Some(b'*') => {
                let stars = pattern[p..].iter().take_while(|b| **b == b'*').count();
                p += stars;
                if stars > 1 {
                    (two, one) = (Some((p, t)), None);
                } else {
                    one = Some((p, t));
                }
                continue;
            }
            Some(_) if t == text.len() => return false,
            Some(b'?') => {
                p += 1;
                text[t] != b'/'
            }
            Some(b'[') => match class(&pattern[p + 1..], text[t]) {
                Some((size, yes)) => {
                    p += 1 + size;
                    yes && text[t] != b'/'
                }
                None => return false,
            },
            Some(b'\\') if p + 1 < pattern.len() => {
                p += 2;
                pattern[p - 1] == text[t]
            }
            Some(b) => {
                p += 1;
                *b == text[t]
            }
        };
        if fits {
            if t == text.len() {
                return true;
            }
            t += 1;
            continue;
        }
        // Let the last star take one more.
        match (&mut one, &mut two) {
            (Some((next, at)), _) if *at < text.len() && text[*at] != b'/' => {
                *at += 1;
                (p, t) = (*next, *at);
            }
            (_, Some((next, at))) if *at < text.len() => {
                *at += 1;
                (p, t) = (*next, *at);
                one = None;
            }
            _ => return false,
        }
    }
}
/// The length of a class behind its `[`, and whether B is in it.
fn class(text: &[u8], b: u8) -> Option<(usize, bool)> {
    let mut i = 0;
    let not = matches!(text.first(), Some(b'!' | b'^'));
    i += usize::from(not);
    let (mut yes, mut first) = (false, true);
    loop {
        let mut from = *text.get(i)?;
        if from == b']' && !first {
            return Some((i + 1, yes != not));
        }
        first = false;
        if from == b'[' && text.get(i + 1) == Some(&b':') {
            if let Some(end) = text[i + 2..].windows(2).position(|two| two == b":]") {
                yes |= match &text[i + 2..i + 2 + end] {
                    b"alnum" => b.is_ascii_alphanumeric(),
                    b"alpha" => b.is_ascii_alphabetic(),
                    b"blank" => matches!(b, b' ' | b'\t'),
                    b"cntrl" => b.is_ascii_control(),
                    b"digit" => b.is_ascii_digit(),
                    b"graph" => b.is_ascii_graphic(),
                    b"lower" => b.is_ascii_lowercase(),
                    b"print" => b.is_ascii_graphic() || b == b' ',
                    b"punct" => b.is_ascii_punctuation(),
                    b"space" => b.is_ascii_whitespace() || b == 0x0b,
                    b"upper" => b.is_ascii_uppercase(),
                    b"xdigit" => b.is_ascii_hexdigit(),
                    _ => return None,
                };
                i += end + 4;
                continue;
            }
        }
        if from == b'\\' {
            i += 1;
            from = *text.get(i)?;
        }
        i += 1;
        let mut to = from;
        if text.get(i) == Some(&b'-') && text.get(i + 1).is_some_and(|b| *b != b']') {
            i += 1;
            if text[i] == b'\\' {
                i += 1;
            }
            to = *text.get(i)?;
            i += 1;
        }
        yes |= (from..=to).contains(&b);
    }
}

/// So many files with rules can be read for one another. A thread has the stack for several times as many.
const DEEP: usize = 200;
/// A file with rules while they are read, and the one that names it.
struct Opened<'a> {
    it: Look,
    by: Option<&'a Opened<'a>>,
}
impl Opened<'_> {
    /// It, and those that are read for it.
    fn up(&self) -> impl Iterator<Item = &Opened<'_>> {
        std::iter::successors(Some(self), |file| file.by)
    }
}
/// Where rules come from while they are read.
struct Reading<'a> {
    base: Base,
    how: How,
    /// The name of the file and the line, for a message.
    place: Option<(&'a [u8], usize)>,
    /// The folder of a merge file, where a path in it begins, and that of the transfer, where a mere name is.
    folder: Option<(&'a [u8], &'a [u8])>,
    /// A `!` was read: what the folders above say does not count.
    cleared: bool,
    /// --from0: a NUL ends a line, and not a newline.
    nul: bool,
    /// The rules are a daemon's own.
    own: bool,
    /// The file where they are, if it is known.
    by: Option<&'a Opened<'a>>,
}
/// The text of a file with rules, which are a daemon's OWN or not, with what the file is, and a path without links.
fn text_in(name: &[u8], own: bool, want: Want) -> io::Result<(Vec<u8>, Look)> {
    if own { crate::wall::own_file(name) } else { crate::trust::read(name, want) }
}
fn real(name: &[u8], own: bool) -> io::Result<Vec<u8>> {
    if own { Ok(name.to_vec()) } else { crate::trust::real(name) }
}
/// How a message names a rule of a file.
fn source(file: &[u8], line: usize) -> String {
    match line {
        0 => format!("<rule from {}>", Shown(file)),
        line => format!("<rule from {} line {line}>", Shown(file)),
    }
}
impl Rules {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    fn plain() -> Reading<'static> {
        let base = Base::Transfer(Arc::from(&b""[..]));
        Reading { base, how: How::default(), place: None, folder: None, cleared: false, nul: false, own: false, by: None }
    }
    pub fn add(&mut self, text: &[u8], way: Way, nul: bool) -> Result<(), Quit> {
        let mut reading = Reading { nul, ..Self::plain() };
        self.one(text, way, &mut reading)
    }
    /// All the rules of TEXT, which blanks keep apart, as a daemon's configuration has them. The blank between the name
    /// of a rule and its pattern does not.
    pub fn add_all(&mut self, text: &[u8], way: Way) -> Result<(), Quit> {
        let mut words = text.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty());
        while let Some(word) = words.next() {
            let names = [&b"exclude"[..], b"include", b"merge", b"dir-merge", b"hide", b"show", b"protect", b"risk"];
            let marks = |rest: &[u8]| rest.iter().all(|b| b",/!srpxenw+-".contains(b));
            let half = match way {
                Way::Filter => {
                    let long = names.iter().find_map(|name| word.strip_prefix(*name)).filter(|rest| matches!(rest.first(), None | Some(b',')));
                    marks(long.unwrap_or(&word[1..])) && (long.is_some() || b"-+.:HSPR".contains(&word[0]))
                }
                _ => matches!(word, b"-" | b"+"),
            };
            let pattern = if half { words.next() } else { None };
            let rule = pattern.map_or_else(|| word.to_vec(), |pattern| [word, b" ", pattern].concat());
            self.add(&rule, way, false)?;
        }
        Ok(())
    }
    /// These are the rules of a daemon's module, and it reads what their files say itself.
    pub fn of_module(mut self) -> Self {
        self.own = true;
        self
    }
    /// The rules of --exclude-from and --include-from, or `.` in a rule.
    pub fn file(&mut self, name: &[u8], way: Way, nul: bool) -> Result<(), Quit> {
        let mut reading = Reading { nul, ..Self::plain() };
        self.read_file(name, way, &mut reading)
    }
    fn read_file(&mut self, name: &[u8], way: Way, reading: &mut Reading<'_>) -> Result<(), Quit> {
        let above = || reading.by.into_iter().flat_map(Opened::up);
        let ring = || Err(io::Error::from_raw_os_error(bu_sys::errno::ELOOP));
        let result = match name {
            b"-" if !crate::wall::stands() => {
                let mut text = Vec::new();
                io::stdin().read_to_end(&mut text).map(|_| (text, None))
            }
            _ if above().count() >= DEEP => ring(),
            // A file in the tree can name another one.
            name => match text_in(name, reading.own, if reading.folder.is_some() { Want::Rules } else { Want::File }) {
                // It names itself, or others do that in a ring. As mere patterns it names nothing.
                Ok((_, it)) if reading.how.only.is_none() && above().any(|file| file.it.is_same(&it)) => ring(),
                found => found.map(|(text, it)| (text, Some(it))),
            },
        };
        let (text, it) = match result {
            Ok(found) => found,
            Err(e) => return Err(Self::unread(name, way, reading, &e)),
        };
        let opened = it.map(|it| Opened { it, by: reading.by });
        self.text(&text, name, way, reading, opened.as_ref().or(reading.by))
    }
    /// What to say of a file with rules that cannot be read.
    fn unread(name: &[u8], way: Way, reading: &Reading<'_>, e: &io::Error) -> Quit {
        let (reason, number) = (bu_sys::errno::reason(e), e.raw_os_error().unwrap_or(0));
        // The name in a file is not shown: that file can be one that the user may not read.
        let what = if way == Way::Include { "include" } else { "exclude" };
        let text = match reading.place {
            Some((file, line)) => format!("failed to open {what} file {}", source(file, line)),
            None => format!("rsync: [client] failed to open {what} file {}: {reason} ({number})", Shown(name)),
        };
        Quit::saying(11, "exclude.c(1719)", text)
    }
    /// The rules of the TEXT of the file NAME, which is BY.
    fn text(&mut self, text: &[u8], name: &[u8], way: Way, reading: &mut Reading<'_>, by: Option<&Opened<'_>>) -> Result<(), Quit> {
        let (how, nul) = (reading.how, reading.nul);
        if how.words {
            for word in text.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty()) {
                let mut inner = Reading { base: reading.base.clone(), place: Some((name, 0)), cleared: false, by, ..*reading };
                self.one(word, way, &mut inner)?;
                reading.cleared |= inner.cleared;
            }
            return Ok(());
        }
        for (i, line) in text.split(|b| if nul { *b == 0 } else { matches!(b, b'\n' | b'\r') }).enumerate() {
            // Nothing counts behind a NUL in a line.
            let line = line.split(|b| *b == 0).next().unwrap_or_default();
            if line.is_empty() || !nul && matches!(line[0], b'#' | b';') {
                continue;
            }
            let mut inner = Reading {
                base: reading.base.clone(),
                how,
                place: Some((name, i + 1)),
                folder: reading.folder,
                cleared: false,
                nul,
                own: reading.own,
                by,
            };
            self.one(line, way, &mut inner)?;
            reading.cleared |= inner.cleared;
        }
        Ok(())
    }
    /// Take one rule.
    fn one(&mut self, text: &[u8], way: Way, reading: &mut Reading<'_>) -> Result<(), Quit> {
        let named = || match reading.place {
            Some((file, line)) => source(file, line),
            None => Shown(text).to_string(),
        };
        reading.how.marks.file = reading.place.is_some();
        let only = match way {
            Way::Exclude => Some(false),
            Way::Include => Some(true),
            Way::Filter => reading.how.only,
        };
        if let Some(include) = only {
            let bare = way == Way::Filter;
            if text == b"!" && (!bare || reading.how.cvs) {
                self.list.clear();
                reading.cleared = true;
                return Ok(());
            }
            let (include, pattern) = match text {
                [b'+', b' ', rest @ ..] if !bare => (true, rest),
                [b'-', b' ', rest @ ..] if !bare => (false, rest),
                text => (include, text),
            };
            if !pattern.is_empty() {
                self.list.push(Rule::new(include, reading.how.marks, pattern, &reading.base));
            }
            return Ok(());
        }
        // The rule's name: a character, or a word that a comma, a space, or an underscore ends.
        let words: [(&[u8], u8); 9] = [
            (b"exclude", b'-'), (b"include", b'+'), (b"merge", b'.'), (b"dir-merge", b':'), (b"hide", b'H'),
            (b"show", b'S'), (b"protect", b'P'), (b"risk", b'R'), (b"clear", b'!'),
        ];
        let long = words.iter().find(|(word, _)| {
            text.strip_prefix(*word).is_some_and(|rest| matches!(rest.first(), None | Some(b',' | b' ' | b'_')))
        });
        let (letter, mut at) = match (long, text.first()) {
            (Some((word, letter)), _) => (*letter, word.len()),
            (None, Some(letter)) if b"-+.:HSPR!".contains(letter) => (*letter, 1),
            _ => return Err(wrong(format!("Unknown filter rule: {}", named()))),
        };
        if letter == b'!' {
            if text.len() > at {
                return Err(wrong(format!("'!' rule has trailing characters: {}", named())));
            }
            self.list.clear();
            reading.cleared = true;
            return Ok(());
        }
        at += usize::from(text.get(at) == Some(&b','));
        let merge = matches!(letter, b'.' | b':');
        let mut how = How { marks: reading.how.marks, ..How::default() };
        let mut cvs = false;
        let sided = how.marks.sender || how.marks.receiver;
        let mut sides = false;
        while let Some(mark) = text.get(at).filter(|b| !matches!(b, b' ' | b'_')) {
            let marks = &mut how.marks;
            match mark {
                b'/' => marks.absolute = true,
                b'!' if !merge => marks.not = true,
                b's' if b"-+.:".contains(&letter) => (marks.sender, sides) = (true, true),
                b'r' if b"-+.:".contains(&letter) => (marks.receiver, sides) = (true, true),
                b'p' => marks.perishable = true,
                b'x' => marks.xattr = true,
                b'C' if merge && how.only.is_none() => (how.cvs, how.alone, how.words, how.only) = (true, true, true, Some(false)),
                b'C' if b"-+".contains(&letter) && !cvs => cvs = true,
                b'-' if merge && how.only.is_none() => how.only = Some(false),
                b'+' if merge && how.only.is_none() => how.only = Some(true),
                b'e' if merge => how.hidden = true,
                b'n' if merge => how.alone = true,
                b'w' if merge => how.words = true,
                _ => {
                    let mark = char::from(*mark);
                    let text = match reading.place {
                        Some(_) => format!("invalid modifier in filter rule: {}", named()),
                        None => format!("invalid modifier '{mark}' at position {at} in filter rule: {}", named()),
                    };
                    return Err(Quit::usage(text, "exclude.c(1379)"));
                }
            }
            at += 1;
        }
        let pattern = text.get(at + 1..).unwrap_or_default();
        match letter {
            b'H' | b'S' => (how.marks.sender, sides) = (true, true),
            b'P' | b'R' => (how.marks.receiver, sides) = (true, true),
            _ => {}
        }
        if sided && sides {
            return Err(wrong(format!("specified-side merge file contains specified-side filter: {}", named())));
        }
        if cvs {
            let list = Self::cvs(letter == b'+', how.marks, how.marks).list.into();
            self.list.push(Rule { include: letter == b'+', marks: how.marks, pattern: pattern.to_vec(), kind: Kind::Cvs(list) });
            return Ok(());
        }
        if pattern.is_empty() && !(merge && how.cvs) {
            return Err(wrong(format!("unexpected end of filter rule: {}", named())));
        }
        if !merge {
            let include = matches!(letter, b'+' | b'S' | b'R');
            self.list.push(Rule::new(include, how.marks, pattern, &reading.base));
            return Ok(());
        }
        let pattern = if pattern.is_empty() { &b".cvsignore"[..] } else { pattern };
        let name = pattern.rsplit(|b| *b == b'/').next().unwrap_or(pattern);
        if how.hidden {
            let hidden = Marks { xattr: false, ..Marks::default() };
            self.list.push(Rule::new(false, hidden, name, &reading.base));
        }
        if letter == b'.' {
            let mut inner = Reading {
                base: reading.base.clone(), how, place: reading.place, folder: reading.folder, cleared: false, nul: reading.nul, own: reading.own,
                by: reading.by,
            };
            let joined = match reading.folder {
                Some((folder, root)) if !pattern.starts_with(b"/") => {
                    [if name.len() < pattern.len() { folder } else { root }, b"/", pattern].concat()
                }
                // A module's folder is where its paths begin.
                Some((_, root)) if reading.own => [root, pattern].concat(),
                _ => pattern.to_vec(),
            };
            self.read_file(&joined, Way::Filter, &mut inner)?;
            reading.cleared |= inner.cleared;
            return Ok(());
        }
        let from = (name.len() < pattern.len()).then(|| pattern[..pattern.len() - name.len()].to_vec());
        let marks = how.marks;
        let merge = Merge { name: name.to_vec(), from, how, nul: reading.nul };
        self.list.push(Rule { include: false, marks, pattern: pattern.to_vec(), kind: Kind::PerFolder(Arc::new(merge)) });
        Ok(())
    }
    /// Take a rule as a client sent it.
    pub fn learn(&mut self, rule: &[u8], protocol: i32) -> Result<(), Quit> {
        self.add(rule, if protocol >= 29 { Way::Filter } else { Way::Exclude }, false)
    }
    /// The names that CVS leaves out, those of the user, and those of CVSIGNORE.
    fn cvs(include: bool, marks: Marks, own: Marks) -> Self {
        let base = Self::plain().base;
        let mut rules = Self::default();
        let mut words = |text: &[u8], marks: Marks| {
            for word in text.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty()) {
                match word {
                    b"!" => rules.list.clear(),
                    word => rules.list.push(Rule::new(include, marks, word, &base)),
                }
            }
        };
        words(CVS, Marks { perishable: true, own: true, ..own });
        if let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty() && !crate::wall::stands()) {
            words(&std::fs::read(std::path::Path::new(&home).join(".cvsignore")).unwrap_or_default(), marks);
        }
        if let Some(more) = std::env::var_os("CVSIGNORE") {
            words(more.as_encoded_bytes(), marks);
        }
        rules
    }
    /// What -C adds behind all other rules.
    /// They are for BOTH sides even with --delete-excluded if this side alone knows of them.
    pub fn add_cvs(&mut self, both: bool) -> Result<(), Quit> {
        let marks = Marks { sender: both, receiver: both, ..Marks::default() };
        self.add(b":C", Way::Filter, false)?;
        if let Some(Rule { marks: at, .. }) = self.list.last_mut() {
            *at = Marks { own: true, ..marks };
        }
        self.list.extend(Self::cvs(false, marks, marks).list);
        Ok(())
    }
    /// A rule that an option brings.
    pub fn add_made(&mut self, text: &[u8]) -> Result<(), Quit> {
        self.add(text, Way::Filter, false)?;
        if let Some(rule) = self.list.last_mut() {
            rule.marks.made = true;
        }
        Ok(())
    }
    /// What the protocol, once it is known, changes: before 30 no rule of an option is perishable.
    pub fn settle(&mut self, protocol: i32) {
        if protocol >= 30 {
            return;
        }
        for rule in &mut self.list {
            rule.marks.perishable &= !(rule.marks.own || rule.marks.made);
            if let Kind::Cvs(list) = &mut rule.kind {
                *list = list.iter().cloned().map(|mut rule| {
                    rule.marks.perishable &= !rule.marks.own;
                    rule
                }).collect();
            }
        }
    }
    /// --from0 counts for the files in folders too, wherever it was given.
    pub fn end_with_nul(&mut self) {
        for rule in &mut self.list {
            if let Kind::PerFolder(merge) = &mut rule.kind {
                Arc::make_mut(merge).nul = true;
            }
        }
    }

    /// The first rule that says something decides: true to take NAME, and false to leave it out.
    pub fn say(&self, ask: &Ask<'_>, name: &[u8], folder: bool) -> Option<bool> {
        if self.list.is_empty() {
            return None;
        }
        first(&self.list, ask, name, folder).map(|(rule, _)| rule.include)
    }
    /// The same with what -vv says of it.
    pub fn takes_aloud(&self, ask: &Ask<'_>, name: &[u8], folder: bool, say: &Say, role: &str) -> bool {
        self.takes_shown(ask, name, name, folder, say, role)
    }
    /// SHOWN is how it says the name.
    pub fn takes_shown(&self, ask: &Ask<'_>, name: &[u8], shown: &[u8], folder: bool, say: &Say, role: &str) -> bool {
        let Some((rule, merge)) = first(&self.list, ask, name, folder) else { return true };
        let what = match (ask.side, rule.include) {
            (Side::Sender, false) => "hiding",
            (Side::Sender, true) => "showing",
            (Side::Receiver, false) => "protecting",
            (Side::Receiver, true) => "risking",
        };
        let kind = if folder { "directory" } else { "file" };
        let pattern = if rule.marks.file { "<rule from a file read earlier>".into() } else { Shown(&rule.pattern).to_string() };
        let from = match merge {
            Some(merge) => format!(" [per-dir {}]", Shown(&merge.name)),
            None if rule.marks.own => " [global CVS]".into(),
            None => String::new(),
        };
        say.line(format_args!("[{role}] {what} {kind} {} because of pattern {pattern}{from}", Shown(shown)));
        rule.include
    }
    pub fn takes(&self, ask: &Ask<'_>, name: &[u8], folder: bool) -> bool {
        self.say(ask, name, folder) != Some(false)
    }
    /// Whether an extended attribute is copied. Nothing if no rule is for those.
    pub fn attribute(&self, side: Side, name: &[u8]) -> Option<bool> {
        let mut rules = self.list.iter().filter(|rule| rule.marks.xattr).peekable();
        rules.peek()?;
        let hit = rules.find(|rule| {
            let mine = match side {
                Side::Sender => rule.marks.sender || !rule.marks.receiver,
                Side::Receiver => rule.marks.receiver || !rule.marks.sender,
            };
            mine && rule.hits(name, false, b"")
        });
        Some(hit.is_none_or(|rule| rule.include))
    }
    /// Whether a folder can have rules of its own.
    pub fn has_files(&self) -> bool {
        self.list.iter().any(|rule| matches!(rule.kind, Kind::PerFolder(_)))
    }
    fn merges(&self) -> impl Iterator<Item = &Arc<Merge>> {
        self.list.iter().filter_map(|rule| match &rule.kind {
            Kind::PerFolder(merge) => Some(merge),
            _ => None,
        })
    }
    /// Whether a file with the name BASE, in a folder with SCOPE, has rules.
    pub fn is_file(&self, scope: Option<&Scope>, base: &[u8]) -> bool {
        let named = std::iter::successors(scope, |scope| scope.up.as_deref()).flat_map(|scope| &scope.more);
        self.merges().chain(named).any(|merge| merge.name == base)
    }
    /// The rules above the folder ROOT of this computer, where the transfer begins.
    pub fn above(&self, root: &[u8]) -> Result<Option<Arc<Scope>>, Quit> {
        let whole = crate::trust::real(root).unwrap_or_default();
        let merges: Vec<_> = self.merges().cloned().collect();
        parents(&merges, &whole, &whole, None, self.own)
    }
    /// The rules in the folder PATH, which is NAME in the transfer, on top of those above it.
    pub fn enter(&self, up: Option<&Arc<Scope>>, path: &[u8], name: &[u8]) -> Result<Option<Arc<Scope>>, Quit> {
        let name = if name == b"." { b"" } else { name };
        let root = path.strip_suffix(name).unwrap_or(path);
        let mut merges: Vec<Arc<Merge>> = self.merges().cloned().collect();
        let mut at = up;
        while let Some(scope) = at {
            merges.extend(scope.more.iter().cloned());
            at = scope.up.as_ref();
        }
        let mut next = Scope { up: up.cloned(), ..Scope::default() };
        let mut done = 0;
        while done < merges.len() {
            let known = merges.len();
            for merge in &merges[done..] {
                next.read(merge, path, root, Base::Transfer(Arc::from(name)), self.own)?;
            }
            // A file that a rule in one of these names is looked for at once, and in the folders above where it says so.
            let new: Vec<_> = next.more.iter().filter(|merge| !merges.contains(merge)).cloned().collect();
            merges.extend(new);
            if merges.len() > known && merges[known..].iter().any(|merge| merge.from.is_some()) {
                let whole = real(root, self.own).unwrap_or_default();
                let over = crate::tree::Tree::split(name).0;
                let end = if over.is_empty() { whole.clone() } else { [&whole[..], b"/", over].concat() };
                next.up = parents(&merges[known..], &whole, &end, next.up.take(), self.own)?;
            }
            done = known;
        }
        // Rules that are not inherited count in their own folder alone.
        let alone = merges.iter().any(|merge| merge.how.alone);
        Ok(match next.lists.is_empty() && next.unread.is_empty() && !alone {
            true => up.cloned(),
            false => Some(Arc::new(next)),
        })
    }

    /// The texts that a server gets, or an error if it is too old for them.
    pub fn told(&self, protocol: i32, to: Side, excluded: bool) -> Result<Vec<Vec<u8>>, Quit> {
        let mut out = Vec::new();
        for rule in &self.list {
            if let Kind::Cvs(list) = &rule.kind {
                if to == Side::Receiver || protocol < 29 {
                    out.extend(Self { list: list.to_vec(), own: self.own }.told(protocol, to, excluded)?);
                    continue;
                }
            }
            let (marks, inner) = (&rule.marks, rule.inner());
            let both = !marks.sender && !marks.receiver;
            let counts = match to {
                Side::Sender => both || marks.sender,
                Side::Receiver => both && !excluded || marks.receiver,
            };
            if !counts {
                continue;
            }
            if let (Kind::PerFolder(_), ..29) = (&rule.kind, protocol) {
                if marks.own {
                    continue;
                }
                return Err(modern());
            }
            if protocol < 30 && marks.perishable && to == Side::Receiver {
                return Err(modern());
            }
            if protocol < 29 {
                if marks.absolute || marks.not || marks.xattr {
                    return Err(modern());
                }
                out.push(match rule.include {
                    true => [b"+ ", &rule.pattern[..]].concat(),
                    false if rule.pattern.starts_with(b"+ ") || rule.pattern.starts_with(b"- ") => {
                        [b"- ", &rule.pattern[..]].concat()
                    }
                    false => rule.pattern.clone(),
                });
                continue;
            }
            out.push(rule.text(protocol, &inner));
        }
        Ok(out)
    }
    /// All of them as a user can write them, but for those of the option -C.
    pub fn written(&self) -> Vec<Vec<u8>> {
        self.list.iter().filter(|rule| !rule.marks.own).map(|rule| rule.text(crate::begin::NEWEST, &rule.inner())).collect()
    }
    /// The same in the form from before protocol 29, which knows only `+` and `-`, for a run that has no sender: those for the
    /// sender are left out, and those for the receiver need not say so. A rule that cannot be said is the error. With
    /// EXCLUDED, as for --delete-excluded, that is one for the receiver too, for a plain one keeps nothing there then.
    pub fn written_before_29(&self, excluded: bool) -> Result<Vec<Vec<u8>>, Vec<u8>> {
        let here = self.list.iter().filter(|rule| !rule.marks.own && (rule.marks.receiver || !rule.marks.sender));
        here.map(|rule| {
            let text = rule.text(crate::begin::NEWEST, &rule.inner());
            let one = rule.marks.receiver && !rule.marks.sender;
            let sides = text.iter().take_while(|b| **b != b' ').filter(|b| matches!(b, b'r' | b's')).count();
            let plain = matches!(text[0], b'+' | b'-') && text.get(1 + sides) == Some(&b' ') && !(one && excluded);
            if plain { Ok([&text[..1], &text[1 + sides..]].concat()) } else { Err(text) }
        }).collect()
    }
}
impl Rule {
    /// The letters of what the rule itself is.
    fn inner(&self) -> Vec<u8> {
        match &self.kind {
            Kind::PerFolder(merge) if !merge.how.cvs => {
                let how = &merge.how;
                let only = how.only.map(|include| (true, if include { b'+' } else { b'-' }));
                let marks = [(how.alone, b'n'), (how.words, b'w')].into_iter().chain(only);
                marks.filter(|(yes, _)| *yes).map(|(_, mark)| mark).collect()
            }
            Kind::PerFolder(_) | Kind::Cvs(_) => vec![b'C'],
            Kind::Match { .. } => Vec::new(),
        }
    }
    fn text(&self, protocol: i32, inner: &[u8]) -> Vec<u8> {
        let mut text = vec![match self.kind {
            Kind::PerFolder(_) => b':',
            _ if self.include => b'+',
            _ => b'-',
        }];
        self.marks.letters(protocol, inner, &mut text);
        text.push(b' ');
        text.extend_from_slice(&self.pattern);
        text
    }
}
fn modern() -> Quit {
    Quit::saying(2, "exclude.c(1926)", "filter rules are too modern for remote rsync.")
}
impl Marks {
    /// The letters of a rule in their order. INNER are those of a merge file.
    fn letters(&self, protocol: i32, inner: &[u8], text: &mut Vec<u8>) {
        let mut add = |all: &[(bool, u8)]| text.extend(all.iter().filter(|(yes, _)| *yes).map(|(_, mark)| *mark));
        // -C gives the same rules to both sides. The marks are its own.
        let sides = !self.own;
        add(&[(self.absolute, b'/'), (self.not, b'!')]);
        inner.iter().for_each(|b| add(&[(true, *b)]));
        add(&[
            (self.xattr, b'x'), (self.sender && sides, b's'), (self.receiver && sides, b'r'),
            (self.perishable && protocol >= 30, b'p'),
        ]);
    }
}
/// Who asks for a verdict, and where.
pub struct Ask<'a> {
    pub side: Side,
    /// The folder of this computer that names in the transfer begin at.
    pub root: &'a [u8],
    pub scope: Option<&'a Arc<Scope>>,
    /// The folder of the file is being deleted.
    pub dying: bool,
    /// --delete-excluded: a rule that names no side is for the sender alone.
    pub excluded: bool,
}
/// The rule that decides, and the file in a folder that it is from.
fn first<'a>(rules: &'a [Rule], ask: &'a Ask<'_>, name: &[u8], folder: bool) -> Option<(&'a Rule, Option<&'a Merge>)> {
    for rule in rules {
        if let Kind::Cvs(list) = &rule.kind {
            match first(list, ask, name, folder) {
                None => continue,
                said => return said,
            }
        }
        let Kind::PerFolder(merge) = &rule.kind else {
            // What is absolute can only be told where the files are.
            let near = ask.root.is_empty() && rule.marks.absolute;
            if !near && rule.counts(ask.side, ask.dying, ask.excluded) && rule.hits(name, folder, ask.root) {
                return Some((rule, None));
            }
            continue;
        };
        let mut at = ask.scope;
        while let Some(scope) = at {
            if let Some((_, rules, cleared)) = scope.lists.iter().find(|(one, ..)| one == merge) {
                if let Some((rule, _)) = first(rules, ask, name, folder) {
                    return Some((rule, Some(merge)));
                }
                if *cleared {
                    break;
                }
            }
            if merge.how.alone {
                break;
            }
            at = scope.up.as_ref();
        }
    }
    None
}
/// The rules of the files MERGES in the folders from where each says down to END. WHOLE is where the transfer begins.
fn parents(merges: &[Arc<Merge>], whole: &[u8], end: &[u8], up: Option<Arc<Scope>>, own: bool) -> Result<Option<Arc<Scope>>, Quit> {
    let starts: Vec<Option<Vec<u8>>> = merges
        .iter()
        .map(|merge| {
            let from = merge.from.as_ref()?;
            if from.starts_with(b"../") {
                // Only the folder where the transfer begins is looked at.
                return Some(whole.to_vec());
            }
            let start = if from.starts_with(b"/") { from.clone() } else { [whole, b"/", from].concat() };
            real(&start, own).ok()
        })
        .collect();
    let mut scope = up;
    if starts.iter().all(Option::is_none) {
        return Ok(scope);
    }
    let mut ends: Vec<usize> = end.iter().enumerate().filter(|(_, b)| **b == b'/').map(|(at, _)| at).collect();
    if end.len() > 1 {
        ends.push(end.len());
    }
    for at in ends {
        let folder = if at == 0 { &b"/"[..] } else { &end[..at] };
        let mut next = Scope { up: scope.clone(), ..Scope::default() };
        for (merge, start) in std::iter::zip(merges, &starts) {
            let below = |start: &Vec<u8>| {
                folder.strip_prefix(&start[..]).is_some_and(|rest| rest.is_empty() || rest[0] == b'/' || start == b"/")
            };
            if start.as_ref().is_some_and(below) {
                next.read(merge, folder, whole, Base::Here(Arc::from(if at == 0 { &b""[..] } else { folder })), own)?;
            }
        }
        if !next.lists.is_empty() || !next.unread.is_empty() {
            scope = Some(Arc::new(next));
        }
    }
    Ok(scope)
}
impl Scope {
    /// The files that are there and could not be read, here and in the folders above.
    pub fn unread(&self) -> impl Iterator<Item = &(Vec<u8>, i32)> {
        std::iter::successors(Some(self), |scope| scope.up.as_deref()).flat_map(|scope| &scope.unread)
    }
    fn read(&mut self, merge: &Arc<Merge>, folder: &[u8], root: &[u8], base: Base, own: bool) -> Result<(), Quit> {
        let path = [folder, b"/", &merge.name].concat();
        let (text, it) = match text_in(&path, own, Want::Rules) {
            Ok(found) => found,
            Err(e) => {
                if !matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) {
                    self.unread.push((path, e.raw_os_error().unwrap_or(0)));
                }
                return Ok(());
            }
        };
        let mut rules = Rules::default();
        let mut reading = Reading { base, how: merge.how, place: None, folder: Some((folder, root)), cleared: false, nul: merge.nul, own, by: None };
        rules.text(&text, &path, Way::Filter, &mut reading, Some(&Opened { it, by: None }))?;
        self.more.extend(rules.merges().cloned());
        self.lists.push((merge.clone(), rules.list, reading.cleared));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{matches, Ask, Rules, Side, Way, DEEP};

    const NAMES: [(&str, bool); 11] = [
        ("a", false), ("a.o", false), ("b", false), ("c", false), ("CVS", true), ("d", true), ("d/a", false),
        ("d/b", false), ("d/e", true), ("d/e/a", false), ("d/e/f", false),
    ];
    /// What each rule left of those names in the original.
    #[test]
    fn rules_choose_names() {
        for (rule, left) in [
            ("- a", "a.o b c CVS d d/b d/e d/e/f"), ("-! a", "a"), ("-! */", "CVS d d/e"),
            ("- d/a", "a a.o b c CVS d d/b d/e d/e/a d/e/f"), ("- d/***", "a a.o b c CVS"),
            ("- d/**", "a a.o b c CVS d"), ("- */a", "a a.o b c CVS d d/b d/e d/e/f"),
            ("- **/a", "a.o b c CVS d d/b d/e d/e/f"), ("- **a", "a.o b c CVS d d/b d/e d/e/f"),
            ("- a/", "a a.o b c CVS d d/a d/b d/e d/e/a d/e/f"), ("- [!ab]", "a a.o b CVS"),
            ("- [[:alpha:]]", "a.o CVS"), ("- /*/a", "a a.o b c CVS d d/b d/e d/e/a d/e/f"),
            ("- /d/**/a", "a a.o b c CVS d d/a d/b d/e d/e/f"), ("- d/**/a", "a a.o b c CVS d d/a d/b d/e d/e/f"),
            ("- d/**a", "a a.o b c CVS d d/b d/e d/e/f"), ("- **/e/**", "a a.o b c CVS d d/a d/b d/e"),
            ("-/ s/d/a", "a a.o b c CVS d d/b d/e d/e/a d/e/f"), ("-/ /w/s/a", "a.o b c CVS d d/a d/b d/e d/e/a d/e/f"),
            ("- [a-b]*", "c CVS d d/e d/e/f"), ("- [\\]a]", "a.o b c CVS d d/b d/e d/e/f"),
            ("- [a\\-c]", "a.o b CVS d d/b d/e d/e/f"), ("- \\a*", "b c CVS d d/b d/e d/e/f"),
            ("-C", "a b c d d/a d/b d/e d/e/a d/e/f"),
        ] {
            let mut rules = Rules::default();
            rules.add(rule.as_bytes(), Way::Filter, false).unwrap_or_else(|quit| panic!("{rule}: {}", quit.said));
            let ask = Ask { side: Side::Sender, root: b"/w/s", scope: None, dying: false, excluded: false };
            let mut gone: Vec<&str> = Vec::new();
            let mut kept = Vec::new();
            for (name, folder) in NAMES {
                if gone.iter().any(|dir| name.strip_prefix(dir).is_some_and(|rest| rest.starts_with('/'))) {
                    continue;
                }
                match rules.takes(&ask, name.as_bytes(), folder) {
                    true => kept.push(name),
                    false => gone.push(name),
                }
            }
            assert_eq!(kept.join(" "), left, "{rule}");
        }
    }
    /// Files that name one another have an end: a ring is refused, and a long chain is right, also on the stack of a thread.
    #[test]
    fn files_name_one_another() {
        let lab = std::env::temp_dir().join(format!("rsync-chain-{}", std::process::id()));
        std::fs::create_dir(&lab).unwrap();
        let name = |n: usize| lab.join(n.to_string()).into_os_string().into_encoded_bytes();
        let write = |n: usize, text: &[u8]| std::fs::write(lab.join(n.to_string()), text).unwrap();
        let last = DEEP - 1;
        for n in 0..last {
            write(n, &[b". ", &name(n + 1)[..], b"\n- a\n"].concat());
        }
        let status = |n: usize| {
            let first = name(n);
            let all = std::thread::spawn(move || {
                let mut rules = Rules::default();
                rules.file(&first, Way::Filter, false).map(|()| rules.list.len()).map_err(|quit| quit.code)
            });
            all.join().unwrap()
        };
        write(last, b"- b\n");
        assert_eq!(status(0), Ok(DEEP));
        // A file can hold itself as patterns.
        write(last, &[b".- ", &name(last)[..], b"\n"].concat());
        assert_eq!(status(last), Ok(1));
        for to in [last - 1, last] {
            write(last, &[b". ", &name(to)[..], b"\n"].concat());
            assert_eq!(status(last - 1), Err(11));
        }
        std::fs::remove_dir_all(&lab).unwrap();
    }
    #[test]
    fn wildcards() {
        for (pattern, text, yes) in [
            ("a*b*c", "aXbYbZc", true), ("*", "a/b", false), ("**", "a/b", true), ("a**c", "a/b/c", true), ("[a", "a", false),
            ("*.o", "x.oo", false), ("**/x/*", "a/x/b", true), ("**/x/*", "a/x/b/c", false), ("?", "/", false),
        ] {
            assert_eq!(matches(pattern.as_bytes(), text.as_bytes()), yes, "{pattern} {text}");
        }
    }
}
