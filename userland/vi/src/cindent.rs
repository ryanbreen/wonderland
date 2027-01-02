//! The indent of a line of C, and of languages that look like it: the operator =, and the
//! option cindent. Vim's reference manual, indent.txt (C-indenting, cinoptions-values), and
//! what Debian's vi was measured to do where that does not say it.
//!
//! The lines above are read from the start of the outermost block that is open, or from the
//! start of the text, and never changed. What they leave open says where the next line goes:
//! a comment, parentheses, and in each block the statement that has not ended.
use crate::texts::PARTS;
use bu_lines::{interrupted, Columns};
use std::collections::HashSet;
use std::ops::{Deref, DerefMut, Range};

/// The most lines above that are read.
const FARTHEST: usize = 10_000;

/// How the lines are indented.
pub(crate) struct Rules {
    pub(crate) columns: Columns,
    shift: isize,
    /// What cinoptions sets, by its letters.
    lengths: [Option<isize>; 128],
    /// The words after which one statement is indented.
    pub(crate) words: HashSet<Vec<u8>>,
    /// The words that start a part of a class.
    pub(crate) scopes: HashSet<Vec<u8>>,
}

impl Rules {
    pub(crate) fn new(columns: Columns, shift: usize) -> Self {
        Self {
            columns,
            shift: shift as isize,
            lengths: [None; 128],
            words: HashSet::new(),
            scopes: HashSet::new(),
        }
    }

    /// Use cinoptions.
    pub(crate) fn set_lengths(&mut self, text: &[u8]) {
        for (key, tenths, shifts) in bu_lines::lengths(text).unwrap_or_default() {
            let by = if shifts { self.shift } else { 1 };
            self.lengths[usize::from(key)] = Some(tenths * by / 10);
        }
    }

    /// Whether a line so far is a label that ends with a colon.
    pub(crate) fn is_label(&self, text: &[u8]) -> bool {
        matches!(self.label(text), Some(Label::Case(end) | Label::Scope(end) | Label::Name(end))
            if end == text.len())
    }

    fn get(&self, key: u8, default: isize) -> isize {
        self.lengths[usize::from(key)].unwrap_or(default)
    }

    fn label(&self, text: &[u8]) -> Option<Label> {
        let name = word(text);
        if name == b"case" {
            let mut at = name.len();
            while at < text.len() {
                if text[at..].starts_with(b"::") {
                    at += 2;
                } else if text[at] == b':' {
                    return Some(Label::Case(at + 1));
                } else {
                    at += quoted(&text[at..]).unwrap_or(1);
                }
            }
            return None;
        }
        let end = colon(text, name.len()).filter(|_| !name.is_empty())?;
        Some(match () {
            () if name == b"default" => Label::Case(end),
            () if self.scopes.contains(name) => Label::Scope(end),
            () => Label::Name(end),
        })
    }

    /// How far from its start the first name of a declaration is, where it starts with a type.
    /// The names on the lines below go under it.
    fn names(&self, text: &[u8]) -> isize {
        let more = self.get(b'+', self.shift);
        if text.ends_with(b"],") {
            return 0;
        }
        let blanks = |at: usize| at + text[at..].iter().take_while(|b| blank(b)).count();
        let mut at = 0;
        let after = |at: usize| blanks(at + word(&text[at..]).len());
        for marks in [&[&b"static"[..]][..], &[b"struct", b"enum"]] {
            if marks.contains(&word(&text[at..])) {
                at = after(at);
            }
        }
        let long: [&[u8]; 4] = [b"int", b"long", b"short", b"char"];
        if word(&text[at..]) == b"unsigned" && long.contains(&word(&text[after(at)..])) {
            at = after(at);
        }
        let end = at + word(&text[at..]).len();
        match blanks(end) {
            next if end > at && next > end && next < text.len() => self.width(&text[..next]),
            _ => more,
        }
    }

    fn width(&self, text: &[u8]) -> isize {
        self.columns.width(text) as isize
    }
}

/// An open parenthesis.
#[derive(Clone)]
struct Paren {
    row: usize,
    /// Its own column, that of the line's text, and that of what comes after it, if anything.
    col: isize,
    line: isize,
    after: Option<isize>,
    /// How many on its line are open, with this one, and whether the line starts inside one.
    count: isize,
    inside: bool,
    /// The indent of the last line that starts directly in it.
    last: Option<isize>,
    /// It belongs to an if, a for, or a while, and so does the first one on the line.
    condition: bool,
    first: bool,
}

/// What a word such as "if" left to come.
#[derive(Clone, Copy, PartialEq)]
enum Wait {
    /// Its statement. An if can have an else after that.
    If,
    Loop,
    Do,
    /// An else, or the while of a do, unless another statement comes.
    Else,
    While,
}

#[derive(Clone, Copy)]
struct Head {
    wait: Wait,
    col: isize,
    /// Its condition has not come yet.
    open: bool,
}

/// A statement without such a word, which has not ended.
#[derive(Clone, Copy)]
struct Simple {
    col: isize,
    /// The indent of the last line that goes on with it.
    last: Option<isize>,
    /// Its braces have values in them, and not statements.
    values: bool,
    /// Where an = with a [ after it is.
    list: Option<isize>,
    /// Where a line that starts with a comma goes.
    comma: Option<isize>,
    /// Where the names of a declaration go when a comma ends its first line.
    names: isize,
    /// It has no = or ? so far.
    plain: bool,
    /// It is a constructor with initializers, and more than one line has them.
    parts: Option<bool>,
    /// The last line that starts after a comma: its indent, and whether it goes on.
    item: Option<(isize, bool)>,
}

#[derive(Clone, Default)]
struct Block {
    /// The closing brace goes here, and the first statement there.
    base: isize,
    inner: isize,
    values: bool,
    /// Where the last statement that ended started, and the last label.
    before: Option<isize>,
    label: Option<(isize, isize)>,
    /// Where the statement that has not ended started.
    start: Option<isize>,
    heads: Vec<Head>,
    simple: Option<Simple>,
    /// A block has ended on this line, and with it most likely the statement.
    closed: bool,
    /// It is not in braces: each line that starts in it starts a statement.
    outside: bool,
    /// The line of its brace.
    row: usize,
    /// A comma has ended the last item, and not on a line that starts with a brace.
    comma: bool,
}

#[derive(Clone)]
enum Frame {
    Paren(Paren),
    /// A bracket, with the indent of its line, and whether that line ends with it.
    Bracket(isize, bool),
    Block(Block),
}

#[derive(Clone, Copy)]
enum Kind {
    Paren,
    Bracket,
    Braces,
    /// A block that is not in braces.
    Lines,
}

/// What is open, one in the other, and where those of each kind are, so that no look for the
/// last one goes through the others.
#[derive(Default)]
struct Frames {
    all: Vec<Frame>,
    places: [Vec<usize>; 4],
}

impl Frames {
    fn push(&mut self, frame: Frame) {
        let kind = match &frame {
            Frame::Paren(_) => Kind::Paren,
            Frame::Bracket(..) => Kind::Bracket,
            Frame::Block(block) if block.outside => Kind::Lines,
            Frame::Block(_) => Kind::Braces,
        };
        self.places[kind as usize].push(self.all.len());
        self.all.push(frame);
    }
    fn truncate(&mut self, len: usize) {
        self.all.truncate(len);
        for places in &mut self.places {
            while places.last().is_some_and(|&at| at >= len) {
                places.pop();
            }
        }
    }
    fn last_of(&self, kind: Kind) -> Option<usize> {
        self.places[kind as usize].last().copied()
    }
    fn last_block(&self) -> Option<usize> {
        self.last_of(Kind::Braces).max(self.last_of(Kind::Lines))
    }
}

impl Deref for Frames {
    type Target = [Frame];
    fn deref(&self) -> &[Frame] {
        &self.all
    }
}
impl DerefMut for Frames {
    fn deref_mut(&mut self) -> &mut [Frame] {
        &mut self.all
    }
}

/// What is known of the lines outside of all blocks.
#[derive(Clone, Copy, Default)]
struct Outside {
    /// Where the next line goes.
    next: isize,
    /// The last line ended with a comma or a backslash.
    goes_on: bool,
    /// The last line was the head of a function.
    function: bool,
    /// Where a line that starts with a comma goes, after one that starts with a colon.
    list: Option<isize>,
}

struct Comment {
    /// The column of its start, and that of its text on the first line.
    col: isize,
    text: Option<isize>,
    /// The last line in it that has text: its indent, and whether a * starts it.
    last: Option<(isize, bool)>,
}

/// What the lines so far leave open.
pub(crate) struct Reader {
    rules: Rules,
    row: usize,
    frames: Frames,
    outside: Outside,
    /// The last character that is not blank and not in a comment.
    before: u8,
    comment: Option<Comment>,
    /// The indent of a comment with // on the last line.
    remark: Option<isize>,
    /// The blocks that the definition of a macro has interrupted, and whether it has them.
    aside: Option<(Frames, Outside)>,
    /// The line has ended in a string that goes on in the next one.
    string: bool,
    /// What the next line lines up with: the text after the = of one with a backslash at
    /// its end.
    value: Option<isize>,
}

fn is_braces(frame: &Frame) -> bool {
    matches!(frame, Frame::Block(block) if !block.outside)
}

fn blank(b: &u8) -> bool {
    matches!(b, b' ' | b'\t')
}

fn letter(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$') || !b.is_ascii()
}

fn word(text: &[u8]) -> &[u8] {
    &text[..text.iter().take_while(|b| letter(b)).count()]
}

/// Where the rest of a string ends, after its mark.
fn string(rest: &[u8]) -> Option<usize> {
    let mut at = 0;
    while at < rest.len() && rest[at] != b'"' {
        at += 1 + usize::from(rest[at] == b'\\');
    }
    (at < rest.len()).then_some(at + 1)
}

/// Whether a line ends in a string.
fn is_in_string(text: &[u8]) -> bool {
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        if rest.starts_with(b"//") {
            return false;
        }
        if rest[0] == b'"' && string(&rest[1..]).is_none() {
            return true;
        }
        at += quoted(rest).unwrap_or(1);
    }
    false
}

/// How many bytes a string or a character takes, with its marks.
fn quoted(text: &[u8]) -> Option<usize> {
    match text {
        [b'"', rest @ ..] => Some(string(rest).map_or(text.len(), |end| end + 1)),
        [b'\'', b'\\', rest @ ..] => {
            let end = rest.iter().skip(1).take(8).position(|&b| b == b'\'')?;
            Some(end + 4)
        }
        [b'\'', _, b'\'', ..] => Some(3),
        _ => None,
    }
}

/// Where a line's text ends: before its blanks and its last comments.
fn code(text: &[u8]) -> &[u8] {
    let (mut at, mut end, mut parts) = (0, 0, 0);
    while at < text.len() {
        parts += 1;
        if parts % PARTS == 0 && interrupted() {
            break;
        }
        if text[at..].starts_with(b"//") {
            break;
        }
        if text[at..].starts_with(b"/*") {
            let close = text[at + 2..].windows(2).position(|two| two == b"*/");
            match close {
                Some(close) => at += close + 4,
                None => break,
            }
            continue;
        }
        let step = quoted(&text[at..]).unwrap_or(1);
        if !blank(&text[at]) {
            end = at + step;
        }
        at += step;
    }
    &text[..end]
}

/// The length of a label: case and default, a part of a class, or a name with a colon.
#[derive(Clone, Copy, PartialEq)]
enum Label {
    Case(usize),
    Scope(usize),
    Name(usize),
}

fn colon(text: &[u8], from: usize) -> Option<usize> {
    let at = from + text[from..].iter().take_while(|b| blank(b)).count();
    (text.get(at) == Some(&b':') && text.get(at + 1) != Some(&b':')).then_some(at + 1)
}

/// Whether a line is the head of a function: a name with parentheses at the end. The lines
/// after it can have the rest of them.
fn is_function<'a>(text: &[u8], more: impl Iterator<Item = &'a [u8]>) -> bool {
    is_head(code(text), more)
}
/// The same for the code of a line.
fn is_head<'a>(text: &[u8], mut more: impl Iterator<Item = &'a [u8]>) -> bool {
    let open = text.iter().position(|&b| b == b'(');
    let Some(open) = open.filter(|_| !text.starts_with(b"#")) else {
        return false;
    };
    let named = |b: &u8| letter(b) || blank(b) || b"*&:~<>,.".contains(b);
    if open == 0 || text.starts_with(b":") || !text[..open].iter().all(named) {
        return false;
    }
    let (mut depth, mut rest, mut left) = (0isize, &text[open..], 20);
    let mut line;
    loop {
        let mut at = 0;
        while at < rest.len() {
            match rest[at] {
                b'(' => depth += 1,
                b')' => depth -= 1,
                b';' | b'{' | b'}' => return false,
                _ if depth == 0 && !blank(&rest[at]) => return false,
                _ => {}
            }
            at += quoted(&rest[at..]).unwrap_or(1);
        }
        if depth <= 0 {
            return true;
        }
        left -= 1;
        line = match more.next() {
            Some(line) if left > 0 => line,
            _ => return false,
        };
        rest = code(line.trim_ascii());
    }
}

impl Block {
    /// Where the next statement goes.
    fn next(&self) -> isize {
        let after = self.label.map(|(_, after)| after);
        self.before.or(after).unwrap_or(self.inner)
    }

    fn is_new(&self) -> bool {
        self.simple.is_none() && self.heads.is_empty()
    }

    /// Whether a label can be here. One of a switch or of a class ends a statement such as
    /// a macro without its semicolon.
    fn takes(&self, label: &Label, first: bool) -> bool {
        match label {
            Label::Name(_) => self.is_new() && !self.comma,
            _ => self.is_new() || first && self.simple.is_some(),
        }
    }

    /// The statement, or the one after a word such as "if", is complete.
    fn complete(&mut self) {
        self.simple = None;
        self.closed = false;
        while let Some(head) = self.heads.last_mut() {
            match head.wait {
                Wait::If => {
                    head.wait = Wait::Else;
                    return;
                }
                Wait::Do => {
                    head.wait = Wait::While;
                    return;
                }
                _ => {
                    self.heads.pop();
                }
            }
        }
        self.before = self.start.take().or(self.before);
    }

    /// What waits for an else or a while gets another word.
    fn settle(&mut self, next: &[u8]) {
        while let Some(head) = self.heads.last().filter(|_| self.simple.is_none()) {
            match head.wait {
                Wait::Else if next != b"else" => {}
                Wait::While if next != b"while" && !head.open => {}
                _ => return,
            }
            self.heads.pop();
            self.complete();
        }
    }
}

/// Whether a line has only annotations of Java, such as @Override, which leave the place of a
/// statement to the next line.
fn is_annotation(line: &[u8]) -> bool {
    let Some(rest) = line.strip_prefix(b"@") else {
        return false;
    };
    let part = |b: &&u8| b.is_ascii_alphanumeric() || b"_.$".contains(b);
    let (name, rest) = rest.split_at(rest.iter().take_while(part).count());
    let (mut depth, mut quoted, mut end) = (0, false, 0);
    while end < rest.len() {
        match rest[end] {
            b'\\' if quoted => end += 1,
            b'"' => quoted = !quoted,
            b'(' if !quoted => depth += 1,
            b')' if !quoted => depth -= 1,
            _ if depth == 0 => break,
            _ => {}
        }
        end += 1;
    }
    let after = rest.get(end..).unwrap_or_default().trim_ascii_start();
    name != b"interface" && depth == 0 && (after.is_empty() || is_annotation(after))
}

impl Reader {
    pub(crate) fn new(rules: Rules) -> Self {
        let mut frames = Frames::default();
        frames.push(Frame::Block(Block {
            outside: true,
            ..Block::default()
        }));
        Self {
            rules,
            row: 0,
            frames,
            outside: Outside::default(),
            before: 0,
            comment: None,
            remark: None,
            aside: None,
            string: false,
            value: None,
        }
    }

    /// Where to start reading for a line, so that nothing before it counts.
    pub(crate) fn start<'a>(row: usize, line: impl Fn(usize) -> &'a [u8]) -> usize {
        let least = row.saturating_sub(FARTHEST).max(1);
        let starts = |&at: &usize| matches!(line(at).first(), Some(b'{' | b'}'));
        (least..row).rev().find(starts).unwrap_or(least)
    }

    fn block(&mut self) -> Option<&mut Block> {
        let at = self.frames.last_block()?;
        match &mut self.frames[at] {
            Frame::Block(block) => Some(block),
            _ => None,
        }
    }

    /// Read the next line, with the indent that it has.
    pub(crate) fn read<'a>(&mut self, line: &'a [u8], more: impl Iterator<Item = &'a [u8]>) {
        self.row += 1;
        if self.comment.is_none() && !self.string && is_annotation(line.trim_ascii()) {
            return;
        }
        let blanks = line.iter().take_while(|b| blank(b)).count();
        let mut indent = self.rules.width(&line[..blanks]);
        let mut at = blanks;
        if at == line.len() {
            return;
        }
        if let Some(comment) = &mut self.comment {
            let Some(end) = line[at..].windows(2).position(|two| two == b"*/") else {
                comment.last = Some((indent, line[at] == b'*'));
                return;
            };
            self.comment = None;
            at += end + 2;
            at += line[at..].iter().take_while(|b| blank(b)).count();
            if at == line.len() {
                return;
            }
            indent = self.rules.width(&line[..at]);
        }
        self.remark = None;
        self.value = None;
        let ends = |text: &[u8]| text.ends_with(b"\\");
        if self.string {
            let end = string(&line[at..]);
            self.string = end.is_none() && ends(line);
            at = end.map_or(line.len(), |end| at + end);
            at += line[at..].iter().take_while(|b| blank(b)).count();
            if at == line.len() {
                self.before = b'"';
                if let Some(simple) = self.statements().and_then(|b| b.simple.as_mut()) {
                    simple.last = Some(indent);
                }
                return;
            }
        }
        if ends(line) {
            self.string = is_in_string(&line[at..]);
            let after = line.iter().position(|&b| b == b'=').map(|at| at + 1);
            self.value = after.filter(|_| self.aside.is_none()).map(|after| {
                let blanks = line[after..].iter().take_while(|b| blank(b)).count();
                let quote = line[after + blanks] == b'"';
                self.rules
                    .width(&line[..after + blanks + usize::from(quote)])
            });
        }
        if line[at] == b'#' && self.aside.is_none() {
            if ends(line) {
                let frames = std::mem::take(&mut self.frames);
                self.aside = Some((frames, self.outside));
                // What comes after the name and its parameters is like the text of a block.
                self.frames.push(Frame::Block(Block {
                    inner: self.rules.get(b'+', self.rules.shift),
                    ..Block::default()
                }));
                let line = line.strip_suffix(b"\\").unwrap_or(line);
                let mut rest = &line[at + 1..];
                for _ in 0..2 {
                    rest = rest.trim_ascii_start();
                    rest = &rest[word(rest).len()..];
                }
                if rest.starts_with(b"(") {
                    let end = rest.iter().position(|&b| b == b')');
                    rest = &rest[end.map_or(0, |end| end + 1)..];
                }
                let rest = rest.trim_ascii_start().len();
                let from = line.len() - rest;
                self.read_code(line, from..from + code(&line[from..]).len(), 0, 0);
            }
            return;
        }
        let whole = &line[at..];
        let text = whole.strip_suffix(b"\\").unwrap_or(whole);
        let is_outside = |frames: &[Frame]| frames.len() == 1 && !is_braces(&frames[0]);
        let outside = is_outside(&self.frames);
        if let Some(Frame::Block(block)) = self.frames.last_mut().filter(|_| outside) {
            (block.heads, block.simple) = (Vec::new(), None);
            block.closed = false;
        }
        let code = code(text);
        let function = outside && !self.outside.goes_on && is_head(code, more);
        self.read_code(text, 0..code.len(), indent, self.rules.width(&line[..at]));
        if outside && !code.is_empty() {
            self.leave_line(code, indent, function, ends(whole));
        } else if is_outside(&self.frames) && !outside {
            // The line has ended a block.
            let ends = code.ends_with(b"}") && !text.starts_with(b"}");
            self.outside = Outside {
                next: if ends { indent } else { 0 },
                ..Outside::default()
            };
        }
        if !ends(whole) {
            if let Some((frames, outside)) = self.aside.take() {
                (self.frames, self.outside) = (frames, outside);
            }
        }
    }

    /// Remember where the next line outside of all blocks goes.
    fn leave_line(&mut self, text: &[u8], indent: isize, function: bool, ends: bool) {
        let more = self.rules.get(b'+', self.rules.shift);
        let was = std::mem::take(&mut self.outside);
        let starts_class = matches!(word(text), b"class" | b"struct");
        let head = text
            .strip_suffix(b":")
            .is_some_and(|text| starts_class || is_function(text, std::iter::empty()));
        let colon = text.starts_with(b":");
        let goes_on = text.ends_with(b",") || head || colon && !was.function;
        if colon && was.function {
            let after = text[1..].iter().take_while(|b| blank(b)).count() + 1;
            self.outside.list = Some(indent + self.rules.width(&text[..after]));
        } else if text.starts_with(b",") {
            self.outside.list = was.list;
        }
        self.outside.function = function;
        self.outside.next = match () {
            () if colon && was.function => indent,
            () if text.starts_with(b"}") => 0,
            () if ends && was.goes_on => indent,
            () if ends => self.value.unwrap_or(indent + 2 * more),
            () if function => self.rules.get(b'p', self.rules.shift),
            () if text.ends_with(b",") && !was.goes_on && !starts_class => {
                indent + self.rules.names(text)
            }
            () if goes_on && !was.goes_on => indent + more,
            () if text.ends_with(b";") && was.goes_on => 0,
            () => indent,
        };
        self.outside.goes_on = goes_on || ends;
    }

    /// Read a line whose text is at a column, where the code is at a place in it.
    fn read_code(&mut self, text: &[u8], place: Range<usize>, indent: isize, first: isize) {
        let (from, end) = (place.start, place.end);
        let shift = self.rules.shift;
        let paren = self.frames.last_of(Kind::Paren);
        let inside = paren.is_some();
        if !text.starts_with(b"//") && !text.starts_with(b"/*") {
            if let Some(Frame::Paren(paren)) = paren.map(|at| &mut self.frames[at]) {
                paren.last = Some(indent);
            }
        }
        if let Some(Frame::Block(block)) = self.frames.last_mut().filter(|_| self.aside.is_some()) {
            // In a macro each line starts a statement.
            block.before = Some(indent).filter(|_| from == 0).or(block.before);
            (block.simple, block.closed) = (None, false);
            block.heads.clear();
        }
        let before = self.before;
        let mut first_in_bracket = false;
        if let Some(Frame::Bracket(_, last)) = self.frames.last_mut() {
            first_in_bracket = std::mem::take(last);
        }
        if let Some(block) = self.statements() {
            if block.closed {
                block.complete();
            }
            if let Some(simple) = &mut block.simple {
                if !matches!(text[..], [] | [b'{' | b'}', ..] | [b'/', b'/' | b'*', ..]) {
                    simple.item = match simple.item {
                        _ if before == b',' => Some((indent, false)),
                        Some((indent, _)) => Some((indent, true)),
                        None => None,
                    };
                    if !first_in_bracket || simple.last.is_none() {
                        simple.last = Some(indent);
                    }
                }
            }
        }
        // Where the text of the line starts: after a label it is that after the label.
        let head = word(text);
        let class = matches!(head, b"class" | b"struct");
        let mut start = indent;
        let mut after_label = None;
        let mut at = from;
        let mut condition_first = false;
        let mut count = 0;
        // How far the columns of the line are known.
        let (mut seen, mut width) = (0, 0);
        // Where the next label of a case ends, if one does, as far as it was looked for.
        let mut case = None;
        let mut parts = 0;
        while at < text.len() {
            parts += 1;
            if parts % PARTS == 0 && interrupted() {
                return;
            }
            let rest = &text[at..];
            if blank(&rest[0]) {
                at += 1;
                continue;
            }
            let columns = self.rules.columns.width_from(&text[seen..at], width);
            if text[at] & 0xc0 != 0x80 {
                (seen, width) = (at, columns);
            }
            let col = first + columns as isize;
            // The rest of the line without a comment at its end.
            let code = &text[at..end.max(at)];
            let row = self.row;
            let origin = match self.statements() {
                // What comes after a brace on its line is where the next line goes.
                Some(block) if block.row == row => block.inner,
                _ => start,
            };
            if rest.starts_with(b"//") {
                self.remark = Some(col);
                // Measured: a semicolon at the end of the line ends a statement all the same,
                // as after an address with // in it.
                let ends = rest.trim_ascii_end().ends_with(b";");
                if let Some(Frame::Block(block)) = self.frames.last_mut().filter(|_| ends) {
                    if !block.is_new() {
                        block.start.get_or_insert(origin);
                        block.complete();
                        self.before = b';';
                    }
                }
                return;
            }
            if rest.starts_with(b"/*") {
                if let Some(end) = rest[2..].windows(2).position(|two| two == b"*/") {
                    at += end + 4;
                    continue;
                }
                let marks = rest[2..].iter().take_while(|&&b| b == b'*').count() + 2;
                let after = rest[marks..].iter().take_while(|b| blank(b)).count() + marks;
                self.comment = Some(Comment {
                    col,
                    text: (after < rest.len()).then(|| col + self.rules.width(&rest[..after])),
                    last: None,
                });
                return;
            }
            let name = word(rest);
            let step = quoted(rest).unwrap_or(name.len()).max(1);
            if let Some(Frame::Block(block)) = self.frames.last_mut() {
                block.settle(name);
                let label = match case {
                    Some(None) if name == b"case" => None,
                    Some(Some(end)) if name == b"case" && at + 4 < end => {
                        Some(Label::Case(end - at))
                    }
                    _ => self.rules.label(rest),
                };
                if name == b"case" {
                    case = Some(match label {
                        Some(Label::Case(end)) => Some(at + end),
                        _ => None,
                    });
                }
                let label = label.filter(|label| block.takes(label, at == 0));
                if let Some(label) = label {
                    if !block.is_new() {
                        // What comes next goes on with the statement.
                        block.start = None;
                        if let Some(simple) = &mut block.simple {
                            simple.last = None;
                        }
                    }
                    let end = match label {
                        Label::Case(end) | Label::Scope(end) | Label::Name(end) => end,
                    };
                    let more = match label {
                        Label::Scope(_) => self.rules.get(b'h', shift),
                        _ => self.rules.get(b'=', shift),
                    };
                    if let Some(block) = self.block().filter(|_| !matches!(label, Label::Name(_))) {
                        block.label = Some((col, col + more));
                    }
                    self.before = b';';
                    at += end;
                    at += text[at..].iter().take_while(|b| blank(b)).count();
                    width = self.rules.columns.width_from(&text[seen..at], width);
                    seen = at;
                    start = first + width as isize;
                    after_label = Some(col).filter(|_| self.rules.get(b'l', 0) != 0);
                    continue;
                }
            }
            let label = after_label.take();
            let known = self.rules.words.contains(name);
            match rest[0] {
                b'(' => {
                    count += 1;
                    let after = rest[1..].iter().take_while(|b| blank(b)).count() + 1;
                    let condition = match self.frames.last() {
                        Some(Frame::Block(block)) => {
                            block.simple.is_none() && block.heads.last().is_some_and(|h| h.open)
                        }
                        _ => false,
                    };
                    if count == 1 {
                        condition_first = condition;
                    }
                    if !condition {
                        self.go_on(origin, code);
                    }
                    self.frames.push(Frame::Paren(Paren {
                        row: self.row,
                        col,
                        line: if at == 0 { col } else { origin },
                        after: (after < code.len()).then(|| col + self.rules.width(&rest[..after])),
                        count,
                        inside,
                        last: None,
                        condition,
                        first: condition_first,
                    }));
                }
                b'[' => {
                    self.go_on(origin, code);
                    let last = code.len() == 1;
                    self.frames.push(Frame::Bracket(indent, last));
                }
                b')' | b']' => {
                    let found = self.frames.last_of(match rest[0] {
                        b')' => Kind::Paren,
                        _ => Kind::Bracket,
                    });
                    let edge = self.frames.last_block();
                    if let Some(found) = found.filter(|&found| Some(found) > edge) {
                        let condition =
                            matches!(&self.frames[found], Frame::Paren(p) if p.condition);
                        self.frames.truncate(found);
                        count = (count - isize::from(rest[0] == b')')).max(0);
                        if let Some(Frame::Block(block)) = self.frames.last_mut() {
                            if let Some(head) = block.heads.last_mut().filter(|_| condition) {
                                head.open = false;
                                if head.wait == Wait::While {
                                    // The semicolon comes after it.
                                    block.simple = Some(Simple {
                                        col: head.col,
                                        last: None,
                                        values: false,
                                        list: None,
                                        comma: None,
                                        names: head.col + shift,
                                        plain: true,
                                        parts: None,
                                        item: None,
                                    });
                                    block.heads.pop();
                                }
                            }
                        }
                    }
                }
                b'{' => self.open_block(at == 0, origin, indent, label),
                b'}' => {
                    let found = self.frames.last_of(Kind::Braces);
                    if let Some(at) = found.filter(|&at| at > 0) {
                        self.frames.truncate(at);
                    }
                    if let Some(Frame::Block(block)) = self.frames.last_mut() {
                        match block.simple {
                            Some(_) => block.closed = true,
                            None => block.complete(),
                        }
                    }
                    count = 0;
                }
                b';' => {
                    let breaks = at > 0 && head == b"break" && self.rules.get(b'b', 0) != 0;
                    if let Some(Frame::Block(block)) = self.frames.last_mut() {
                        block.start.get_or_insert(origin);
                        if breaks {
                            // It is out of line with the other statements.
                            block.start = block.before;
                        }
                        block.complete();
                    }
                }
                b',' => {
                    if let Some(block) = self.statements() {
                        block.closed = false;
                        if let Some(Simple { parts, .. }) = &mut block.simple {
                            *parts = parts.map(|_| true);
                        }
                        if block.values {
                            block.complete();
                            block.comma = !text.starts_with(b"}");
                        }
                    }
                }
                _ if !name.is_empty() && self.starts() && (known || name == b"else") => {
                    if let Some(Frame::Block(block)) = self.frames.last_mut() {
                        let open = !matches!(name, b"else" | b"do");
                        let only = block.heads.len() == 1;
                        block.start.get_or_insert(origin);
                        match block
                            .heads
                            .last_mut()
                            .filter(|_| name == b"while" || name == b"else")
                        {
                            Some(head) if head.wait == Wait::While => head.open = true,
                            Some(head) if head.wait == Wait::Else => {
                                if only {
                                    block.start = Some(origin);
                                }
                                *head = Head {
                                    wait: Wait::Loop,
                                    col: origin,
                                    open,
                                };
                            }
                            _ => {
                                let wait = match name {
                                    b"if" => Wait::If,
                                    b"do" => Wait::Do,
                                    _ => Wait::Loop,
                                };
                                block.heads.push(Head {
                                    wait,
                                    col: origin,
                                    open,
                                });
                            }
                        }
                    }
                }
                _ => {
                    self.go_on(origin, code);
                    let simple = match self.frames.last_mut() {
                        Some(Frame::Block(block)) => block.simple.as_mut(),
                        _ => None,
                    };
                    if let Some(simple) = simple {
                        let next = rest[1..].trim_ascii_start();
                        let sign = at > 0 && b"=!<>".contains(&text[at - 1]);
                        if rest[0] == b'=' && !rest[1..].starts_with(b"=") && !sign {
                            simple.values = next.is_empty() || next.starts_with(b"{");
                            let list = next.starts_with(b"[") && code.ends_with(b",");
                            simple.list = list.then_some(col);
                        }
                        simple.values |= name == b"enum";
                        simple.plain &= !matches!(rest[0], b'=' | b'?');
                        let single = rest[0] == b':' && !next.starts_with(b":");
                        if single && self.before == b')' && simple.plain {
                            simple.parts = Some(at > 0 && !next.is_empty());
                        }
                        if single && !next.is_empty() && at > 0 && self.before != b':' {
                            // The initializers of a constructor, or the parents of a class.
                            if self.before == b')' && simple.plain || class {
                                simple.last = Some(simple.col);
                            }
                        }
                        if rest[0] == b':' && at == 0 {
                            let after = rest[1..].iter().take_while(|b| blank(b)).count() + 1;
                            simple.comma = Some(col + self.rules.width(&rest[..after]));
                        }
                    }
                }
            }
            self.before = rest[step - 1];
            at += step;
        }
    }

    /// Whether a statement can start here.
    fn starts(&self) -> bool {
        match self.frames.last() {
            Some(Frame::Block(block)) => {
                block.simple.is_none() && !block.heads.last().is_some_and(|head| head.open)
            }
            _ => false,
        }
    }

    /// The block that a statement here belongs to.
    fn statements(&mut self) -> Option<&mut Block> {
        let paren = self.frames.last_of(Kind::Paren);
        let at = self.frames.last_block().max(paren)?;
        match &mut self.frames[at] {
            Frame::Block(block) => Some(block),
            _ => None,
        }
    }

    /// The text belongs to a statement without a word such as "if".
    fn go_on(&mut self, origin: isize, text: &[u8]) {
        let new = self
            .statements()
            .is_some_and(|block| block.simple.is_none());
        let names = if new { self.rules.names(text) } else { 0 };
        let row = self.row;
        if let Some(block) = self.statements() {
            block.comma = false;
            if block.simple.is_some() {
                block.start.get_or_insert(origin);
            }
            if block.simple.is_none() && !block.heads.last().is_some_and(|head| head.open) {
                block.start.get_or_insert(origin);
                block.simple = Some(Simple {
                    col: origin,
                    last: (block.row == row).then_some(origin),
                    values: false,
                    list: None,
                    comma: None,
                    names: origin + names,
                    plain: true,
                    parts: None,
                    item: None,
                });
            }
        }
    }

    fn open_block(&mut self, first: bool, origin: isize, indent: isize, label: Option<isize>) {
        let rules = &self.rules;
        let mut values = matches!(self.before, b'=' | b':' | b',');
        let mut base = origin;
        if let Some(Frame::Block(block)) = self.frames.last_mut() {
            match (&block.simple, block.heads.last_mut()) {
                (Some(simple), _) => {
                    values |= simple.values;
                    base = simple.last.unwrap_or(simple.col);
                }
                (None, Some(head)) => {
                    head.open = false;
                    base = head.col;
                }
                (None, None) => {
                    values |= block.values;
                    let own = if first { rules.get(b'{', 0) } else { 0 };
                    block.start = Some(origin - own);
                }
            }
        }
        if first {
            base = indent;
        }
        // With l in cinoptions the block of a label goes with the label.
        if let Some(col) = label {
            base = col;
        }
        let mut inner = base + rules.get(b'>', rules.shift);
        if first && self.frames.last_of(Kind::Braces).is_some() {
            inner -= rules.get(b'{', 0);
        }
        if first && indent == 0 {
            inner += rules.get(b'^', 0);
        }
        if !first {
            inner += rules.get(b'e', 0);
        }
        self.frames.push(Frame::Block(Block {
            base: base + rules.get(b'}', 0),
            inner,
            values,
            row: self.row,
            ..Block::default()
        }));
    }

    /// The indent for a line that comes next, or none for one without text.
    pub(crate) fn indent<'a>(
        &self,
        line: &'a [u8],
        mut more: impl Iterator<Item = &'a [u8]>,
    ) -> Option<usize> {
        let text = line.trim_ascii();
        if text.is_empty() {
            return None;
        }
        let amount = match &self.comment {
            Some(comment) => self.in_comment(comment, text),
            None if text.starts_with(b"#") && self.aside.is_none() => 0,
            None if text.starts_with(b"//") && self.remark.is_some() => {
                self.remark.unwrap_or_default()
            }
            None => {
                let amount = match self.frames.last_of(Kind::Braces).is_some() {
                    true => self.in_block(text),
                    false => match self.in_parens(text) {
                        Some(amount) => amount,
                        None => self.outside(text, &mut more),
                    },
                };
                let comment = text.starts_with(b"/*") || text.starts_with(b"//");
                let comment = comment && self.before != 0;
                amount + if comment { self.rules.get(b'/', 0) } else { 0 }
            }
        };
        Some(amount.max(0) as usize)
    }

    fn in_comment(&self, comment: &Comment, text: &[u8]) -> isize {
        if text.starts_with(b"*") {
            return match comment.last {
                Some((indent, true)) => indent,
                _ => comment.col + 1,
            };
        }
        let step = self.rules.get(b'c', 3);
        match (comment.last, comment.text) {
            (Some((indent, _)), _) => indent,
            (None, Some(col)) if self.rules.get(b'C', 0) == 0 => col,
            _ => comment.col + step,
        }
    }

    /// The indent for a line outside of all blocks.
    fn outside<'a>(&self, text: &'a [u8], more: &mut dyn Iterator<Item = &'a [u8]>) -> isize {
        let rules = &self.rules;
        if text.starts_with(b"{") {
            return if self.before == 0 {
                0
            } else {
                rules.get(b'f', 0)
            };
        }
        if let Some(Frame::Bracket(indent, _)) = self.frames.last() {
            return indent + rules.get(b'+', rules.shift);
        }
        // A type can be on the line before its function.
        let mut more = more.peekable();
        let text_of = |line: &&'a [u8]| !line.trim_ascii().is_empty();
        let close = more.peek().is_some_and(text_of);
        let lines: Vec<_> = more.filter(text_of).take(20).collect();
        if text.starts_with(b"}") {
            return 0;
        }
        let ends = code(text).last().is_some_and(|b| b";,={}:".contains(b));
        let next = lines.split_first().filter(|_| close);
        let next =
            next.is_some_and(|(next, rest)| is_function(next.trim_ascii(), rest.iter().copied()));
        let comment = text.starts_with(b"/*") || text.starts_with(b"//");
        if self.row > 0 && !ends && next && !comment {
            return rules.get(b't', rules.shift);
        }
        if text.starts_with(b":") && self.outside.function {
            return rules.shift;
        }
        if let Some(col) = self.outside.list.filter(|_| text.starts_with(b",")) {
            return col;
        }
        if !self.outside.goes_on && is_function(text, lines.iter().copied()) {
            return 0;
        }
        self.outside.next
    }

    /// The indent for a line in parentheses that are not too far away.
    fn in_parens(&self, text: &[u8]) -> Option<isize> {
        let rules = &self.rules;
        if text.starts_with(b"]") {
            if let Some(Frame::Bracket(indent, _)) = self.frames.last() {
                return Some(*indent);
            }
        }
        let found = self.frames.last_of(Kind::Paren)?;
        let Frame::Paren(paren) = &self.frames[found] else {
            return None;
        };
        if (self.row + 1 - paren.row) as isize > rules.get(b')', 20)
            || rules.get(b'j', 0) != 0 && self.frames.last_of(Kind::Braces) > Some(found)
        {
            return None;
        }
        let closes = text.starts_with(b")");
        if closes && rules.get(b'm', 0) != 0 {
            return Some(paren.line);
        }
        if closes && rules.get(b'M', 0) != 0 {
            return Some(paren.last.unwrap_or(paren.line));
        }
        if let Some(last) = paren.last.filter(|_| !closes) {
            return Some(last);
        }
        let shift = rules.shift;
        let step = rules.get(b'u', shift);
        let plain = match rules.get(b'k', 0) {
            more if paren.first && more != 0 => more,
            _ => rules.get(b'(', 2 * shift),
        };
        let first = if paren.inside { step } else { plain };
        let alone = paren.col == paren.line && rules.get(b'U', 0) == 0;
        let aligns = plain == 0 && (!paren.inside || step == 0);
        if aligns || alone {
            let after = match rules.get(b'w', 0) {
                0 => paren.after,
                _ => paren.after.map(|_| paren.col + 1),
            };
            let line = match (after, rules.get(b'W', 0)) {
                (Some(col), _) => col,
                (None, 0) => paren.col + 1,
                (None, more) => paren.line + more,
            };
            return Some(if closes { line.min(paren.col) } else { line });
        }
        let amount = paren.line + first + (paren.count - 1) * step;
        Some(if closes {
            amount.min(paren.col)
        } else {
            amount
        })
    }

    /// The indent for a line in a block.
    fn in_block(&self, text: &[u8]) -> isize {
        let rules = &self.rules;
        let shift = rules.shift;
        let found = self.frames.last_block().map(|at| &self.frames[at]);
        let mut block = match found {
            Some(Frame::Block(block)) => block.clone(),
            _ => Block::default(),
        };
        if self.aside.is_some() && matches!(self.frames.last(), Some(Frame::Block(_))) {
            block.simple = None;
            block.heads.clear();
        }
        if block.closed {
            block.complete();
        }
        block.settle(word(text));
        let label = rules.label(text).filter(|label| block.takes(label, true));
        if let Some(Label::Name(_)) = label {
            let jump = rules.get(b'L', -1);
            return if jump < 0 { 0 } else { block.next() - jump };
        }
        let step = rules.get(b'>', shift);
        if let Some(label) = label.filter(|_| matches!(self.frames.last(), Some(Frame::Block(_)))) {
            let part = match label {
                Label::Scope(_) => rules.get(b'g', shift),
                _ => rules.get(b':', shift),
            };
            return block
                .label
                .map_or(block.inner - step + part, |(col, _)| col);
        }
        if let Some(amount) = self.in_parens(text) {
            return amount;
        }
        if text.starts_with(b"}") {
            return block.base;
        }
        let brace = text.starts_with(b"{");
        if brace && self.aside.is_some() && self.frames.len() == 1 {
            return 0;
        }
        let own = if brace { rules.get(b'{', 0) } else { 0 };
        if let Some(simple) = block.simple {
            let bracket = match self.frames.last() {
                Some(Frame::Bracket(_, last)) => Some(*last),
                _ => None,
            };
            if brace && bracket.is_none() {
                // The body of a constructor goes with the statements of the class.
                return own
                    + if simple.parts == Some(true) {
                        block.inner
                    } else {
                        simple.col
                    };
            }
            let more = rules.get(b'+', shift);
            if let Some(col) = simple.comma.filter(|_| text.starts_with(b",")) {
                return col;
            }
            if let Some(last) = simple.last.filter(|_| bracket == Some(true)) {
                return last + if brace { 0 } else { more };
            }
            match simple.item {
                Some((item, _)) if self.before == b',' => return item,
                Some((item, false)) => return item + more,
                _ => {}
            }
            let first = match self.before {
                b',' => simple.names,
                _ => simple.col + more,
            };
            return simple.last.or(simple.list).or(self.value).unwrap_or(first);
        }
        if let Some(head) = block.heads.last() {
            return match head.wait {
                Wait::Else | Wait::While => head.col,
                _ if brace => head.col + own,
                _ => head.col + rules.get(b'>', shift) + rules.get(b'n', 0),
            };
        }
        match block.label {
            Some((col, _)) if rules.get(b'b', 0) != 0 && word(text) == b"break" => col,
            _ => own + block.next(),
        }
    }
}
