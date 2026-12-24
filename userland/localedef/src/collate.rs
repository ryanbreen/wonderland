//! LC_COLLATE: the order of characters, and the weights that compare them.
//!
//! An element is a character, a sequence of them that sorts as one, or a
//! symbol that only gives a weight. The elements form one list, in which
//! `reorder-after` moves them, and the weights are numbered by that list once
//! the source has been read.
use crate::charmap::Charmap;
use crate::ctype::{garbage, Translit};
use crate::lexer::{code, Lexer, Names, Range, Token};
use crate::report::Report;
use crate::source::{Context, Fatal};
use crate::table::Table;
use locale::format::{Builder, Category};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range as Span;

const FORWARD: u8 = 1;
const BACKWARD: u8 = 2;
const POSITION: u8 = 4;
/// The most levels of weights, one bit each in a mask.
const MAX_LEVELS: usize = 32;
/// The end of the list, and a place that is not in it.
const NONE: u32 = u32::MAX;
/// The start of the list, which is an element that nothing names.
const HEAD: usize = 0;

struct Element {
    /// Its name between angle brackets, or nothing for a character.
    name: Vec<u8>,
    /// The characters it stands for, or nothing for a symbol.
    wide: Vec<u32>,
    /// What `collating-element` made it from, in the character map. There are
    /// no bytes when a character has none, and no transliteration either.
    sequence: Option<Vec<u8>>,
    /// Whether another element stands for the same characters.
    is_double: bool,
    /// The elements that give its weight at each level, in `Collate::pool`.
    /// It has its own weight at a level that is not there.
    weights: Vec<Option<Span<usize>>>,
    section: u32,
    /// Where it was put in order: a file and a line.
    place: Option<(u32, u32)>,
    before: u32,
    after: u32,
}

struct Section {
    name: Vec<u8>,
    /// Its place among the sections that were ordered.
    order: Option<u32>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Kind {
    #[default]
    Undefined,
    Codepoint,
    Order,
}

/// What the next line may be.
#[derive(Clone, Copy, PartialEq)]
enum State {
    Declarations,
    Order,
    Reorder,
    Done,
}

pub struct Collate {
    kind: Kind,
    elements: Vec<Element>,
    characters: HashMap<u32, u32>,
    /// The elements with names.
    names: HashMap<Vec<u8>, u32>,
    pool: Vec<u32>,
    files: Vec<Vec<u8>>,
    copied: HashSet<Vec<u8>>,
    /// The element that the next one follows.
    cursor: u32,
    sections: Vec<Section>,
    /// The rules of the sections in the order that they were ordered.
    rules: Vec<Vec<u8>>,
    section: u32,
    levels: usize,
    defines: HashSet<Vec<u8>>,
    /// The line of `UNDEFINED`.
    undefined: Option<usize>,
}

impl Default for Collate {
    fn default() -> Self {
        let mut new = Self {
            kind: Kind::default(),
            elements: Vec::new(),
            characters: HashMap::new(),
            names: HashMap::new(),
            pool: Vec::new(),
            files: Vec::new(),
            copied: HashSet::new(),
            cursor: HEAD as u32,
            sections: Vec::new(),
            rules: Vec::new(),
            section: 0,
            levels: 0,
            defines: HashSet::new(),
            undefined: None,
        };
        new.add(Vec::new(), Vec::new());
        new
    }
}

/// A line of weights that has been read.
type Weights = Vec<Option<Vec<u32>>>;

fn syntax_error(lexer: &mut Lexer<'_>) {
    lexer.error("LC_COLLATE: syntax error");
    lexer.skip_line();
}

impl Collate {
    fn add(&mut self, name: Vec<u8>, wide: Vec<u32>) -> u32 {
        self.elements.push(Element {
            name,
            wide,
            sequence: None,
            is_double: false,
            weights: Vec::new(),
            section: 0,
            place: None,
            before: NONE,
            after: NONE,
        });
        self.elements.len() as u32 - 1
    }

    fn character(&mut self, c: u32) -> u32 {
        if let Some(&at) = self.characters.get(&c) {
            return at;
        }
        let at = self.add(Vec::new(), vec![c]);
        self.characters.insert(c, at);
        at
    }

    /// The element of a character or a name, which need not be known yet.
    fn element(&mut self, token: &Token, names: &Names<'_>) -> Option<u32> {
        match token {
            Token::Code(c) => Some(self.character(*c)),
            Token::Symbol(name) => {
                if let Some(&at) = self.names.get(name) {
                    return Some(at);
                }
                // A character may have another name in the character map.
                let c = names.charmap.named(name);
                if let Some(c) = c.and_then(|bytes| names.charmap.decode(bytes)) {
                    return Some(self.character(c));
                }
                let at = self.add(name.clone(), Vec::new());
                self.names.insert(name.clone(), at);
                Some(at)
            }
            _ => None,
        }
    }

    /// Put an element after the last one, wherever it was before.
    fn place(&mut self, at: u32) {
        if at == self.cursor {
            return;
        }
        let Element { before, after, .. } = self.elements[at as usize];
        if before != NONE {
            self.elements[before as usize].after = after;
            if after != NONE {
                self.elements[after as usize].before = before;
            }
        }
        let next = self.elements[self.cursor as usize].after;
        self.elements[self.cursor as usize].after = at;
        if next != NONE {
            self.elements[next as usize].before = at;
        }
        let element = &mut self.elements[at as usize];
        (element.before, element.after) = (self.cursor, next);
        self.cursor = at;
    }

    /// The elements in their order.
    fn list(&self) -> impl Iterator<Item = u32> + '_ {
        let next = |at: u32| Some(self.elements[at as usize].after).filter(|&at| at != NONE);
        std::iter::successors(next(HEAD as u32), move |&at| next(at))
    }

    fn describe(&self, at: u32) -> Vec<u8> {
        let element = &self.elements[at as usize];
        match element.wide[..] {
            [c] if element.name.is_empty() => format!("U{c:08X}").into_bytes(),
            _ => element.name.clone(),
        }
    }

    pub fn section(
        &mut self,
        context: &Context<'_>,
        translit: &Translit,
        lexer: &mut Lexer<'_>,
        category: Category,
        depth: usize,
    ) -> Result<(), Fatal> {
        let names = context.names(Some(translit));
        let file = self.files.len() as u32;
        self.files.push(lexer.file.clone());
        let mut state = State::Declarations;
        let mut empty = true;
        // Whether the lines of each `ifdef` around this one are read.
        let mut conditions: Vec<bool> = Vec::new();
        // The start of a range, and the weights of what is in it.
        let mut range: Option<(u32, Range, Weights)> = None;
        loop {
            let token = lexer.next(&names);
            let word: &[u8] = match &token {
                Token::Eol => continue,
                Token::Eof => {
                    lexer.error("LC_COLLATE: premature end of file");
                    return Ok(());
                }
                Token::Word(word) => word,
                _ => b"",
            };
            let is_read = conditions.iter().all(|&read| read);
            match word {
                b"ifdef" | b"ifndef" => {
                    match lexer.next(&names) {
                        Token::Word(name) => {
                            conditions.push(self.defines.contains(&name) == (word == b"ifdef"));
                            lexer.finish_line(&names, garbage);
                        }
                        _ => syntax_error(lexer),
                    }
                    continue;
                }
                b"else" | b"endif" => {
                    match conditions.pop() {
                        None => {
                            syntax_error(lexer);
                            continue;
                        }
                        Some(read) if word == b"else" => conditions.push(!read),
                        Some(_) => {}
                    }
                    lexer.finish_line(&names, garbage);
                    continue;
                }
                b"END" => {}
                _ if !is_read => {
                    lexer.skip_line();
                    continue;
                }
                _ => {}
            }
            match word {
                b"END" => {
                    if state == State::Order {
                        lexer.error("LC_COLLATE: missing `order_end' keyword");
                    } else if state == State::Reorder {
                        lexer.error("LC_COLLATE: missing `reorder-end' keyword");
                    }
                    if !conditions.is_empty() {
                        lexer.error("LC_COLLATE: missing `endif' keyword");
                    }
                    if empty {
                        lexer.error("LC_COLLATE: empty category description not allowed");
                    }
                    context.end(lexer, category);
                    return Ok(());
                }
                _ if state == State::Done => syntax_error(lexer),
                b"copy" if state == State::Declarations => {
                    empty = false;
                    // A source that two others copy is read once.
                    let from = context.copied(lexer);
                    if let Some(from) = from.filter(|from| self.copied.insert(from.clone())) {
                        let copied = context.translit(&from);
                        let translit = copied.as_deref().unwrap_or(translit);
                        context.copy(&from, category, depth, |context, lexer, depth| {
                            self.section(context, translit, lexer, category, depth)
                        })?;
                    }
                }
                b"codepoint_collation" if state == State::Declarations => {
                    empty = false;
                    lexer.finish_line(&names, |lexer| {
                        lexer.error("LC_COLLATE: syntax error");
                    });
                    self.kind = Kind::Codepoint;
                }
                b"define" | b"undef" if state == State::Declarations => match lexer.next(&names) {
                    Token::Word(name) => {
                        if word == b"define" {
                            self.defines.insert(name);
                        } else {
                            self.defines.remove(&name);
                        }
                        lexer.finish_line(&names, garbage);
                    }
                    _ => syntax_error(lexer),
                },
                b"script" | b"section-symbol" if state == State::Declarations => {
                    match lexer.next(&names) {
                        Token::Symbol(name) => {
                            if self.sections.iter().any(|s| s.name == name) {
                                lexer.error(
                                    [b"duplicate definition of script `", &name[..], b"'"].concat(),
                                );
                            } else {
                                self.sections.push(Section { name, order: None });
                            }
                            lexer.finish_line(&names, garbage);
                        }
                        _ => syntax_error(lexer),
                    }
                }
                b"collating-symbol" if state == State::Declarations => self.symbols(lexer, &names),
                b"collating-element" if state == State::Declarations => {
                    self.sequence(lexer, &names)
                }
                b"symbol-equivalence" if state == State::Declarations => {
                    self.equivalence(lexer, &names)
                }
                b"order_start" if state == State::Declarations => {
                    empty = false;
                    self.kind = Kind::Order;
                    if self.order_start(lexer, &names) {
                        self.cursor = self.list().last().unwrap_or(HEAD as u32);
                        state = State::Order;
                    }
                }
                b"order_end" if state == State::Order => {
                    self.no_range(lexer, &mut range, "order_end");
                    lexer.finish_line(&names, garbage);
                    state = State::Declarations;
                }
                b"reorder-after"
                    if matches!(state, State::Declarations | State::Reorder)
                        && self.kind == Kind::Order =>
                {
                    self.no_range(lexer, &mut range, "reorder-after");
                    state = State::Reorder;
                    let token = lexer.next(&names);
                    let Some(at) = self.element(&token, &names) else {
                        syntax_error(lexer);
                        continue;
                    };
                    if self.elements[at as usize].before == NONE {
                        lexer.error(
                            [
                                b"LC_COLLATE: cannot reorder after ",
                                &self.describe(at)[..],
                                b": symbol not known",
                            ]
                            .concat(),
                        );
                    } else {
                        self.cursor = at;
                    }
                    lexer.finish_line(&names, garbage);
                }
                b"reorder-end" if state == State::Reorder => {
                    self.no_range(lexer, &mut range, "reorder-end");
                    lexer.finish_line(&names, garbage);
                    state = State::Done;
                }
                // The characters without an entry sort as the first element
                // does, and no weight here changes that, as in the reference.
                b"UNDEFINED" if state == State::Order => {
                    if let Some(line) = self.undefined.replace(lexer.line) {
                        let place = [&lexer.file[..], b":", line.to_string().as_bytes()].concat();
                        lexer.error(
                            [
                                b"LC_COLLATE: order for `UNDEFINED' already defined at ",
                                &place[..],
                            ]
                            .concat(),
                        );
                    }
                    lexer.skip_line();
                }
                // There is no limit to set.
                b"coll_weight_max" if state == State::Declarations => lexer.skip_line(),
                b"" if matches!(state, State::Order | State::Reorder) => {
                    if let Token::Range(kind) = token {
                        if range.is_some() || self.cursor == HEAD as u32 {
                            syntax_error(lexer);
                            continue;
                        }
                        let weights = self.weights(lexer, &names, true);
                        range = Some((self.cursor, kind, weights));
                        continue;
                    }
                    let Some(at) = self.element(&token, &names) else {
                        syntax_error(lexer);
                        continue;
                    };
                    let line = lexer.line as u32;
                    let weights = self.weights(lexer, &names, false);
                    if let Some((from, kind, weights)) = range.take() {
                        self.between(lexer, &names, from, at, kind, &weights, (file, line));
                    }
                    self.order(lexer, at, weights, (file, line), state == State::Reorder);
                }
                // Before the first section, the symbols that weigh the least.
                b"" if state == State::Declarations && self.kind != Kind::Order => {
                    let symbol = match &token {
                        Token::Symbol(name) => self.names.get(name).copied(),
                        _ => None,
                    };
                    match symbol.filter(|&at| self.elements[at as usize].wide.is_empty()) {
                        None => syntax_error(lexer),
                        Some(at) => {
                            let place = (file, lexer.line as u32);
                            lexer.finish_line(&names, |lexer| {
                                lexer.error("LC_COLLATE: too many values");
                            });
                            self.order(lexer, at, Vec::new(), place, false);
                        }
                    }
                }
                _ => syntax_error(lexer),
            }
        }
    }

    fn no_range(&self, lexer: &Lexer<'_>, range: &mut Option<(u32, Range, Weights)>, before: &str) {
        if range.take().is_some() {
            lexer.error(format!(
                "LC_COLLATE: symbolic range ellipsis must not be directly followed by `{before}'"
            ));
        }
    }

    /// Put an element in the order, with its weights.
    fn order(
        &mut self,
        lexer: &Lexer<'_>,
        at: u32,
        weights: Weights,
        place: (u32, u32),
        reorder: bool,
    ) {
        if let Some((file, line)) = self.elements[at as usize].place.filter(|_| !reorder) {
            let line = line.to_string();
            let message: [&[u8]; 6] = [
                b"order for `",
                &self.describe(at),
                b"' already defined at ",
                &self.files[file as usize],
                b":",
                line.as_bytes(),
            ];
            return lexer.error(message.concat());
        }
        self.place(at);
        let weights = weights
            .into_iter()
            .map(|level| {
                let level = level?;
                let start = self.pool.len();
                self.pool.extend(level);
                Some(start..self.pool.len())
            })
            .collect();
        let element = &mut self.elements[at as usize];
        element.weights = weights;
        element.section = self.section;
        element.place = Some(place);
    }

    /// Order the characters between two that an ellipsis separates.
    #[allow(clippy::too_many_arguments)]
    fn between(
        &mut self,
        lexer: &Lexer<'_>,
        names: &Names<'_>,
        from: u32,
        to: u32,
        kind: Range,
        weights: &Weights,
        place: (u32, u32),
    ) {
        let single = |at: u32| match self.elements[at as usize].wide[..] {
            [c] => Some(c),
            _ => None,
        };
        let (Some(from), Some(to)) = (single(from), single(to)) else {
            return lexer.error("LC_COLLATE: an ellipsis must be between two characters");
        };
        if from > to {
            return lexer.error(format!(
                "LC_COLLATE: symbol range from `U{from:08X}' to `U{to:08X}' is backward"
            ));
        }
        let inside: Vec<u32> = match kind {
            Range::Absolute => {
                let encoded = |c| {
                    let bytes = names.charmap.encode(c)?;
                    crate::charmap::Encoded::new(bytes)
                };
                let (Some(from), Some(to)) = (encoded(from), encoded(to)) else {
                    return lexer
                        .error("LC_COLLATE: both ends of `...' must be in the character map");
                };
                let mut all: Vec<u32> = names.charmap.between(from, to).collect();
                all.pop();
                all.drain(1.min(all.len())..).collect()
            }
            Range::Hexadecimal(step) => (from..to).step_by(step.max(1) as usize).skip(1).collect(),
            // The digits of the names, read as decimal numbers.
            Range::Decimal(step) => (from + 1..to)
                .filter(|c| !format!("{c:X}").bytes().any(|b| b.is_ascii_alphabetic()))
                .skip(step.max(1) as usize - 1)
                .step_by(step.max(1) as usize)
                .collect(),
        };
        for c in inside {
            let at = self.character(c);
            if self.elements[at as usize].place.is_none() {
                self.order(lexer, at, weights.clone(), place, false);
            }
        }
    }

    /// The weights on the rest of a line, one for each level. In the line of
    /// a range, an ellipsis is the weight of the character itself.
    fn weights(&mut self, lexer: &mut Lexer<'_>, names: &Names<'_>, is_range: bool) -> Weights {
        let mut levels = Vec::new();
        loop {
            let mut level: Option<Vec<u32>> = None;
            let mut after = false;
            if let Some(parts) = lexer.parts() {
                match parts {
                    None => {}
                    Some(parts) if parts.is_empty() => {
                        lexer.error("LC_COLLATE: empty weight string not allowed");
                    }
                    Some(parts) => {
                        level = Some(
                            parts
                                .iter()
                                .filter_map(|part| self.element(part, names))
                                .collect(),
                        );
                    }
                }
                after = true;
            }
            let mut token = lexer.next(names);
            if !after {
                let found = match &token {
                    Token::Eol | Token::Eof => None,
                    Token::Word(word) if word == b"IGNORE" => Some(Some(Vec::new())),
                    Token::Range(_) if is_range => Some(None),
                    token => match self.element(token, names) {
                        Some(at) => Some(Some(vec![at])),
                        None => {
                            syntax_error(lexer);
                            break;
                        }
                    },
                };
                if let Some(found) = found {
                    level = found;
                    token = lexer.next(names);
                }
            }
            if levels.len() < self.levels {
                levels.push(level);
            } else if level.is_some() {
                lexer.error("LC_COLLATE: too many values");
                lexer.skip_line();
                break;
            }
            match token {
                Token::Eol | Token::Eof => break,
                Token::Semicolon => {}
                _ => {
                    syntax_error(lexer);
                    break;
                }
            }
        }
        levels
    }

    /// `order_start`: a section, and the rules of each level.
    fn order_start(&mut self, lexer: &mut Lexer<'_>, names: &Names<'_>) -> bool {
        let mut token = lexer.next(names);
        let mut section = Vec::new();
        if let Token::Symbol(name) = token {
            if !self.sections.iter().any(|s| s.name == name) {
                lexer.error([b"LC_COLLATE: unknown section name `", &name[..], b"'"].concat());
                lexer.skip_line();
                return false;
            }
            section = name;
            token = lexer.next(names);
            if token == Token::Semicolon {
                token = lexer.next(names);
            }
        }
        let mut rules = Vec::new();
        let mut rule = 0;
        loop {
            match &token {
                Token::Word(word) => {
                    let bit = match word.as_slice() {
                        b"forward" => FORWARD,
                        b"backward" => BACKWARD,
                        b"position" => POSITION,
                        _ => {
                            syntax_error(lexer);
                            break;
                        }
                    };
                    let both = FORWARD | BACKWARD;
                    if rule & bit != 0 {
                        let level = format!("{}", rules.len() + 1);
                        lexer.error(
                            [
                                b"LC_COLLATE: `",
                                &word[..],
                                b"' mentioned more than once in definition of weight ",
                                level.as_bytes(),
                            ]
                            .concat(),
                        );
                    } else if (rule | bit) & both == both {
                        lexer.error(
                            "LC_COLLATE: `forward' and `backward' are mutually excluding each other",
                        );
                    } else {
                        rule |= bit;
                    }
                }
                _ => {
                    syntax_error(lexer);
                    break;
                }
            }
            token = lexer.next(names);
            match token {
                Token::Comma => {}
                _ => {
                    if rule & (FORWARD | BACKWARD) == 0 {
                        rule |= FORWARD;
                    }
                    rules.push(std::mem::take(&mut rule));
                    match token {
                        Token::Semicolon => {}
                        Token::Eol | Token::Eof => break,
                        _ => {
                            syntax_error(lexer);
                            break;
                        }
                    }
                }
            }
            token = lexer.next(names);
        }
        if rules.is_empty() {
            rules.push(FORWARD);
        }
        if rules.len() > MAX_LEVELS {
            lexer.error(format!("LC_COLLATE: more than {MAX_LEVELS} levels"));
            rules.truncate(MAX_LEVELS);
        }
        if self.levels == 0 {
            self.levels = rules.len();
        } else if rules.len() < self.levels {
            lexer.error("LC_COLLATE: not enough sorting rules");
        } else if rules.len() > self.levels {
            lexer.error(format!(
                "LC_COLLATE: too many rules; first entry only had {}",
                self.levels
            ));
        }
        rules.resize(self.levels, FORWARD);
        let at = match self.sections.iter().position(|s| s.name == section) {
            Some(at) => at,
            None => {
                self.sections.push(Section {
                    name: section,
                    order: None,
                });
                self.sections.len() - 1
            }
        };
        let found = &mut self.sections[at];
        match found.order {
            Some(order) => {
                lexer.error(if found.name.is_empty() {
                    b"LC_COLLATE: multiple order definitions for unnamed section".to_vec()
                } else {
                    [
                        b"LC_COLLATE: multiple order definitions for section `",
                        &found.name[..],
                        b"'",
                    ]
                    .concat()
                });
                self.section = order;
                self.rules[order as usize] = rules;
            }
            None => {
                self.section = self.rules.len() as u32;
                found.order = Some(self.section);
                self.rules.push(rules);
            }
        }
        true
    }

    /// `collating-symbol`: one, or a range of them.
    fn symbols(&mut self, lexer: &mut Lexer<'_>, names: &Names<'_>) {
        let mut declare = |lexer: &Lexer<'_>, name: Vec<u8>| {
            if self.names.contains_key(&name) || code(&name).is_some() {
                return lexer
                    .error([b"`", &name[..], b"' already defined as collating symbol"].concat());
            }
            let at = self.add(name.clone(), Vec::new());
            self.names.insert(name, at);
        };
        let Token::Symbol(from) = lexer.next(names) else {
            return syntax_error(lexer);
        };
        match lexer.next(names) {
            Token::Eol | Token::Eof => declare(lexer, from),
            Token::Range(range @ (Range::Hexadecimal(_) | Range::Decimal(_))) => {
                let Token::Symbol(to) = lexer.next(names) else {
                    return syntax_error(lexer);
                };
                let hexadecimal = matches!(range, Range::Hexadecimal(_));
                match crate::charmap::sequence(&from, &to, hexadecimal) {
                    Some(all) => {
                        for name in all {
                            declare(lexer, name);
                        }
                    }
                    None => lexer.error(
                        [
                            b"LC_COLLATE: `",
                            &from[..],
                            b"' and `",
                            &to,
                            b"' are not the ends of a range",
                        ]
                        .concat(),
                    ),
                }
                lexer.finish_line(names, garbage);
            }
            _ => syntax_error(lexer),
        }
    }

    /// `collating-element`: a name for a sequence of characters.
    fn sequence(&mut self, lexer: &mut Lexer<'_>, names: &Names<'_>) {
        let Token::Symbol(name) = lexer.next(names) else {
            return syntax_error(lexer);
        };
        if lexer.next(names) != Token::Word(b"from".to_vec()) {
            return syntax_error(lexer);
        }
        let Some(parts) = lexer.parts() else {
            return syntax_error(lexer);
        };
        let Some(parts) = parts else {
            return lexer.skip_line();
        };
        lexer.finish_line(names, garbage);
        if let Some(&at) = self.names.get(&name) {
            let kind: &[u8] = match self.elements[at as usize].sequence {
                Some(_) => b"' already defined as collating element",
                None => b"' already defined as collating symbol",
            };
            return lexer.error([b"`", &name[..], kind].concat());
        }
        let mut wide = Vec::new();
        for part in &parts {
            let c = match part {
                Token::Code(c) => Some(*c),
                Token::Symbol(name) => names
                    .charmap
                    .named(name)
                    .and_then(|bytes| names.charmap.decode(bytes))
                    .or_else(|| names.repertoire.code(name)),
                _ => None,
            };
            match (c, part) {
                (Some(c), _) => wide.push(c),
                (None, Token::Symbol(name)) => {
                    return lexer.error([b"symbol `", &name[..], b"' not in charmap"].concat());
                }
                _ => return syntax_error(lexer),
            }
        }
        if wide.is_empty() {
            return lexer
                .error([b"LC_COLLATE: `", &name[..], b"' stands for no characters"].concat());
        }
        let mut bytes = Vec::new();
        for &c in &wide {
            let other = || names.translit?.representable(c, names.charmap);
            match names.charmap.encode(c).map(<[u8]>::to_vec).or_else(other) {
                Some(more) => bytes.extend(more),
                None => {
                    bytes.clear();
                    break;
                }
            }
        }
        let at = self.add(name.clone(), wide);
        self.elements[at as usize].sequence = Some(bytes);
        self.names.insert(name, at);
    }

    /// `symbol-equivalence`: another name for a symbol.
    fn equivalence(&mut self, lexer: &mut Lexer<'_>, names: &Names<'_>) {
        let (new, old) = (lexer.next(names), lexer.next(names));
        let (Token::Symbol(new), Token::Symbol(old)) = (new, old) else {
            return syntax_error(lexer);
        };
        lexer.finish_line(names, garbage);
        match self.names.get(&old).copied() {
            None => lexer.error(
                [
                    b"LC_COLLATE: unknown symbol `",
                    &old[..],
                    b"' in equivalent definition",
                ]
                .concat(),
            ),
            Some(at) if !self.names.contains_key(&new) => {
                self.names.insert(new, at);
            }
            Some(_) => {
                lexer.error([b"`", &new[..], b"' already defined as collating symbol"].concat())
            }
        }
    }

    /// Say what only the whole source shows to be wrong. A weight of an
    /// element that has no place is the weight of the element it is for.
    pub fn complete(&mut self, report: &Report) {
        let all: Vec<u32> = self.list().collect();
        let source = |new: &Self, at: u32, message: Vec<u8>| {
            let (file, line) = new.elements[at as usize].place.unwrap_or_default();
            let message = [&b"[error] "[..], &message].concat();
            report.source(&new.files[file as usize], line as usize, message);
        };
        let mut sequences = HashMap::new();
        for &at in &all {
            let element = &self.elements[at as usize];
            if element.sequence.is_some() {
                let same = match element.wide[..] {
                    [c] => self.characters.get(&c).copied(),
                    _ => sequences.insert(element.wide.clone(), at),
                };
                if let Some(same) = same {
                    let name = [
                        b"symbol `",
                        &self.describe(same)[..],
                        b"' has the same encoding as",
                    ];
                    source(self, same, name.concat());
                    source(
                        self,
                        at,
                        [b"symbol `", &self.describe(at)[..], b"'"].concat(),
                    );
                    self.elements[at as usize].is_double = true;
                }
            }
        }
        for at in all {
            for level in 0..self.elements[at as usize].weights.len() {
                let Some(span) = self.elements[at as usize].weights[level].clone() else {
                    continue;
                };
                for slot in span {
                    let weight = &self.elements[self.pool[slot] as usize];
                    if weight.before != NONE {
                        continue;
                    }
                    let name = self.describe(self.pool[slot]);
                    source(
                        self,
                        at,
                        [b"symbol `", &name[..], b"' not defined"].concat(),
                    );
                    self.pool[slot] = at;
                }
            }
        }
        for level in 0..self.levels {
            let mut positions = self.rules.iter().map(|r| r[level] & POSITION);
            let first = positions.next();
            if positions.any(|p| Some(p) != first) {
                report.error(
                    "LC_COLLATE: `position' must be used for a specific level in all sections or none",
                );
            }
        }
    }

    /// The elements whose weights an element has at a level.
    fn level<'a>(&'a self, at: &'a u32, level: usize) -> &'a [u32] {
        match self.elements[*at as usize].weights.get(level) {
            Some(Some(span)) => &self.pool[span.clone()],
            _ => std::slice::from_ref(at),
        }
    }

    pub fn encode(&self, context: &Context<'_>, category: Category, big: bool) -> Vec<u8> {
        let charmap = context.charmap;
        let mut out = Builder::new(category, big);
        if self.kind != Kind::Order || self.levels == 0 {
            out.words([0]);
            for _ in 1..13 {
                out.bytes(b"");
            }
            out.words([0]);
            out.bytes(b"");
            out.bytes(b"");
            if self.kind == Kind::Undefined {
                for _ in 16..19 {
                    out.bytes(b"");
                }
                return out.finish();
            }
            out.bytes(&(0..=255).collect::<Vec<u8>>());
            let mut same = Table::new(0, 8, 0);
            for c in 0..256 {
                *same.slot(c) = c;
            }
            out.bytes(&same.encode(0, false, big));
            out.string(&charmap.name);
            return out.finish();
        }
        out.words([self.levels as u32]);
        let (rules, sets) = self.rule_sets();
        out.bytes(&rules);
        let set_of = |at: u32| sets[self.elements[at as usize].section as usize] << 24;
        let encoded = self.encoded(charmap);
        let numbers = self.numbers(&encoded);

        let mut table = [0; 256];
        let mut weights = Vec::new();
        let mut chains = Chains::new(true, big);
        for (first, group) in groups(encoded.iter().map(|(at, bytes)| {
            let key: Vec<u32> = bytes.iter().map(|&b| u32::from(b)).collect();
            (key, *at)
        })) {
            // Nothing compares a NUL, so it has no weights here.
            if first != 0 {
                table[first as usize] = chains.add(group, |at| {
                    let index = set_of(at) | weights.len() as u32;
                    for level in 0..self.levels {
                        let start = weights.len();
                        weights.push(0);
                        for &weight in self.level(&at, level) {
                            put(numbers.of(weight, level), &mut weights);
                        }
                        weights[start] = (weights.len() - start - 1) as u8;
                    }
                    index
                });
            }
        }
        out.words(table);
        out.bytes(&weights);
        out.align();
        out.bytes(&chains.extra);
        out.words(chains.indirect);
        for _ in 6..9 {
            out.bytes(b"");
        }

        let mut table = Table::new(10, 6, 0);
        let mut weights = Vec::new();
        let mut chains = Chains::new(false, big);
        for (first, group) in groups(
            encoded
                .iter()
                .map(|(at, _)| (self.elements[*at as usize].wide.clone(), *at)),
        ) {
            *table.slot(first) = chains.add(group, |at| {
                let index = set_of(at) | weights.len() as u32;
                for level in 0..self.levels {
                    let from = self.level(&at, level);
                    weights.push(from.len() as u32);
                    weights.extend(from.iter().map(|&weight| numbers.wide[weight as usize]));
                }
                index
            });
        }
        out.align();
        out.bytes(&table.encode(0, false, big));
        out.words(weights);
        out.bytes(&chains.extra);
        out.words(chains.indirect);
        self.write_places(&encoded, &mut out);
        out.string(&charmap.name);
        out.finish()
    }

    /// The elements that the character map has, in order, with their bytes.
    fn encoded(&self, charmap: &Charmap) -> Vec<(u32, Vec<u8>)> {
        self.list()
            .filter_map(|at| {
                let element = &self.elements[at as usize];
                if element.wide.is_empty() || element.is_double {
                    return None;
                }
                if let Some(bytes) = &element.sequence {
                    return Some((at, bytes.clone())).filter(|_| !bytes.is_empty());
                }
                let mut bytes = Vec::new();
                for &c in &element.wide {
                    bytes.extend_from_slice(charmap.encode(c)?);
                }
                Some((at, bytes))
            })
            .collect()
    }

    /// The rules of the sections without repetition, and which each has.
    fn rule_sets(&self) -> (Vec<u8>, Vec<u32>) {
        let mut sets: Vec<&Vec<u8>> = Vec::new();
        let of = self
            .rules
            .iter()
            .map(|rules| match sets.iter().position(|set| *set == rules) {
                Some(at) => at as u32,
                None => {
                    sets.push(rules);
                    sets.len() as u32 - 1
                }
            })
            .collect();
        (sets.into_iter().flatten().copied().collect(), of)
    }

    fn numbers(&self, encoded: &[(u32, Vec<u8>)]) -> Numbers {
        // The levels at which something has the weight of each element.
        let mut used = vec![0u32; self.elements.len()];
        for (at, _) in encoded {
            for level in 0..self.levels {
                for &weight in self.level(at, level) {
                    used[weight as usize] |= 1 << level;
                }
            }
        }
        let mut numbers = Numbers {
            levels: self.levels,
            narrow: vec![0; self.elements.len() * self.levels],
            wide: vec![0; self.elements.len()],
        };
        let mut next = vec![2; self.levels];
        let mut next_wide = 2;
        for at in self.list().map(|at| at as usize) {
            for level in (0..self.levels).filter(|level| used[at] >> level & 1 != 0) {
                numbers.narrow[at * self.levels + level] = next[level];
                next[level] += 1;
            }
            if used[at] != 0 {
                numbers.wide[at] = next_wide;
                next_wide += 1;
            }
        }
        numbers
    }

    /// The names of the sequences, and the place of each element: what a
    /// range in a regular expression is made of.
    fn write_places(&self, encoded: &[(u32, Vec<u8>)], out: &mut Builder) {
        let mut bytes = [0u8; 256];
        let mut next_byte = 0u8;
        let mut table = Table::new(10, 6, u32::MAX);
        let mut names = Vec::new();
        for (place, (at, encoding)) in encoded.iter().enumerate() {
            let element = &self.elements[*at as usize];
            if element.sequence.is_some() {
                names.push((place as u32, element, encoding));
                continue;
            }
            if let [c] = element.wide[..] {
                *table.slot(c) = place as u32;
            }
            if let [b] = encoding[..] {
                bytes[usize::from(b)] = next_byte;
                next_byte = next_byte.wrapping_add(1);
            }
        }
        let size = hash_size(names.len());
        let mut slots = vec![[0u32; 2]; size];
        let mut extra = Vec::new();
        for (place, element, encoding) in names {
            let hash = element
                .name
                .iter()
                .fold(element.name.len() as u32, |hash, &b| {
                    (hash << 3).wrapping_add(u32::from(b))
                });
            let mut at = hash as usize % size;
            while slots[at] != [0, 0] {
                at = (at + 1 + hash as usize % (size - 2)) % size;
            }
            slots[at] = [hash, extra.len() as u32];
            for part in [&element.name, encoding] {
                extra.push(part.len() as u8);
                extra.extend_from_slice(part);
            }
            extra.resize(extra.len().next_multiple_of(4), 0);
            for word in [0, element.wide.len() as u32]
                .into_iter()
                .chain(element.wide.iter().copied())
                .chain([place])
            {
                extra.extend(order(word, out.big()));
            }
        }
        out.words([size as u32]);
        out.words(slots.into_iter().flatten());
        out.bytes(&extra);
        out.bytes(&bytes);
        out.align();
        out.bytes(&table.encode(0, false, out.big()));
    }
}

/// The numbers of the weights: for bytes, each level has its own.
struct Numbers {
    levels: usize,
    narrow: Vec<u32>,
    wide: Vec<u32>,
}
impl Numbers {
    fn of(&self, at: u32, level: usize) -> u32 {
        self.narrow[at as usize * self.levels + level]
    }
}

/// The first number after 1.5 times the count that no smaller odd number
/// divides. The reference takes 3 for such a product, and 1 for a prime.
fn hash_size(count: usize) -> usize {
    if count < 2 {
        return 1;
    }
    let divided = |n: usize| {
        n == 3
            || (3..)
                .step_by(2)
                .take_while(|d| d * d <= n)
                .any(|d| n.is_multiple_of(d))
    };
    ((count * 3 / 2) | 1..)
        .step_by(2)
        .find(|&n| !divided(n))
        .expect("there is always another prime")
}

fn order(word: u32, big: bool) -> [u8; 4] {
    if big {
        word.to_be_bytes()
    } else {
        word.to_le_bytes()
    }
}

/// Add a number in the way that UTF-8 first encoded 31 bits, so that bytes
/// compare as the numbers do.
fn put(n: u32, out: &mut Vec<u8>) {
    if n < 0x80 {
        return out.push(n as u8);
    }
    let more = (1..5).find(|more| n < 1 << (6 + 5 * more)).unwrap_or(5);
    out.push((0xff00u32 >> (more + 1)) as u8 | (n >> (6 * more)) as u8);
    out.extend(
        (0..more)
            .rev()
            .map(|at| 0x80 | (n >> (6 * at)) as u8 & 0x3f),
    );
}

/// The rest of a sequence after its first part, and its element.
type Group = Vec<(Vec<u32>, u32)>;

fn groups(all: impl Iterator<Item = (Vec<u32>, u32)>) -> BTreeMap<u32, Group> {
    let mut groups: BTreeMap<u32, Group> = BTreeMap::new();
    for (mut key, at) in all {
        let first = key.remove(0);
        groups.entry(first).or_default().push((key, at));
    }
    groups
}

/// The lists of the sequences that start alike, the longest first. Entries
/// that differ by one in the last part share a line, whose weights are in the
/// table `indirect`.
struct Chains {
    /// Whether the parts are bytes, or else wide characters.
    narrow: bool,
    big: bool,
    extra: Vec<u8>,
    indirect: Vec<u32>,
}

impl Chains {
    fn new(narrow: bool, big: bool) -> Self {
        // No list and no line has the number zero.
        Self {
            narrow,
            big,
            extra: vec![0; 4],
            indirect: vec![0],
        }
    }

    fn entry(&mut self, index: u32, len: usize, keys: &[&[u32]]) {
        self.extra.extend(order(index, self.big));
        if self.narrow {
            self.extra.push(len as u8);
        } else {
            self.extra.extend(order(len as u32, self.big));
        }
        for &part in keys.iter().copied().flatten() {
            if self.narrow {
                self.extra.push(part as u8);
            } else {
                self.extra.extend(order(part, self.big));
            }
        }
        self.extra.resize(self.extra.len().next_multiple_of(4), 0);
    }

    /// Add what starts with one part. `weights` writes those of an element
    /// and says where. The result does so for one element, and is the
    /// negative place of a list for several.
    fn add(&mut self, mut group: Group, mut weights: impl FnMut(u32) -> u32) -> u32 {
        if let [(rest, at)] = &group[..] {
            if rest.is_empty() {
                return weights(*at);
            }
        }
        group.sort_by(|(a, _), (b, _)| b.len().cmp(&a.len()).then_with(|| b.cmp(a)));
        let place = self.extra.len() / if self.narrow { 1 } else { 4 };
        let mut start = 0;
        while start < group.len() {
            let follows = |a: &[u32], b: &[u32]| match (a.split_last(), b.split_last()) {
                (Some((a, before)), Some((b, same))) => before == same && *a == b + 1,
                _ => false,
            };
            let run = group[start..]
                .windows(2)
                .take_while(|two| follows(&two[0].0, &two[1].0))
                .count();
            let (last, first) = (&group[start].0, &group[start + run].0);
            if run == 0 {
                let index = weights(group[start].1);
                self.entry(index, last.len(), &[last]);
            } else {
                let line = (self.indirect.len() as u32).wrapping_neg();
                for (_, at) in group[start..=start + run].iter().rev() {
                    let index = weights(*at);
                    self.indirect.push(index);
                }
                self.entry(line, last.len(), &[first, last]);
            }
            start += run + 1;
        }
        // What starts with no sequence has the first weights.
        if group.last().is_some_and(|(rest, _)| !rest.is_empty()) {
            self.entry(0, 0, &[]);
        }
        (place as u32).wrapping_neg()
    }
}
