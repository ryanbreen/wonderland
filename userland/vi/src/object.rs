//! Text objects, as Vim's reference manual describes them (motion.txt, text-objects). They
//! follow an operator, or extend a selection.
use crate::edit::{Result, Visual};
use crate::motion::{blank, next, prev, Pos, Shape};

pub(crate) const NONE: &str = "No such text object here";

/// The text of an object, without the character at its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    from: Pos,
    to: Pos,
    lines: Option<Whole>,
}

/// An object that is whole lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Whole {
    /// A selection of it selects lines.
    Lines,
    /// The lines inside a pair, which a selection takes as characters.
    Inside,
}

impl Span {
    fn text(from: Pos, to: Pos) -> Self {
        Self {
            from,
            to,
            lines: None,
        }
    }
}

impl Visual {
    /// Let an operator act on a text object, or add it to the selection.
    pub(crate) fn object(&mut self, around: bool, k: u8, n: usize, op: Option<u8>) -> Result<()> {
        let n = n.max(1);
        let Some((anchor, shape)) = self.anchor else {
            let mut p = self.pos;
            while k == b's' && self.empty(p.row) && p.row < self.end() && self.empty(p.row + 1) {
                // Of some empty lines, an operator takes the last.
                p.row += 1;
            }
            let span = self.find_object(p, around, k, n)?;
            return self.apply_object(op, span, around, k);
        };
        // Part of a line is no part of a paragraph.
        let fresh = k == b'p' && anchor.row == self.pos.row && shape != Shape::Lines;
        let here = k == b'p' && anchor.row == self.pos.row;
        if self.pos < anchor && !here {
            return self.object_before(around, k, n);
        }
        let (from, end) = self.taken(anchor, shape);
        // Measured: a line that is a whole paragraph is selected already, so that the next one
        // comes to it.
        let whole = k == b'p' && here && shape == Shape::Lines && end.row < self.end() && {
            let own = self.paragraph_object(self.pos, false, 1)?;
            own.from.row == own.to.row
        };
        if (anchor == self.pos || fresh) && !whole {
            let mut span = self.find_object(self.pos, around, k, n)?;
            if span.from == span.to && matches!(k, b'"' | b'\'' | b'`') {
                // Nothing is between the quotes, so they are selected.
                span.from.col -= 1;
                span.to.col += 1;
            }
            // Measured: a word, and what is between quotes, leave a selection a block.
            let words = matches!(k, b'w' | b'W' | b'"' | b'\'' | b'`');
            let shape = match shape {
                Shape::Block if !words => Shape::Inclusive,
                shape => shape,
            };
            return self.select(span, shape, true);
        }
        if matches!(k, b'"' | b'\'' | b'`') {
            return Err("A quoted string does not extend a selection");
        }
        let pair = !matches!(k, b'w' | b'W' | b's' | b'p');
        if pair {
            // The next pair that is more than the selection.
            let after = Pos::new(end.row, next(self.line(end.row), end.col));
            let mut last = false;
            for outer in n.. {
                if last {
                    break;
                }
                let mut span = match k {
                    b't' => self.find_object(from, around, k, outer)?,
                    _ => {
                        let pair = pair_of(k).ok_or(NONE)?;
                        let mut open = self.unmatched(from, pair.0, true, outer, false);
                        if open.is_none() {
                            open = self.unmatched(from, pair.0, false, 1, false);
                            last = true;
                        }
                        self.inside(open.ok_or(NONE)?, around, pair)?
                    }
                };
                if k == b't' && (span.from, span.to) == (from, after) {
                    // Around what is inside the tags are the tags.
                    span = self.find_object(from, true, k, outer)?;
                }
                if span.from < from || span.to > after {
                    return self.select(span, shape, true);
                }
            }
            return Err(NONE);
        }
        let start = if k == b'p' {
            Some(Pos::new(end.row + 1, 0)).filter(|p| p.row <= self.end())
        } else {
            self.step(end, false)
        };
        let mut span = self.find_object(start.ok_or(NONE)?, around, k, n)?;
        span.from = from;
        self.select(span, shape, !matches!(k, b's' | b'p'))
    }

    /// Add the text objects before the cursor to a selection whose start it is.
    fn object_before(&mut self, around: bool, k: u8, n: usize) -> Result<()> {
        let (anchor, shape) = self.anchor.ok_or(NONE)?;
        let mut p = self.pos;
        // What is left of the count at the start of the text is nothing.
        match k {
            b'w' | b'W' => {
                for _ in 0..n {
                    p = self.word_before(p, around, k == b'W').unwrap_or(p);
                }
                if shape == Shape::Lines {
                    self.anchor = Some((anchor, Shape::Inclusive));
                }
            }
            b's' => {
                for _ in 0..n {
                    p = self.sentence_before(p, around).unwrap_or(p);
                }
            }
            b'p' => {
                for _ in 0..if around { 2 * n } else { n } {
                    p = self.paragraph_before(p);
                }
            }
            b'"' | b'\'' | b'`' => p = self.quote_before(p, around, k).ok_or(NONE)?,
            b't' => {
                let span = self.find_object(p, around, k, n)?;
                return self.select(span, shape, true);
            }
            _ => {
                let pair = pair_of(k).ok_or(NONE)?;
                let open = self.unmatched(p, pair.0, true, n, false);
                let open = open.or_else(|| self.unmatched(p, pair.0, false, 1, false));
                let span = self.inside(open.ok_or(NONE)?, around, pair)?;
                return self.select(span, shape, true);
            }
        }
        if p == self.pos {
            return Err(NONE);
        }
        self.pos = p;
        Ok(())
    }

    /// The start of the lines of one kind, text or blanks, that are before a place.
    fn paragraph_before(&self, p: Pos) -> Pos {
        let white = |row: usize| self.line(row).iter().all(blank);
        let mut row = p.row;
        if row > 1 && white(row - 1) != white(row) {
            row -= 1;
        }
        while row > 1 && white(row - 1) == white(row) {
            row -= 1;
        }
        Pos::new(row, 0)
    }

    /// The start of the last quoted text that starts before a place in its line.
    fn quote_before(&self, p: Pos, around: bool, quote: u8) -> Option<Pos> {
        let line = self.line(p.row);
        let (mut at, mut open, mut found) = (0, None, None);
        while at < p.col {
            match line[at] {
                b'\\' => at += 1,
                b if b == quote => {
                    (open, found) = match open {
                        None => (Some(at), Some(at)),
                        Some(_) => (None, found),
                    };
                }
                _ => (),
            }
            at += 1;
        }
        let start = Pos::new(p.row, found? + usize::from(!around));
        (start < p).then_some(start)
    }

    /// The start of the word or of the blanks before a place, or of both.
    fn word_before(&self, p: Pos, around: bool, big: bool) -> Option<Pos> {
        let at = self.step(p, true)?;
        let start = self.run_start(at, big);
        if !around {
            return Some(start);
        }
        if self.at_blank(at) || self.empty(at.row) {
            // Blanks, and the word or the empty line before them.
            let mut start = start;
            loop {
                let Some(at) = self.step(start, true) else {
                    return Some(start);
                };
                start = self.run_start(at, big);
                if self.empty(at.row) || !self.at_blank(at) {
                    return Some(start);
                }
            }
        }
        let blanks = start.col > 0 && self.at_blank(Pos::new(start.row, start.col - 1));
        Some(match blanks {
            true => self.run_start(Pos::new(start.row, start.col - 1), big),
            false => start,
        })
    }

    /// The start of the sentence before a place, with the blanks before it if `around`.
    fn sentence_before(&self, p: Pos, around: bool) -> Option<Pos> {
        let mut at = self.step(p, true)?;
        if self.empty(p.row) {
            // All the empty lines are one sentence.
            while self.empty(at.row) {
                at = self.step(at, true)?;
            }
            return Some(self.sentence_at(at).0);
        }
        let (from, text, _) = self.sentence_at(at);
        let white = at >= text && !self.empty(at.row);
        if !around {
            return Some(if white { text } else { from });
        }
        if white {
            return Some(from);
        }
        let mut start = from;
        while start.col > 0 && blank(&self.line(start.row)[start.col - 1]) {
            start.col -= 1;
        }
        Some(start)
    }

    /// Select an object. Measured: lines or a block stay that for one more sentence or paragraph,
    /// which is not fresh.
    fn select(&mut self, span: Span, shape: Shape, fresh: bool) -> Result<()> {
        if span.from == span.to && !self.line(span.from.row).is_empty() {
            return Err(NONE);
        }
        let shape = match (span.lines, shape) {
            (_, Shape::Lines | Shape::Block) if !fresh => shape,
            (Some(Whole::Lines), _) => Shape::Lines,
            (_, Shape::Lines) => Shape::Inclusive,
            (_, shape) => shape,
        };
        let whole = span.lines == Some(Whole::Lines);
        let from = match self.anchor {
            // Lines that start with this one do not move the selection's start.
            Some((anchor, _)) if whole && anchor.row == span.from.row => anchor,
            _ => span.from,
        };
        self.anchor = Some((from, shape));
        self.pos = if whole {
            Pos::new(span.to.row, 0)
        } else if span.lines == Some(Whole::Inside) {
            // The end of the last line is selected too.
            span.to
        } else if span.from < span.to && self.leaves_end() {
            span.to
        } else if span.from < span.to {
            self.last_of(span)
        } else {
            span.from
        };
        Ok(())
    }

    /// The last character of an object that has one.
    fn last_of(&self, span: Span) -> Pos {
        if span.to.row > span.from.row && self.empty(span.to.row) {
            span.to
        } else if span.to.col > 0 || span.lines.is_some() {
            Pos::new(span.to.row, prev(self.line(span.to.row), span.to.col))
        } else {
            let row = span.to.row - 1;
            Pos::new(row, self.line(row).len())
        }
    }

    fn empty(&self, row: usize) -> bool {
        self.line(row).is_empty()
    }

    fn apply_object(&mut self, op: Option<u8>, span: Span, around: bool, k: u8) -> Result<()> {
        let action = op.ok_or(NONE)?;
        self.pos = span.from;
        if span.lines.is_some() {
            return self.apply(op, Pos::new(span.to.row, 0), Shape::Lines, false);
        }
        let next_line = span.to.col == 0 && span.to.row > span.from.row;
        match k {
            b't' if next_line => {
                return self.operate(action, span.from, span.to, false, false);
            }
            b's' if span.to.col == self.line(span.to.row).len() && span.to.row < self.end() => {
                // As a motion to the start of the next line.
                let to = match next_line {
                    true => span.to,
                    false => Pos::new(span.to.row + 1, 0),
                };
                return self.apply(op, to, Shape::Exclusive, false);
            }
            b's' | b'w' | b'W' if next_line && !(around && k != b's') => {
                return self.apply(op, span.to, Shape::Exclusive, false);
            }
            _ => (),
        }
        if span.from == span.to {
            self.force = None;
            return self.operate(action, span.from, span.to, false, false);
        }
        self.apply(op, self.last_of(span), Shape::Inclusive, false)
    }

    fn find_object(&self, p: Pos, around: bool, k: u8, n: usize) -> Result<Span> {
        match k {
            b'w' | b'W' => self.word_object(p, around, k == b'W', n),
            b's' => self.sentence_object(p, around, n),
            b'p' => self.paragraph_object(p, around, n),
            b't' => self.tag_object(p, around, n),
            b'"' | b'\'' | b'`' => self.quote_object(p, around, k, n),
            _ => match pair_of(k) {
                Some(pair) => self.pair_object(p, around, pair, n),
                None => Err("No such text object"),
            },
        }
    }

    /// The end of the run of characters of one kind that starts here.
    fn run_end(&self, p: Pos, big: bool) -> Pos {
        let line = self.line(p.row);
        let kind = self.kind(p, big);
        let mut col = p.col;
        while col < line.len() && self.kind(Pos::new(p.row, col), big) == kind {
            col = next(line, col);
        }
        Pos::new(p.row, col)
    }

    fn run_start(&self, p: Pos, big: bool) -> Pos {
        let line = self.line(p.row);
        let kind = self.kind(p, big);
        let mut col = p.col;
        while col > 0 && self.kind(Pos::new(p.row, prev(line, col)), big) == kind {
            col = prev(line, col);
        }
        Pos::new(p.row, col)
    }

    fn at_blank(&self, p: Pos) -> bool {
        self.line(p.row).get(p.col).is_some_and(blank)
    }

    fn word_object(&self, p: Pos, around: bool, big: bool, n: usize) -> Result<Span> {
        let mut from = self.run_start(p, big);
        let mut to = self.run_end(p, big);
        // The end of a line is no word, but an empty line is.
        let more = |to: Pos| {
            if to.col < self.line(to.row).len() {
                Ok(to)
            } else if to.row < self.end() {
                Ok(Pos::new(to.row + 1, 0))
            } else {
                Err(NONE)
            }
        };
        if !around {
            for _ in 1..n {
                to = self.run_end(more(to)?, big);
            }
            if n > 1 && self.line(to.row).is_empty() && to.row < self.end() {
                to = Pos::new(to.row + 1, 0);
            }
            return Ok(Span::text(from, to));
        }
        let empty = |p: Pos| self.line(p.row).is_empty();
        let before = self.at_blank(p) || empty(p);
        let mut trailing = false;
        let mut at = p;
        for i in 0..n {
            if i > 0 {
                at = more(to)?;
            }
            if self.at_blank(at) || empty(at) {
                // Blanks, and the word or the empty line after them.
                trailing = false;
                loop {
                    let end = self.run_end(at, big);
                    if end.row == self.end() && end.col == self.line(end.row).len() {
                        if i == 0 {
                            return Err(NONE);
                        }
                        to = end;
                        break;
                    }
                    at = more(end)?;
                    if empty(at) {
                        to = at;
                        break;
                    }
                    if !self.at_blank(at) {
                        to = self.run_end(at, big);
                        break;
                    }
                }
            } else {
                to = self.run_end(at, big);
                trailing = self.at_blank(to);
                if trailing {
                    to = self.run_end(to, big);
                }
            }
        }
        if !before && !trailing && from.col > 0 {
            let start = Pos::new(from.row, prev(self.line(from.row), from.col));
            if self.at_blank(start) {
                let start = self.run_start(start, big);
                // The indent of a line stays.
                if start.col > 0 {
                    from = start;
                }
            }
        }
        Ok(Span::text(from, to))
    }

    /// The sentence that has this character or is before it: its start, where its text
    /// ends, and where the next one starts.
    fn sentence_at(&self, p: Pos) -> (Pos, Pos, Pos) {
        if self.empty(p.row) {
            // Empty lines are a sentence of their own.
            let mut row = p.row;
            while row < self.end() && self.empty(row) {
                row += 1;
            }
            return (p, Pos::new(row, 0), Pos::new(row, 0));
        }
        let mut from = p;
        if !self.sentence_starts(p) {
            while let Some(q) = self.step(from, true) {
                if self.line(q.row).is_empty() && !self.line(from.row).is_empty() {
                    break;
                }
                from = q;
                if self.sentence_starts(q) {
                    break;
                }
            }
        }
        let mut text = Pos::new(from.row, next(self.line(from.row), from.col));
        if self.at_blank(from) {
            // The indent of a paragraph's first line.
            text = from;
        }
        let mut to = from;
        loop {
            let Some(q) = self.step(to, false) else {
                to = Pos::new(to.row, self.line(to.row).len());
                break;
            };
            to = q;
            let line = self.line(q.row);
            if self.sentence_starts(q) || line.is_empty() != self.line(from.row).is_empty() {
                break;
            }
            if !line.is_empty() && !blank(&line[q.col]) {
                text = Pos::new(q.row, next(line, q.col));
            }
        }
        (from, text, to)
    }

    fn sentence_starts(&self, p: Pos) -> bool {
        let line = self.line(p.row);
        match line.get(p.col) {
            Some(b) => !blank(b) && self.starts_sentence(p),
            None => p.row == 1 || !self.line(p.row - 1).is_empty(),
        }
    }

    fn sentence_object(&self, p: Pos, around: bool, n: usize) -> Result<Span> {
        let (mut from, mut text, mut to) = self.sentence_at(p);
        let (mut p, mut lead) = (p, None);
        if text == from && self.at_blank(from) && from.row == p.row {
            // Measured: on the indent of a paragraph's first line, it is the sentence after that,
            // and the indent is a part of it at the start of the text.
            p.col = self.line(p.row).iter().take_while(|b| blank(b)).count();
            if p.col < self.line(p.row).len() {
                lead = Some(from).filter(|from| from.row == 1);
                (from, text, to) = self.sentence_at(p);
            }
        }
        let mut white = p >= text && text < to && !self.line(p.row).is_empty();
        let start = lead.unwrap_or(if white { text } else { from });
        let first_white = white;
        let before = from;
        let mut end = if white { to } else { text };
        let last = Pos::new(self.end(), self.line(self.end()).len());
        let step = |to: Pos| (to < last).then(|| self.sentence_at(to));
        // Whether blanks are between two places, and not only the end of a line.
        let blanks =
            |text: Pos, to: Pos| text < to && (text.col < self.line(text.row).len() || to.col > 0);
        if around {
            let mut trailing = false;
            for i in 0..n {
                if i > 0 || first_white {
                    let Some(found) = step(to) else {
                        if i == 0 {
                            return Err(NONE);
                        }
                        break;
                    };
                    (from, text, to) = found;
                }
                let _ = from;
                trailing = !first_white && blanks(text, to);
                end = if trailing { to } else { text };
            }
            if !first_white && !trailing {
                // Without blanks after it, the ones before it go too.
                let mut start = before;
                while start.col > 0 && blank(&self.line(start.row)[start.col - 1]) {
                    start.col -= 1;
                }
                return Ok(Span::text(start, end));
            }
        } else {
            for _ in 1..n {
                if !white && text < to {
                    end = to;
                    white = true;
                    continue;
                }
                let Some(found) = step(to) else { break };
                (_, text, to) = found;
                end = text;
                white = false;
            }
        }
        Ok(Span::text(start, end))
    }

    fn paragraph_object(&self, p: Pos, around: bool, n: usize) -> Result<Span> {
        let white = |row: usize| self.line(row).iter().all(blank);
        let run = |mut row: usize| {
            let kind = white(row);
            while row < self.end() && white(row + 1) == kind {
                row += 1;
            }
            row
        };
        let more = |row: usize| Some(row + 1).filter(|&row| row <= self.end()).ok_or(NONE);
        let mut from = p.row;
        let kind = white(from);
        while from > 1 && white(from - 1) == kind {
            from -= 1;
        }
        let mut to = run(p.row);
        for i in 0..n {
            if i > 0 {
                to = run(more(to)?);
            }
            if !around {
                continue;
            }
            if kind {
                to = run(more(to)?);
            } else if to < self.end() {
                to = run(to + 1);
            } else if i + 1 == n {
                // Without blank lines after it, the ones before it go too.
                while from > 1 && white(from - 1) {
                    from -= 1;
                }
            }
        }
        Ok(Span {
            from: Pos::new(from, 0),
            to: Pos::new(to, self.line(to).len()),
            lines: Some(Whole::Lines),
        })
    }

    fn pair_object(&self, p: Pos, around: bool, pair: (u8, u8), n: usize) -> Result<Span> {
        let line = self.line(p.row);
        let mut p = p;
        // In the indent, the search starts at the text.
        while line.get(p.col).is_some_and(blank) && line[..p.col].iter().all(blank) {
            p.col += 1;
        }
        let left = n - usize::from(line.get(p.col) == Some(&pair.0));
        let mut open = p;
        if left > 0 {
            // Outside a pair, the object is the next one.
            open = self
                .unmatched(p, pair.0, true, left, false)
                .or_else(|| self.unmatched(p, pair.0, false, n, false))
                .ok_or(NONE)?;
        }
        self.inside(open, around, pair)
    }

    /// The pair that starts here, or what is inside it.
    fn inside(&self, open: Pos, around: bool, pair: (u8, u8)) -> Result<Span> {
        let close = self.unmatched(open, pair.1, false, 1, true).ok_or(NONE)?;
        let after = Pos::new(close.row, close.col + 1);
        if around {
            return Ok(Span::text(open, after));
        }
        let mut from = Pos::new(open.row, open.col + 1);
        let mut to = close;
        let mut lines = false;
        if from.col == self.line(from.row).len() && from.row < to.row {
            from = Pos::new(from.row + 1, 0);
            lines = true;
        }
        let blanks = self.line(to.row)[..to.col].iter().all(blank);
        if blanks && to.row > from.row {
            to = Pos::new(to.row - 1, self.line(to.row - 1).len());
        } else if blanks && lines {
            // Nothing lies between the two lines.
            return Ok(Span::text(close, close));
        } else {
            lines = false;
        }
        let lines = lines.then_some(Whole::Inside);
        Ok(Span { from, to, lines })
    }

    fn quote_object(&self, p: Pos, around: bool, quote: u8, n: usize) -> Result<Span> {
        let line = self.line(p.row);
        // The quotes that no backslash before them protects.
        let next_quote = |mut at: usize| loop {
            match *line.get(at)? {
                b'\\' => at += 2,
                b if b == quote => return Some(at),
                _ => at += 1,
            }
        };
        let pair_from = |at: usize| {
            let open = next_quote(at)?;
            Some((open, next_quote(open + 1)? + 1))
        };
        let found = if line.get(p.col) == Some(&quote) {
            // On a quote, the pairs from the start of the line tell which one it is.
            let mut pair = pair_from(0);
            while let Some((_, end)) = pair.filter(|pair| pair.1 <= p.col) {
                pair = pair_from(end);
            }
            pair
        } else {
            let protected = |at: usize| {
                let marks = line[..at].iter().rev().take_while(|&&b| b == b'\\');
                marks.count() % 2 == 1
            };
            let open = (0..p.col)
                .rev()
                .find(|&at| line[at] == quote && !protected(at));
            match open {
                Some(open) => next_quote(open + 1).map(|end| (open, end + 1)),
                None => pair_from(p.col),
            }
        };
        let (mut from, mut to) = found.ok_or(NONE)?;
        if !around && n < 2 {
            from += 1;
            to -= 1;
        } else if around {
            let trailing = line[to..].iter().take_while(|b| blank(b)).count();
            to += trailing;
            if trailing == 0 {
                from -= line[..from].iter().rev().take_while(|b| blank(b)).count();
            }
        }
        Ok(Span::text(Pos::new(p.row, from), Pos::new(p.row, to)))
    }

    /// The nth pair of tags around a place, with the same name.
    fn tag_object(&self, p: Pos, around: bool, n: usize) -> Result<Span> {
        // The text as one string, with where each line starts.
        let mut text = Vec::new();
        let mut starts = Vec::new();
        for row in 1..=self.end() {
            starts.push(text.len());
            text.extend_from_slice(self.line(row));
            text.push(b'\n');
        }
        let place = |at: usize| {
            let row = starts.partition_point(|&start| start <= at);
            Pos::new(row, at - starts[row - 1])
        };
        let here = starts[p.row - 1] + p.col;
        let mut open: Vec<(&[u8], usize, usize)> = Vec::new();
        let mut pairs = Vec::new();
        let mut at = 0;
        while let Some(start) = text[at..].iter().position(|&b| b == b'<') {
            let start = at + start;
            at = start + 1;
            let closing = text.get(at) == Some(&b'/');
            let name = at + usize::from(closing);
            let length = text[name..]
                .iter()
                .take_while(|b| !b.is_ascii_whitespace() && !matches!(b, b'>' | b'/' | b'<'))
                .count();
            if length == 0 {
                continue;
            }
            let Some(end) = text[name..].iter().position(|&b| b == b'>') else {
                break;
            };
            let end = name + end + 1;
            let name = &text[name..name + length];
            if closing {
                if let Some(index) = open.iter().rposition(|tag| tag.0 == name) {
                    let (_, from, inside) = open[index];
                    open.truncate(index);
                    if from <= here && here < end {
                        pairs.push((from, inside, start, end));
                    }
                }
            } else if text[end - 2] != b'/' {
                open.push((name, start, end));
            }
            at = end;
        }
        let &(from, inside, close, end) = pairs.get(n - 1).ok_or(NONE)?;
        Ok(if around {
            Span::text(place(from), place(end - 1).after(1))
        } else {
            Span::text(place(inside), place(close))
        })
    }
}

/// The two characters that a key names a pair by.
fn pair_of(k: u8) -> Option<(u8, u8)> {
    Some(match k {
        b'(' | b')' | b'b' => (b'(', b')'),
        b'[' | b']' => (b'[', b']'),
        b'{' | b'}' | b'B' => (b'{', b'}'),
        b'<' | b'>' => (b'<', b'>'),
        _ => return None,
    })
}

impl Pos {
    fn after(self, bytes: usize) -> Self {
        Self::new(self.row, self.col + bytes)
    }
}
