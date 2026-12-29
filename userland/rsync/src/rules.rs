//! The filter rules: how they are written, how they are sent, and what they match.
use crate::say::{Quit, Shown};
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
}
/// A file with rules, which each folder can have.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Merge {
    /// The name in the folder, and the folder above the transfer where the search begins.
    name: Vec<u8>,
    from: Option<Vec<u8>>,
    how: How,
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
}
/// The rules that the files in a folder of the transfer, and in those above it, gave.
#[derive(Debug, Default)]
pub struct Scope {
    up: Option<Arc<Scope>>,
    /// The files that are looked for below, too, because a rule of a file named them.
    more: Vec<Arc<Merge>>,
    lists: Vec<(Arc<Merge>, Vec<Rule>, bool)>,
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
        let hit = match (anchored, pattern.strip_suffix(b"/***")) {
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

/// Where rules come from while they are read.
struct Reading<'a> {
    base: Base,
    how: How,
    /// The name of the file and the line, for a message.
    place: Option<(&'a [u8], usize)>,
    /// The folder that the names of files in a merge file begin at.
    folder: Option<&'a [u8]>,
    /// A `!` was read: what the folders above say does not count.
    cleared: bool,
}
impl Rules {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
    fn plain() -> Reading<'static> {
        let base = Base::Transfer(Arc::from(&b""[..]));
        Reading { base, how: How::default(), place: None, folder: None, cleared: false }
    }
    pub fn add(&mut self, text: &[u8], way: Way) -> Result<(), Quit> {
        let mut reading = Self::plain();
        self.one(text, way, &mut reading)
    }
    /// The rules of --exclude-from and --include-from, or `.` in a rule.
    pub fn file(&mut self, name: &[u8], way: Way, nul: bool) -> Result<(), Quit> {
        let mut reading = Self::plain();
        self.from_file(name, way, nul, &mut reading)
    }
    fn from_file(&mut self, name: &[u8], way: Way, nul: bool, reading: &mut Reading<'_>) -> Result<(), Quit> {
        let mut text = Vec::new();
        let result = match name {
            b"-" => io::stdin().read_to_end(&mut text),
            name => std::fs::File::open(bu_sys::os_str(name)).and_then(|mut file| file.read_to_end(&mut text)),
        };
        if let Err(e) = result {
            let (reason, number) = (bu_sys::errno::reason(&e), e.raw_os_error().unwrap_or(0));
            let text = format!("rsync: [client] failed to open exclude file {}: {reason} ({number})", Shown(name));
            return Err(Quit::saying(11, "exclude.c(1719)", text));
        }
        self.text(&text, name, way, nul, reading)
    }
    fn text(&mut self, text: &[u8], name: &[u8], way: Way, nul: bool, reading: &mut Reading<'_>) -> Result<(), Quit> {
        let how = reading.how;
        if how.words {
            let mut words = text.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty());
            while let Some(word) = words.next() {
                let mut word = word.to_vec();
                if how.only.is_none() && !how.cvs && way == Way::Filter && word != b"!" {
                    // The space behind the prefix does not end the word.
                    if let Some(next) = words.next() {
                        word.push(b' ');
                        word.extend_from_slice(next);
                    }
                }
                self.one(&word, way, reading)?;
            }
            return Ok(());
        }
        for (i, line) in text.split(|b| if nul { *b == 0 } else { matches!(b, b'\n' | b'\r') }).enumerate() {
            if line.is_empty() || !nul && matches!(line[0], b'#' | b';') {
                continue;
            }
            self.one(line, way, &mut Reading {
                base: reading.base.clone(),
                how,
                place: Some((name, i + 1)),
                folder: reading.folder,
                cleared: false,
            })?;
            reading.cleared |= line == b"!" || way == Way::Filter && how.only.is_none() && line == b"clear";
        }
        Ok(())
    }
    /// Take one rule.
    fn one(&mut self, text: &[u8], way: Way, reading: &mut Reading<'_>) -> Result<(), Quit> {
        let named = || match reading.place {
            Some((file, line)) => format!("<rule from {} line {line}>", Shown(file)),
            None => Shown(text).to_string(),
        };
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
        let mut all_cvs = false;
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
                b'C' if merge => (how.cvs, how.alone, how.words, how.only) = (true, true, true, Some(false)),
                b'C' => all_cvs = true,
                b'-' if merge => how.only = Some(false),
                b'+' if merge => how.only = Some(true),
                b'e' if merge => how.hidden = true,
                b'n' if merge => how.alone = true,
                b'w' if merge => how.words = true,
                _ => {
                    let mark = char::from(*mark);
                    let text = format!("invalid modifier '{mark}' at position {at} in filter rule: {}", named());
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
        if all_cvs {
            self.cvs();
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
                base: reading.base.clone(), how, place: None, folder: reading.folder, cleared: false,
            };
            let joined = match reading.folder {
                Some(folder) if !pattern.starts_with(b"/") => [folder, b"/", pattern].concat(),
                _ => pattern.to_vec(),
            };
            return self.from_file(&joined, Way::Filter, false, &mut inner);
        }
        let from = (name.len() < pattern.len()).then(|| pattern[..pattern.len() - name.len()].to_vec());
        let marks = how.marks;
        let merge = Merge { name: name.to_vec(), from, how };
        self.list.push(Rule { include: false, marks, pattern: pattern.to_vec(), kind: Kind::PerFolder(Arc::new(merge)) });
        Ok(())
    }
    /// Take a rule as a client sent it.
    pub fn learn(&mut self, rule: &[u8], protocol: i32) -> Result<(), Quit> {
        self.add(rule, if protocol >= 29 { Way::Filter } else { Way::Exclude })
    }
    /// The names that CVS leaves out, those of the user, and those of CVSIGNORE.
    fn cvs(&mut self) {
        let base = Self::plain().base;
        let marks = Marks { perishable: true, ..Marks::default() };
        let mut words = |text: &[u8], marks: Marks| {
            for word in text.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty()) {
                self.list.push(Rule::new(false, marks, word, &base));
            }
        };
        words(CVS, marks);
        if let Some(home) = std::env::var_os("HOME").filter(|home| !home.is_empty()) {
            words(&std::fs::read(std::path::Path::new(&home).join(".cvsignore")).unwrap_or_default(), marks);
        }
        if let Some(more) = std::env::var_os("CVSIGNORE") {
            words(more.as_encoded_bytes(), marks);
        }
    }
    /// What -C adds behind all other rules.
    pub fn add_cvs(&mut self) -> Result<(), Quit> {
        self.add(b":C", Way::Filter)?;
        self.cvs();
        Ok(())
    }

    /// The first rule that says something decides: true to take NAME, and false to leave it out.
    pub fn say(&self, ask: &Ask<'_>, name: &[u8], folder: bool) -> Option<bool> {
        if self.list.is_empty() {
            return None;
        }
        first(&self.list, ask, name, folder)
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
            Kind::Match { .. } => None,
        })
    }
    /// The rules above the folder ROOT of this computer, where the transfer begins.
    pub fn above(&self, root: &[u8]) -> Result<Option<Arc<Scope>>, Quit> {
        let mut scope: Option<Arc<Scope>> = None;
        let whole = std::fs::canonicalize(bu_sys::os_str(root)).unwrap_or_default();
        let whole = whole.as_os_str().as_encoded_bytes();
        let starts: Vec<Option<Vec<u8>>> = self
            .merges()
            .map(|merge| {
                let from = merge.from.as_ref()?;
                let start = match from.starts_with(b"/") {
                    true => from.clone(),
                    false => [whole, b"/", from].concat(),
                };
                let start = std::fs::canonicalize(bu_sys::os_str(&start)).ok()?.into_os_string().into_encoded_bytes();
                Some(start)
            })
            .collect();
        if starts.iter().all(Option::is_none) {
            return Ok(None);
        }
        let mut ends: Vec<usize> = whole.iter().enumerate().filter(|(_, b)| **b == b'/').map(|(at, _)| at).collect();
        ends.dedup();
        for end in ends {
            let folder = if end == 0 { &b"/"[..] } else { &whole[..end] };
            let mut next = Scope { up: scope.clone(), ..Scope::default() };
            for (merge, start) in std::iter::zip(self.merges(), &starts) {
                if start.as_ref().is_some_and(|start| folder.starts_with(start)) {
                    let at = Base::Here(Arc::from(if end == 0 { &b""[..] } else { folder }));
                    next.read(merge, folder, at)?;
                }
            }
            if !next.lists.is_empty() {
                scope = Some(Arc::new(next));
            }
        }
        Ok(scope)
    }
    /// The rules in the folder PATH, which is NAME in the transfer, on top of those above it.
    pub fn enter(&self, up: Option<&Arc<Scope>>, path: &[u8], name: &[u8]) -> Result<Option<Arc<Scope>>, Quit> {
        let mut next = Scope { up: up.cloned(), ..Scope::default() };
        let name = if name == b"." { b"" } else { name };
        let mut more = Vec::new();
        let mut at = up;
        while let Some(scope) = at {
            more.extend(scope.more.iter().cloned());
            at = scope.up.as_ref();
        }
        for merge in self.merges().chain(&more) {
            next.read(merge, path, Base::Transfer(Arc::from(name)))?;
        }
        Ok(match next.lists.is_empty() {
            true => up.cloned(),
            false => Some(Arc::new(next)),
        })
    }

    /// The texts that a server gets, or an error if it is too old for them.
    pub fn told(&self, protocol: i32, to: Side, excluded: bool) -> Result<Vec<Vec<u8>>, Quit> {
        let mut out = Vec::new();
        for rule in &self.list {
            let marks = &rule.marks;
            let both = !marks.sender && !marks.receiver;
            let counts = match to {
                Side::Sender => both || marks.sender,
                Side::Receiver => both && !excluded || marks.receiver,
            };
            if !counts {
                continue;
            }
            let Kind::Match { .. } = &rule.kind else {
                let Kind::PerFolder(merge) = &rule.kind else { continue };
                let mut text = vec![b':'];
                let how = &merge.how;
                if how.cvs {
                    text.push(b'C');
                } else {
                    let known = [(how.words, b'w'), (how.alone, b'n')];
                    text.extend(how.only.map(|include| if include { b'+' } else { b'-' }));
                    text.extend(known.iter().filter(|(yes, _)| *yes).map(|(_, mark)| *mark));
                }
                text.extend(marks.letters(protocol));
                text.push(b' ');
                text.extend_from_slice(&rule.pattern);
                if protocol < 29 {
                    return Err(modern());
                }
                out.push(text);
                continue;
            };
            let letters = marks.letters(protocol);
            if protocol < 29 {
                let side = marks.sender || marks.receiver;
                if marks.absolute || marks.not || marks.xattr || side {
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
            let mut text = vec![if rule.include { b'+' } else { b'-' }];
            text.extend(letters);
            text.push(b' ');
            text.extend_from_slice(&rule.pattern);
            out.push(text);
        }
        Ok(out)
    }
}
fn modern() -> Quit {
    Quit::saying(2, "exclude.c(1949)", "filter rules are too modern for remote rsync.")
}
impl Marks {
    fn letters(&self, protocol: i32) -> impl Iterator<Item = u8> {
        [
            (self.absolute, b'/'),
            (self.not, b'!'),
            (self.sender, b's'),
            (self.receiver, b'r'),
            (self.xattr, b'x'),
            (self.perishable && protocol >= 30, b'p'),
        ]
        .into_iter()
        .filter(|(yes, _)| *yes)
        .map(|(_, mark)| mark)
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
fn first(rules: &[Rule], ask: &Ask<'_>, name: &[u8], folder: bool) -> Option<bool> {
    for rule in rules {
        let Kind::PerFolder(merge) = &rule.kind else {
            if rule.counts(ask.side, ask.dying, ask.excluded) && rule.hits(name, folder, ask.root) {
                return Some(rule.include);
            }
            continue;
        };
        let mut at = ask.scope;
        while let Some(scope) = at {
            if let Some((_, rules, cleared)) = scope.lists.iter().find(|(one, ..)| one == merge) {
                if let Some(said) = first(rules, ask, name, folder) {
                    return Some(said);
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
impl Scope {
    fn read(&mut self, merge: &Arc<Merge>, folder: &[u8], base: Base) -> Result<(), Quit> {
        let path = [folder, b"/", &merge.name].concat();
        let Ok(text) = std::fs::read(bu_sys::os_str(&path)) else {
            return Ok(());
        };
        let mut rules = Rules::default();
        let mut reading = Reading { base, how: merge.how, place: None, folder: Some(folder), cleared: false };
        rules.text(&text, &path, Way::Filter, false, &mut reading)?;
        self.more.extend(rules.merges().cloned());
        self.lists.push((merge.clone(), rules.list, reading.cleared));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{matches, Ask, Rules, Side, Way};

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
            rules.add(rule.as_bytes(), Way::Filter).unwrap_or_else(|quit| panic!("{rule}: {}", quit.said));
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
