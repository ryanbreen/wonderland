//! Reading input: a stack of files, macros, and strings, the escape sequences
//! of groff(7), and copy mode.
use super::{
    layout::{repeated, Shape},
    tty::COLUMNS,
    Env, Fault, Font, Node, Troff, HORIZONTAL, POINT,
};
use std::rc::Rc;

/// One element of stored text. A diversion holds finished pieces of lines
/// between its characters.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Item {
    Char(char),
    Node(Rc<Node>),
    /// Vertical space inside a diversion.
    Vertical(i64),
    /// The start of a `.while` loop's text.
    Loop,
}

pub(crate) type Text = Rc<[Item]>;

pub(crate) fn text(s: &str) -> Vec<Item> {
    s.chars().map(Item::Char).collect()
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Tok {
    Char(char),
    /// A character that is never a control character or delimiter.
    Quoted(char),
    Special(String),
    /// `\e`: the escape character itself.
    Escape,
    Space,
    Newline,
    Tab,
    Leader,
    /// `\ `, a space that neither breaks nor stretches.
    Fixed,
    /// `\~`, a space that stretches but does not break.
    Stretch,
    Dummy,
    Transparent,
    Hyphen,
    Break,
    Interrupt,
    Spread,
    Left,
    Right,
    Node(Rc<Node>),
    Vertical(i64),
    Loop,
    Eof,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    File,
    Text,
    Macro,
    Loop,
}

/// What a frame reads: stored text, or characters as they came from a file.
pub(crate) enum Source {
    Stored(Text),
    Plain(String),
}

impl From<Text> for Source {
    fn from(items: Text) -> Self {
        Self::Stored(items)
    }
}

impl From<String> for Source {
    fn from(characters: String) -> Self {
        Self::Plain(characters)
    }
}

impl Source {
    /// The element at a place, and how far it is to the next one.
    fn at(&self, pos: usize) -> Option<(Item, usize)> {
        match self {
            Self::Stored(items) => Some((items.get(pos)?.clone(), 1)),
            Self::Plain(characters) => {
                let byte = *characters.as_bytes().get(pos)?;
                if byte.is_ascii() {
                    return Some((Item::Char(char::from(byte)), 1));
                }
                let c = characters.get(pos..)?.chars().next()?;
                Some((Item::Char(c), c.len_utf8()))
            }
        }
    }

    /// The same when it is an ASCII character, which is one step long.
    fn ascii(&self, pos: usize) -> Option<char> {
        match self {
            Self::Stored(items) => match items.get(pos)? {
                Item::Char(c) if c.is_ascii() => Some(*c),
                _ => None,
            },
            Self::Plain(characters) => {
                let byte = *characters.as_bytes().get(pos)?;
                byte.is_ascii().then(|| char::from(byte))
            }
        }
    }
}

pub(crate) struct Frame {
    items: Source,
    pos: usize,
    pub kind: Kind,
    /// The name and arguments of a macro or string call.
    pub name: String,
    pub args: Option<Vec<Text>>,
    pub line: usize,
}

/// groff(1)'s fatal error for input that never ends its nesting.
const DEPTH: usize = 1000;

impl Source {
    fn len(&self) -> usize {
        match self {
            Self::Stored(items) => items.len(),
            Self::Plain(characters) => characters.len(),
        }
    }
}

impl Troff<'_> {
    /// Read the innermost loop again from its start. False means that it has gone on for
    /// too long.
    pub(crate) fn rewind(&mut self) -> bool {
        let Some(frame) = self.frames.last_mut() else {
            return false;
        };
        frame.pos = 0;
        let length = frame.items.len();
        self.pay(length)
    }

    /// Count text that a macro, a string, or a loop puts into the input, or that is copied.
    pub(super) fn pay(&mut self, length: usize) -> bool {
        if self.settings.reach.pay(1 + length / 4) {
            return true;
        }
        if self.fault.is_none() {
            self.say("fatal error: a loop runs too long, or the page holds too much text");
            self.fault = Some(Fault::Failed);
        }
        false
    }

    pub(crate) fn push(
        &mut self,
        items: impl Into<Source>,
        kind: Kind,
        name: &str,
        args: Option<Vec<Text>>,
    ) {
        if self.frames.len() >= DEPTH {
            if self.fault.is_none() {
                self.say("fatal error: input stack limit exceeded (probable infinite loop)");
                self.fault = Some(Fault::Failed);
            }
            return;
        }
        let items = items.into();
        // What a file holds has counted when it was read.
        let length = if kind == Kind::File { 0 } else { items.len() };
        if !self.pay(length) {
            return;
        }
        self.frames.push(Frame {
            items,
            pos: 0,
            kind,
            name: name.to_owned(),
            args,
            line: 1,
        });
    }

    pub(crate) fn push_text(&mut self, items: Vec<Item>) {
        self.push(Text::from(items), Kind::Text, "", None);
    }

    pub(crate) fn push_str(&mut self, text: impl Into<String>) {
        self.push(text.into(), Kind::Text, "", None);
    }

    /// The next element of the input, before any interpretation.
    pub(crate) fn raw(&mut self) -> Option<Item> {
        if self.fault.is_some() {
            return None;
        }
        while self.frames.len() > self.floor {
            let frame = self.frames.last_mut()?;
            if let Some((item, step)) = frame.items.at(frame.pos) {
                frame.pos += step;
                if frame.kind == Kind::File {
                    self.line = frame.line;
                    if item == Item::Char('\n') {
                        frame.line += 1;
                    }
                }
                self.level = self.frames.len();
                return Some(item);
            }
            if frame.kind == Kind::Loop {
                if !self.rewind() {
                    return None;
                }
            } else {
                self.frames.pop();
            }
        }
        None
    }

    /// The element `raw` would return, without taking it.
    fn peek(&self) -> Option<Item> {
        self.frames[self.floor..]
            .iter()
            .rev()
            .find_map(|f| f.items.at(f.pos))
            .map(|(item, _)| item)
    }

    /// Take the characters that come next in the frame being read and that `plain`
    /// accepts. None of them is a newline or an escape character.
    pub(crate) fn plain_run(
        &mut self,
        mut plain: impl FnMut(char) -> bool,
        mut take: impl FnMut(char),
    ) {
        if self.fault.is_some() || self.frames.len() <= self.floor {
            return;
        }
        let Some(frame) = self.frames.last_mut() else {
            return;
        };
        let start = frame.pos;
        while let Some(c) = frame.items.ascii(frame.pos) {
            if c == '\n' || Some(c) == self.escape || !plain(c) {
                break;
            }
            take(c);
            frame.pos += 1;
        }
        if frame.pos > start {
            if frame.kind == Kind::File {
                self.line = frame.line;
            }
            self.level = self.frames.len();
        }
    }

    pub(crate) fn peek_is(&self, c: char) -> bool {
        self.peek() == Some(Item::Char(c))
    }

    /// Skip a comment up to its newline.
    fn comment(&mut self) {
        while self.peek().is_some() && !self.peek_is('\n') {
            self.raw();
        }
    }

    /// The next element in copy mode: only the escapes that insert text, end
    /// a line, or stand for one character are interpreted. The second value
    /// is whether an escape character was left for later.
    pub(crate) fn copy(&mut self) -> Option<(Item, bool)> {
        loop {
            let item = self.raw()?;
            let (Item::Char(c), Some(escape)) = (&item, self.escape) else {
                return Some((item, false));
            };
            if *c != escape {
                return Some((item, false));
            }
            let level = self.level;
            let Some(Item::Char(next)) = self.peek() else {
                return Some((item, true));
            };
            match next {
                '\n' => {
                    self.raw();
                }
                '"' => self.comment(),
                '#' => {
                    self.comment();
                    self.raw();
                }
                't' => {
                    self.raw();
                    return Some((Item::Char('\t'), false));
                }
                'a' => {
                    self.raw();
                    return Some((Item::Char('\u{1}'), false));
                }
                '.' => {
                    self.raw();
                    return Some((Item::Char('.'), false));
                }
                'n' | '*' | '$' | 'V' | 'g' => {
                    self.raw();
                    self.interpolate(next);
                }
                _ if next == escape => {
                    self.raw();
                    return Some((item, false));
                }
                _ => {
                    self.level = level;
                    return Some((item, true));
                }
            }
        }
    }

    /// The rest of the line in copy mode, without its newline.
    pub(crate) fn copy_line(&mut self) -> Vec<Item> {
        let mut out = Vec::new();
        loop {
            self.plain_run(|_| true, |c| out.push(Item::Char(c)));
            match self.copy() {
                None | Some((Item::Char('\n'), _)) => return out,
                Some((item, _)) => out.push(item),
            }
        }
    }

    /// A string request's value: one opening quote keeps leading spaces.
    pub(crate) fn copy_value(&mut self) -> Vec<Item> {
        while matches!(self.peek(), Some(Item::Char(' '))) {
            self.raw();
        }
        let mut line = self.copy_line();
        if line.first() == Some(&Item::Char('"')) {
            line.remove(0);
        }
        line
    }

    /// The arguments of a macro call, through the end of its line.
    pub(crate) fn arguments(&mut self) -> Vec<Text> {
        let mut args = Vec::new();
        let mut current: Vec<Item> = Vec::new();
        let (mut inside, mut quoted) = (false, false);
        let mut closed = false;
        while let Some((item, escape)) = self.copy() {
            let Item::Char(c) = item else {
                current.push(item);
                inside = true;
                continue;
            };
            if c == '\n' {
                break;
            }
            if closed {
                // A doubled quote inside quotes stands for one.
                closed = false;
                if c == '"' {
                    current.push(Item::Char('"'));
                    quoted = true;
                    continue;
                }
                args.push(std::mem::take(&mut current).into());
                inside = false;
            }
            if escape {
                current.push(item);
                inside = true;
                if let Some(next) = self.raw() {
                    current.push(next);
                }
            } else if quoted {
                if c == '"' {
                    quoted = false;
                    closed = true;
                } else {
                    current.push(item);
                }
            } else if c == ' ' || (c == '\t' && !inside) {
                if inside {
                    args.push(std::mem::take(&mut current).into());
                    inside = false;
                }
            } else if c == '"' && !inside {
                quoted = true;
                inside = true;
            } else {
                current.push(item);
                inside = true;
            }
        }
        if inside {
            args.push(current.into());
        }
        args
    }

    /// A name after an escape: one character, `(` and two, or `[` and any
    /// number up to `]`. A line that ends within it is an error, and there is no name.
    pub(crate) fn name(&mut self) -> Option<String> {
        Some(match self.named() {
            Some((Item::Char('\n'), _)) => return self.unfinished(),
            Some((Item::Char('('), _)) => {
                let mut name = String::new();
                for _ in 0..2 {
                    match self.named() {
                        Some((Item::Char('\n'), _)) => return self.unfinished(),
                        Some((Item::Char(c), _)) => name.push(c),
                        _ => (),
                    }
                }
                name
            }
            Some((Item::Char('['), _)) => {
                let mut name = String::new();
                let mut depth = 0;
                self.plain_run(|c| c != '[' && c != ']', |c| name.push(c));
                while let Some((item, _)) = self.named() {
                    match item {
                        Item::Char('\n') => return self.unfinished(),
                        Item::Char(']') if depth == 0 => break,
                        Item::Char(c) => {
                            depth += i32::from(c == '[') - i32::from(c == ']');
                            name.push(c);
                        }
                        _ => (),
                    }
                }
                name
            }
            Some((Item::Char(c), _)) => c.to_string(),
            _ => String::new(),
        })
    }

    /// Report a line that ends within the name after an escape. The line still ends.
    fn unfinished(&mut self) -> Option<String> {
        self.say("error: a newline character is not allowed in an escape sequence parameter");
        self.push(Text::from([Item::Char('\n')]), Kind::Text, "", None);
        None
    }

    /// The next character of a name, in which `\E` is an escape character too.
    fn named(&mut self) -> Option<(Item, bool)> {
        loop {
            let next = self.copy()?;
            if !next.1 || !self.peek_is('E') {
                return Some(next);
            }
            self.raw();
            self.push(Text::from([next.0]), Kind::Text, "", None);
        }
    }

    /// The macro or string call whose arguments `\$` means.
    pub(crate) fn call(&self) -> Option<&Frame> {
        self.frames.iter().rev().find(|f| f.args.is_some())
    }

    /// Insert the value of `\n`, `\*`, `\$`, `\V`, or `\g`.
    fn interpolate(&mut self, code: char) {
        match code {
            'n' => {
                let sign = match self.peek() {
                    Some(Item::Char(c @ ('+' | '-'))) => {
                        self.raw();
                        Some(c)
                    }
                    _ => None,
                };
                let Some(name) = self.name() else { return };
                if !name.is_empty() && self.warnings.has("reg") && !self.has_register(&name) {
                    self.warn_undefined("reg", "register", &name);
                }
                if let Some(sign) = sign {
                    self.step(&name, sign);
                }
                let value = self.register_text(&name);
                self.push_str(value);
            }
            'g' => {
                let Some(name) = self.name() else { return };
                let format = self.format_of(&name);
                self.push_str(format);
            }
            'V' => {
                let Some(name) = self.name() else { return };
                // The environment of the reader is no business of a stranger's page.
                if !self.settings.reach.is_strict() {
                    self.push_str(std::env::var(name).unwrap_or_default());
                }
            }
            '*' => {
                let Some(whole) = self.name() else { return };
                let mut words = whole.split(' ');
                let name = words.next().unwrap_or_default();
                let args: Vec<Text> = words
                    .filter(|w| !w.is_empty())
                    .map(|w| text(w).into())
                    .collect();
                if let Some(value) = self.object(name) {
                    let args = (!args.is_empty()).then_some(args);
                    self.push(value, Kind::Text, name, args);
                } else if !name.is_empty() {
                    self.warn_undefined("mac", "macro", name);
                }
            }
            _ => {
                let Some(name) = self.name() else { return };
                let Some(call) = self.call() else {
                    return;
                };
                let args = call.args.as_deref().unwrap_or_default();
                let value: Vec<Item> = match name.as_str() {
                    "0" => text(&call.name),
                    "*" => args.join(&Item::Char(' ')),
                    "@" | "^" => {
                        let mut out = Vec::new();
                        for (i, arg) in args.iter().enumerate() {
                            if i > 0 {
                                out.push(Item::Char(' '));
                            }
                            out.push(Item::Char('"'));
                            out.extend(arg.iter().cloned());
                            out.push(Item::Char('"'));
                        }
                        out
                    }
                    number => number
                        .parse::<usize>()
                        .ok()
                        .and_then(|n| args.get(n.checked_sub(1)?))
                        .map(|arg| arg.to_vec())
                        .unwrap_or_default(),
                };
                self.push_text(value);
            }
        }
    }

    /// Read the next token into `self.tok`.
    pub(crate) fn next(&mut self) {
        if std::mem::take(&mut self.hold) {
            return;
        }
        self.tok = match self.plain() {
            Some(c) => Tok::Char(c),
            None => self.token(),
        };
    }

    /// The next character when it is one that only stands for itself, which most are.
    fn plain(&mut self) -> Option<char> {
        let depth = self.frames.len();
        if self.fault.is_some() || depth <= self.floor {
            return None;
        }
        let frame = self.frames.last_mut()?;
        let c = frame.items.ascii(frame.pos)?;
        if c <= ' ' || Some(c) == self.escape {
            return None;
        }
        frame.pos += 1;
        if frame.kind == Kind::File {
            self.line = frame.line;
        }
        self.level = depth;
        Some(c)
    }

    fn token(&mut self) -> Tok {
        loop {
            let Some(item) = self.raw() else {
                return Tok::Eof;
            };
            let c = match item {
                Item::Char(c) => c,
                Item::Node(node) => return Tok::Node(node),
                Item::Vertical(n) => return Tok::Vertical(n),
                Item::Loop => return Tok::Loop,
            };
            if Some(c) == self.escape {
                match self.escaped() {
                    Some(tok) => return tok,
                    None => continue,
                }
            }
            return match c {
                ' ' => Tok::Space,
                '\n' => Tok::Newline,
                '\t' => Tok::Tab,
                '\u{1}' => Tok::Leader,
                // An unbreakable space and a soft hyphen are other ways to write
                // `\~` and `\%` (groff_char(7)).
                '\u{a0}' => Tok::Stretch,
                '\u{ad}' => Tok::Hyphen,
                c => Tok::Char(c),
            };
        }
    }

    /// The token an escape sequence makes, if it makes one.
    fn escaped(&mut self) -> Option<Tok> {
        // `\E` is the escape character itself once text is not only copied.
        while self.peek_is('E') {
            self.raw();
        }
        if let Some(Item::Char('f' | 's' | 'm' | 'M' | 'F' | 'H' | 'S' | 'k')) = self.peek() {
            self.touched = true;
        }
        let Some(item) = self.raw() else {
            return Some(Tok::Eof);
        };
        let Item::Char(c) = item else {
            return None;
        };
        if Some(c) == self.escape {
            return Some(Tok::Escape);
        }
        Some(match c {
            '\n' => return None,
            '"' => {
                self.comment();
                return None;
            }
            '#' => {
                self.comment();
                self.raw();
                return None;
            }
            'n' | '*' | '$' | 'V' | 'g' => {
                self.interpolate(c);
                return None;
            }
            'e' => Tok::Escape,
            '&' => Tok::Dummy,
            ')' => Tok::Transparent,
            '%' => Tok::Hyphen,
            ':' => Tok::Break,
            'c' => Tok::Interrupt,
            'p' => Tok::Spread,
            '{' => Tok::Left,
            '}' => Tok::Right,
            ' ' => Tok::Fixed,
            '~' => Tok::Stretch,
            '0' => {
                let digit = if self.dev.tty {
                    None
                } else {
                    super::faces::glyph_named("0")
                        .and_then(|id| self.face_at(self.env.face).metric(id))
                };
                let width = digit.map_or(self.en(), |_| self.digit_width());
                Tok::Node(Rc::new(Node::Motion(width)))
            }
            // On a terminal too thin to see, but unlike the corrections a separate thing.
            '|' | '^' if self.dev.tty => Tok::Node(Rc::new(Node::Motion(0))),
            '|' => Tok::Node(Rc::new(Node::Motion(self.em() / 6))),
            '^' => Tok::Node(Rc::new(Node::Motion(self.em() / 12))),
            '/' if !self.dev.tty => {
                let more = match self.env.partial.nodes.last() {
                    Some(Node::Glyph(glyph)) if self.env.partial.pending == 0 => {
                        let size = self.units(i64::from(glyph.style.size));
                        super::faces::scaled(self.metric_of(glyph).italic, size)
                    }
                    _ => 0,
                };
                if more == 0 {
                    return None;
                }
                Tok::Node(Rc::new(Node::Kern(more)))
            }
            ',' if !self.dev.tty => {
                // The correction is that of the glyph that follows.
                self.lean = true;
                return None;
            }
            '/' | ',' => return None,
            '.' => Tok::Quoted('.'),
            '\'' => Tok::Special("aa".into()),
            '`' => Tok::Special("ga".into()),
            '-' => Tok::Special("-".into()),
            '_' => Tok::Special("ul".into()),
            // These are a tab and a leader in copy mode only.
            't' | 'a' => return None,
            '(' => {
                let mut name = String::new();
                for _ in 0..2 {
                    match self.copy() {
                        Some((Item::Char('\n'), _)) => {
                            self.unfinished();
                            return None;
                        }
                        Some((Item::Char(c), _)) => name.push(c),
                        _ => (),
                    }
                }
                Tok::Special(name)
            }
            '[' => {
                let mut name = String::new();
                while let Some((Item::Char(c), _)) = self.copy() {
                    match c {
                        ']' => break,
                        '\n' => {
                            self.unfinished();
                            return None;
                        }
                        c => name.push(c),
                    }
                }
                Tok::Special(name)
            }
            'C' => Tok::Special(self.delimited_text()),
            'N' => {
                let code = self.delimited_text().trim().parse().ok();
                if !self.dev.tty {
                    return code
                        .and_then(|code| self.numbered(code))
                        .map(|node| Tok::Node(Rc::new(node)));
                }
                match code.and_then(char::from_u32) {
                    Some(c) => Tok::Quoted(c),
                    None => return None,
                }
            }
            'f' => {
                let name = self.name()?;
                self.select_font(&name);
                return None;
            }
            'F' => {
                let name = self.name()?;
                self.set_family(&name);
                return None;
            }
            's' => {
                if let Some(size) = self.size_escape() {
                    self.set_size(size);
                }
                return None;
            }
            'm' | 'M' => {
                let name = self.name()?;
                self.select_color(&name, c == 'M');
                return None;
            }
            'H' | 'S' => {
                let text = self.delimited_text();
                if !self.dev.tty {
                    self.stretch(c, &text);
                }
                return None;
            }
            'k' => {
                let name = self.name()?;
                let at = self.position();
                self.set_register(&name, at);
                return None;
            }
            'R' => {
                self.register_escape();
                return None;
            }
            'h' => {
                self.origin = self.position();
                let n = self.delimited_number('m')?;
                Tok::Node(Rc::new(Node::Motion(super::quantum(n, self.dev.hor))))
            }
            'v' => {
                self.origin = self.position_now();
                let n = self.delimited_number('v')?;
                Tok::Node(Rc::new(Node::Raise(-super::quantum(n, self.dev.vert))))
            }
            'u' => Tok::Node(Rc::new(Node::Raise(self.half()))),
            'd' => Tok::Node(Rc::new(Node::Raise(-self.half()))),
            'r' if self.dev.tty => Tok::Node(Rc::new(Node::Raise(super::VERTICAL))),
            'r' => Tok::Node(Rc::new(Node::Raise(self.em()))),
            'x' => {
                let n = self.delimited_number('v')?;
                Tok::Node(Rc::new(Node::Extra(super::quantum(n, self.dev.vert))))
            }
            'w' => {
                let nodes = self.delimited_nodes();
                let width: i64 = nodes.iter().map(Node::width).sum();
                self.width_registers(&nodes);
                self.push_str(width.to_string());
                return None;
            }
            'A' => {
                let name = self.delimited_text();
                let valid = !name.is_empty() && !name.contains([' ', '\t']);
                self.push_str(if valid { "1" } else { "0" });
                return None;
            }
            'B' => {
                let text_ = self.delimited_text();
                let valid = self.measure(&text_, 'u').is_some();
                self.push_str(if valid { "1" } else { "0" });
                return None;
            }
            'o' => {
                let nodes = self.delimited_nodes();
                Tok::Node(Rc::new(Node::over(nodes)))
            }
            'b' => {
                let nodes = self.delimited_nodes();
                Tok::Node(Rc::new(Node::Pile(nodes)))
            }
            'z' => {
                let saved = std::mem::take(&mut self.env.partial);
                self.next();
                if self.tok == Tok::Newline {
                    self.warn("missing", "missing ordinary or special character");
                    self.env.partial = saved;
                    return Some(Tok::Newline);
                }
                self.add();
                let nodes = std::mem::replace(&mut self.env.partial, saved).nodes;
                Tok::Node(Rc::new(Node::Zero(nodes)))
            }
            'Z' => {
                let nodes = self.delimited_nodes();
                let nodes = if self.dev.tty {
                    nodes
                } else {
                    vec![Node::Group(nodes)]
                };
                Tok::Node(Rc::new(Node::Zero(nodes)))
            }
            'l' | 'L' => Tok::Node(Rc::new(self.rule(c == 'L')?)),
            'D' => Tok::Node(Rc::new(self.drawing()?)),
            'X' => {
                let command = self.delimited_text();
                return self.device_command(&command).map(|n| Tok::Node(Rc::new(n)));
            }
            'O' => {
                self.name();
                return None;
            }
            'Y' => {
                let name = self.name()?;
                let body = self.object(&name)?;
                let command = super::request::device_text(&super::request::plain(&body));
                return self.device_command(&command).map(|n| Tok::Node(Rc::new(n)));
            }
            '!' => {
                let line = self.copy_line();
                self.transparent(line);
                return None;
            }
            '\t' => Tok::Tab,
            c => Tok::Char(c),
        })
    }

    /// A delimited argument's characters, with nested escapes that insert
    /// text already replaced.
    pub(crate) fn delimited_text(&mut self) -> String {
        let Some((Item::Char(open), _)) = self.copy() else {
            return String::new();
        };
        let level = self.level;
        let mut out = String::new();
        while let Some((item, _)) = self.copy() {
            match item {
                Item::Char('\n') => {
                    self.push_str("\n");
                    break;
                }
                Item::Char(c) if c == open && self.level == level => break,
                Item::Char(c) => out.push(c),
                _ => (),
            }
        }
        out
    }

    /// A delimited argument formatted on its own, as `\w` measures it. Font
    /// changes inside do not last.
    pub(crate) fn delimited_nodes(&mut self) -> Vec<Node> {
        self.next();
        if matches!(self.tok, Tok::Newline | Tok::Eof) {
            return vec![];
        }
        let (open, level) = (self.tok.clone(), self.level);
        let nodes = self.nodes_until(&open, level);
        if self.tok == Tok::Newline {
            self.push_str("\n");
        }
        nodes
    }

    /// Format tokens up to `close`, which `self.tok` then holds, unless the
    /// line ends first.
    pub(crate) fn nodes_until(&mut self, close: &Tok, level: usize) -> Vec<Node> {
        let saved = std::mem::take(&mut self.env.partial);
        let look = self.look();
        loop {
            self.next();
            match self.tok {
                Tok::Newline | Tok::Eof => break,
                _ if self.tok == *close && self.level == level => break,
                _ => self.add(),
            }
        }
        self.flush_spaces();
        self.restore_look(look);
        std::mem::replace(&mut self.env.partial, saved).nodes
    }

    /// Format stored text on its own.
    pub(crate) fn nodes_of(&mut self, items: &[Item]) -> Vec<Node> {
        let mut items = items.to_vec();
        // A newline cannot occur in the text, so it ends it.
        items.push(Item::Char('\n'));
        let depth = self.frames.len();
        self.push_text(items);
        let saved = std::mem::take(&mut self.env.partial);
        let look = self.look();
        let tok = self.tok.clone();
        loop {
            self.next();
            if matches!(self.tok, Tok::Newline | Tok::Eof) {
                break;
            }
            self.add();
        }
        // A table asks for thousands of texts before it reads on.
        let ended = |frame: &Frame| frame.items.at(frame.pos).is_none();
        if self.frames.len() == depth + 1 && self.frames.last().is_some_and(ended) {
            self.frames.pop();
        }
        self.flush_spaces();
        self.tok = tok;
        self.restore_look(look);
        std::mem::replace(&mut self.env.partial, saved).nodes
    }

    /// Read the rest of a line, and any `\{` block it opens, unprocessed.
    pub(crate) fn block(&mut self) -> Vec<Item> {
        let mut out = Vec::new();
        let mut depth = 0;
        while let Some(item) = self.raw() {
            let c = match &item {
                Item::Char(c) => *c,
                _ => ' ',
            };
            out.push(item);
            if Some(c) == self.escape {
                let Some(next) = self.raw() else {
                    break;
                };
                depth += match next {
                    Item::Char('{') => 1,
                    Item::Char('}') => -1,
                    _ => 0,
                };
                out.push(next);
            } else if c == '\n' && depth <= 0 {
                break;
            }
        }
        out
    }

    /// `\s` with its many forms: the size to set. A terminal has one size, so there
    /// only the argument matters, and only to be skipped.
    fn size_escape(&mut self) -> Option<i64> {
        let mut sign = None;
        let mut next = self.named();
        if let Some((Item::Char(c @ ('+' | '-')), _)) = next {
            sign = Some(c);
            next = self.named();
        }
        let mut digits = String::new();
        let mut expression = None;
        match next {
            Some((Item::Char('('), _)) => {
                let mut left = 2;
                while left > 0 {
                    left -= 1;
                    match self.named() {
                        Some((Item::Char(c @ ('+' | '-')), _)) if sign.is_none() => {
                            sign = Some(c);
                            left = 2;
                        }
                        Some((Item::Char(c), _)) => digits.push(c),
                        _ => (),
                    }
                }
            }
            Some((Item::Char(open @ ('[' | '\'')), _)) => {
                let close = if open == '[' { ']' } else { open };
                let mut text = String::new();
                while let Some((Item::Char(c), _)) = self.named() {
                    if c == close || c == '\n' {
                        break;
                    }
                    text.push(c);
                }
                if let Some(rest) = text.strip_prefix(['+', '-']).filter(|_| sign.is_none()) {
                    sign = text.chars().next();
                    text = rest.to_owned();
                }
                expression = Some(text);
            }
            Some((Item::Char(c), _)) => digits.push(c),
            _ => (),
        }
        if self.dev.tty && !self.is_web() {
            return None;
        }
        let amount = match expression {
            Some(text) => self.measure(&text, 'z')?,
            None => digits.parse::<i64>().ok()? * POINT,
        };
        let now = self.env.size;
        Some(match sign {
            Some('+') => now + amount,
            Some(_) => now - amount,
            None if amount == 0 => self.env.previous_size,
            None => amount,
        })
    }

    /// `\H` and `\S`.
    fn stretch(&mut self, escape: char, text: &str) {
        let (sign, rest) = match text.strip_prefix(['+', '-']) {
            Some(rest) => (text.chars().next(), rest),
            None => (None, text),
        };
        let tall = escape == 'H';
        let Some(amount) = self.measure(rest, if tall { 'z' } else { 'u' }) else {
            return;
        };
        let amount = amount as i32;
        let now = match (tall, self.env.height) {
            (true, 0) => self.env.size as i32,
            (true, height) => height,
            (false, _) => self.env.slant,
        };
        let new = match sign {
            Some('+') => now.saturating_add(amount),
            Some('-') if tall => now.saturating_sub(amount),
            Some('-') => -amount,
            _ => amount,
        };
        if tall {
            self.env.height = if i64::from(new) == self.env.size {
                0
            } else {
                new
            };
        } else {
            self.env.slant = new;
        }
    }

    /// What `\u` and `\d` move by. On a terminal, half an em is less than half a row.
    fn half(&self) -> i64 {
        if self.dev.tty {
            0
        } else {
            self.em() / 2
        }
    }

    /// The registers that `\w` sets.
    fn width_registers(&mut self, nodes: &[Node]) {
        let [high, low, top, bottom] = self.reaches(nodes);
        for (name, value) in [("st", high), ("sb", low), ("rst", top), ("rsb", bottom)] {
            self.set_register(name, value);
        }
        let shown: Vec<&Node> = nodes.iter().filter(|n| !matches!(n, Node::Dummy)).collect();
        // A correction after the last character takes from both, and one before it adds.
        let (last, after) = match shown[..] {
            [.., glyph @ Node::Glyph(_), Node::Kern(more)] => (Some(glyph), *more),
            _ => (shown.last().copied(), 0),
        };
        let before = match shown[..] {
            [Node::Kern(more), Node::Glyph(_)]
            | [Node::Kern(more), Node::Glyph(_), Node::Kern(_)] => *more,
            _ => 0,
        };
        let (mut skew, mut subscript) = (0, 0);
        if let (Some(Node::Glyph(glyph)), false) = (last, self.dev.tty) {
            let size = self.units(i64::from(glyph.style.size));
            let metric = self.metric_of(glyph);
            let slope = self.face_at(glyph.style.font).slope;
            if metric.leans {
                let height = super::faces::scaled(metric.height, size);
                skew = (height as f64 * slope).round() as i64 - after / 2 + before / 2;
            }
            subscript = super::faces::scaled(metric.subscript, size) - after;
        }
        let mut kind = 0;
        for node in nodes {
            let parts = match node {
                Node::Zero(parts) => match parts.first() {
                    Some(Node::Group(parts)) => parts,
                    _ => parts,
                },
                node => std::slice::from_ref(node),
            };
            for part in parts {
                if let (Node::Glyph(glyph), false) = (part, self.dev.tty) {
                    let face = self.face_at(glyph.style.font);
                    kind |= face.kind(self.metric_of(glyph));
                }
            }
        }
        self.set_register("ct", kind);
        self.set_register("skw", skew);
        self.set_register("ssc", subscript);
    }

    fn register_escape(&mut self) {
        let argument = self.delimited_text();
        let Some((name, value)) = argument.trim_start().split_once(' ') else {
            return;
        };
        let old = self.number_of(name);
        if let Some(value) = self.measure_from(value.trim(), 'u', Some(old)) {
            self.set_register(name, value);
        }
    }

    /// Where the next glyph goes, from the start of the input line.
    pub(crate) fn position(&self) -> i64 {
        let Env { partial, .. } = &self.env;
        partial.width + partial.pending as i64 * self.env.space - partial.start
    }

    /// `\l` and `\L`: a line drawn with a repeated character.
    fn rule(&mut self, vertical: bool) -> Option<Node> {
        self.next();
        let (open, level) = (self.tok.clone(), self.level);
        self.next();
        self.origin = self.position();
        let length = self.number(if vertical { 'v' } else { 'm' })?;
        let saved = std::mem::take(&mut self.env.partial);
        let mut name = None;
        while !(self.tok == open && self.level == level) {
            if let (None, Tok::Special(special)) = (&name, &self.tok) {
                name = Some(special.clone());
            }
            if matches!(self.tok, Tok::Newline | Tok::Eof) {
                self.push_str("\n");
                break;
            }
            self.add();
            self.next();
        }
        let mut glyphs = std::mem::replace(&mut self.env.partial, saved).nodes;
        glyphs.retain(|n| {
            n.width() > 0 || !self.dev.tty && matches!(n, Node::Glyph(_) | Node::Group(_))
        });
        let usual = glyphs.is_empty();
        if usual {
            glyphs.push(self.special(if vertical { "br" } else { "ru" })?);
        }
        let glyph = glyphs.swap_remove(0);
        Some(if !self.dev.tty {
            let overlaps = match name.as_deref() {
                None if usual => true,
                Some("br") => vertical,
                Some("ru" | "ul" | "rn" | "radicalex" | "sqrtex") => !vertical,
                _ => {
                    let flags = match &glyph {
                        Node::Glyph(g) => self.flags.get(&g.code).copied().unwrap_or(0),
                        _ => 0,
                    };
                    flags & if vertical { 16 } else { 8 } != 0
                }
            };
            self.typeset_rule(glyph, length, vertical, overlaps)
        } else if vertical {
            let count = length.abs() / super::VERTICAL;
            let count = count.min(COLUMNS);
            let wide = glyph.width();
            let mut parts = Vec::new();
            let down = if length < 0 { 1 } else { -1 };
            for _ in 0..count {
                if length > 0 {
                    parts.push(Node::Raise(down * super::VERTICAL));
                }
                parts.push(Node::Zero(vec![glyph.clone()]));
                if length < 0 {
                    parts.push(Node::Raise(down * super::VERTICAL));
                }
            }
            parts.push(Node::Motion(wide));
            Node::Group(parts)
        } else {
            let line = repeated(&glyph, super::quantum(length.abs(), HORIZONTAL));
            if length.abs() < glyph.width() {
                // There is always one, and only the length is moved over.
                let over = super::quantum(length, HORIZONTAL);
                Node::Group(vec![Node::Zero(vec![glyph]), Node::Motion(over)])
            } else if length < 0 {
                Node::Group(vec![Node::Motion(length), line])
            } else {
                line
            }
        })
    }

    /// The same on a typesetter: glyphs over a distance, or for `\L` one below
    /// another. What does not divide comes before them, and glyphs that may overlap
    /// fill it with one more.
    fn typeset_rule(&mut self, glyph: Node, length: i64, vertical: bool, overlaps: bool) -> Node {
        let distance = length.abs();
        let mut parts = Vec::new();
        if vertical {
            let step = self.em().max(1);
            let count = (distance / step).min(COLUMNS);
            let rest = distance - count * step;
            let extra = overlaps && count > 0;
            let wide = glyph.width();
            let still = Node::Zero(vec![glyph.clone()]);
            if length >= 0 {
                if extra {
                    parts.extend([Node::Raise(-step), still.clone(), Node::Raise(step)]);
                }
                parts.push(Node::Raise(-rest));
                for i in 0..count {
                    let last = i + 1 == count;
                    parts.push(Node::Raise(-step));
                    parts.push(if last { glyph.clone() } else { still.clone() });
                }
            } else {
                for i in 0..count {
                    let last = i + 1 == count && !extra;
                    parts.push(if last { glyph.clone() } else { still.clone() });
                    parts.push(Node::Raise(step));
                }
                parts.push(Node::Raise(rest));
                if extra {
                    parts.extend([Node::Raise(-step), glyph, Node::Raise(step)]);
                }
            }
            if count == 0 {
                parts.push(Node::Motion(wide));
            }
            return Node::Group(parts);
        }
        let own = glyph.width().max(1);
        if length < 0 {
            parts.push(Node::Motion(length));
        }
        let rest = distance % own;
        if distance < own {
            let before = (distance - own) / 2;
            parts.push(Node::Motion(before));
            parts.push(glyph);
            parts.push(Node::Motion(distance - own - before));
        } else {
            if rest > 0 && overlaps {
                parts.push(glyph.clone());
                parts.push(Node::Motion(rest - own));
            } else {
                parts.push(Node::Motion(rest));
            }
            parts.push(repeated(&glyph, distance));
        }
        Node::Group(parts)
    }

    fn drawing(&mut self) -> Option<Node> {
        let start = (self.position(), self.position_now());
        let command = self.delimited_text();
        let mut words = command.split_whitespace();
        let shape = words.next()?;
        if let Some(scheme) = shape.strip_prefix('F') {
            let words = Some(scheme)
                .filter(|s| !s.is_empty())
                .into_iter()
                .chain(words);
            self.fill_escape(words.collect::<Vec<_>>().join(" ").as_str());
            return None;
        }
        let mut numbers = Vec::new();
        for (word, down) in words.zip([false, true].into_iter().cycle()) {
            let (scale, origin) = match shape {
                "t" | "f" => ('u', 0),
                _ if down => ('v', start.1),
                _ => ('m', start.0),
            };
            self.origin = origin;
            let number = self.measure(word, scale);
            self.origin = 0;
            let unit = if down { self.dev.vert } else { self.dev.hor };
            numbers.push(super::quantum(number?, unit));
        }
        self.shape(shape, numbers)
    }

    /// `\X'tty: link URL'` starts a hyperlink and `\X'tty: link'` ends it.
    pub(crate) fn device_command(&mut self, command: &str) -> Option<Node> {
        if self.settings.intermediate || !self.dev.tty {
            return Some(Node::Special(command.to_owned(), self.env.style()));
        }
        let link = command.strip_prefix("tty: link")?;
        (!self.settings.terminal.overstrike).then(|| Node::Link(link.trim().to_owned()))
    }

    fn shape(&mut self, shape: &str, mut numbers: Vec<i64>) -> Option<Node> {
        let kind = shape.chars().next().filter(|_| shape.len() == 1)?;
        let least = match kind {
            'l' => 2,
            'c' | 'C' | 't' | 'f' => 1,
            'e' | 'E' => 2,
            'a' => 4,
            'p' | 'P' | '~' => 2,
            _ => {
                self.warn("range", &format!("unknown drawing command '{shape}'"));
                return None;
            }
        };
        if numbers.len() < least {
            numbers.resize(least, 0);
        }
        let sum = |from: usize| numbers.iter().skip(from).step_by(2).sum::<i64>();
        let (width, down) = match kind {
            'l' | 'p' | 'P' | '~' | 'a' => (sum(0), sum(1)),
            'c' | 'C' | 'e' | 'E' => (numbers[0], 0),
            _ => (0, 0),
        };
        match kind {
            'l' => numbers.truncate(2),
            'a' => numbers.truncate(4),
            'e' | 'E' => numbers.truncate(2),
            'c' => numbers.truncate(1),
            'C' | 't' | 'f' => {
                numbers.truncate(1);
                numbers.push(0);
            }
            _ => (),
        }
        Some(Node::Shape(Rc::new(Shape {
            kind,
            numbers,
            width,
            down,
            style: self.env.style(),
        })))
    }

    /// `\D'F'`: a fill color without a name.
    fn fill_escape(&mut self, text: &str) {
        let mut words = text.splitn(2, ' ');
        let scheme = words.next().unwrap_or_default();
        if matches!(scheme, "" | "d" | "default") {
            self.env.fill_color = None;
            return;
        }
        let scheme = match scheme {
            "r" => "rgb",
            "c" => "cmy",
            "k" => "cmyk",
            "g" => "gray",
            other => other,
        };
        let tok = self.tok.clone();
        let rest = words.next().unwrap_or_default();
        self.push_text(super::input::text(&format!("{scheme} {rest}\n")));
        self.next();
        self.define_named_color("\\D'F'");
        while !matches!(self.tok, Tok::Newline | Tok::Eof) {
            self.next();
        }
        self.tok = tok;
        self.env.fill_color = self.palette.find("\\D'F'");
    }

    pub(crate) fn select_font(&mut self, name: &str) {
        if !self.dev.tty {
            return self.select_face(name);
        }
        // A translation is followed once, and leads to a name and not a number.
        let used = self.font_names.get(name).map_or(name, String::as_str);
        let translated = used != name;
        let font = match used {
            "" | "P" => self.env.previous_font,
            "R" => Font::ROMAN,
            // A heading is bold throughout.
            "I" if !translated && self.in_heading() => Font::BOTH,
            "I" => Font::ITALIC,
            "B" => Font::BOLD,
            "BI" => Font::BOTH,
            "1" if !translated => Font::ROMAN,
            "2" if !translated && self.in_heading() => Font::BOTH,
            "2" if !translated => Font::ITALIC,
            "3" if !translated => Font::BOLD,
            "4" if !translated => Font::BOTH,
            _ if self.is_web() && Font::of_browser(used).is_some() => {
                Font::of_browser(used).unwrap_or_default()
            }
            _ => {
                if name.bytes().all(|b| b.is_ascii_digit()) {
                    self.warn("font", &format!("no font mounted at position {name}"));
                } else {
                    self.warn("font", &format!("cannot select font '{name}'"));
                    // `\fP` that follows changes nothing.
                    self.env.previous_font = self.env.font;
                }
                return;
            }
        };
        self.env.previous_font = std::mem::replace(&mut self.env.font, font);
    }

    pub(crate) fn select_color(&mut self, name: &str, fill: bool) {
        let color = self.palette.find(name);
        if color.is_none() && !matches!(name, "" | "default") {
            self.warn_undefined("color", "color", name);
        }
        let (now, before) = if fill {
            (&mut self.env.fill_color, &mut self.env.previous_fill_color)
        } else {
            (&mut self.env.color, &mut self.env.previous_color)
        };
        let next = match name {
            "" => *before,
            _ => color,
        };
        *before = std::mem::replace(now, next);
    }
}
