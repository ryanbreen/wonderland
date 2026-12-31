//! What a Redis server and its clients say (redis.io, "Redis serialization protocol
//! specification"). Its first version is shown by its parts. The types that its third version
//! added show as they were written.
use super::*;

/// What the line behind `$` or `*` says.
enum Count {
    Wrong,
    Many(usize),
    /// Whatever it says, a line of it is over.
    Nothing(&'static str),
}

impl Show {
    pub(super) fn resp(&mut self, p: Part<'_>) -> Done {
        self.proto = "resp";
        self.o.s(": RESP");
        let mut rest = p;
        // The parts that the arrays so far still wait for.
        let mut wanted = 0usize;
        while rest.len > 0 {
            wanted = wanted.saturating_sub(1);
            rest = match rest.u8(0)? {
                b'+' | b'-' | b':' => {
                    let n = line_end(rest.d).ok_or(Cut)?;
                    self.quoted(&rest.d[1..n]);
                    rest.skip(n + 2)
                }
                kind @ (b'$' | b'*') => {
                    let (count, size) = count(rest.d)?;
                    let next = rest.skip(size);
                    match count {
                        Count::Wrong => {
                            self.o.s(" invalid");
                            next
                        }
                        Count::Nothing(why) => {
                            self.o.s(why);
                            next
                        }
                        Count::Many(n) if kind == b'*' => {
                            if n == 0 {
                                self.o.s(" empty");
                            }
                            wanted = wanted.saturating_add(n);
                            next
                        }
                        Count::Many(n) => {
                            if n == 0 {
                                self.o.s(" empty");
                            } else {
                                self.quoted(next.get(0, n)?);
                            }
                            let next = next.skip(n);
                            next.skip(line_end(next.d).ok_or(Cut)? + 2)
                        }
                    }
                }
                _ => self.typed(rest)?,
            };
        }
        if wanted > 0 {
            return Err(Cut);
        }
        Ok(())
    }
    /// A command as somebody typed it: a line of words, whatever ends it.
    fn typed<'a>(&mut self, p: Part<'a>) -> Done<Part<'a>> {
        let ends = |b: &u8| matches!(b, b'\r' | b'\n');
        let from = p.d.iter().position(|b| !ends(b)).ok_or(Cut)?;
        let text = p.skip(from);
        let n = text.d.iter().position(ends).ok_or(Cut)?;
        self.quoted(&text.d[..n]);
        let rest = text.skip(n);
        Ok(rest.skip(rest.d.iter().take_while(|b| ends(b)).count()))
    }
    fn quoted(&mut self, text: &[u8]) {
        self.o.s(" \"");
        self.o.text(text);
        self.o.c(b'"');
    }
}

/// Where the line ends that starts here, if it does.
fn line_end(d: &[u8]) -> Option<usize> {
    d.windows(2).position(|two| two == b"\r\n")
}

/// The number behind the first byte, and how many bytes the two are, with the end of the line.
/// Of a line that is no number, that is as far as it was read.
fn count(d: &[u8]) -> Done<(Count, usize)> {
    let below = d.get(1) == Some(&b'-');
    let from = 1 + usize::from(below);
    let digits = d.get(from..).ok_or(Cut)?;
    let n = digits.iter().take_while(|b| b.is_ascii_digit()).count();
    let at = from + n;
    let end = *d.get(at).ok_or(Cut)?;
    if end != b'\r' {
        return Ok((Count::Wrong, at + 1));
    }
    let next = *d.get(at + 1).ok_or(Cut)?;
    if n == 0 || next != b'\n' {
        return Ok((Count::Wrong, at + 2));
    }
    let value = digits[..n].iter().fold(0u64, |all, b| {
        all.saturating_mul(10).saturating_add(u64::from(b - b'0'))
    });
    let count = match (below, value) {
        (true, 1) => Count::Nothing(" null"),
        (true, 1..) => Count::Nothing(" length negative and not -1"),
        (_, 0x8000_0000..) => Count::Nothing(" length too large"),
        (_, value) => Count::Many(value as usize),
    };
    Ok((count, at + 2))
}
