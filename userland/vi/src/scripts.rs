//! The indents of Vim script, where the first word of a line says what it is. What these words are
//! is from Vim's reference manual; where the lines go is from what Debian's Vim was measured to do with samples of our own.
use crate::texts::{string_end, Below, Here, PARTS};
use bu_lines::{interrupted, Columns};

fn blanks(line: &[u8]) -> usize {
    line.iter().take_while(|b| b" \t".contains(b)).count()
}
fn word(text: &[u8]) -> &[u8] {
    let part = |b: &&u8| b.is_ascii_alphanumeric() || **b == b'_';
    &text[..text.iter().take_while(part).count()]
}

pub(crate) struct Script {
    columns: Columns,
    shift: isize,
    /// The blocks that are open, each with its kind and the indent of its line.
    open: Vec<(Block, isize)>,
    /// Where those of each kind are among them.
    places: [Vec<usize>; 6],
    /// Where the next line goes, and the indent of the last one that is not a part of another.
    next: isize,
    line: isize,
    /// The last line ended with an operator, and its statement goes on.
    goes_on: bool,
    /// The text that a command such as let x =<< END, lua << END, or append has, and whether
    /// blanks can be before its end.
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

/// The commands for other languages, which can have a text in their language after <<, with the
/// letters that a name can have after those that it needs.
const LANGUAGES: [(&str, &str); 10] = [
    ("lua", ""),
    ("mz", "scheme"),
    ("pe", "rl"),
    ("py", "thon"),
    ("py3", ""),
    ("python3", ""),
    ("pyx", ""),
    ("pythonx", ""),
    ("rub", "y"),
    ("tc", "l"),
];
/// Those whose text starts in the next line, and ends with a dot.
const TYPED: [(&str, &str); 3] = [("a", "ppend"), ("i", "nsert"), ("c", "hange")];

/// Whether a command has one of some names.
fn is_named(name: &[u8], (least, more): (&str, &str)) -> bool {
    let rest = name.strip_prefix(least.as_bytes());
    rest.is_some_and(|rest| more.as_bytes().starts_with(rest))
}
/// The word that ends a text, and whether blanks can be before it, from what comes after <<.
/// Without one a dot ends it, if the command can have that.
fn marker(rest: &[u8], dot: bool) -> Option<(Vec<u8>, bool)> {
    let mut words = rest.split(|b| b" \t".contains(b));
    let mut trims = false;
    let end = words.find(|word| {
        trims |= *word == b"trim";
        !matches!(*word, b"" | b"trim" | b"eval")
    });
    let end = end.or(dot.then_some(b"."))?;
    Some((end.to_vec(), trims))
}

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
        let mut commands = COMMANDS.iter();
        let found = commands.find(|(least, more, _)| is_named(name, (least, more)));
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
            places: Default::default(),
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
        let at = *self.places[block as usize].last()?;
        let base = self.open[at].1;
        for (other, _) in self.open.drain(at..) {
            self.places[other as usize].pop();
        }
        Some(base)
    }
    fn base(&self, block: Block) -> Option<isize> {
        let at = self.places[block as usize].last()?;
        Some(self.open[*at].1)
    }
    fn push(&mut self, block: Block) {
        self.places[block as usize].push(self.open.len());
        self.open.push((block, self.line));
    }
    /// Whether a line ends the text that is open.
    fn ends(&self, line: &[u8]) -> bool {
        self.text.as_ref().is_some_and(|(end, deep)| {
            let from = if *deep { blanks(line) } else { 0 };
            line[from..] == end[..]
        })
    }

    pub(crate) fn read(&mut self, line: &[u8], below: Below) {
        if self.text.is_some() {
            if self.ends(line) {
                self.text = None;
            }
            return;
        }
        let from = blanks(line);
        let text = line[from..].trim_ascii_end();
        if text.is_empty() || text[0] == b'"' || text[0] == b'#' {
            return;
        }
        let along = text[0] == b'\\';
        let goes_on = std::mem::take(&mut self.goes_on);
        // A name alone in a list is no command.
        let bracket = self
            .open
            .last()
            .is_some_and(|(block, _)| *block == Block::Bracket);
        let alone = !along && !goes_on && !bracket;
        if goes_on && !along {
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
        // Measured: what a function takes goes two lines deeper.
        let takes = command(text).0 == Does::Opens(Block::Function);
        let calls = text.contains(&b'(');
        let mut parts = 0;
        while at < text.len() {
            parts += 1;
            if parts % PARTS == 0 && interrupted() {
                return;
            }
            if std::mem::take(&mut starts) {
                at += text[at..]
                    .iter()
                    .take_while(|b| b" \t|".contains(b))
                    .count();
                let (does, end) = command(&text[at..]);
                let before = text[at..at + end].trim_ascii_end();
                let before = before.strip_suffix(b"!").unwrap_or(before);
                let letters = before.iter().rev();
                let name = letters.take_while(|b| b.is_ascii_alphanumeric()).count();
                let name = &before[before.len() - name..];
                let rest = text[at + end..].trim_ascii_start();
                if let Some(rest) = rest.strip_prefix(b"<<") {
                    if LANGUAGES.iter().any(|known| is_named(name, *known)) {
                        if self.takes(marker(rest, true), below) {
                            return;
                        }
                    }
                }
                let types = alone && rest.is_empty() && below.has(b".");
                if types && TYPED.iter().any(|known| is_named(name, *known)) {
                    self.text = Some((b".".to_vec(), false));
                    return;
                }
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
                        if word(&text[at..]).starts_with(b"fu") && !calls => {}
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
                    Some(_) if rest[0] == b'"' => {
                        string_end(&rest[1..], b"\"").map_or(rest.len(), |end| end + 1)
                    }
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
                    let twice = rest[0] == b'(' && takes;
                    self.push(Block::Bracket);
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
                    if self.takes(marker(&rest[3..], false), below) {
                        return;
                    }
                    3
                }
                _ => 1,
            };
        }
    }
    /// A command can have a text, if that ends below.
    fn takes(&mut self, text: Option<(Vec<u8>, bool)>, below: Below) -> bool {
        let ends = |(end, deep): &(Vec<u8>, bool)| {
            let here = Here::new(end, if *deep { b" \t" } else { b"" });
            below.here(&here, 0).is_some()
        };
        self.text = text.filter(ends);
        self.text.is_some()
    }
    fn opens(&mut self, block: Block) {
        self.push(block);
        self.next = self.line + self.shift;
    }

    /// The indent of a line whose blanks can be in front of it. A word that ends a text with
    /// "trim" goes along with the line of the command.
    pub(crate) fn indent(&self, text: &[u8]) -> Option<isize> {
        if let Some((_, deep)) = &self.text {
            return (*deep && self.ends(text)).then_some(self.line);
        }
        let text = text.trim_ascii();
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
