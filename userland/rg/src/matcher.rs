//! The search for the user's patterns in lines and in whole texts.
use super::options::{Binary, Case, Engine, Options};
use bu_bytes::{find_byte, Charset, Unit};
use bu_pattern::{Around, Flags, Matcher, Parsed};
use bu_regex::{
    literals::Set,
    tree::{Assert, Tree},
};
use std::{ops::Range, sync::Arc};

pub type Captures = Vec<Option<Range<usize>>>;

/// More plain texts than this are looked for by a machine for texts alone.
const FEW: usize = 12;

enum Kind {
    /// There is no pattern at all.
    Never,
    /// The first finds lines, and may find some too many. The second is the pattern.
    Rust(Option<Box<Matcher>>, Box<Matcher>),
    Many(Arc<Set>),
    Perl(Box<bu_pcre::Regex>),
}

/// What each thread makes a search of its own from.
pub struct Plan {
    /// All patterns as one.
    joined: String,
    flags: Flags,
    around: Around,
    crlf: bool,
    null: bool,
    many: Option<Arc<Set>>,
    perl: bool,
    never: bool,
    /// No set takes a CR.
    clean: bool,
    /// A match can go over the end of a line.
    pub multiline: bool,
}

pub struct Finder {
    kind: Kind,
    around: Around,
    crlf: bool,
    /// What ends a line.
    end: u8,
    /// There is a match between any two bytes, also inside a character.
    hollow: bool,
    /// A match starts between two characters, unless there is one between any two bytes.
    unicode: bool,
}

fn is_word(unit: Unit) -> bool {
    unit.scalar().is_some_and(bu_pattern::in_word)
}

/// The text that TREE stands for, if it is one.
fn text(tree: &Tree) -> Option<String> {
    match tree {
        Tree::Char(c) => Some(c.to_string()),
        Tree::Concat(all) => all.iter().map(text).collect(),
        _ => None,
    }
}

/// Whether TREE asks for C alone somewhere.
fn asks(tree: &Tree, c: char) -> bool {
    match tree {
        Tree::Char(one) => *one == c,
        Tree::Set(runs) => runs[..] == [(c, c)],
        Tree::Group(_, tree) | Tree::Repeat { tree, .. } => asks(tree, c),
        Tree::Concat(all) => all.iter().any(|tree| asks(tree, c)),
        Tree::Alternate(all) => {
            let single = |tree: &Tree| matches!(tree, Tree::Char(_));
            !all.iter().all(single) && all.iter().any(|tree| asks(tree, c))
        }
        Tree::Empty | Tree::Assert(_) => false,
    }
}

/// Whether TREE has an assertion that IS says.
fn asserts(tree: &Tree, is: fn(&Assert) -> bool) -> bool {
    match tree {
        Tree::Assert(assert) => is(assert),
        Tree::Group(_, tree) | Tree::Repeat { tree, .. } => asserts(tree, is),
        Tree::Concat(all) | Tree::Alternate(all) => all.iter().any(|tree| asserts(tree, is)),
        _ => false,
    }
}

/// Whether TREE matches nothing at all wherever that is.
fn is_hollow(tree: &Tree) -> bool {
    match tree {
        Tree::Empty => true,
        Tree::Char(_) | Tree::Set(_) | Tree::Assert(_) => false,
        Tree::Group(_, tree) => is_hollow(tree),
        Tree::Repeat { tree, min, .. } => *min == 0 || is_hollow(tree),
        Tree::Concat(all) => all.iter().all(is_hollow),
        Tree::Alternate(all) => all.iter().any(is_hollow),
    }
}

/// An end of a line or text.
fn is_edge(assert: &Assert) -> bool {
    is_end(assert) || matches!(assert, Assert::LineStart | Assert::TextStart)
}

/// The end of a line or text.
fn is_end(assert: &Assert) -> bool {
    matches!(assert, Assert::LineEnd | Assert::TextEnd)
}

/// TREE without its regard to the ends of lines, which matches all that it does.
fn without_ends(tree: Tree) -> Tree {
    let all = |all: Vec<Tree>| all.into_iter().map(without_ends).collect();
    match tree {
        Tree::Assert(Assert::LineEnd | Assert::TextEnd) => Tree::Empty,
        Tree::Group(n, tree) => Tree::Group(n, Box::new(without_ends(*tree))),
        Tree::Concat(trees) => Tree::Concat(all(trees)),
        Tree::Alternate(trees) => Tree::Alternate(all(trees)),
        Tree::Repeat {
            tree,
            min,
            max,
            greedy,
        } => Tree::Repeat {
            tree: Box::new(without_ends(*tree)),
            min,
            max,
            greedy,
        },
        other => other,
    }
}

/// TREE without a CR in its sets. In a line that ends at a CR and an LF, none of them takes one.
fn without_returns(tree: Tree) -> Tree {
    let all = |all: Vec<Tree>| all.into_iter().map(without_returns).collect();
    match tree {
        Tree::Set(runs) => {
            let mut rest = Vec::new();
            for (lo, hi) in runs {
                if !(lo..=hi).contains(&'\r') {
                    rest.push((lo, hi));
                    continue;
                }
                if lo < '\r' {
                    rest.push((lo, '\u{c}'));
                }
                if hi > '\r' {
                    rest.push(('\u{e}', hi));
                }
            }
            Tree::Set(rest)
        }
        Tree::Group(n, tree) => Tree::Group(n, Box::new(without_returns(*tree))),
        Tree::Concat(trees) => Tree::Concat(all(trees)),
        Tree::Alternate(trees) => Tree::Alternate(all(trees)),
        Tree::Repeat {
            tree,
            min,
            max,
            greedy,
        } => Tree::Repeat {
            tree: Box::new(without_returns(*tree)),
            min,
            max,
            greedy,
        },
        other => other,
    }
}

fn too_large(error: bu_regex::Error) -> String {
    match error {
        bu_regex::Error::Limit => "the compiled pattern is too large".to_string(),
        error => format!("{error}"),
    }
}

impl Plan {
    /// A plan for PATTERNS, and the search of the first thread.
    pub fn new(patterns: &[String], o: &Options) -> Result<(Self, Finder), String> {
        let plan = Self::of(patterns, o);
        match o.engine {
            // What the one refuses is for the other.
            Engine::Auto => plan.or_else(|error| {
                let empty = Self::empty(patterns, o);
                empty.with_perl(o, patterns).map_err(|_| error)
            }),
            _ => plan,
        }
    }

    fn empty(patterns: &[String], o: &Options) -> Self {
        Self {
            joined: String::new(),
            flags: Flags {
                icase: o.case == Case::Ignored,
                lines: true,
                dot_all: o.multiline && o.dotall,
                unicode: o.unicode,
                crlf: o.crlf,
                ..Flags::default()
            },
            around: match (o.line, o.word) {
                (true, _) => Around::Lines,
                (_, true) => Around::Words,
                _ => Around::Nothing,
            },
            crlf: o.crlf,
            null: o.null_data,
            many: None,
            perl: o.engine == Engine::Perl,
            never: patterns.is_empty(),
            clean: o.crlf && !o.multiline,
            multiline: false,
        }
    }

    fn of(patterns: &[String], o: &Options) -> Result<(Self, Finder), String> {
        let mut plan = Self::empty(patterns, o);
        if plan.never {
            let finder = plan.finder()?;
            return Ok((plan, finder));
        }
        if o.fixed && patterns.len() > FEW && !plan.perl && !o.multiline && plan.takes_texts() {
            let capital = patterns.iter().any(|p| p.chars().any(char::is_uppercase));
            plan.flags.icase |= o.case == Case::Smart && !capital;
            let clean = |p: &String| !p.is_empty() && !p.contains(['\n', '\r', '\0']);
            if patterns.iter().all(clean) && plan.texts(patterns, plan.flags.icase) {
                let finder = plan.finder()?;
                return Ok((plan, finder));
            }
        }
        let one = |pattern: &String| match o.fixed {
            true => bu_pattern::escape(pattern),
            false => pattern.clone(),
        };
        let each = patterns.iter().map(|p| format!("(?:{})", one(p)));
        plan.joined = each.collect::<Vec<_>>().join("|");
        if plan.perl {
            return plan.with_perl(o, patterns);
        }
        let mut parsed = match Parsed::new(&plan.joined, plan.flags) {
            Ok(parsed) => parsed,
            Err(error) => {
                let mut text = error.explain(&plan.joined);
                if error.perl {
                    text += "\n\nConsider enabling PCRE2 with the --pcre2 flag, which can handle \
                             backreferences\nand look-around.";
                }
                return Err(text);
            }
        };
        if o.case == Case::Smart && parsed.literal && !parsed.capital {
            plan.flags.icase = true;
            let explain = |error: bu_pattern::Error| error.explain(&plan.joined);
            parsed = Parsed::new(&plan.joined, plan.flags).map_err(explain)?;
        }
        let mut banned = vec![('\n', "\\n")];
        if o.crlf {
            banned.push(('\r', "\\r"));
        }
        if o.null_data {
            banned = vec![('\0', "\\0")];
        }
        if let Some((_, name)) = banned.iter().find(|(c, _)| !o.multiline && asks(&parsed.tree, *c)) {
            return Err(format!(
                "the literal \"{name}\" is not allowed in a regex\n\nConsider enabling multiline \
                 mode with the --multiline flag (or -U for short).\nWhen multiline mode is \
                 enabled, new line characters can be matched."
            ));
        }
        if o.binary != Binary::Text && !o.null_data && asks(&parsed.tree, '\0') {
            return Err("pattern contains \"\\0\", which no line can have where a file with a NUL \
                        byte is binary\n\nWith --text (or -a for short) all files are taken for \
                        text."
                .to_string());
        }
        let over = match o.null_data {
            true => parsed.tree.can_have('\0'),
            false => parsed.tree.can_have('\n'),
        } || asserts(&parsed.tree, is_edge);
        plan.multiline = o.multiline && (over || plan.around == Around::Lines);
        if patterns.len() > FEW && !plan.multiline && !parsed.is_bytes() && plan.takes_texts() {
            if let Tree::Alternate(arms) = &parsed.tree {
                let texts: Option<Vec<String>> = arms.iter().map(text).collect();
                let texts = texts.filter(|t| t.len() == patterns.len());
                if texts.is_some_and(|t| !t.iter().any(String::is_empty) && plan.texts(&t, parsed.folds())) {
                    let finder = plan.finder()?;
                    return Ok((plan, finder));
                }
            }
        }
        let finder = plan.finder()?;
        Ok((plan, finder))
    }

    /// Whether a machine for texts alone finds what a pattern would. It knows the cases, the
    /// words, and the lines of UTF-8 text, and that a record without LF is one line.
    fn takes_texts(&self) -> bool {
        self.flags.unicode && !(self.null && self.around == Around::Lines)
    }

    /// Look for TEXTS, if the first of them that matches is also the longest.
    fn texts(&mut self, texts: &[String], icase: bool) -> bool {
        let fold = |text: &str| match icase {
            true => text.chars().map(bu_pattern::fold).collect(),
            false => text.to_string(),
        };
        let mut seen = std::collections::HashSet::new();
        let mut set = Set::with_cases(icase, Charset::Utf8, is_word, bu_pattern::cases);
        for text in texts {
            let text = fold(text);
            let starts = text.char_indices().skip(1).map(|(i, _)| &text[..i]);
            let covered = seen.contains(&text) || starts.into_iter().any(|part| seen.contains(part));
            if covered && self.around != Around::Lines {
                if self.around == Around::Words && !seen.contains(&text) {
                    return false;
                }
                continue;
            }
            set.insert(text.as_bytes());
            seen.insert(text);
        }
        set.finish();
        self.many = Some(Arc::new(set));
        true
    }

    fn with_perl(mut self, o: &Options, patterns: &[String]) -> Result<(Self, Finder), String> {
        self.perl = true;
        let one = |p: &String| match o.fixed {
            true => format!("\\Q{}\\E", p.replace("\\E", "\\E\\\\E\\Q")),
            false => p.clone(),
        };
        self.joined = match patterns {
            [pattern] => one(pattern),
            _ => {
                let all = patterns.iter().map(|p| format!("(?:{})", one(p)));
                all.collect::<Vec<_>>().join("|")
            }
        };
        if o.case == Case::Smart {
            // The letter after a backslash does not count.
            let escaped = |p: &String| bu_pattern::escape(p);
            let text = match o.fixed {
                true => patterns.iter().map(escaped).collect(),
                false => self.joined.clone(),
            };
            let mut chars = text.chars();
            let mut capital = false;
            while let Some(c) = chars.next() {
                capital |= c.is_uppercase();
                if c == '\\' {
                    chars.next();
                }
            }
            self.flags.icase = !capital;
        }
        self.multiline = o.multiline;
        let finder = self.finder()?;
        Ok((self, finder))
    }

    /// A search for one thread.
    pub fn finder(&self) -> Result<Finder, String> {
        let end = if self.null { 0 } else { b'\n' };
        let mut hollow = false;
        let mut unicode = false;
        let kind = if self.never {
            Kind::Never
        } else if let Some(set) = &self.many {
            Kind::Many(Arc::clone(set))
        } else if self.perl {
            let regex = self.compile_perl()?;
            unicode = self.flags.unicode;
            // Is it content with no text between bytes that are no characters?
            let empty = |text: &[u8]| regex.find_at_bytes(text, 1).is_ok_and(|hit| hit == Some(1..1));
            let anywhere = empty(b"\x01\x01") && empty(b"\x01.a") && empty(b"\x01a");
            hollow = empty(b"\xff\xff") && (anywhere || empty(b"a\xff"));
            Kind::Perl(Box::new(regex))
        } else {
            let explain = |error: bu_pattern::Error| error.explain(&self.joined);
            let lines = self.crlf && !self.multiline;
            let parse = || {
                let mut parsed = Parsed::new(&self.joined, self.flags).map_err(explain)?;
                if self.clean {
                    parsed.tree = without_returns(parsed.tree);
                }
                Ok::<_, String>(parsed)
            };
            let parsed = parse()?;
            let mut loose = None;
            hollow = self.around == Around::Nothing && is_hollow(&parsed.tree);
            if lines && (self.around == Around::Lines || asserts(&parsed.tree, is_end)) {
                let mut other = parse()?;
                other.tree = without_ends(other.tree);
                let around = match self.around {
                    Around::Lines => Around::Nothing,
                    around => around,
                };
                loose = Some(Box::new(other.compile(around, false).map_err(too_large)?));
            }
            let whole = parsed.compile(self.around, self.multiline || self.null);
            let whole = whole.map_err(too_large)?;
            unicode = !whole.is_bytes();
            Kind::Rust(loose, Box::new(whole))
        };
        Ok(Finder {
            kind,
            around: self.around,
            crlf: self.crlf && !self.multiline,
            end,
            hollow,
            unicode,
        })
    }

    fn compile_perl(&self) -> Result<bu_pcre::Regex, String> {
        let (before, after) = match self.around {
            Around::Nothing => ("", ""),
            Around::Words => ("(?<!\\w)(?:", ")(?!\\w)"),
            Around::Lines => ("^(?:", ")$"),
        };
        let mut head = String::new();
        if self.flags.unicode {
            head += "(*UCP)";
        }
        head += if self.flags.dot_all { "(?ms)" } else { "(?m)" };
        head += before;
        let pattern = format!("{head}{}{after}", self.joined);
        let options = bu_pcre::Options {
            charset: match self.flags.unicode {
                true => Charset::Utf8,
                false => Charset::Bytes,
            },
            icase: self.flags.icase,
            whole: false,
        };
        bu_pcre::Regex::with_options(pattern.as_bytes(), options)
            .map_err(|error| format!("PCRE2: error compiling pattern: {error}"))
    }
}

impl Finder {
    /// LINE without a CR at its end, if that is part of the end.
    fn cut<'a>(&self, line: &'a [u8]) -> &'a [u8] {
        match self.crlf {
            true => line.strip_suffix(b"\r").unwrap_or(line),
            false => line,
        }
    }

    /// The first line of BLOCK with a match, without its end. FROM is where a line starts, and
    /// BLOCK ends with the end of one.
    pub fn line(&self, block: &[u8], mut from: usize) -> Result<Option<Range<usize>>, String> {
        let fast = self.end == b'\n';
        loop {
            let found = match &self.kind {
                Kind::Never => return Ok(None),
                Kind::Rust(None, all) if fast => {
                    return all.union().line(block, from).map_err(too_large)
                }
                Kind::Rust(Some(loose), _) if fast => {
                    loose.union().line(block, from).map_err(too_large)?
                }
                Kind::Many(set) if fast => {
                    let word = self.around == Around::Words;
                    let exact = self.around == Around::Lines;
                    if !(exact && self.crlf) {
                        return Ok(set.line(block, from, word, exact));
                    }
                    self.next_line(block, from)
                }
                _ => self.next_line(block, from),
            };
            let Some(line) = found else {
                return Ok(None);
            };
            if self.find(&block[line.clone()], 0)?.is_some() {
                return Ok(Some(line));
            }
            from = line.end + 1;
        }
    }

    fn next_line(&self, block: &[u8], from: usize) -> Option<Range<usize>> {
        let rest = block.get(from..).filter(|rest| !rest.is_empty())?;
        Some(from..from + find_byte(rest, self.end).unwrap_or(rest.len()))
    }

    /// How many lines of BLOCK have a match, if that can be told at once.
    pub fn count(&self, block: &[u8]) -> Result<Option<usize>, String> {
        match &self.kind {
            Kind::Rust(None, all) if self.end == b'\n' => {
                all.union().count(block).map(Some).map_err(too_large)
            }
            _ => Ok(None),
        }
    }

    /// The first match in TEXT, which is a line or all of a text, at FROM or later.
    pub fn find(&self, text: &[u8], from: usize) -> Result<Option<Range<usize>>, String> {
        Ok(self.search(text, from, false)?.map(|found| found.0))
    }

    /// The same, with the places of its groups if they are ASKED for.
    pub fn search(
        &self,
        text: &[u8],
        mut from: usize,
        asked: bool,
    ) -> Result<Option<(Range<usize>, Captures)>, String> {
        let text = self.cut(text);
        if from > text.len() {
            return Ok(None);
        }
        while self.unicode && !Charset::Utf8.is_boundary(text, from) {
            if self.hollow {
                return Ok(Some((from..from, Captures::new())));
            }
            from += 1;
        }
        // The start of a match says nothing of where the search for it began (\K, look-behind).
        let found = match &self.kind {
            Kind::Never => None,
            Kind::Rust(_, all) => {
                let found = all.union().find_at_bytes(text, from).map_err(too_large)?;
                if asked && found.is_some() {
                    let groups = all.union().captures_at_bytes(text, from).map_err(too_large)?;
                    return Ok(found.zip(groups));
                }
                found
            }
            Kind::Many(set) => {
                let word = self.around == Around::Words;
                set.find(text, from, word, self.around == Around::Lines)
            }
            Kind::Perl(regex) => {
                let wrong = |error| format!("PCRE2: error matching: {error}");
                if asked {
                    let groups = regex.captures_at_bytes(text, from).map_err(wrong)?;
                    return Ok(groups.and_then(|groups| Some((groups[0].clone()?, groups))));
                }
                regex.find_at_bytes(text, from).map_err(wrong)?
            }
        };
        Ok(found.map(|found| (found, Captures::new())))
    }

    /// The match at or after END, where LAST is where the one before ended.
    pub fn next(
        &self,
        text: &[u8],
        from: usize,
        last: Option<usize>,
        asked: bool,
    ) -> Result<Option<(Range<usize>, Captures)>, String> {
        let found = self.search(text, from, asked)?;
        match found {
            Some((m, _)) if m.is_empty() && Some(m.end) == last => {
                self.search(text, m.end + 1, asked)
            }
            found => Ok(found),
        }
    }

    /// The number of the group with this name.
    pub fn group(&self, name: &str) -> Option<usize> {
        match &self.kind {
            Kind::Rust(_, all) => all.group(name),
            Kind::Perl(regex) => {
                let mut names = regex.named_groups().iter();
                names.find(|group| group.1 == name).map(|group| group.0)
            }
            _ => None,
        }
    }
}
