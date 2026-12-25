//! The parts of a DNS message (RFC 1035) that every reader and writer of one needs.

pub type Name = Vec<u8>;

/// A name as its labels, from text with RFC 1035's escapes. A name without a
/// final dot is relative, and `origin` completes it.
pub fn name(text: &[u8], origin: &[u8]) -> Result<Name, &'static str> {
    if text == b"." {
        return Ok(vec![0]);
    }
    let mut out = Vec::new();
    let mut label = Vec::new();
    let mut ended = false;
    let mut rest = text.iter().copied();
    if text.is_empty() {
        return Err("unexpected end of input");
    }
    while let Some(b) = rest.next() {
        ended = b == b'.';
        if ended {
            if label.is_empty() {
                return Err("empty label");
            }
            out.push(label.len() as u8);
            out.append(&mut label);
            continue;
        }
        let byte = if b != b'\\' {
            b
        } else {
            match rest.next().ok_or("unexpected end of input")? {
                d @ b'0'..=b'9' => {
                    let mut value = u32::from(d - b'0');
                    for _ in 0..2 {
                        let digit = rest.next().filter(u8::is_ascii_digit).ok_or("bad escape")?;
                        value = value * 10 + u32::from(digit - b'0');
                    }
                    u8::try_from(value).map_err(|_| "bad escape")?
                }
                c => c,
            }
        };
        label.push(byte);
        if label.len() > 63 {
            return Err("label too long");
        }
    }
    if ended {
        out.push(0);
    } else {
        out.push(label.len() as u8);
        out.extend(label);
        out.extend(origin);
    }
    if out.len() > 255 {
        return Err("ran out of space");
    }
    Ok(out)
}

const SHORT: &str = "unexpected end of input";
pub struct Reader<'a> {
    pub bytes: &'a [u8],
    pub at: usize,
}
impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        let part = self.bytes.get(self.at..self.at + n).ok_or(SHORT)?;
        self.at += n;
        Ok(part)
    }
    pub fn byte(&mut self) -> Result<u8, &'static str> {
        Ok(self.take(1)?[0])
    }
    pub fn word(&mut self) -> Result<u16, &'static str> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    pub fn long(&mut self) -> Result<u32, &'static str> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn rest(&mut self) -> &'a [u8] {
        let rest = &self.bytes[self.at..];
        self.at = self.bytes.len();
        rest
    }
    /// A name, with its compression undone. A pointer must go backwards.
    pub fn name(&mut self) -> Result<Name, &'static str> {
        let mut out = Vec::new();
        let mut at = self.at;
        let mut limit = at;
        let mut end = None;
        loop {
            let len = *self.bytes.get(at).ok_or(SHORT)?;
            match len {
                0 => {
                    out.push(0);
                    self.at = end.unwrap_or(at + 1);
                    return Ok(out);
                }
                1..=63 => {
                    let next = at + 1 + usize::from(len);
                    out.extend(self.bytes.get(at..next).ok_or(SHORT)?);
                    at = next;
                }
                192.. => {
                    let low = *self.bytes.get(at + 1).ok_or(SHORT)?;
                    end.get_or_insert(at + 2);
                    at = usize::from(len & 63) << 8 | usize::from(low);
                    if at >= limit {
                        return Err("bad compression pointer");
                    }
                    limit = at;
                }
                _ => return Err("bad label type"),
            }
            if out.len() > 254 {
                return Err("name too long");
            }
        }
    }
}
