//! Tracing and input reports, from the GNU M4 manual, chapter 7.
use super::*;

const FLAGS: &[u8] = b"aceflipqtx";

impl<W: Write> Processor<W> {
    pub(super) fn flag(&self, flag: u8) -> bool {
        self.flags.contains(&flag)
    }
    /// Choose what to report. A leading plus or minus sign changes the
    /// current choice. Return false, with no change, for an unknown letter.
    pub(super) fn set_flags(&mut self, spec: &[u8]) -> bool {
        let (sign, letters) = match spec.split_first() {
            Some((&sign @ (b'+' | b'-'), rest)) => (Some(sign), rest),
            _ => (None, spec),
        };
        let mut set = Vec::new();
        for &c in if spec.is_empty() { b"aeq" } else { letters } {
            match c {
                b'V' => set.extend(FLAGS),
                c if FLAGS.contains(&c) => set.push(c),
                _ => return false,
            }
        }
        match sign {
            Some(b'+') => self.flags.extend(set),
            Some(_) => self.flags.retain(|c| !set.contains(c)),
            None => self.flags = set,
        }
        true
    }
    /// Write a line to the debug file, after the output that precedes it.
    pub(super) fn report(&mut self, parts: &[&[u8]]) -> Result<()> {
        self.out.flush()?;
        self.debug.write_all(&parts.concat())?;
        self.debug.write_all(b"\n")
    }
    fn place(&self, kind: &str, file: &[u8], line: usize) -> Bytes {
        let mut head = format!("{kind}:").into_bytes();
        if line > 0 && self.flag(b'f') {
            head.extend(file);
            head.push(b':');
        }
        if line > 0 && self.flag(b'l') {
            head.extend(decimal(line));
            head.push(b':');
        }
        head.push(b' ');
        head
    }
    pub(super) fn debug_line(&mut self, parts: &[&[u8]]) -> Result<()> {
        let (file, line) = self.here();
        let head = self.place("m4debug", &file, line);
        self.report(&[&head, &parts.concat()])
    }
    /// Report a change of input, when asked to.
    pub(super) fn input_note(&mut self, parts: &[&[u8]]) -> Result<()> {
        if self.flag(b'i') {
            self.debug_line(parts)?;
        }
        Ok(())
    }
    pub(super) fn trace_line(&mut self, call: &Call, level: usize, tail: &[u8]) -> Result<()> {
        let mut head = self.place("m4trace", &call.file, call.line);
        write!(head, "-{level}- ")?;
        if self.flag(b'x') {
            write!(head, "id {}: ", call.id)?;
        }
        self.report(&[&head, &call.name, tail])
    }
    /// Text as a trace shows it, cut to the length that -l allows.
    pub(super) fn shown(&self, s: &[u8]) -> Bytes {
        let text = if self.arglen > 0 && s.len() >= self.arglen {
            [&s[..self.arglen], b"..."].concat()
        } else {
            s.to_vec()
        };
        if self.flag(b'q') {
            self.quoted(&text)
        } else {
            text
        }
    }
    pub(super) fn trace_args(&self, call: &Call) -> Bytes {
        if !self.flag(b'a') || call.args.is_empty() {
            return vec![];
        }
        let shown: Vec<_> = call
            .args
            .iter()
            .zip(&call.tokens)
            .map(|(text, token)| match token {
                Some(op) => format!("<{op}>").into_bytes(),
                None => self.shown(text),
            })
            .collect();
        [b"(", shown.join(&b", "[..]).as_slice(), b")"].concat()
    }
}
