use super::{
    class::{self, Clusters, Fold, Part, Property, Set},
    Atom, Branches, Condition, Empty,
    Error::Syntax,
    Flags, Look, Options, Piece, Regex, Result, Verb,
};
use bu_bytes::{Charset, Unit};
use std::collections::HashMap;

/// The least and the greatest number of characters that something matches.
type Width = Option<(usize, usize)>;
/// The groups of each name.
type Names<'a> = HashMap<&'a str, Vec<usize>>;

struct Parser<'a> {
    charset: Charset,
    rest: &'a [u8],
    flags: Flags,
    /// Whether the classes and \b know all characters.
    unicode: bool,
    /// Whether \R takes only the ends of lines of ASCII.
    plain_lines: bool,
    quoted: bool,
    depth: usize,
    assertions: usize,
    /// The number of the next group.
    next: usize,
    names: Names<'a>,
    widths: Vec<Width>,
    highest_ref: usize,
    /// What a first reading found, for what stands before the group it names.
    known: Option<(Names<'a>, Vec<Width>)>,
    /// Whether the pattern needs a second reading.
    again: bool,
    /// Whether it has what a search cannot take a short way around.
    special: bool,
    verbs: bool,
    /// Whether a call runs the whole pattern.
    whole_called: bool,
}

pub fn compile(pattern: &[u8], options: Options) -> Result<Regex> {
    let mut p = Parser {
        charset: options.charset,
        rest: pattern,
        flags: Flags {
            i: options.icase,
            ..Flags::default()
        },
        unicode: false,
        plain_lines: false,
        quoted: false,
        depth: 0,
        assertions: 0,
        next: 1,
        names: Names::new(),
        widths: vec![None],
        highest_ref: 0,
        known: None,
        again: false,
        special: false,
        verbs: false,
        whole_called: false,
    };
    let mut optimize = true;
    let mut not_empty = Empty::Nowhere;
    let mut possess = true;
    loop {
        if p.eat("(*UTF8)") || p.eat("(*UTF)") {
            p.charset = Charset::Utf8;
        } else if p.eat("(*UCP)") {
            p.unicode = true;
        } else if p.eat("(*CASELESS_RESTRICT)") {
            p.flags.restrict = true;
        } else if p.eat("(*BSR_ANYCRLF)") || p.eat("(*BSR_UNICODE)") {
            p.plain_lines = pattern[..pattern.len() - p.rest.len()].ends_with(b"CRLF)");
        } else if p.eat("(*NO_START_OPT)") {
            optimize = false;
        } else if p.eat("(*NO_AUTO_POSSESS)") {
            possess = false;
        } else if p.eat("(*NOTEMPTY)") {
            not_empty = Empty::Anywhere;
        } else if p.eat("(*NOTEMPTY_ATSTART)") {
            not_empty = Empty::AtStart;
        } else if !p.eat("(*NO_JIT)")
            && !p.eat("(*NO_DOTSTAR_ANCHOR)")
            && !p.eat("(*LF)")
            && !p.limit()?
        {
            break;
        }
    }
    let (start, flags) = (p.rest, p.flags);
    let mut branches = p.whole()?;
    if p.again {
        p.known = Some((
            std::mem::take(&mut p.names),
            std::mem::replace(&mut p.widths, vec![None]),
        ));
        (p.rest, p.flags, p.quoted, p.next, p.highest_ref) = (start, flags, false, 1, 0);
        branches = p.whole()?;
    }
    if possess && p.whole_called {
        settle_ends(&mut branches);
    }
    if options.whole {
        let edge = |c| Piece::once(Atom::Anchor(c, false));
        let whole = Piece::once(Atom::Group(branches, None));
        branches = vec![vec![edge('A'), whole, edge('z')]];
    }
    let groups = p.widths.len() - 1;
    if p.highest_ref > groups {
        return Err(Syntax(NO_GROUP));
    }
    let special = p.special || p.verbs;
    if p.highest_ref == 0 && !special {
        assign_memo_ids(&mut branches, 0);
    }
    // Only skip starts that cannot reach the literal in ANY alternative.
    let required = required_literal(&branches[0]).and_then(|(c, fold, mut bound)| {
        for seq in &branches[1..] {
            let (other, other_fold, width) = required_literal(seq)?;
            if (c, fold) != (other, other_fold) {
                return None;
            }
            bound = bound.max(width);
        }
        Some((c, fold, bound))
    });
    let mut starts = Box::new([false; 256]);
    let empty = first_bytes(&branches, &mut starts).unwrap_or(true);
    let starts = (!empty && !p.verbs).then_some(starts);
    Ok(Regex {
        charset: p.charset,
        branches,
        groups,
        required: required
            .filter(|_| !p.verbs)
            .map(|(c, fold, bound)| (Set::new(vec![Part::Literal(c)], false, fold), bound)),
        starts,
        optimize,
        special,
        verbs: p.verbs,
        not_empty,
    })
}

/// Nothing goes back into a repeated character at the end of the pattern, which shows
/// where a call runs the whole pattern, as pcre2api(3) says of PCRE2_NO_AUTO_POSSESS.
fn settle_ends(branches: &mut Branches) {
    for piece in branches.iter_mut().filter_map(|seq| seq.last_mut()) {
        match &mut piece.atom {
            Atom::Char(_) | Atom::Newline(_) | Atom::Byte | Atom::Cluster(_) if !piece.lazy => {
                let repeated = std::mem::replace(piece, Piece::once(Atom::Atomic(vec![])));
                piece.atom = Atom::Atomic(vec![vec![repeated]]);
            }
            Atom::Group(inner, None) | Atom::Cond(_, inner) if piece.max == 1 => settle_ends(inner),
            _ => {}
        }
    }
}

/// Mark the bytes that a match can start with, and tell whether it can be empty. None if
/// that is not known.
fn first_bytes(branches: &Branches, bytes: &mut [bool; 256]) -> Option<bool> {
    let mut empty = false;
    for seq in branches {
        let mut open = true;
        for piece in seq {
            let nothing = match &piece.atom {
                Atom::Char(set) => {
                    for b in 0..=u8::MAX {
                        bytes[usize::from(b)] |= !b.is_ascii() || set.has_ascii(b);
                    }
                    false
                }
                Atom::Invalid(b) => {
                    bytes[usize::from(*b)] = true;
                    false
                }
                Atom::Newline(_) => {
                    bytes[0x0a..=0x0d].fill(true);
                    bytes[128..].fill(true);
                    false
                }
                Atom::Anchor(..) | Atom::Edge(..) | Atom::Reset | Atom::Look(_) => true,
                Atom::Group(inner, _) | Atom::Atomic(inner) => first_bytes(inner, bytes)?,
                _ => return None,
            };
            if !nothing && piece.min > 0 {
                open = false;
                break;
            }
        }
        empty |= open;
    }
    Some(empty)
}

fn required_literal(seq: &[Piece]) -> Option<(char, Fold, usize)> {
    seq.iter().enumerate().skip(1).rev().find_map(|(i, piece)| {
        let Atom::Char(set) = &piece.atom else {
            return None;
        };
        match set.parts.as_slice() {
            [Part::Literal(c)] if piece.min > 0 && !set.inverted => {
                Some((*c, set.fold, max_bytes(&seq[..i])))
            }
            _ => None,
        }
    })
}

// Saturation, unbounded repeats and unknown capture lengths all disable
// the distance skip. A scalar or CRLF consumes at most four UTF-8 bytes.
fn max_bytes(seq: &[Piece]) -> usize {
    seq.iter().fold(0usize, |sum, p| {
        let width = match &p.atom {
            Atom::Char(_) | Atom::Newline(_) => 4,
            Atom::Invalid(_) | Atom::Byte => 1,
            Atom::Anchor(..) | Atom::Edge(..) | Atom::Reset | Atom::Look(_) | Atom::Verb(_) => 0,
            Atom::Ref(..) | Atom::Call(_) | Atom::Cluster(_) => usize::MAX,
            Atom::Group(b, _) | Atom::Atomic(b) | Atom::Cond(_, b) => {
                b.iter().map(|s| max_bytes(s)).max().unwrap_or(0)
            }
        };
        sum.saturating_add(width.saturating_mul(p.max))
    })
}

// A group executed once preserves the fixed continuation of its loops.
// Inside a repeated group the enclosing count can change at the same offset.
fn assign_memo_ids(branches: &mut Branches, mut next: usize) -> usize {
    for piece in branches.iter_mut().flatten() {
        if piece.max == usize::MAX {
            piece.memo = Some(next);
            next += 1;
        } else if piece.min == 1 && piece.max == 1 {
            if let Atom::Group(inner, _) = &mut piece.atom {
                next = assign_memo_ids(inner, next);
            }
        }
    }
    next
}

fn has_byte(seq: &[Piece]) -> bool {
    seq.iter().any(|piece| match &piece.atom {
        Atom::Byte => true,
        Atom::Group(b, _) | Atom::Atomic(b) | Atom::Cond(_, b) => b.iter().any(|seq| has_byte(seq)),
        _ => false,
    })
}

impl Piece {
    fn once(atom: Atom) -> Self {
        Self {
            atom,
            min: 1,
            max: 1,
            lazy: false,
            memo: None,
        }
    }
}
fn syntax(bytes: &[u8]) -> Result<&str> {
    std::str::from_utf8(bytes).map_err(|_| Syntax("invalid character in pattern syntax"))
}
const BAD_VERB: &str = "(*VERB) not recognized or malformed";
const SETTING: &str = "this setting at the start of a pattern is not supported";
const NAME: &str = "subpattern name expected";
const NO_DIGITS: &str = "digits missing after \\x or in \\x{} or \\o{} or \\N{U+}";
const LARGE: &str = "character code point value in \\x{} or \\o{} is too large";
const NO_ESCAPE: &str = r"\ at end of pattern";
const UNCLOSED: &str = "missing terminating ] for character class";
const NO_GROUP: &str = "reference to non-existent subpattern";
const REPEATED: &str = "quantifier does not follow a repeatable item";
const NOT_FIXED: &str = "length of lookbehind assertion is not limited";
const ASSERTION: &str = "(*alpha_assertion) not recognized";
impl<'a> Parser<'a> {
    /// A limit at the start of the pattern. Those of the memory do nothing in the
    /// original either, whose compiled patterns do not use that memory.
    fn limit(&mut self) -> Result<bool> {
        let Some(rest) = self.rest.strip_prefix(b"(*LIMIT_") else {
            return Ok(false);
        };
        let name = rest.iter().take_while(|b| b.is_ascii_uppercase()).count();
        let (name, rest) = rest.split_at(name);
        let Some(rest) = rest.strip_prefix(b"=") else {
            return Ok(false);
        };
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let (number, rest) = rest.split_at(digits);
        if syntax(number)?.parse::<u32>().is_err() || !rest.starts_with(b")") {
            return Ok(false);
        }
        self.rest = &rest[1..];
        match name {
            b"HEAP" | b"DEPTH" | b"RECURSION" => Ok(true),
            b"MATCH" => Err(Syntax(SETTING)),
            _ => Err(Syntax(BAD_VERB)),
        }
    }
    fn eat(&mut self, s: &str) -> bool {
        if let Some(t) = self.rest.strip_prefix(s.as_bytes()) {
            self.rest = t;
            true
        } else {
            false
        }
    }
    fn invalid(&mut self) -> Option<Atom> {
        if self.charset == Charset::Bytes {
            return None;
        }
        if let Some(Unit::Invalid(b)) = self.charset.units(self.rest).next() {
            self.rest = &self.rest[1..];
            Some(Atom::Invalid(b))
        } else {
            None
        }
    }
    fn bump(&mut self) -> Result<char> {
        let next = self.charset.units(self.rest).next();
        let unit = next.ok_or(Syntax("unexpected end of pattern"))?;
        self.rest = &self.rest[unit.width()..];
        super::character(unit, self.charset).ok_or(Syntax("expected a character"))
    }
    fn fold(&self) -> Fold {
        match (self.flags.i, self.charset) {
            (false, _) => Fold::None,
            (true, Charset::Bytes) => Fold::Ascii,
            (true, _) if self.flags.restrict => Fold::Restricted,
            (true, Charset::Utf8) => Fold::All,
        }
    }
    fn until(&mut self, end: char) -> Result<&'a str> {
        if self.rest.is_empty() {
            return Err(Syntax(NAME));
        }
        let i = self
            .rest
            .iter()
            .position(|&b| b == end as u8)
            .ok_or(Syntax(
                "syntax error in subpattern name (missing terminator?)",
            ))?;
        let s = syntax(&self.rest[..i])?;
        self.rest = &self.rest[i + 1..];
        Ok(s)
    }
    /// Drop a comment, if one is next and it ends.
    fn comment(&mut self) -> bool {
        let Some(text) = self.rest.strip_prefix(b"(?#") else {
            return false;
        };
        let end = text.iter().position(|&b| b == b')');
        if let Some(end) = end {
            self.rest = &text[end + 1..];
        }
        end.is_some()
    }
    // Quoting changes tokenization, so a following quantifier still binds
    // just the last quoted character. Extended mode never strips class text.
    fn skip(&mut self, in_class: bool) {
        loop {
            if self.eat("\\E") {
                self.quoted = false
            } else if self.quoted {
                break;
            } else if self.eat("\\Q") {
                self.quoted = true
            } else if !in_class && self.comment() {
            } else if !in_class && self.flags.x {
                while self
                    .rest
                    .first()
                    .is_some_and(|b| b.is_ascii_whitespace() || *b == 0x0b)
                {
                    self.rest = &self.rest[1..];
                }
                if self.eat("#") {
                    self.rest = self
                        .rest
                        .splitn(2, |&b| b == b'\n')
                        .nth(1)
                        .unwrap_or_default()
                } else if ![b"\\Q".as_slice(), b"\\E", b"(?#"]
                    .iter()
                    .any(|next| self.rest.starts_with(next))
                    || self.rest.starts_with(b"(?#") && !self.rest.contains(&b')')
                {
                    break;
                }
            } else if in_class && self.flags.xx && (self.eat(" ") || self.eat("\t")) {
            } else {
                break;
            }
        }
    }

    fn whole(&mut self) -> Result<Branches> {
        let branches = self.branches(false)?;
        if !self.rest.is_empty() {
            return Err(Syntax("unmatched closing parenthesis"));
        }
        Ok(branches)
    }
    /// With `reset`, the groups of each branch have the same numbers.
    fn branches(&mut self, reset: bool) -> Result<Branches> {
        let first = self.next;
        let mut last = first;
        let mut branches = vec![];
        loop {
            let mut seq = vec![];
            loop {
                self.skip(false);
                if self.rest.is_empty()
                    || !self.quoted && matches!(self.rest.first(), Some(b')' | b'|'))
                {
                    break;
                }
                let atom = if let Some(a) = self.invalid() {
                    a
                } else if self.quoted {
                    let c = self.bump()?;
                    self.single(Part::Literal(c))
                } else {
                    if self.bounds()?.is_some() {
                        return Err(Syntax(REPEATED));
                    }
                    match self.bump()? {
                        '(' => {
                            let Some(a) = self.group()? else { continue };
                            a
                        }
                        '[' => self.class()?,
                        '\\' => self.escape()?,
                        '.' => self.single(Part::Kind(if self.flags.s { '.' } else { 'n' })),
                        c @ ('^' | '$') => Atom::Anchor(c, self.flags.m),
                        c => self.single(Part::Literal(c)),
                    }
                };
                let mut piece = Piece::once(atom);
                self.skip(false);
                if !self.quoted {
                    if let Some((min, max)) = self.bounds()? {
                        let once = match &piece.atom {
                            Atom::Reset | Atom::Anchor(..) | Atom::Edge(..) => true,
                            Atom::Verb(verb) => !matches!(verb, Verb::Accept),
                            _ => false,
                        };
                        if once {
                            return Err(Syntax(REPEATED));
                        }
                        piece.min = min;
                        piece.max = max;
                        self.skip(false);
                        piece.lazy = self.flags.ungreedy;
                        if !self.quoted && self.eat("?") {
                            piece.lazy ^= true
                        } else if !self.quoted && self.eat("+") {
                            piece.lazy = false;
                            piece = Piece::once(Atom::Atomic(vec![vec![piece]]));
                        }
                    }
                }
                seq.push(piece);
            }
            branches.push(seq);
            last = last.max(self.next);
            if !self.eat("|") {
                self.next = last;
                return Ok(branches);
            }
            if reset {
                self.next = first;
            }
        }
    }
    fn bounds(&mut self) -> Result<Option<(usize, usize)>> {
        if self.eat("*") {
            return Ok(Some((0, usize::MAX)));
        }
        if self.eat("+") {
            return Ok(Some((1, usize::MAX)));
        }
        if self.eat("?") {
            return Ok(Some((0, 1)));
        }
        let Some(body) = self.rest.strip_prefix(b"{") else {
            return Ok(None);
        };
        let len = body
            .iter()
            .copied()
            .take_while(|b| matches!(b, b'0'..=b'9' | b' ' | b'\t' | b','))
            .count();
        let Some(tail) = body[len..].strip_prefix(b"}") else {
            return Ok(None);
        };
        let spec = syntax(&body[..len])?;
        let (a, b) = spec.split_once(',').unwrap_or((spec, spec));
        let (a, b) = (a.trim(), b.trim());
        if a.is_empty() && b.is_empty()
            || ![a, b].iter().all(|s| s.bytes().all(|b| b.is_ascii_digit()))
        {
            return Ok(None);
        }
        let count = |s: &str| {
            s.parse::<u16>()
                .map(usize::from)
                .map_err(|_| Syntax("number too big in {} quantifier"))
        };
        let min = if a.is_empty() { 0 } else { count(a)? };
        let max = if b.is_empty() { usize::MAX } else { count(b)? };
        if min > max {
            return Err(Syntax("numbers out of order in {} quantifier"));
        }
        self.rest = tail;
        Ok(Some((min, max)))
    }

    /// The groups of a name. A first reading may meet the name before a group has it.
    fn named(&mut self, name: &str) -> Result<Vec<usize>> {
        if name.is_empty() {
            return Err(Syntax(NAME));
        }
        if name.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(Syntax("subpattern name must start with a non-digit"));
        }
        if let Some((names, _)) = &self.known {
            return names.get(name).cloned().ok_or(Syntax(NO_GROUP));
        }
        self.again = true;
        Ok(vec![1])
    }
    /// The number of a group, which may count from here.
    fn numbered(&self, s: &str) -> Option<usize> {
        let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
        if !digits.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        let n: usize = digits.parse().ok()?;
        match s.as_bytes()[0] {
            b'-' => self.next.checked_sub(n).filter(|_| n > 0),
            b'+' => (self.next - 1).checked_add(n).filter(|_| n > 0),
            _ => Some(n),
        }
    }
    fn is_number(s: &str) -> bool {
        let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
        digits.starts_with(|c: char| c.is_ascii_digit())
    }
    /// A call of a group by its name or number.
    fn call(&mut self, s: &str) -> Result<Atom> {
        let id = if Self::is_number(s) {
            self.numbered(s).ok_or(Syntax(NO_GROUP))?
        } else {
            self.named(s)?[0]
        };
        self.special = true;
        self.whole_called |= id == 0;
        // The widths of groups that come later matter in a lookbehind.
        self.again |= self.known.is_none();
        if id
            >= self
                .known
                .as_ref()
                .map_or(usize::MAX, |known| known.1.len())
        {
            return Err(Syntax(NO_GROUP));
        }
        Ok(Atom::Call(id))
    }
    /// The text of a callout, which nothing here hears.
    fn callout(&mut self) -> Result<()> {
        let digits = self.rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let (number, rest) = self.rest.split_at(digits);
        if syntax(number)?.parse::<u8>().is_err() && digits > 0 {
            return Err(Syntax("number after (?C is greater than 255"));
        }
        self.rest = rest;
        if let Some((&open, text)) = self.rest.split_first().filter(|_| digits == 0) {
            if b"`'\"^%#${".contains(&open) {
                let close = if open == b'{' { b'}' } else { open };
                let mut text = text;
                loop {
                    let end = text.iter().position(|&b| b == close);
                    let end = end.ok_or(Syntax(
                        "missing terminating delimiter for callout with string argument",
                    ))?;
                    text = &text[end + 1..];
                    match text.strip_prefix(&[close]) {
                        Some(more) => text = more,
                        None => break,
                    }
                }
                self.rest = text;
            }
        }
        if self.eat(")") {
            Ok(())
        } else {
            Err(Syntax("closing parenthesis for (?C expected"))
        }
    }
    /// The rest of `(*`.
    fn verb(&mut self) -> Result<Atom> {
        let len = self
            .rest
            .iter()
            .take_while(|b| b.is_ascii_alphabetic() || **b == b'_')
            .count();
        let (name, rest) = self.rest.split_at(len);
        self.rest = rest;
        let argument = if self.eat(":") {
            let end = self
                .rest
                .iter()
                .position(|&b| b == b')')
                .ok_or(Syntax(BAD_VERB))?;
            let text = &self.rest[..end];
            self.rest = &self.rest[end..];
            Some(text)
        } else {
            None
        };
        if !self.eat(")") {
            return Err(Syntax(BAD_VERB));
        }
        let text = argument.filter(|text| !text.is_empty());
        self.verbs = true;
        Ok(Atom::Verb(match name {
            b"" | b"MARK" => {
                Verb::Mark(text.ok_or(Syntax("(*MARK) must have an argument"))?.into())
            }
            b"ACCEPT" => Verb::Accept,
            b"F" | b"FAIL" => Verb::Fail,
            b"COMMIT" => Verb::Commit,
            b"PRUNE" => Verb::Prune,
            b"SKIP" => Verb::Skip(text.map(Into::into)),
            b"THEN" => Verb::Then,
            b"CR" | b"CRLF" | b"ANYCRLF" | b"ANY" | b"NUL" | b"TURKISH_CASING" => {
                return Err(Syntax(SETTING))
            }
            _ => return Err(Syntax(BAD_VERB)),
        }))
    }
    /// The options up to the parenthesis or colon that ends them. True for a colon.
    fn options(&mut self) -> Result<bool> {
        const UNKNOWN: &str = "unrecognized character after (? or (?-";
        let mut on = true;
        let mut hyphen = false;
        if self.eat("^") {
            self.flags = Flags {
                ungreedy: self.flags.ungreedy,
                twice: self.flags.twice,
                ..Flags::default()
            };
            hyphen = true;
        }
        loop {
            if matches!(self.rest, b"" | b"P") {
                return Err(Syntax("missing closing parenthesis"));
            }
            match self.bump()? {
                'i' => self.flags.i = on,
                'm' => self.flags.m = on,
                's' => self.flags.s = on,
                'n' => self.flags.named = on,
                'r' => self.flags.restrict = on,
                'U' => self.flags.ungreedy = on,
                'J' => {
                    self.flags.twice = on;
                    // A name can have another group further on.
                    self.again |= self.known.is_none();
                }
                'x' => {
                    self.flags.xx = self.eat("x") && on;
                    self.flags.x = on;
                }
                'a' => {
                    let ascii = &mut self.flags.ascii;
                    let part = self
                        .rest
                        .first()
                        .and_then(|b| b"DSWPT".iter().position(|p| p == b));
                    match part {
                        Some(part) => {
                            self.rest = &self.rest[1..];
                            ascii[part] = on;
                            // The digits are classes too.
                            if part == 3 {
                                ascii[4] = on;
                            }
                        }
                        None => *ascii = [on; 5],
                    }
                }
                '-' if hyphen => return Err(Syntax("invalid hyphen in option setting")),
                '-' => (on, hyphen) = (false, true),
                ')' => return Ok(false),
                ':' => return Ok(true),
                _ => return Err(Syntax(UNKNOWN)),
            }
        }
    }
    /// The rest of a conditional group after `(?`.
    fn conditional(&mut self) -> Result<Atom> {
        let outer = self.flags;
        let condition = if matches!(self.rest.get(1), Some(b'?' | b'*')) {
            self.rest = &self.rest[1..];
            let mut look = None;
            while look.is_none() {
                look = self.group()?;
                // A callout can stand before the assertion.
                if look.is_none() && !(self.eat("(")) {
                    break;
                }
            }
            match look {
                Some(Atom::Look(look)) => Condition::Look(Box::new(look)),
                _ => return Err(Syntax("assertion expected after (?( or (?(?C)")),
            }
        } else {
            self.rest = &self.rest[1..];
            let end = self.rest.iter().position(|&b| b == b')');
            let end = end.ok_or(Syntax("missing closing parenthesis for condition"))?;
            let text = syntax(&self.rest[..end])?;
            self.rest = &self.rest[end + 1..];
            self.condition(text)?
        };
        self.special = true;
        self.depth += 1;
        let branches = self.branches(false)?;
        self.depth -= 1;
        if !self.eat(")") {
            return Err(Syntax("missing closing parenthesis"));
        }
        self.flags = outer;
        if matches!(condition, Condition::Define) && branches.len() > 1 {
            return Err(Syntax("DEFINE subpattern contains more than one branch"));
        }
        if branches.len() > 2 {
            return Err(Syntax(
                "conditional subpattern contains more than two branches",
            ));
        }
        Ok(Atom::Cond(condition, branches))
    }
    fn condition(&mut self, text: &str) -> Result<Condition> {
        if let Some(version) = text.strip_prefix("VERSION") {
            let least = version.strip_prefix('>').unwrap_or(version);
            let number = least.strip_prefix('=').and_then(|text| {
                let (major, minor) = text.split_once('.').unwrap_or((text, "00"));
                let minor = format!("{minor:0<2}").parse().ok()?;
                Some((major.parse::<u32>().ok()?, minor))
            });
            let number = number.ok_or(Syntax(
                "syntax error or number too big in (?(VERSION condition",
            ))?;
            // The version whose syntax this is.
            return Ok(Condition::Always(if least.len() < version.len() {
                number <= (10, 46)
            } else {
                number == (10, 46)
            }));
        }
        let quoted = text
            .strip_prefix('<')
            .and_then(|s| s.strip_suffix('>'))
            .or_else(|| text.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')));
        if let Some(name) = quoted {
            return Ok(Condition::Group(self.named(name)?));
        }
        if Self::is_number(text) {
            if !text[1..].bytes().all(|b| b.is_ascii_digit()) {
                return Err(Syntax("missing closing parenthesis for condition"));
            }
            let id = self
                .numbered(text)
                .filter(|&n| n > 0)
                .ok_or(Syntax(NO_GROUP))?;
            self.highest_ref = self.highest_ref.max(id);
            return Ok(Condition::Group(vec![id]));
        }
        if let Some(name) = text.strip_prefix("R&") {
            return Ok(Condition::Called(Some(self.named(name)?)));
        }
        match (self.named(text), text) {
            (Ok(ids), _) if self.known.is_some() => Ok(Condition::Group(ids)),
            (Err(_), "DEFINE") | (Ok(_), "DEFINE") => Ok(Condition::Define),
            (_, "R") => Ok(Condition::Called(None)),
            (Err(error), _) => {
                let id = text.strip_prefix('R').and_then(|s| s.parse().ok());
                let id = id.ok_or(error)?;
                self.highest_ref = self.highest_ref.max(id);
                Ok(Condition::Called(Some(vec![id])))
            }
            (Ok(ids), _) => Ok(Condition::Group(ids)),
        }
    }

    fn group(&mut self) -> Result<Option<Atom>> {
        if self.depth >= 250 {
            return Err(Syntax("parentheses are too deeply nested"));
        }
        let outer = self.flags;
        // Whether an assertion holds when its text is there, whether it looks behind, and
        // whether what it matched is settled.
        let mut look = None;
        let mut atomic = false;
        let mut reset = false;
        let mut capture = !self.flags.named;
        let mut name = None;
        if self.eat("*") {
            if self.rest.is_empty() {
                return Err(Syntax(REPEATED));
            }
            if !self.rest.first().is_some_and(u8::is_ascii_lowercase) {
                return self.verb().map(Some);
            }
            capture = false;
            let end = self
                .rest
                .iter()
                .position(|&b| !b.is_ascii_lowercase() && b != b'_');
            let (word, rest) = self.rest.split_at(end.unwrap_or(self.rest.len()));
            match word {
                b"atomic" => atomic = true,
                b"pla" | b"positive_lookahead" => look = Some((true, false, true)),
                b"nla" | b"negative_lookahead" => look = Some((false, false, true)),
                b"plb" | b"positive_lookbehind" => look = Some((true, true, true)),
                b"nlb" | b"negative_lookbehind" => look = Some((false, true, true)),
                b"napla" | b"non_atomic_positive_lookahead" => look = Some((true, false, false)),
                b"naplb" | b"non_atomic_positive_lookbehind" => look = Some((true, true, false)),
                b"sr" | b"script_run" | b"asr" | b"atomic_script_run" | b"scs"
                | b"scan_substring" => {
                    return Err(Syntax("script runs and scans of a group are not supported"))
                }
                _ => return Err(Syntax(ASSERTION)),
            }
            self.rest = rest;
            if !self.eat(":") {
                return Err(Syntax(ASSERTION));
            }
        } else if self.eat("?") {
            capture = false;
            let sign = matches!(self.rest.first(), Some(b'+' | b'-'));
            match self.rest {
                [b'R', rest @ ..] => {
                    self.rest = rest;
                    if !self.eat(")") {
                        return Err(Syntax(
                            "(?R (recursive pattern call) must be followed by a closing parenthesis",
                        ));
                    }
                    return self.call("0").map(Some);
                }
                [b'&', rest @ ..] | [b'P', b'>', rest @ ..] => {
                    self.rest = rest;
                    let s = self.until(')')?;
                    return self.call(s).map(Some);
                }
                [b'0'..=b'9', ..] | [b'+' | b'-', b'0'..=b'9', ..] => {
                    let digits = self.rest[usize::from(sign)..].iter();
                    let len = digits.take_while(|b| b.is_ascii_digit()).count();
                    let (number, rest) = self.rest.split_at(len + usize::from(sign));
                    self.rest = rest;
                    if !self.eat(")") {
                        return Err(Syntax("missing closing parenthesis"));
                    }
                    return self.call(syntax(number)?).map(Some);
                }
                [b'C', rest @ ..] => {
                    self.rest = rest;
                    return self.callout().map(|()| None);
                }
                [b'(', ..] => return self.conditional().map(Some),
                [b'[', ..] => return Err(Syntax("extended character classes are not supported")),
                [b'#', ..] => return Err(Syntax("missing ) after (?# comment")),
                _ => {}
            }
            if self.eat("P=") {
                let s = self.until(')')?;
                return self.reference(s).map(Some);
            } else if self.eat("|") {
                reset = true
            } else if self.eat(">") {
                atomic = true
            } else if self.eat("=") {
                look = Some((true, false, true))
            } else if self.eat("!") {
                look = Some((false, false, true))
            } else if self.eat("*") {
                look = Some((true, false, false))
            } else if self.eat("<=") {
                look = Some((true, true, true))
            } else if self.eat("<!") {
                look = Some((false, true, true))
            } else if self.eat("<*") {
                look = Some((true, true, false))
            } else if self.eat("P<") || self.eat("<") {
                name = Some(self.until('>')?)
            } else if self.eat("'") {
                name = Some(self.until('\'')?)
            } else if self.rest.starts_with(b"P") && self.rest.len() > 1 {
                return Err(Syntax("unrecognized character after (?P"));
            } else if !self.options()? {
                return Ok(None);
            }
        }
        let id = if capture || name.is_some() {
            let id = self.next;
            self.next += 1;
            if let Some(name) = name {
                self.name(name, id)?;
            }
            Some(id)
        } else {
            None
        };
        self.assertions += usize::from(look.is_some());
        self.depth += 1;
        let again = id.is_some_and(|id| id < self.widths.len());
        if id.is_some() && !again {
            self.widths.push(None);
        }
        let branches = self.branches(reset)?;
        self.depth -= 1;
        self.assertions -= usize::from(look.is_some());
        if !self.eat(")") {
            return Err(Syntax("missing closing parenthesis"));
        }
        self.flags = outer;
        if let Some(id) = id {
            let width = self.either(&branches);
            // Two groups can have one number.
            self.widths[id] = width.filter(|_| !again || self.widths[id] == width);
        }
        Ok(Some(if let Some((positive, back, settled)) = look {
            let behind = if back {
                Some(self.behind(&branches)?)
            } else {
                None
            };
            Atom::Look(Look {
                positive,
                branches,
                behind,
                settled,
            })
        } else if atomic {
            Atom::Atomic(branches)
        } else {
            Atom::Group(branches, id)
        }))
    }
    fn name(&mut self, name: &'a str, id: usize) -> Result<()> {
        if name.starts_with(|c: char| c.is_ascii_digit()) {
            return Err(Syntax("subpattern name must start with a non-digit"));
        }
        if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            return Err(Syntax(NAME));
        }
        if name.chars().count() > 128 {
            return Err(Syntax(
                "subpattern name is too long (maximum 128 code units)",
            ));
        }
        let other = |(known, ids): (&&str, &Vec<usize>)| *known != name && ids.contains(&id);
        if self.names.iter().any(other) {
            return Err(Syntax(
                "different names for subpatterns of the same number are not allowed",
            ));
        }
        let ids = self.names.entry(name).or_default();
        if ids.iter().any(|&known| known != id) && !self.flags.twice {
            return Err(Syntax(
                "two named subpatterns have the same name (PCRE2_DUPNAMES not set)",
            ));
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
        Ok(())
    }
    /// How far back the branches of a lookbehind start.
    fn behind(&self, branches: &Branches) -> Result<Vec<(usize, usize)>> {
        let width = |seq: &Vec<Piece>| {
            if self.charset == Charset::Utf8 && has_byte(seq) {
                return Err(Syntax(
                    "\\C is not allowed in a lookbehind assertion in UTF-8 mode",
                ));
            }
            match self.width(seq).ok_or(Syntax(NOT_FIXED))? {
                (least, most) if least != most && most > 255 => Err(Syntax(
                    "branch too long in variable-length lookbehind assertion",
                )),
                (_, 65536..) => Err(Syntax("lookbehind assertion is too long")),
                width => Ok(width),
            }
        };
        branches.iter().map(width).collect()
    }
    /// The widths of all branches together.
    fn either(&self, branches: &Branches) -> Width {
        let mut widths = branches.iter().map(|seq| self.width(seq));
        let first = widths.next()??;
        widths.try_fold(first, |(least, most), width| {
            width.map(|(a, b)| (least.min(a), most.max(b)))
        })
    }
    fn width(&self, seq: &[Piece]) -> Width {
        let of_group = |id: usize| {
            let known = self
                .known
                .as_ref()
                .and_then(|known| known.1.get(id).copied().flatten());
            self.widths.get(id).copied().flatten().or(known)
        };
        seq.iter().try_fold((0usize, 0usize), |sum, p| {
            if p.max == 0 {
                return Some(sum);
            }
            let (least, most) = match &p.atom {
                Atom::Char(_) | Atom::Invalid(_) | Atom::Byte => (1, 1),
                Atom::Group(b, _) | Atom::Atomic(b) => self.either(b)?,
                Atom::Cond(Condition::Define, _) => (0, 0),
                Atom::Cond(_, b) if b.len() == 1 => (0, self.either(b)?.1),
                Atom::Cond(_, b) => self.either(b)?,
                Atom::Newline(_) => (1, 2),
                Atom::Cluster(_) => return None,
                Atom::Ref(ids, _) => match ids[..] {
                    [id] => of_group(id)?,
                    _ => return None,
                },
                // In a first reading, a group may come later.
                Atom::Call(_) if self.known.is_none() => (0, 0),
                Atom::Call(id) => of_group(*id)?,
                _ => (0, 0),
            };
            if most != 0 && p.max == usize::MAX {
                return None;
            }
            Some((
                sum.0.checked_add(least.checked_mul(p.min)?)?,
                sum.1.checked_add(if most == 0 {
                    0
                } else {
                    most.checked_mul(p.max)?
                })?,
            ))
        })
    }

    fn reference(&mut self, s: &str) -> Result<Atom> {
        let ids = if Self::is_number(s) {
            vec![self
                .numbered(s)
                .filter(|&n| n > 0)
                .ok_or(Syntax(NO_GROUP))?]
        } else {
            self.named(s)?
        };
        self.highest_ref = self.highest_ref.max(ids[0]);
        Ok(Atom::Ref(ids, self.fold()))
    }
    fn escape(&mut self) -> Result<Atom> {
        if let Some(a) = self.invalid() {
            return Ok(a);
        }
        let start = self.rest;
        if start.is_empty() {
            return Err(Syntax(NO_ESCAPE));
        }
        let c = self.bump()?;
        match c {
            'A' | 'G' | 'Z' | 'z' => Ok(Atom::Anchor(c, false)),
            'b' | 'B' => {
                let word = self.kind('w');
                let set = Set::new(vec![word], false, Fold::None);
                Ok(Atom::Edge(c == 'b', set))
            }
            'K' if self.assertions == 0 => Ok(Atom::Reset),
            'K' => Err(Syntax(
                "\\K is not allowed in lookarounds (but see PCRE2_EXTRA_ALLOW_LOOKAROUND_BSK)",
            )),
            'R' => Ok(Atom::Newline(self.plain_lines)),
            'X' => Ok(Atom::Cluster(Clusters::new())),
            'C' => Ok(Atom::Byte),
            'N' if !self.rest.starts_with(b"{")
                || self
                    .rest
                    .get(1)
                    .is_some_and(|b| b.is_ascii_digit() || b", ".contains(b)) =>
            {
                Ok(self.single(Part::Kind('n')))
            }
            '1'..='7' if self.octal(start) => {
                let part = self.escaped_part(c)?;
                Ok(self.single(part))
            }
            '1'..='9' => {
                while self.rest.first().is_some_and(u8::is_ascii_digit) {
                    self.rest = &self.rest[1..];
                }
                self.reference(syntax(&start[..start.len() - self.rest.len()])?)
            }
            'k' | 'g' => {
                const NONE: &str = "\\g is not followed by a braced, angle-bracketed, or quoted \
                    name/number or by a plain number";
                const NO_NAME: &str =
                    "\\k is not followed by a braced, angle-bracketed, or quoted name";
                let bad = Syntax(if c == 'g' { NONE } else { NO_NAME });
                let none = |e| if e == Syntax(NAME) { e } else { bad };
                let next = if self.rest.is_empty() {
                    ' '
                } else {
                    self.bump()?
                };
                let s = match next {
                    '{' => self.until('}').map_err(none)?.trim(),
                    '<' | '\'' => {
                        let end = if next == '<' { '>' } else { '\'' };
                        let s = self.until(end).map_err(none)?;
                        if c == 'g' {
                            return self.call(s);
                        }
                        s
                    }
                    '0'..='9' | '-' | '+' if c == 'g' => {
                        while self.rest.first().is_some_and(u8::is_ascii_digit) {
                            self.rest = &self.rest[1..];
                        }
                        syntax(&start[1..start.len() - self.rest.len()])?
                    }
                    _ => return Err(bad),
                };
                if c == 'g' && s.starts_with(['+', '-']) && !Self::is_number(s) {
                    return Err(bad);
                }
                self.reference(s)
            }
            _ => {
                let part = self.escaped_part(c)?;
                Ok(self.single(part))
            }
        }
    }
    /// Whether digits after a backslash are a character's number and not a group's: two
    /// or more of them, with fewer groups than that before them.
    fn octal(&self, digits: &[u8]) -> bool {
        let len = digits.iter().take_while(|b| b.is_ascii_digit()).count();
        let number = syntax(&digits[..len]).ok().and_then(|s| s.parse().ok());
        len > 1 && number.unwrap_or(usize::MAX) >= self.next
    }
    fn single(&self, part: Part) -> Atom {
        Atom::Char(Set::new(vec![part], false, self.fold()))
    }
    fn escaped_part(&mut self, c: char) -> Result<Part> {
        let literal = match c {
            'w' | 'W' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' | 'v' | 'V' => return Ok(self.kind(c)),
            'p' | 'P' => return self.property(c == 'P'),
            'a' => '\x07',
            'b' => '\x08',
            't' => '\t',
            'n' => '\n',
            'r' => '\r',
            'f' => '\x0c',
            'e' => '\x1b',
            'N' if self.eat("{U+") => self.scalar(16)?,
            'F' | 'L' | 'l' | 'N' | 'U' | 'u' => {
                return Err(Syntax(
                    "PCRE2 does not support \\F, \\L, \\l, \\N{name}, \\U, or \\u",
                ))
            }
            'c' => {
                if self.rest.is_empty() {
                    return Err(Syntax("\\c at end of pattern"));
                }
                let c = self.bump()?;
                if !c.is_ascii() || c.is_ascii_control() {
                    return Err(Syntax(
                        "\\c must be followed by a printable ASCII character",
                    ));
                }
                char::from(c.to_ascii_uppercase() as u8 ^ 0x40)
            }
            // Up to three octal digits.
            '1'..='7' => {
                let mut value = c as u32 - '0' as u32;
                for _ in 0..2 {
                    let Some(digit @ b'0'..=b'7') = self.rest.first() else {
                        break;
                    };
                    value = value * 8 + u32::from(digit - b'0');
                    self.rest = &self.rest[1..];
                }
                char::from_u32(value).expect("at most nine bits")
            }
            'x' | 'o' | '0' => {
                let radix = if c == 'x' { 16 } else { 8 };
                let digits = if c != '0' && self.eat("{") {
                    return self.scalar(radix).and_then(|c| self.literal(c));
                } else if c == 'o' {
                    return Err(Syntax("missing opening brace after \\o"));
                } else {
                    let len = self
                        .rest
                        .iter()
                        .map(|&b| b as char)
                        .take(2)
                        .take_while(|c| c.is_digit(radix))
                        .count();
                    let (digits, t) = self.rest.split_at(len);
                    self.rest = t;
                    if len == 0 && c == 'x' {
                        return Err(Syntax(NO_DIGITS));
                    } else if len == 0 {
                        "0"
                    } else {
                        syntax(digits)?
                    }
                };
                let number = u8::from_str_radix(digits, radix);
                char::from(number.expect("two digits"))
            }
            c if !c.is_ascii_alphanumeric() => c,
            _ => return Err(Syntax("unrecognized character follows \\")),
        };
        self.literal(literal)
    }
    fn literal(&self, c: char) -> Result<Part> {
        if self.charset == Charset::Bytes && c > '\u{ff}' {
            return Err(Syntax(LARGE));
        }
        Ok(Part::Literal(c))
    }
    /// The number of a character up to a closing brace.
    fn scalar(&mut self, radix: u32) -> Result<char> {
        let blank = |b: &&u8| matches!(b, b' ' | b'\t');
        let blanks = |rest: &[u8]| rest.iter().take_while(blank).count();
        self.rest = &self.rest[blanks(self.rest)..];
        if matches!(self.rest, [] | [b'}', ..]) {
            return Err(Syntax(NO_DIGITS));
        }
        let mut value = 0u32;
        while let Some((&b, rest)) = self.rest.split_first() {
            let Some(digit) = char::from(b).to_digit(radix) else {
                break;
            };
            value = value.saturating_mul(radix).saturating_add(digit);
            self.rest = rest;
        }
        if value > 0x10_ffff {
            return Err(Syntax(LARGE));
        }
        self.rest = &self.rest[blanks(self.rest)..];
        if !self.eat("}") {
            return Err(Syntax(if radix == 8 {
                "non-octal character in \\o{} (closing brace missing?)"
            } else {
                "non-hex character in \\x{} (closing brace missing?)"
            }));
        }
        char::from_u32(value).ok_or(Syntax(
            "disallowed Unicode code point (>= 0xd800 && <= 0xdfff)",
        ))
    }
    /// A class of characters by its letter.
    fn kind(&self, c: char) -> Part {
        let name = match (c.to_ascii_lowercase(), self.flags.ascii) {
            ('d', [false, ..]) => "nd",
            ('s', [_, false, ..]) => "xps",
            ('w', [_, _, false, ..]) => "xwd",
            _ => "",
        };
        match Property::named(name).filter(|_| self.unicode) {
            Some(set) => Part::Property(set, c.is_ascii_uppercase()),
            None => Part::Kind(c),
        }
    }
    /// A class of characters by the name that POSIX gives it.
    fn posix(&self, name: &str, negated: bool) -> Result<Part> {
        class::posix(name, 'a', false).ok_or(Syntax("unknown POSIX class name"))?;
        let set = match name {
            "alpha" => "l",
            "lower" | "upper" if self.flags.i => "lc",
            "lower" => "ll",
            "upper" => "lu",
            "alnum" => "xan",
            "space" => "xps",
            "word" => "xwd",
            "cntrl" => "cc",
            "digit" => "nd",
            "graph" => "posix:graph",
            "print" => "posix:print",
            "punct" => "posix:punct",
            "xdigit" => "posix:xdigit",
            _ => "",
        };
        let digits = matches!(name, "digit" | "xdigit");
        let ascii = self.flags.ascii[if digits { 4 } else { 3 }];
        if !self.unicode || ascii {
            return Ok(Part::Posix(name.to_owned(), negated));
        }
        Ok(match Property::named(set) {
            Some(set) => Part::Property(set, negated),
            None if name == "blank" => Part::Kind(if negated { 'H' } else { 'h' }),
            None => Part::Posix(name.to_owned(), negated),
        })
    }
    /// What follows \p or \P.
    fn property(&mut self, mut negated: bool) -> Result<Part> {
        const MALFORMED: &str = "malformed \\P or \\p sequence";
        const UNKNOWN: &str = "unknown property after \\P or \\p";
        let text = if self.eat("{") {
            self.until('}').map_err(|_| Syntax(MALFORMED))?
        } else {
            let (letter, rest) = self.rest.split_at_checked(1).ok_or(Syntax(MALFORMED))?;
            self.rest = rest;
            std::str::from_utf8(letter).map_err(|_| Syntax(MALFORMED))?
        };
        let mut name: String = text
            .chars()
            .filter(|c| !matches!(c, ' ' | '\t' | '-' | '_'))
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if let Some(rest) = name.strip_prefix('^') {
            negated = !negated;
            name = rest.to_owned();
        }
        let set = if let Some((kind, value)) = name.split_once([':', '=']) {
            let kind = match kind {
                "sc" | "script" => "sc",
                "scx" | "scriptextensions" => "scx",
                "bc" | "bidiclass" => "bc",
                _ => return Err(Syntax(UNKNOWN)),
            };
            Property::named(&format!("{kind}:{value}"))
        } else if self.flags.i && matches!(name.as_str(), "lu" | "ll" | "lt") {
            Property::named("lc")
        } else {
            Property::named(&name).or_else(|| Property::named(&format!("scx:{name}")))
        };
        Ok(Part::Property(set.ok_or(Syntax(UNKNOWN))?, negated))
    }
    fn part(&mut self) -> Result<Part> {
        if !self.quoted {
            if self.eat("\\") {
                if self.rest.is_empty() {
                    return Err(Syntax(NO_ESCAPE));
                }
                let c = self.bump()?;
                // Not a group in a class, and nothing else either.
                if matches!(c, 'g' | 'k') {
                    return Ok(Part::Literal(c));
                }
                if matches!(c, 'R' | 'X' | 'B') {
                    return Err(Syntax("escape sequence is invalid in character class"));
                }
                if c == 'N' && !self.rest.starts_with(b"{U+") {
                    return Err(Syntax("\\N is not supported in a class"));
                }
                return self.escaped_part(c);
            }
            // The bracket stands for itself unless the first ] ends such a name.
            if let [b'[', kind @ (b':' | b'.' | b'='), name @ ..] = self.rest {
                let end = name.iter().position(|&b| b == b']').unwrap_or(0);
                if let Some(text) = name[..end].strip_suffix(&[*kind]) {
                    if *kind != b':' {
                        return Err(Syntax("POSIX collating elements are not supported"));
                    }
                    self.rest = &name[end + 1..];
                    let positive = text.strip_prefix(b"^");
                    return self.posix(syntax(positive.unwrap_or(text))?, positive.is_some());
                }
            }
        }
        self.bump().map(Part::Literal)
    }
    fn class(&mut self) -> Result<Atom> {
        let inverted = self.eat("^");
        let mut parts = vec![];
        loop {
            self.skip(true);
            if !self.quoted && !parts.is_empty() && self.eat("]") {
                break;
            }
            if self.rest.is_empty() {
                return Err(Syntax(UNCLOSED));
            }
            let first = self.part()?;
            self.skip(true);
            if !self.quoted && !self.rest.starts_with(b"-]") && self.eat("-") {
                self.skip(true);
                if self.rest.is_empty() {
                    return Err(Syntax(UNCLOSED));
                }
                match (first, self.part()?) {
                    (Part::Literal(a), Part::Literal(b)) if a <= b => parts.push(Part::Range(a, b)),
                    (Part::Literal(_), Part::Literal(_)) => {
                        return Err(Syntax("range out of order in character class"))
                    }
                    _ => return Err(Syntax("invalid range in character class")),
                }
            } else {
                parts.push(first)
            }
        }
        Ok(Atom::Char(Set::new(parts, inverted, self.fold())))
    }
}
