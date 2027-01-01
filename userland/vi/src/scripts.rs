//! The indents of makefiles and of Vim script, where the first word of a line says what it is.
//! What these words are is from POSIX.1-2024 make, the manual of GNU make, and Vim's reference
//! manual; where the lines go is from what Debian's Vim was measured to do with samples of our own.
use bu_lines::Columns;

fn blanks(line: &[u8]) -> usize {
    line.iter().take_while(|b| b" \t".contains(b)).count()
}
fn word(text: &[u8]) -> &[u8] {
    let part = |b: &&u8| b.is_ascii_alphanumeric() || **b == b'_';
    &text[..text.iter().take_while(part).count()]
}

pub(crate) struct Make {
    columns: Columns,
    shift: isize,
    /// The commands of a rule can come next.
    rule: bool,
    /// The last line goes on, and the next one goes here.
    along: Option<isize>,
    /// The columns of the conditions that are open.
    open: Vec<isize>,
    /// Between define and endef.
    text: bool,
}

/// What a line of a makefile is.
#[derive(PartialEq)]
enum Part {
    /// The start of a condition, another part of one, and its end.
    If,
    Else,
    Endif,
    /// Another word that make itself knows, or a variable.
    Word,
    Variable,
    Rule,
    Other,
}

impl Part {
    fn of(text: &[u8]) -> Self {
        let first = text.strip_prefix(b"-").unwrap_or(text);
        let named = word(first);
        let apart = first.get(named.len()).is_none_or(|b| b" \t(#".contains(b));
        match named {
            b"ifeq" | b"ifneq" | b"ifdef" | b"ifndef" if apart => return Self::If,
            b"else" if apart => return Self::Else,
            b"endif" if apart => return Self::Endif,
            b"include" | b"sinclude" | b"define" | b"endef" | b"export" | b"unexport"
            | b"override" | b"vpath" | b"undefine"
                if apart =>
            {
                return Self::Word
            }
            _ => {}
        }
        // Names of targets and of variables can have others in them, as in $(A).o: b.c.
        let mut depth = 0;
        for (at, b) in text.iter().enumerate() {
            match b {
                b'(' | b'{' => depth += 1,
                b')' | b'}' => depth -= 1,
                b'#' | b'"' | b'\'' | b';' | b'&' | b'|' if depth == 0 => return Self::Other,
                b'=' if depth == 0 => return Self::Variable,
                b':' if depth == 0 => {
                    let colons = text[at..].iter().take_while(|b| **b == b':').count();
                    return match text.get(at + colons) {
                        Some(b'=') => Self::Variable,
                        _ => Self::Rule,
                    };
                }
                _ => {}
            }
        }
        Self::Other
    }
}

impl Make {
    pub(crate) fn new(columns: Columns, shift: isize) -> Self {
        Self {
            columns,
            shift,
            rule: false,
            along: None,
            open: Vec::new(),
            text: false,
        }
    }
    fn level(&self) -> isize {
        self.open.last().map_or(0, |column| column + self.shift)
    }
    fn tab(&self) -> isize {
        self.columns.width(b"\t") as isize
    }
    pub(crate) fn in_text(&self) -> bool {
        self.text
    }
    pub(crate) fn read(&mut self, line: &[u8]) {
        let from = blanks(line);
        let text = line[from..].trim_ascii_end();
        let goes_on = text.ends_with(b"\\") && !text.ends_with(b"\\\\");
        let indent = self.columns.width(&line[..from]) as isize;
        if self.text {
            self.text = !(word(text) == b"endef");
            return;
        }
        if let Some(along) = self.along {
            self.along = goes_on.then_some(along);
            return;
        }
        if text.is_empty() {
            self.rule = false;
            return;
        }
        if line[0] == b'\t' && self.rule {
            self.along = goes_on.then_some(indent + self.shift);
            return;
        }
        if text[0] == b'#' {
            return;
        }
        let part = Part::of(text);
        let mut place = indent + self.shift;
        match part {
            Part::If => self.open.push(indent),
            Part::Endif => drop(self.open.pop()),
            Part::Else => {}
            Part::Word => {
                self.text = word(text) == b"define" || text.starts_with(b"override define");
                self.rule = false;
            }
            Part::Variable => {
                self.rule = false;
                // The values of a list go below the first one.
                let sign = line
                    .iter()
                    .position(|b| *b == b'=')
                    .map_or(from, |at| at + 1);
                let value = sign + blanks(&line[sign..]);
                if value + 1 < line.trim_ascii_end().len() {
                    place = self.columns.width(&line[..value]) as isize;
                }
            }
            Part::Rule => self.rule = true,
            Part::Other => {}
        }
        self.along = goes_on.then_some(place);
    }
    pub(crate) fn indent(&self, text: &[u8], now: isize, typed: bool) -> Option<isize> {
        if self.text {
            return (word(text) == b"endef").then_some(0);
        }
        if self.along.is_some() {
            return self.along;
        }
        let part = Part::of(text);
        match part {
            // The shell has these words too, in commands, which start with a tab.
            Part::If | Part::Else | Part::Endif if self.rule && !typed && now >= self.tab() => {
                return Some(now)
            }
            Part::If => return Some(if self.rule { 0 } else { self.level() }),
            Part::Else | Part::Endif => return Some(self.open.last().copied().unwrap_or(0)),
            _ => {}
        }
        // The colon of a new rule was typed just now.
        let rule = typed && part == Part::Rule && text.ends_with(b":") && !text.contains(&b' ');
        if !self.rule || rule {
            return Some(self.level());
        }
        // A tab in front would make a command of it.
        let own = !typed && now < self.tab() && part != Part::Other || text.starts_with(b"#");
        Some(if own { 0 } else { self.tab() })
    }
}

pub(crate) struct Script {
    columns: Columns,
    shift: isize,
    /// The blocks that are open, each with its kind and the indent of its line.
    open: Vec<(Block, isize)>,
    /// Where the next line goes, and the indent of the last one that is not a part of another.
    next: isize,
    line: isize,
    /// The last line ended with an operator, and its statement goes on.
    goes_on: bool,
    /// The text that an assignment such as =<< END has, and whether blanks can be before its end.
    text: Option<(Vec<u8>, bool)>,
}

#[derive(Clone, Copy, PartialEq)]
enum Block {
    If,
    Loop,
    Try,
    Function,
    Group,
    Bracket,
}

/// What the first word of a command does.
#[derive(Clone, Copy, PartialEq)]
enum Does {
    Opens(Block),
    /// Another part of a block starts, such as else.
    Parts(Block),
    Closes(Block),
    /// The rest of the line belongs to it, commands too.
    Takes,
    Nothing,
}

/// The commands that count here: the letters that a name needs, those that it can have after them,
/// and what it does.
const COMMANDS: [(&str, &str, Does); 32] = [
    ("if", "", Does::Opens(Block::If)),
    ("el", "se", Does::Parts(Block::If)),
    ("elsei", "f", Does::Parts(Block::If)),
    ("en", "dif", Does::Closes(Block::If)),
    ("wh", "ile", Does::Opens(Block::Loop)),
    ("for", "", Does::Opens(Block::Loop)),
    ("endw", "hile", Does::Closes(Block::Loop)),
    ("endfo", "r", Does::Closes(Block::Loop)),
    ("try", "", Does::Opens(Block::Try)),
    ("cat", "ch", Does::Parts(Block::Try)),
    ("fina", "lly", Does::Parts(Block::Try)),
    ("endt", "ry", Does::Closes(Block::Try)),
    ("fu", "nction", Does::Opens(Block::Function)),
    ("def", "", Does::Opens(Block::Function)),
    ("class", "", Does::Opens(Block::Function)),
    ("interface", "", Does::Opens(Block::Function)),
    ("enum", "", Does::Opens(Block::Function)),
    ("endf", "unction", Does::Closes(Block::Function)),
    ("enddef", "", Does::Closes(Block::Function)),
    ("endclass", "", Does::Closes(Block::Function)),
    ("endinterface", "", Does::Closes(Block::Function)),
    ("endenum", "", Does::Closes(Block::Function)),
    ("aug", "roup", Does::Opens(Block::Group)),
    ("au", "tocmd", Does::Takes),
    ("com", "mand", Does::Takes),
    ("sy", "ntax", Does::Takes),
    ("hi", "ghlight", Does::Takes),
    ("norm", "al", Does::Takes),
    ("se", "t", Does::Takes),
    ("setl", "ocal", Does::Takes),
    ("setg", "lobal", Does::Takes),
    ("g", "lobal", Does::Takes),
];

/// What a command does, and where what it has starts.
fn command(text: &[u8]) -> (Does, usize) {
    let mut at = text.iter().take_while(|b| b" \t:".contains(b)).count();
    loop {
        let rest = &text[at..];
        let name = word(rest);
        let mut end = at + name.len();
        end += usize::from(text.get(end) == Some(&b'!'));
        let after = end + blanks(&text[end..]);
        // Words that only say how the command after them runs, or whose it is.
        let whole = [
            "silent",
            "sil",
            "export",
            "static",
            "abstract",
            "public",
            "noautocmd",
            "noa",
            "unsilent",
            "legacy",
            "vim9cmd",
        ];
        if after > end && whole.iter().any(|other| other.as_bytes() == name) {
            at = after;
            continue;
        }
        // A map can have the other commands in it.
        let maps = name.len() > 2
            && [&b"map"[..], b"noremap"]
                .iter()
                .any(|end| name.ends_with(end));
        let apart = text.get(after) != Some(&b'=') || text.get(after + 1) == Some(&b'=');
        let found = COMMANDS.iter().find(|(least, more, _)| {
            let more = name
                .strip_prefix(least.as_bytes())
                .map(|rest| more.as_bytes().starts_with(rest));
            more == Some(true)
        });
        return match found {
            _ if maps => (Does::Takes, end),
            Some((.., does)) if apart => (*does, end),
            _ => (Does::Nothing, end),
        };
    }
}

impl Script {
    pub(crate) fn new(columns: Columns, shift: isize) -> Self {
        Self {
            columns,
            shift,
            open: Vec::new(),
            next: 0,
            line: 0,
            goes_on: false,
            text: None,
        }
    }
    pub(crate) fn in_text(&self) -> bool {
        self.text.is_some()
    }
    fn close(&mut self, block: Block) -> Option<isize> {
        let at = self.open.iter().rposition(|(other, _)| *other == block)?;
        let base = self.open[at].1;
        self.open.truncate(at);
        Some(base)
    }
    fn base(&self, block: Block) -> Option<isize> {
        let mut open = self.open.iter().rev();
        open.find(|(other, _)| *other == block)
            .map(|(_, base)| *base)
    }

    pub(crate) fn read(&mut self, line: &[u8]) {
        let from = blanks(line);
        let text = line[from..].trim_ascii_end();
        if let Some((end, deep)) = &self.text {
            if text == end && (*deep || from == 0) {
                self.text = None;
            }
            return;
        }
        if text.is_empty() || text[0] == b'"' || text[0] == b'#' {
            return;
        }
        let along = text[0] == b'\\';
        if std::mem::take(&mut self.goes_on) && !along {
            self.next = self.line;
        } else if !along {
            self.line = self.columns.width(&line[..from]) as isize;
            self.next = self.line;
        }
        let sign = text[text.len() - 1];
        self.goes_on = b"+-*/=.".contains(&sign) && text.len() > 1 && text[text.len() - 2] == b' ';
        let mut at = usize::from(along);
        // The rest of a command that goes on is no command.
        let mut starts = !along || text[1..].trim_ascii_start().starts_with(b"|");
        while at < text.len() {
            if std::mem::take(&mut starts) {
                at += text[at..]
                    .iter()
                    .take_while(|b| b" \t|".contains(b))
                    .count();
                let (does, end) = command(&text[at..]);
                match does {
                    Does::Takes => return,
                    _ if along => {}
                    Does::Opens(Block::Group) => {
                        let name = text[at + end..].trim_ascii();
                        match name.eq_ignore_ascii_case(b"END") {
                            true => drop(self.close(Block::Group)),
                            false => self.opens(Block::Group),
                        }
                        return;
                    }
                    // Without parentheses it shows a function.
                    Does::Opens(Block::Function)
                        if word(&text[at..]).starts_with(b"fu") && !text.contains(&b'(') => {}
                    Does::Opens(block) => self.opens(block),
                    Does::Parts(_) => self.next = self.line + self.shift,
                    Does::Closes(block) => {
                        if let Some(base) = self.close(block) {
                            self.next = base;
                        }
                    }
                    Does::Nothing => {}
                }
                at += end;
                continue;
            }
            let rest = &text[at..];
            at += match rest[0] {
                b'\'' | b'"' => match rest[1..].iter().position(|b| *b == rest[0]) {
                    Some(_) if rest[0] == b'"' => string_end(rest),
                    Some(end) => end + 2,
                    // A comment starts here.
                    None => break,
                },
                b'#' if at > 0 && text[at - 1] == b' ' && rest.get(1) == Some(&b' ') => break,
                b'|' if rest.starts_with(b"||") => 2,
                b'|' => {
                    starts = true;
                    1
                }
                b'(' | b'[' | b'{' => {
                    // Measured: what a function takes goes two lines deeper.
                    let twice = rest[0] == b'(' && command(text).0 == Does::Opens(Block::Function);
                    self.open.push((Block::Bracket, self.line));
                    self.next = self.line + self.shift * if twice { 2 } else { 1 };
                    1
                }
                b')' | b']' | b'}' => {
                    if let Some(base) = self.close(Block::Bracket) {
                        // The line that had the bracket can have opened something else too.
                        let own = self.open.last().is_some_and(|(_, line)| *line == base);
                        self.next = base + if own { self.shift } else { 0 };
                    }
                    1
                }
                b'=' if rest.starts_with(b"=<<") => {
                    let words = rest[3..]
                        .split(|b| *b == b' ')
                        .filter(|word| !word.is_empty());
                    let words: Vec<_> = words.collect();
                    if let Some(end) = words.last() {
                        self.text = Some((end.to_vec(), words.contains(&&b"trim"[..])));
                    }
                    return;
                }
                _ => 1,
            };
        }
    }
    fn opens(&mut self, block: Block) {
        self.open.push((block, self.line));
        self.next = self.line + self.shift;
    }

    pub(crate) fn indent(&self, text: &[u8]) -> Option<isize> {
        if let Some((end, deep)) = &self.text {
            return (text == end).then_some(if *deep { self.line } else { 0 });
        }
        if text.starts_with(b"\\") || text.starts_with(b"\"\\ ") {
            return Some(self.line + 3 * self.shift);
        }
        let base = match command(text) {
            (Does::Parts(block) | Does::Closes(block), _) => self.base(block),
            (Does::Opens(Block::Group), end)
                if text[end..].trim_ascii().eq_ignore_ascii_case(b"END") =>
            {
                self.base(Block::Group)
            }
            _ if text.first().is_some_and(|b| b")]}".contains(b)) => self.base(Block::Bracket),
            _ => None,
        };
        let more = if self.goes_on { self.shift } else { 0 };
        Some(base.unwrap_or(self.next + more))
    }
}

/// How long a string is, in which a backslash takes a mark.
fn string_end(rest: &[u8]) -> usize {
    let mut at = 1;
    while at < rest.len() && rest[at] != b'"' {
        at += 1 + usize::from(rest[at] == b'\\');
    }
    (at + 1).min(rest.len())
}
