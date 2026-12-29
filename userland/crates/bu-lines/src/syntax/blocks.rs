//! Where a block of code, a comment, or a section begins and ends, for the folds of
//! foldmethod=syntax. All of it is what the reference shows for texts that were written for that.
use super::{code, Buffer, Span};

/// What makes a fold in a language.
struct Blocks {
    names: &'static str,
    /// The characters that begin a block, each with the one that ends it.
    pairs: &'static [[u8; 2]],
    comments: bool,
}
const BLOCKS: &[Blocks] = &[
    Blocks {
        names: "c objc arduino cpp java css",
        pairs: &[*b"{}"],
        comments: true,
    },
    Blocks {
        names: "go rust",
        pairs: &[*b"{}"],
        comments: false,
    },
    Blocks {
        names: "typescript typescriptreact json jsonc json5",
        pairs: &[*b"{}", *b"[]"],
        comments: false,
    },
    Blocks {
        names: "dosini",
        pairs: &[],
        comments: false,
    },
];

/// In the number of open blocks: the block around them is open too, and does not count. That is
/// the body of a class in Java, and an import, var, or const with a list in Go does count.
const OUTER: u8 = 0x40;

/// How many blocks are open where a line starts, how many it is in, and how many go on after it.
pub(crate) struct Depth {
    pub level: u8,
    pub joined: u8,
    pub next: u8,
    /// What else is open there, such as a text.
    pub mode: u8,
}

impl Buffer {
    /// The blocks at a row, from 0, where some are open before it. `most` is as for kinds.
    pub(crate) fn blocks(&self, name: &str, row: usize, most: usize, before: u8) -> Depth {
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
        depth.mode = mode;
        let line = self.line(row + 1).unwrap_or_default();
        if own.pairs.is_empty() {
            if line.trim_ascii_start().starts_with(b"[") {
                (depth.level, depth.joined, depth.next) = (1, 0, 1);
            }
            return depth;
        }
        // Measured: what #if 0 takes away is in two folds.
        let whole = |mode| match mode {
            code::COMMENT | code::DOC if own.comments => 1,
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
        let stays = mode == after && (mode != code::COMMENT || goes_on);
        if !stays {
            open = open.saturating_sub(whole(mode));
        }
        let list = name == "go" && {
            let word = line.split(|b| matches!(b, b' ' | b'\t' | b'(')).next();
            matches!(word, Some(b"import" | b"var" | b"const"))
        };
        let mut spans = spans.iter().peekable();
        for (at, b) in line.iter().enumerate() {
            while spans.next_if(|span| span.to as usize <= at).is_some() {}
            let text = |span: &&&Span| {
                span.from as usize <= at && b"CSXHh!l".contains(&span.kind)
            };
            if spans.peek().filter(text).is_some() {
                continue;
            }
            match b {
                b'(' if list && !outer => (open, outer) = (open + 1, true),
                b')' if name == "go" && outer && at == 0 => {
                    (open, outer) = (open.saturating_sub(1), false);
                }
                b'{' if name == "java" && !outer => outer = true,
                b'}' if name == "java" && open == 0 => outer = false,
                b if own.pairs.iter().any(|pair| pair[0] == *b) => open = (open + 1).min(OUTER - 1),
                b if own.pairs.iter().any(|pair| pair[1] == *b) => open = open.saturating_sub(1),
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
}
