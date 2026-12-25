//! GNU M4 manual section 15.2. Sizes denote bytes, so embedded newlines
//! and non-UTF-8 names need no escaping.
use super::*;

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn pair(out: &mut impl Write, kind: char, x: &[u8], y: &[u8]) -> Result<()> {
    writeln!(out, "{kind}{},{}", x.len(), y.len())?;
    out.write_all(x)?;
    out.write_all(y)?;
    out.write_all(b"\n")
}

impl<W: Write> Processor<W> {
    pub(super) fn freeze(&self, out: &mut impl Write) -> Result<()> {
        out.write_all(b"V1\n")?;
        pair(out, 'Q', &self.left, &self.right)?;
        pair(out, 'C', &self.comment, &self.stop)?;
        let mut names = self.defs.keys().collect::<Vec<_>>();
        names.sort_unstable();
        for name in names {
            for def in &self.defs[name] {
                match def {
                    Definition::Text(body) => pair(out, 'T', name, body)?,
                    Definition::Builtin(op) => pair(out, 'F', name, op.as_bytes())?,
                    Definition::Missing(op) => pair(out, 'F', name, op)?,
                }
            }
        }
        for (number, data) in &self.diversions {
            writeln!(out, "D{number},{}", data.len())?;
            out.write_all(data)?;
            out.write_all(b"\n")?;
        }
        writeln!(out, "D{},0\n", self.dest)
    }

    /// Read a frozen file. The error is the message for the file named `path`.
    pub(super) fn load(&mut self, path: &[u8], data: &[u8]) -> Result<()> {
        let mut input = Input { data, line: 1 };
        self.defs.clear();
        self.thaw(&mut input).map_err(|e| {
            let path = String::from_utf8_lossy(path);
            io::Error::new(
                e.kind(),
                format!("{path}:{}: {}", input.line, bu_diag::file_error(&e)),
            )
        })
    }
    fn thaw(&mut self, input: &mut Input) -> Result<()> {
        input.blank();
        if !input.take(b'V') {
            return Err(bad("expecting character `V' in frozen file"));
        }
        match input.number() {
            0 => {
                let what = "ill-formed frozen file, version directive expected";
                return Err(bad(what));
            }
            1 => input.newline()?,
            n => {
                let what = format!("frozen file version {n} greater than max supported of 1");
                return Err(io::Error::new(io::ErrorKind::Unsupported, what));
            }
        }
        loop {
            input.blank();
            let Some((&kind, rest)) = input.data.split_first() else {
                return Ok(());
            };
            if !b"TFQCD".contains(&kind) {
                return Err(bad("ill-formed frozen file"));
            }
            input.data = rest;
            let negative = kind == b'D' && input.take(b'-');
            let first = input.number();
            if !input.take(b',') {
                return Err(bad("expecting character `,' in frozen file"));
            }
            let last = input.number();
            if input.data.first() != Some(&b'\n') {
                return Err(bad("expecting line feed in frozen file"));
            }
            let prefix = if kind == b'D' { 0 } else { first };
            let size = prefix.saturating_add(last);
            let Some(text) = input.data[1..].get(..size) else {
                return Err(bad("premature end of frozen file"));
            };
            input.line += 1 + text.iter().filter(|&&c| c == b'\n').count();
            input.data = &input.data[1 + size..];
            input.newline()?;
            let (x, y) = text.split_at(prefix);
            match kind {
                b'T' => self.define(x, Definition::Text(y.into()), true),
                b'F' => {
                    let known = BUILTINS
                        .split_whitespace()
                        .chain(EXTENSIONS.split_whitespace())
                        .find(|op| op.as_bytes() == y);
                    let def =
                        known.map_or_else(|| Definition::Missing(y.to_vec()), Definition::Builtin);
                    self.define(x, def, true)
                }
                b'Q' => (self.left, self.right) = (x.to_vec(), y.to_vec()),
                b'C' => (self.comment, self.stop) = (x.to_vec(), y.to_vec()),
                _ => {
                    let number = i32::try_from(first).unwrap_or(i32::MAX);
                    self.dest = if negative { -number } else { number };
                    self.store(y)?;
                }
            }
        }
    }
}

struct Input<'a> {
    data: &'a [u8],
    line: usize,
}
impl Input<'_> {
    fn take(&mut self, c: u8) -> bool {
        let found = self.data.first() == Some(&c);
        self.data = &self.data[usize::from(found)..];
        found
    }
    fn newline(&mut self) -> Result<()> {
        if !self.take(b'\n') {
            return Err(bad("expecting line feed in frozen file"));
        }
        self.line += 1;
        Ok(())
    }
    /// Pass over empty lines and comments.
    fn blank(&mut self) {
        while let Some(b'\n' | b'#') = self.data.first() {
            let end = self.data.iter().position(|&c| c == b'\n');
            self.data = end.map_or(&[][..], |n| &self.data[n + 1..]);
            self.line += 1;
        }
    }
    /// Read digits. None at all count as 0.
    fn number(&mut self) -> usize {
        let count = self.data.iter().take_while(|c| c.is_ascii_digit()).count();
        let (digits, rest) = self.data.split_at(count);
        self.data = rest;
        digits.iter().fold(0, |n: usize, d| {
            n.saturating_mul(10).saturating_add(usize::from(d - b'0'))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_state_retains_stack_and_diversion() {
        let mut m = Processor::new(Vec::new(), false, false);
        m.process(
            b"base",
            b"define(`a',`\xff')pushdef(`a',`outer')divert(4)\n",
        )
        .unwrap();
        let mut state = Vec::new();
        m.freeze(&mut state).unwrap();
        let mut next = Processor::new(Vec::new(), false, false);
        next.load(b"state", &state).unwrap();
        next.process(b"input", b"a popdef(`a')a divert(0)undivert")
            .unwrap();
        assert_eq!(next.out, b"\nouter \xff ");
        assert!(next.load(b"state", b"V1\nT3,2\nabc\n").is_err());
    }
}
