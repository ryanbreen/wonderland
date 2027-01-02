//! Where the parts of a word end. As in bash, a word is read twice where that
//! makes a difference. The first time finds only its end, and there each brace
//! closes the last expansion. Then the word is a text of its own, and each
//! string or expansion in it is one again: first comes its end, and then what
//! is in it. A subscript there goes to its bracket, whatever is in it. The
//! rules for the levels below that come from runs of bash.
//!
//! Both use `step`, which goes over one quoted string, expansion, command
//! substitution, or character. Most words have nothing that could end in two
//! places, and are read once.
use super::*;

/// How to step over the text of `${...}`.
#[derive(Clone, Copy)]
struct Steps {
    /// `Brace`, `QuotedBrace`, or `HereBrace`.
    mode: Mode,
    /// Whether single quotes hide what is between them.
    hides: bool,
    /// Whether an expansion in the text has a subscript that goes to its
    /// bracket. When a whole word is looked for, none has.
    knows: Option<bool>,
}

/// What the text of an expansion had so far, which decides that for the
/// expansions in it.
#[derive(PartialEq)]
enum So {
    /// Only an operator, or strings and expansions after it.
    Far,
    /// Other characters.
    Text,
    /// The slash of a replacement, which counts for all of the text.
    Slash,
}

/// Why an expansion fails, if not for a brace or quote that is missing.
pub(super) enum Cause {
    Message(Bytes),
    /// The text has no meaning.
    Bad,
}

impl Parser<'_> {
    /// Read text to the end its mode gives, which stays for `Word` and is
    /// consumed for the others.
    pub(super) fn word(&mut self, mode: Mode) -> Parsed<Vec<Part>> {
        if self.inner {
            return if self.exact && !mode.is_arithmetic() {
                self.bounded(mode)
            } else {
                self.word_with(mode, &[])
            };
        }
        self.inner = true;
        let here = std::mem::replace(&mut self.here, mode == Mode::Here);
        let parts = self.outer_word(mode);
        self.inner = false;
        self.here = here;
        parts
    }

    /// Stop, because only a search for the end of the word gives its meaning.
    pub(super) fn unclear<T>(&mut self) -> Parsed<T> {
        self.unclear = true;
        self.fail("")
    }

    /// A word with no other one around it.
    fn outer_word(&mut self, mode: Mode) -> Parsed<Vec<Part>> {
        // Many words have no quotes and no expansions.
        if mode == Mode::Word && self.solid == 0 {
            let len = self.input.run(0, |b| !is(b, ENDS | QUOTES | SINGLE));
            // The others that end a word can start a group or `<(...)`.
            let ends = |b| matches!(b, b' ' | b'\t' | b'\n' | b';' | b')' | b'|');
            if len > 0 && self.input.byte_at(len).is_some_and(ends) {
                let start = self.input.pos;
                self.input.pass(len);
                return Ok(vec![Part::Lit(self.input.slice(start).to_vec())]);
            }
        }
        // Only bash has a word with two readings.
        if self.scanning || !self.dialect.bash {
            return self.word_with(mode, &[]);
        }
        let mut mark = self.input.mark();
        let here = mode == Mode::Here;
        let careful = self.careful;
        if !careful {
            let parts = self.word_with(mode, &[]);
            // An expansion of a here-document fails when it runs.
            let fails = here && parts.is_err() && self.dialect.bash && !self.strict;
            if !std::mem::take(&mut self.unclear) && !fails {
                self.input.keep(mark);
                return parts;
            }
            self.input.rewind(mark);
            mark = self.input.mark();
        }
        // Commands inside are read again too, but not both ways each time.
        self.careful = true;
        self.cause = None;
        let parts = self.word_twice(mode, mark);
        self.careful = careful;
        parts
    }

    /// Find the end of a word, and then read it as a text of its own.
    fn word_twice(&mut self, mode: Mode, mark: Mark) -> Parsed<Vec<Part>> {
        let mut end = 0;
        let mut held = None;
        if mode == Mode::Here {
            self.input.rewind(mark);
        } else {
            self.scanning = true;
            let found = if mode == Mode::Index {
                self.over_subscript()
            } else {
                self.word_with(mode, &[])
            };
            self.scanning = false;
            if found.is_err() || self.keeps {
                self.input.keep(mark);
                return found;
            }
            end = self.input.left();
            self.input.rewind(mark);
            // A bracket is no part of the text, but what ends an expression is.
            let shown = match mode {
                Mode::Index => end + 1,
                Mode::Count => end.saturating_sub(1),
                _ => end,
            };
            held = self.input.hold(Some(shown));
        }
        let begins = self.input.pos;
        self.exact = true;
        let parts = self.word_with(mode, &[]);
        let parts = parts.unwrap_or_else(|error| vec![self.failed(&error, begins)]);
        self.exact = false;
        if mode != Mode::Here {
            self.input.hold(held);
            self.skip(self.input.left().saturating_sub(end));
        }
        Ok(parts)
    }

    /// A part of such a text, which has its end in it.
    fn bounded(&mut self, mode: Mode) -> Parsed<Vec<Part>> {
        let mark = self.input.mark();
        let closed = std::mem::take(&mut self.closed);
        let flags = (self.hides, self.replaces);
        let quotes = std::mem::take(&mut self.quotes);
        (self.scanning, self.exact) = (true, false);
        let found = self.find_end(mode);
        (self.scanning, self.exact) = (false, true);
        (self.hides, self.replaces) = flags;
        let quotes = std::mem::replace(&mut self.quotes, quotes);
        match found {
            Err(_) if closed => {
                while self.at(0).is_some() {
                    self.skip(1);
                }
            }
            Err(error) => {
                self.input.keep(mark);
                return Err(error);
            }
            Ok(()) => {}
        }
        let end = self.input.left();
        self.input.rewind(mark);
        let held = self.input.hold(Some(end));
        let parts = self.word_with(mode, &quotes);
        self.input.hold(held);
        // The slash after a pattern stays, and so does the brace.
        self.skip(usize::from(mode != Mode::Match && !closed));
        self.closed = closed;
        parts
    }

    /// Go to the character that ends the text of a mode.
    fn find_end(&mut self, mode: Mode) -> Parsed<()> {
        let line = self.input.line;
        let steps = Steps {
            mode: match mode {
                Mode::Kept => Mode::QuotedBrace,
                Mode::QuotedBrace | Mode::HereBrace => mode,
                _ => Mode::Brace,
            },
            hides: self.dialect.hiding || mode == Mode::Kept || !mode.is_quoted(),
            knows: Some(true),
        };
        match mode {
            Mode::Double | Mode::Inner => return self.over_text(steps.knows),
            Mode::Index | Mode::Key => return self.over_key(steps),
            _ => {}
        }
        loop {
            match self.at(0) {
                None => return self.unclosed(line, '}'),
                Some(b'}') => return Ok(()),
                Some(b'/') if mode == Mode::Match => return Ok(()),
                _ => self.step(steps)?,
            }
        }
    }

    /// Go over one part of the text of an expansion.
    fn step(&mut self, steps: Steps) -> Parsed<()> {
        match self.at(0) {
            Some(b'\\') => {
                let next = self.raw(1).is_some();
                self.skip(1 + usize::from(next));
            }
            Some(b'\'') if steps.hides => {
                let (start, line) = (self.input.left(), self.input.line);
                let mut n = 1;
                while self.raw(n) != Some(b'\'') {
                    if self.raw(n).is_none() {
                        return self.unclosed(line, '\'');
                    }
                    n += 1;
                }
                self.skip(n);
                self.quotes.push(self.input.left()..start);
                self.skip(1);
            }
            Some(b'"') => {
                self.skip(1);
                self.over_text(steps.knows)?;
                self.skip(1);
            }
            Some(b'`') => drop(self.backquote(steps.mode)?),
            Some(b'$') if self.at(1) == Some(b'{') => {
                self.skip(2);
                self.over_expansion(steps.mode, steps.knows)?;
            }
            Some(b'$') if self.at(1) == Some(b'"') && steps.knows.is_some() => self.skip(1),
            Some(b'$') => self.dollar(steps.mode, &mut Vec::new())?,
            Some(b'<' | b'>') if self.is_process() => {
                self.nest()?;
                self.substitution()?;
            }
            _ => self.skip(self.input.run(0, is_plain).max(1)),
        }
        Ok(())
    }

    /// Go over a subscript that a value is assigned to, with its bracket.
    fn over_subscript(&mut self) -> Parsed<Vec<Part>> {
        self.over_key(Steps {
            mode: Mode::Brace,
            hides: true,
            knows: Some(true),
        })?;
        self.skip(1);
        Ok(Vec::new())
    }

    /// End the text at the brace of the expansion that this is in, and give
    /// what `Input::hold` needs after that.
    pub(super) fn hold_expansion(&mut self) -> Parsed<Option<usize>> {
        let mark = self.input.mark();
        (self.scanning, self.exact) = (true, false);
        let found = self.find_end(Mode::QuotedBrace);
        (self.scanning, self.exact) = (false, true);
        self.quotes.clear();
        let end = self.input.left();
        self.input.rewind(mark);
        found?;
        Ok(self.input.hold(Some(end)))
    }

    /// End the text at the first brace that could close the expansion that this
    /// is in. An expansion of a here-document ends there, unless a fallback
    /// follows its name. Also gives how much is left after that brace.
    pub(super) fn hold_first(&mut self) -> Parsed<(Option<usize>, usize)> {
        let mark = self.input.mark();
        (self.scanning, self.exact) = (true, false);
        let found = self.over_operation(self.input.line, Mode::HereBrace, None);
        (self.scanning, self.exact) = (false, true);
        self.quotes.clear();
        let end = self.input.left();
        self.input.rewind(mark);
        found?;
        Ok((self.input.hold(Some(end + 1)), end))
    }

    /// Go over the rest of `${...}`, with its brace.
    pub(super) fn over_expansion(&mut self, mode: Mode, knows: Option<bool>) -> Parsed<()> {
        self.nest()?;
        let line = self.input.line;
        if self.at(0) == Some(b'!') {
            self.skip(1);
        }
        let special = self.at(0).is_some_and(is_special);
        if special && !self.at(1).is_some_and(|b| name_byte(b) || b == b'}') {
            self.skip(1);
        }
        while self.at(0).is_some_and(name_byte) {
            self.skip(1);
        }
        if knows == Some(true) && !special && self.at(0) == Some(b'[') {
            self.skip(1);
            self.over_key(self.steps(mode, knows))?;
            self.skip(1);
        }
        self.over_operation(line, mode, knows)
    }

    fn steps(&self, mode: Mode, knows: Option<bool>) -> Steps {
        Steps {
            mode,
            hides: self.dialect.hiding || mode == Mode::Brace,
            knows: knows.map(|_| true),
        }
    }

    /// Go over what comes after the name of an expansion that began on `line`.
    fn over_operation(&mut self, line: usize, mode: Mode, knows: Option<bool>) -> Parsed<()> {
        let mut steps = self.steps(mode, knows);
        // Quotes in a pattern count even inside double quotes, but only while
        // the end of the whole word is looked for.
        steps.hides |= knows.is_none() && self.at(0).is_some_and(|b| b"#%/^,".contains(&b));
        let mut so = match self.at(0) {
            Some(b'/') => So::Slash,
            Some(b':' | b'-' | b'=' | b'?' | b'+' | b'~') | None => So::Far,
            _ => So::Text,
        };
        loop {
            let Some(b) = self.at(0) else {
                return self.unclosed(line, '}');
            };
            if b == b'}' {
                break;
            }
            if knows == Some(true) {
                if so == So::Far && self.is_character(b, steps.hides) {
                    if !b"#%+,-/:=?^~".contains(&b) {
                        so = So::Text;
                    }
                    self.skip(1);
                    continue;
                }
                steps.knows = Some(so == So::Text);
            }
            self.step(steps)?;
        }
        self.skip(1);
        Ok(())
    }

    /// Whether this byte is one character of a text, and starts nothing.
    fn is_character(&mut self, b: u8, hides: bool) -> bool {
        match b {
            b'\\' | b'"' | b'`' => false,
            b'\'' => !hides,
            b'$' => !self.at(1).is_some_and(|b| b"{(['\"".contains(&b)),
            b'<' | b'>' => !self.is_process(),
            _ => true,
        }
    }

    /// Go to the quote that ends a string.
    fn over_text(&mut self, knows: Option<bool>) -> Parsed<()> {
        let line = self.input.line;
        loop {
            match self.at(0) {
                None => return self.unclosed(line, '"'),
                Some(b'"') => return Ok(()),
                Some(b'\\') => {
                    let next = self.raw(1).is_some();
                    self.skip(1 + usize::from(next));
                }
                Some(b'`') => drop(self.backquote(Mode::Double)?),
                Some(b'$') if self.at(1) == Some(b'{') => {
                    self.skip(2);
                    self.over_expansion(Mode::QuotedBrace, knows.map(|_| true))?;
                }
                Some(b'$') => self.dollar(Mode::Double, &mut Vec::new())?,
                _ => self.skip(self.input.run(0, is_plain).max(1)),
            }
        }
    }

    /// Go to the bracket that ends a subscript.
    fn over_key(&mut self, steps: Steps) -> Parsed<()> {
        let line = self.input.line;
        let steps = Steps {
            hides: true,
            ..steps
        };
        let mut depth = 0;
        loop {
            match self.at(0) {
                None => return self.unclosed(line, '}'),
                Some(b']') if depth == 0 => return Ok(()),
                Some(b @ (b'[' | b']')) => {
                    depth = if b == b'[' { depth + 1 } else { depth - 1 };
                    self.skip(1);
                }
                _ => self.step(steps)?,
            }
        }
    }

    /// The part for an expansion that has no end or no meaning in the text
    /// that began at `begins`. The rest of the text goes with it.
    pub(super) fn failed(&mut self, error: &SyntaxError, begins: usize) -> Part {
        while self.raw(0).is_some() {
            self.skip(1);
        }
        let text = self.input.slice(begins);
        match self.cause.take() {
            Some(Cause::Message(message)) => wrong(Op::Failed(message)),
            Some(Cause::Bad) => wrong(Op::Bad(text.into())),
            None if error.message.starts_with(UNCLOSED) => no_brace(text),
            None => wrong(Op::Failed(error.message.clone())),
        }
    }
}
