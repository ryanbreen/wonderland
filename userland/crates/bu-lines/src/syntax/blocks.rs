//! Where a block of code, a comment, or a section begins and ends, for the folds of
//! foldmethod=syntax. All of it is what the reference shows for texts that were written for that.
use super::{code, Buffer, Span};

/// What makes a fold in a language.
struct Blocks {
    names: &'static str,
    /// The characters that begin a block, each with the one that ends it.
    pairs: &'static [[u8; 2]],
    /// The comments that are folds.
    comments: &'static [u8],
}
const BLOCKS: &[Blocks] = &[
    Blocks {
        names: "c objc arduino cpp java css",
        pairs: &[*b"{}"],
        comments: &[code::COMMENT, code::DOC],
    },
    Blocks {
        names: "go rust",
        pairs: &[*b"{}"],
        comments: &[],
    },
    Blocks {
        names: "typescript typescriptreact",
        pairs: &[*b"{}", *b"[]"],
        // Measured: only one that starts with two asterisks.
        comments: &[code::DOC],
    },
    Blocks {
        names: "json jsonc json5",
        pairs: &[*b"{}", *b"[]"],
        comments: &[],
    },
    Blocks {
        names: "dosini",
        pairs: &[],
        comments: &[],
    },
];

/// In the number of open blocks: the block around them is open too, and does not count. That is
/// the body of a class in Java. In Go it is the list of an import, var, or const, which counts.
const OUTER: u8 = 0x40;

/// How many blocks are open, of the number that goes on after a line.
pub(crate) fn open(next: u8) -> u8 {
    next & !OUTER
}

/// How many blocks are open where a line starts, how many it is in, and how many go on after it.
pub(crate) struct Depth {
    pub level: u8,
    pub joined: u8,
    pub next: u8,
    /// What else is open there, such as a text.
    pub mode: u64,
}

impl Buffer {
    /// The blocks at a row, from 0, where some are open before it. `most` is as for kinds.
    pub(crate) fn blocks(&self, name: &str, row: usize, most: usize, before: u8) -> Depth {
        let mut depth = self.known_blocks(name, row, most, before);
        let rules = self.rules.as_ref();
        if rules.is_some_and(|rules| rules.items.iter().any(|item| item.fold)) {
            // Measured: a line is in as many folds as are open at its start or at that of the
            // next one, and at the start there can be the fewest that are open in it.
            let own = self.own_folds(name, row, most);
            let least = rules.is_some_and(|rules| rules.minimum);
            let start = |folds: super::own::Folds| if least { folds.least } else { folds.start };
            let next = match row + 1 < self.len() {
                true => start(self.own_folds(name, row + 1, most)),
                false => 0,
            };
            let start = start(own);
            let add = |level: u8, more: usize| level.saturating_add(more.min(100) as u8);
            depth.level = add(depth.level, start.max(next));
            depth.joined = add(depth.joined, start);
            depth.mode |= u64::from(own.state) << 8;
        }
        depth
    }
    fn known_blocks(&self, name: &str, row: usize, most: usize, before: u8) -> Depth {
        let mut depth = Depth {
            level: before & !OUTER,
            joined: before & !OUTER,
            next: before,
            mode: 0,
        };
        let named = |own: &&Blocks| own.names.split(' ').any(|own| own == name);
        let Some(own) = BLOCKS.iter().find(named) else {
            depth.next = 0;
            return depth;
        };
        let mut spans = Vec::new();
        let Some([mode, after]) = self.read_kinds(name, row, most, &mut spans) else {
            return depth;
        };
        depth.mode = mode.into();
        let line = self.line(row + 1).unwrap_or_default();
        if own.pairs.is_empty() {
            if line.trim_ascii_start().starts_with(b"[") {
                (depth.level, depth.joined, depth.next) = (1, 0, 1);
            }
            return depth;
        }
        // Measured: what #if 0 takes away is in two folds.
        let whole = |mode| match mode {
            mode if own.comments.contains(&mode) => 1,
            code::OFF if name != "css" => 2,
            _ => 0,
        };
        let (mut open, mut outer) = (before & !OUTER, before & OUTER > 0);
        let is_comment = |span: &Span| matches!(span.kind, b'C' | b'!');
        let mut end = 0;
        let goes_on = spans.iter().all(|span| {
            let joins = span.from <= end && is_comment(span);
            end = span.to;
            joins
        });
        // A comment that was open can end here, and another one can start.
        let comment = matches!(mode, code::COMMENT | code::DOC);
        let stays = mode == after && (!comment || goes_on);
        if !stays {
            open = open.saturating_sub(whole(mode));
        }
        if name == "go" {
            // A list in parentheses is a block, and what is in it is not.
            let list = go_list(line).filter(|_| !outer);
            let (closed, opened) = parentheses(line, &spans);
            if list.is_some_and(|at| opened.first() == Some(&at)) {
                open += 1;
                depth.next = open | OUTER;
                depth.level = depth.level.max(open);
                return depth;
            }
            if outer && (1..=closed).any(|nth| self.ends_go_list(name, row, most, nth)) {
                outer = false;
                open = open.saturating_sub(1);
            }
            if before & OUTER > 0 {
                depth.next = open | if outer { OUTER } else { 0 };
                return depth;
            }
        }
        for (_, b) in code_of(line, &spans) {
            match b {
                b'{' if name == "java" && !outer => outer = true,
                b'}' if name == "java" && open == 0 => outer = false,
                b if own.pairs.iter().any(|pair| pair[0] == b) => open = (open + 1).min(OUTER - 1),
                b if own.pairs.iter().any(|pair| pair[1] == b) => open = open.saturating_sub(1),
                _ => {}
            }
        }
        if !stays {
            open += whole(after);
        }
        if (mode, after) == (code::OFF, 0) {
            depth.level = depth.level.saturating_sub(1);
            depth.joined = depth.level;
        }
        depth.level = depth.level.max(open);
        depth.next = open | if outer { OUTER } else { 0 };
        depth
    }
    /// Whether the nth parenthesis that a line of Go closes, of those that it does not open, is
    /// the one of a list. The lines between them are read once for that.
    fn ends_go_list(&self, name: &str, row: usize, most: usize, nth: usize) -> bool {
        let mut wanted = nth;
        for row in (0..row).rev() {
            let mut spans = Vec::new();
            if self.read_kinds(name, row, most, &mut spans).is_none() {
                return false;
            }
            let line = self.line(row + 1).unwrap_or_default();
            let (closed, opened) = parentheses(line, &spans);
            if wanted <= opened.len() {
                return go_list(line) == Some(opened[opened.len() - wanted]);
            }
            wanted = wanted - opened.len() + closed;
        }
        false
    }
}

/// The characters of a line that are code, with where they are.
fn code_of<'a>(line: &'a [u8], spans: &'a [Span]) -> impl Iterator<Item = (usize, u8)> + 'a {
    let mut spans = spans.iter().peekable();
    let mut skipped = 0;
    line.iter().copied().enumerate().filter(move |&(at, b)| {
        while spans.next_if(|span| span.to as usize <= at).is_some() {}
        let is_text = |span: &&&Span| {
            span.from as usize <= at && b"CSXHh!l".contains(&span.kind)
        };
        let text = spans.peek().filter(is_text);
        if text.is_some_and(|span| span.kind == b'S' && span.from as usize == at && b == b'/') {
            skipped = skipped.max(at + expression_length(&line[at..]));
        }
        text.is_none() && at >= skipped
    })
}
/// How long the regular expression is that a text starts with. A slash in a class does not end
/// it, also where it ends the color.
fn expression_length(text: &[u8]) -> usize {
    let (mut class, mut quoted) = (false, true);
    for (at, &b) in text.iter().enumerate() {
        match b {
            _ if quoted => quoted = false,
            b'\\' => quoted = true,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => return at + 1,
            _ => {}
        }
    }
    0
}
/// How many parentheses a line closes that it does not open, and where those are that it opens
/// and does not close.
fn parentheses(line: &[u8], spans: &[Span]) -> (usize, Vec<usize>) {
    let (mut closed, mut opened) = (0, Vec::new());
    for (at, b) in code_of(line, spans) {
        match b {
            b'(' => opened.push(at),
            b')' => closed += usize::from(opened.pop().is_none()),
            _ => {}
        }
    }
    (closed, opened)
}
/// Where the parenthesis is of a list in Go, if a line starts one.
fn go_list(line: &[u8]) -> Option<usize> {
    let text = line.trim_ascii_start();
    let words = [&b"import"[..], b"var", b"const"];
    let rest = words.iter().find_map(|word| text.strip_prefix(*word))?;
    let list = rest.trim_ascii_start();
    (list.len() < rest.len() && list.starts_with(b"(")).then_some(line.len() - list.len())
}
