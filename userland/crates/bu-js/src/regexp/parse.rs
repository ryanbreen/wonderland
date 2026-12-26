//! Patterns to trees (sections 22.2.1 and B.1.2).
use super::set::CharSet;
use crate::{
    string::{is_space, pair, JsStr},
    unicode::{is_id_continue, is_id_start},
};
use std::{collections::BTreeSet, rc::Rc};

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Flags {
    pub ignore_case: bool,
    pub multiline: bool,
    pub dot_all: bool,
    /// The flag `u` or `v`.
    pub unicode: bool,
    pub sets: bool,
    pub global: bool,
    pub sticky: bool,
    pub indices: bool,
}
impl Flags {
    pub fn read(text: &JsStr) -> Option<Self> {
        let mut flags = Self::default();
        let mut u = false;
        for unit in text.units() {
            let place = match char::from_u32(unit.into())? {
                'd' => &mut flags.indices,
                'g' => &mut flags.global,
                'i' => &mut flags.ignore_case,
                'm' => &mut flags.multiline,
                's' => &mut flags.dot_all,
                'u' => &mut u,
                'v' => &mut flags.sets,
                'y' => &mut flags.sticky,
                _ => return None,
            };
            if std::mem::replace(place, true) {
                return None;
            }
        }
        flags.unicode = u || flags.sets;
        (!(u && flags.sets)).then_some(flags)
    }
}

#[derive(Debug)]
pub enum Node {
    Empty,
    /// One character, and only itself.
    Char(u32),
    Set(Rc<CharSet>),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Group(Box<Node>, u32),
    Look {
        node: Box<Node>,
        behind: bool,
        negative: bool,
    },
    Repeat {
        node: Box<Node>,
        min: u32,
        /// `u32::MAX` for no end.
        max: u32,
        greedy: bool,
        /// The groups inside, which each turn begins without.
        groups: (u32, u32),
    },
    Start(bool),
    End(bool),
    Word {
        negative: bool,
        /// Which characters are in a word.
        set: Rc<CharSet>,
    },
    /// The groups that it can stand for, and whether case matters.
    Back(Vec<u32>, bool),
    NamedBack(String, bool),
}

pub struct Tree {
    pub node: Node,
    pub flags: Flags,
    /// The name of each group, from the first on.
    pub names: Vec<Option<String>>,
}

type Result<T> = std::result::Result<T, &'static str>;

/// The error of a pattern that is too big for the room there is.
pub const MEMORY: &str = "it needs too much memory";
/// The bytes of a node, in a row that grows, and of the instructions that it becomes.
const EACH: usize = 2 * size_of::<Node>() + 2 * size_of::<super::Inst>();

/// Groups inside groups, which take the stack of the machine.
const DEEP: usize = 250;

struct Parser {
    text: Vec<u32>,
    at: usize,
    flags: Flags,
    /// Groups in the whole pattern, and whether any has a name.
    total: u32,
    named: bool,
    names: Vec<Option<String>>,
    /// Where each group is: in which alternatives of which disjunctions.
    paths: Vec<Vec<(u32, u32)>>,
    path: Vec<(u32, u32)>,
    disjunctions: u32,
    depth: usize,
    /// The bytes that the tree may still take.
    left: usize,
}

/// `room` is how many bytes the tree and the program may take.
pub fn parse(source: &JsStr, flags: &JsStr, room: usize) -> Result<Tree> {
    let flags = Flags::read(flags).ok_or("the flags are not valid")?;
    let left = room.checked_sub(source.len() * 4).ok_or(MEMORY)?;
    let text: Vec<u32> = if flags.unicode {
        source.code_points().collect()
    } else {
        source.units().map(u32::from).collect()
    };
    let mut p = Parser {
        text,
        at: 0,
        flags,
        total: 0,
        named: false,
        names: vec![],
        paths: vec![],
        path: vec![],
        disjunctions: 0,
        depth: 0,
        left,
    };
    p.count();
    let mut node = p.disjunction()?;
    if p.at < p.text.len() {
        return Err("a parenthesis closes nothing");
    }
    p.check_names()?;
    p.resolve(&mut node)?;
    p.check_room()?;
    Ok(Tree {
        node,
        flags,
        names: p.names,
    })
}

fn code(c: char) -> u32 {
    c as u32
}
fn digit(c: u32, base: u32) -> Option<u32> {
    char::from_u32(c)?.to_digit(base)
}
fn is_syntax(c: u32) -> bool {
    char::from_u32(c).is_some_and(|c| "^$\\.*+?()[]{}|".contains(c))
}

/// What a class holds. Only with the flag `v` can it have strings.
#[derive(Clone, Default)]
struct Class {
    chars: CharSet,
    /// Those that are not one character.
    strings: BTreeSet<Vec<u32>>,
    /// Whether the way it is written may give it strings.
    may: bool,
}
impl From<CharSet> for Class {
    fn from(chars: CharSet) -> Self {
        Self {
            chars,
            ..Self::default()
        }
    }
}

impl Parser {
    fn peek(&self) -> Option<u32> {
        self.text.get(self.at).copied()
    }
    fn is(&self, c: char) -> bool {
        self.peek() == Some(code(c))
    }
    fn starts(&self, s: &str) -> bool {
        let rest = &self.text[self.at.min(self.text.len())..];
        s.chars()
            .enumerate()
            .all(|(i, c)| rest.get(i) == Some(&code(c)))
    }
    fn eat(&mut self, s: &str) -> bool {
        let found = self.starts(s);
        if found {
            self.at += s.len();
        }
        found
    }
    /// Count the groups, which an escape may mean before they come.
    fn count(&mut self) {
        let mut class = 0;
        let mut i = 0;
        let is = |i: usize, c: char| self.text.get(i) == Some(&code(c));
        while i < self.text.len() {
            if is(i, '\\') {
                i += 1;
            } else if is(i, '[') && (class == 0 || self.flags.sets) {
                class += 1;
            } else if is(i, ']') && class > 0 {
                class -= 1;
            } else if is(i, '(') && class == 0 {
                let name = is(i + 1, '?') && is(i + 2, '<') && !is(i + 3, '=') && !is(i + 3, '!');
                self.named |= name;
                if name || !is(i + 1, '?') {
                    self.total += 1;
                }
            }
            i += 1;
        }
        self.named |= self.flags.unicode;
    }
    /// Two groups can only have the same name when one of them never takes part.
    fn check_names(&self) -> Result<()> {
        for (i, name) in self.names.iter().enumerate() {
            let Some(name) = name else { continue };
            for (j, other) in self.names[..i].iter().enumerate() {
                let apart = || {
                    let (a, b) = (&self.paths[i], &self.paths[j]);
                    a.iter()
                        .any(|(d, n)| b.iter().any(|(e, m)| d == e && n != m))
                };
                if other.as_ref() == Some(name) && !apart() {
                    return Err("two groups have the same name");
                }
            }
        }
        Ok(())
    }
    fn take(&mut self, bytes: usize) {
        self.left = self.left.saturating_sub(bytes);
    }
    fn check_room(&self) -> Result<()> {
        if self.left == 0 {
            Err(MEMORY)
        } else {
            Ok(())
        }
    }
    fn set(&mut self, set: CharSet) -> Node {
        self.take(set.bytes());
        Node::Set(Rc::new(set))
    }
    fn resolve(&mut self, node: &mut Node) -> Result<()> {
        match node {
            Node::NamedBack(name, ignore_case) => {
                let all = self.names.iter().enumerate();
                let same = all.filter(|(_, n)| n.as_ref() == Some(name));
                let groups: Vec<u32> = same.map(|(i, _)| i as u32 + 1).collect();
                if groups.is_empty() {
                    return Err("there is no group with this name");
                }
                self.take(groups.len() * 8);
                *node = Node::Back(groups, *ignore_case);
                self.check_room()
            }
            Node::Seq(list) | Node::Alt(list) => {
                list.iter_mut().try_for_each(|node| self.resolve(node))
            }
            Node::Group(node, _) | Node::Look { node, .. } | Node::Repeat { node, .. } => {
                self.resolve(node)
            }
            _ => Ok(()),
        }
    }

    fn disjunction(&mut self) -> Result<Node> {
        self.depth += 1;
        if self.depth > DEEP {
            return Err("there are too many groups inside groups");
        }
        self.disjunctions += 1;
        let id = self.disjunctions;
        let mut all = vec![];
        loop {
            self.take(EACH);
            self.path.push((id, all.len() as u32));
            all.push(self.alternative()?);
            self.path.pop();
            if !self.eat("|") {
                break;
            }
        }
        self.depth -= 1;
        Ok(match all.len() {
            1 => all.pop().unwrap_or(Node::Empty),
            _ => Node::Alt(all),
        })
    }
    fn alternative(&mut self) -> Result<Node> {
        let mut all = vec![];
        while let Some(c) = self.peek() {
            if c == code('|') || c == code(')') {
                break;
            }
            let first = self.names.len() as u32;
            let (node, repeats) = self.term()?;
            let last = self.names.len() as u32;
            all.push(self.quantifier(node, repeats, (first, last))?);
        }
        Ok(match all.len() {
            0 => Node::Empty,
            1 => all.pop().unwrap_or(Node::Empty),
            _ => Node::Seq(all),
        })
    }
    /// A number that stands here, which stops growing where it does not matter any more.
    fn number(&mut self) -> Option<u64> {
        let start = self.at;
        let mut n = 0u64;
        while let Some(d) = self.peek().and_then(|c| digit(c, 10)) {
            n = n.saturating_mul(10).saturating_add(d.into());
            self.at += 1;
        }
        (self.at > start).then_some(n)
    }
    /// `{n}`, `{n,}`, or `{n,m}`, or nothing at all.
    fn braces(&mut self) -> Option<(u64, u64)> {
        let start = self.at;
        let found = self.eat("{").then(|| {
            let min = self.number()?;
            let max = if self.eat(",") {
                if self.is('}') {
                    u64::MAX
                } else {
                    self.number()?
                }
            } else {
                min
            };
            self.eat("}").then_some((min, max))
        });
        if found.flatten().is_none() {
            self.at = start;
        }
        found.flatten()
    }
    fn quantifier(&mut self, node: Node, repeats: bool, groups: (u32, u32)) -> Result<Node> {
        let (min, max) = match self.peek().and_then(char::from_u32) {
            Some('*') => (0, u64::MAX),
            Some('+') => (1, u64::MAX),
            Some('?') => (0, 1),
            Some('{') => match self.braces() {
                Some(found) => {
                    self.at -= 1;
                    found
                }
                None if self.flags.unicode => return Err("a brace opens nothing"),
                None => return Ok(node),
            },
            _ => return Ok(node),
        };
        self.at += 1;
        let greedy = !self.eat("?");
        if !repeats {
            return Err("there is nothing to repeat");
        }
        if min > max {
            return Err("the numbers of a quantifier are out of order");
        }
        let small = |n: u64| n.min(u32::MAX.into()) as u32;
        Ok(Node::Repeat {
            node: Box::new(node),
            min: small(min),
            max: small(max),
            greedy,
            groups,
        })
    }
    /// A character as it is, or all that differ from it by case only.
    fn char(&mut self, c: u32) -> Node {
        if self.flags.ignore_case {
            let set = CharSet::one(c).closed(self.flags.unicode);
            if set.single().is_none() {
                return self.set(set);
            }
        }
        Node::Char(c)
    }
    fn word(&self) -> CharSet {
        let set = CharSet::new(vec![(48, 58), (65, 91), (95, 96), (97, 123)]);
        if self.flags.unicode && self.flags.ignore_case {
            set.closed(true)
        } else {
            set
        }
    }
    /// An atom or an assertion, and whether it can be repeated.
    fn term(&mut self) -> Result<(Node, bool)> {
        self.take(EACH);
        self.check_room()?;
        let c = self.text[self.at];
        let node = match char::from_u32(c).unwrap_or('a') {
            '^' => {
                self.at += 1;
                return Ok((Node::Start(self.flags.multiline), false));
            }
            '$' => {
                self.at += 1;
                return Ok((Node::End(self.flags.multiline), false));
            }
            '(' => return self.group(),
            '.' => {
                self.at += 1;
                let mut set = CharSet::default().not();
                if !self.flags.dot_all {
                    let ends = vec![(10, 11), (13, 14), (0x2028, 0x202A)];
                    set = set.minus(&CharSet::new(ends));
                }
                self.set(set)
            }
            '[' => {
                self.at += 1;
                let class = self.class()?;
                self.class_node(class)
            }
            '\\' => {
                self.at += 1;
                if self.is('b') || self.is('B') {
                    let negative = self.is('B');
                    self.at += 1;
                    let set = Rc::new(self.word());
                    self.take(set.bytes());
                    return Ok((Node::Word { negative, set }, false));
                }
                self.atom_escape()?
            }
            '*' | '+' | '?' => return Err("there is nothing to repeat"),
            '{' if self.flags.unicode => return Err("a brace opens nothing"),
            '{' if self.braces().is_some() => return Err("there is nothing to repeat"),
            '}' | ']' if self.flags.unicode => return Err("a bracket closes nothing"),
            _ => {
                self.at += 1;
                self.char(c)
            }
        };
        Ok((node, true))
    }
    fn close(&mut self) -> Result<()> {
        if self.eat(")") {
            Ok(())
        } else {
            Err("a group has no end")
        }
    }
    fn group(&mut self) -> Result<(Node, bool)> {
        self.at += 1;
        for (start, behind, negative) in [
            ("?=", false, false),
            ("?!", false, true),
            ("?<=", true, false),
            ("?<!", true, true),
        ] {
            if self.eat(start) {
                let node = Box::new(self.disjunction()?);
                self.close()?;
                let node = Node::Look {
                    node,
                    behind,
                    negative,
                };
                return Ok((node, !behind && !self.flags.unicode));
            }
        }
        if self.starts("?") && !self.starts("?<") {
            self.at += 1;
            let old = self.flags;
            self.modifiers()?;
            let node = self.disjunction()?;
            self.flags = old;
            self.close()?;
            return Ok((node, true));
        }
        let name = if self.eat("?") {
            Some(self.name()?)
        } else {
            None
        };
        self.names.push(name);
        self.take(48 + self.path.len() * 8);
        self.paths.push(self.path.clone());
        let number = self.names.len() as u32;
        let node = self.disjunction()?;
        self.close()?;
        Ok((Node::Group(Box::new(node), number), true))
    }
    /// `i`, `m`, and `s`, and those to take away after a hyphen.
    fn modifiers(&mut self) -> Result<()> {
        let mut seen = vec![];
        let mut on = true;
        while !self.eat(":") {
            let c = self.peek().and_then(char::from_u32);
            self.at += 1;
            let place = match c {
                Some('i') => &mut self.flags.ignore_case,
                Some('m') => &mut self.flags.multiline,
                Some('s') => &mut self.flags.dot_all,
                Some('-') if on => {
                    on = false;
                    continue;
                }
                _ => return Err("a group begins in a way that is not valid"),
            };
            if seen.contains(&c) {
                return Err("a flag of a group comes twice");
            }
            seen.push(c);
            *place = on;
        }
        if !on && seen.is_empty() {
            return Err("a group has no flags");
        }
        Ok(())
    }
    /// `<name>`.
    fn name(&mut self) -> Result<String> {
        const BAD: &str = "the name of a group is not valid";
        if !self.eat("<") {
            return Err(BAD);
        }
        let mut name = String::new();
        loop {
            let mut c = self.peek().ok_or(BAD)?;
            self.at += 1;
            if c == code('>') && !name.is_empty() {
                return Ok(name);
            }
            if c == code('\\') {
                c = if self.eat("u") {
                    self.unicode_escape(true)
                } else {
                    None
                }
                .ok_or(BAD)?;
            } else if (0xD800..0xDC00).contains(&c) {
                // Without the flag `u`, the two halves of a character come one by one.
                if let Some(low @ 0xDC00..0xE000) = self.peek() {
                    self.at += 1;
                    c = pair(c as u16, low as u16);
                }
            }
            let ok = match c {
                36 | 95 => true,
                0x200C | 0x200D => !name.is_empty(),
                _ if name.is_empty() => is_id_start(c),
                _ => is_id_continue(c),
            };
            name.push(char::from_u32(c).filter(|_| ok).ok_or(BAD)?);
        }
    }

    // Escapes.

    fn hex(&mut self, count: usize) -> Option<u32> {
        let digits = self.text.get(self.at..self.at + count)?;
        let n = digits
            .iter()
            .try_fold(0, |n, c| Some(n * 16 + digit(*c, 16)?))?;
        self.at += count;
        Some(n)
    }
    /// What follows `\u`.
    fn unicode_escape(&mut self, unicode: bool) -> Option<u32> {
        let start = self.at;
        if unicode && self.eat("{") {
            let mut n = 0;
            let first = self.at;
            while let Some(d) = self.peek().and_then(|c| digit(c, 16)) {
                n = (n * 16 + d).min(0x110000);
                self.at += 1;
            }
            let ok = self.at > first && n < 0x110000 && self.eat("}");
            if !ok {
                self.at = start;
            }
            return ok.then_some(n);
        }
        let high = self.hex(4)?;
        if unicode && (0xD800..0xDC00).contains(&high) && self.starts("\\u") {
            let after = self.at;
            self.at += 2;
            if let Some(low @ 0xDC00..0xE000) = self.hex(4) {
                return Some(pair(high as u16, low as u16));
            }
            self.at = after;
        }
        Some(high)
    }
    fn atom_escape(&mut self) -> Result<Node> {
        let Some(c) = self.peek() else {
            return Err("a backslash ends the pattern");
        };
        let start = self.at;
        if (49..58).contains(&c) {
            let n = self.number().unwrap_or(0);
            if n <= self.total.into() {
                return Ok(Node::Back(vec![n as u32], self.flags.ignore_case));
            }
            if self.flags.unicode {
                return Err("there is no group with this number");
            }
            self.at = start;
        }
        if c == code('k') && self.named {
            self.at += 1;
            let name = self.name()?;
            return Ok(Node::NamedBack(name, self.flags.ignore_case));
        }
        if let Some(class) = self.class_escape()? {
            return Ok(self.class_node(class));
        }
        let c = self.char_escape(false)?;
        Ok(self.char(c))
    }
    /// An escape that stands for one character.
    fn char_escape(&mut self, in_class: bool) -> Result<u32> {
        const BAD: &str = "an escape is not valid";
        let unicode = self.flags.unicode;
        let c = self.peek().ok_or("a backslash ends the pattern")?;
        let next = self.text.get(self.at + 1).copied();
        self.at += 1;
        let letter = char::from_u32(c).unwrap_or('\u{FFFD}');
        Ok(match letter {
            'f' => 12,
            'n' => 10,
            'r' => 13,
            't' => 9,
            'v' => 11,
            'c' => match next.and_then(char::from_u32) {
                Some(l) if l.is_ascii_alphabetic() => {
                    self.at += 1;
                    code(l) % 32
                }
                Some(l) if in_class && !unicode && (l.is_ascii_digit() || l == '_') => {
                    self.at += 1;
                    code(l) % 32
                }
                _ if unicode => return Err(BAD),
                _ => {
                    // The backslash itself, and then the letter.
                    self.at -= 1;
                    92
                }
            },
            '0' if next.is_none_or(|c| digit(c, 10).is_none()) => 0,
            '0'..='7' if !unicode => {
                let mut n = c - 48;
                let most = if n < 4 { 2 } else { 1 };
                for _ in 0..most {
                    let Some(d) = self.peek().and_then(|c| digit(c, 8)) else {
                        break;
                    };
                    n = n * 8 + d;
                    self.at += 1;
                }
                n
            }
            'x' => match self.hex(2) {
                Some(n) => n,
                None if unicode => return Err(BAD),
                None => c,
            },
            'u' => match self.unicode_escape(unicode) {
                Some(n) => n,
                None if unicode => return Err(BAD),
                None => c,
            },
            _ if unicode => {
                if !(is_syntax(c) || c == 47 || in_class && c == 45) {
                    return Err(BAD);
                }
                c
            }
            'k' if self.named => return Err(BAD),
            _ => c,
        })
    }
    /// An escape that stands for a set of characters, such as `\d`.
    fn class_escape(&mut self) -> Result<Option<Class>> {
        let Some(c) = self.peek().and_then(char::from_u32) else {
            return Ok(None);
        };
        let set = match c {
            'd' | 'D' => CharSet::new(vec![(48, 58)]),
            's' | 'S' => {
                let all = (0..0x10000).filter(|c| is_space(*c as u16));
                CharSet::new(all.map(|c| (c, c + 1)).collect())
            }
            'w' | 'W' => self.fold(self.word()),
            'p' | 'P' if self.flags.unicode => {
                self.at += 1;
                let set = self.property()?;
                return Ok(Some(if c == 'P' {
                    self.not(&set).into()
                } else {
                    set.into()
                }));
            }
            _ => return Ok(None),
        };
        self.at += 1;
        Ok(Some(if c.is_ascii_uppercase() {
            self.not(&set).into()
        } else {
            set.into()
        }))
    }
    /// With the flags `v` and `i`, sets hold only what characters fold to.
    fn folds(&self) -> bool {
        self.flags.sets && self.flags.ignore_case
    }
    fn fold(&self, set: CharSet) -> CharSet {
        if self.folds() {
            set.folded()
        } else {
            set
        }
    }
    fn not(&self, set: &CharSet) -> CharSet {
        if self.folds() {
            CharSet::default().not().folded().minus(set)
        } else {
            set.not()
        }
    }
    /// `{Name}` or `{Name=Value}`.
    fn property(&mut self) -> Result<CharSet> {
        const BAD: &str = "there is no property with this name";
        if !self.eat("{") {
            return Err(BAD);
        }
        let end = self.text[self.at..].iter().position(|c| *c == code('}'));
        let end = self.at + end.ok_or(BAD)?;
        let all: Option<String> = self.text[self.at..end]
            .iter()
            .map(|c| char::from_u32(*c))
            .collect();
        let all = all.ok_or(BAD)?;
        self.at = end + 1;
        let set = match all.split_once('=') {
            Some((name, value)) => {
                let name = match name {
                    "General_Category" | "gc" => "gc",
                    "Script" | "sc" => "sc",
                    "Script_Extensions" | "scx" => "scx",
                    _ => return Err(BAD),
                };
                CharSet::named(&format!("{name}={value}"))
            }
            None => CharSet::named(&all).or_else(|| CharSet::named(&format!("gc={all}"))),
        };
        Ok(self.fold(set.ok_or(BAD)?))
    }

    // Classes.

    fn class_node(&mut self, class: Class) -> Node {
        let mut chars = class.chars;
        if self.flags.ignore_case {
            chars = chars.closed(self.flags.unicode);
        }
        let chars = self.set(chars);
        if class.strings.is_empty() {
            return chars;
        }
        // The longest first, and one character before none.
        let mut strings: Vec<&Vec<u32>> = class.strings.iter().collect();
        strings.sort_by_key(|s| std::cmp::Reverse(s.len()));
        let empty = strings.last().is_some_and(|s| s.is_empty());
        let mut all: Vec<Node> = strings
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| Node::Seq(s.iter().map(|c| self.char(*c)).collect()))
            .collect();
        all.push(chars);
        if empty {
            all.push(Node::Empty);
        }
        Node::Alt(all)
    }
    fn class(&mut self) -> Result<Class> {
        let negative = self.eat("^");
        let class = if self.flags.sets {
            self.set_expression()?
        } else {
            self.ranges()?
        };
        if !self.eat("]") {
            return Err("a class has no end");
        }
        if !negative {
            return Ok(class);
        }
        if class.may {
            return Err("a class with strings cannot be negated");
        }
        if !self.flags.sets && self.flags.ignore_case {
            // Case counts before the class is turned around.
            return Ok(class.chars.closed(self.flags.unicode).not().into());
        }
        Ok(self.not(&class.chars).into())
    }
    /// What a class holds without the flag `v`.
    fn ranges(&mut self) -> Result<Class> {
        let mut all = vec![];
        let mut sets: Vec<CharSet> = vec![];
        while !self.is(']') {
            if self.at >= self.text.len() {
                return Err("a class has no end");
            }
            self.check_room()?;
            let a = self.class_atom()?;
            if self.is('-') && self.text.get(self.at + 1).is_some_and(|c| *c != code(']')) {
                self.at += 1;
                let b = self.class_atom()?;
                match (a, b) {
                    (Ok(a), Ok(b)) if a <= b => all.push((a, b + 1)),
                    (Ok(_), Ok(_)) => return Err("a range of a class is out of order"),
                    _ if self.flags.unicode => return Err("a range of a class needs characters"),
                    (a, b) => {
                        all.push((45, 46));
                        for one in [a, b] {
                            match one {
                                Ok(c) => all.push((c, c + 1)),
                                Err(set) => sets.push(set),
                            }
                        }
                    }
                }
                continue;
            }
            match a {
                Ok(c) => all.push((c, c + 1)),
                Err(set) => sets.push(set),
            }
        }
        self.check_room()?;
        sets.iter().for_each(|set| all.extend(set.ranges()));
        Ok(CharSet::new(all).into())
    }
    /// One character, or a set such as `\d`.
    fn class_atom(&mut self) -> Result<std::result::Result<u32, CharSet>> {
        let c = self.peek().ok_or("a class has no end")?;
        self.at += 1;
        if c != code('\\') {
            return Ok(Ok(c));
        }
        if self.eat("b") {
            return Ok(Ok(8));
        }
        if let Some(class) = self.class_escape()? {
            self.take(class.chars.bytes());
            return Ok(Err(class.chars));
        }
        self.char_escape(true).map(Ok)
    }
    /// What a class holds with the flag `v`.
    fn set_expression(&mut self) -> Result<Class> {
        if self.is(']') {
            return Ok(Class::default());
        }
        let mut all = self.operand(true)?;
        if self.starts("&&") || self.starts("--") {
            let both = self.starts("&&");
            let sign = if both { "&&" } else { "--" };
            while self.eat(sign) {
                if both && self.is('&') {
                    return Err("a class has a sign too many");
                }
                let b = self.operand(false)?;
                if both {
                    all.chars = all.chars.and(&b.chars);
                    all.strings.retain(|s| b.strings.contains(s));
                    all.may &= b.may;
                } else {
                    all.chars = all.chars.minus(&b.chars);
                    all.strings.retain(|s| !b.strings.contains(s));
                }
            }
            if !self.is(']') {
                return Err("a class mixes signs");
            }
            return Ok(all);
        }
        while !self.is(']') {
            let b = self.operand(true)?;
            all.chars = all.chars.or(&b.chars);
            all.strings.extend(b.strings);
            all.may |= b.may;
            if self.starts("&&") || self.starts("--") {
                return Err("a class mixes signs");
            }
        }
        Ok(all)
    }
    /// A class inside a class, strings, a character, or a range where one can be.
    fn operand(&mut self, range: bool) -> Result<Class> {
        if self.eat("[") {
            self.depth += 1;
            if self.depth > DEEP {
                return Err("there are too many classes inside classes");
            }
            let class = self.class()?;
            self.depth -= 1;
            return Ok(class);
        }
        if self.eat("\\q{") {
            return self.strings();
        }
        if self.is('\\') {
            self.at += 1;
            if let Some(class) = self.class_escape()? {
                return Ok(class);
            }
            self.at -= 1;
        }
        let a = self.set_char()?;
        if range && self.is('-') && !self.starts("--") {
            self.at += 1;
            let b = self.set_char()?;
            if a > b {
                return Err("a range of a class is out of order");
            }
            return Ok(self.fold(CharSet::new(vec![(a, b + 1)])).into());
        }
        Ok(self.fold(CharSet::one(a)).into())
    }
    fn set_char(&mut self) -> Result<u32> {
        let c = self.peek().ok_or("a class has no end")?;
        let next = self.text.get(self.at + 1).copied();
        let is = |list: &str, c: u32| char::from_u32(c).is_some_and(|c| list.contains(c));
        self.at += 1;
        if c == code('\\') {
            let Some(c) = next else {
                return Err("a class has no end");
            };
            if is("&-!#%,:;<=>@`~", c) {
                self.at += 1;
                return Ok(c);
            }
            if self.eat("b") {
                return Ok(8);
            }
            return self.char_escape(false);
        }
        if is("()[]{}/-|", c) || next == Some(c) && is("&!#$%*+,.:;<=>?@^`~", c) {
            return Err("a character of a class needs a backslash");
        }
        Ok(c)
    }
    /// What follows `\q{`.
    fn strings(&mut self) -> Result<Class> {
        let mut class = Class::default();
        let mut chars = vec![];
        let mut one = vec![];
        loop {
            let end = self.eat("}");
            if end || self.eat("|") {
                match one[..] {
                    [c] => chars.push((c, c + 1)),
                    _ => {
                        class.may = true;
                        self.take((one.len() + 1) * EACH);
                        self.check_room()?;
                        class.strings.insert(std::mem::take(&mut one));
                    }
                }
                one.clear();
                if end {
                    class.chars = self.fold(CharSet::new(chars));
                    return Ok(class);
                }
                continue;
            }
            let c = self.set_char()?;
            one.push(if self.folds() {
                crate::unicode::fold(c)
            } else {
                c
            });
        }
    }
}
