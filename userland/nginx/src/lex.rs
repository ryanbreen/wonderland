//! The words of a configuration: ngx_core's "Configuration file's structure" in the documentation.

/// What ends a directive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// A semicolon.
    Simple,
    /// The brace that opens a block.
    Open,
    /// A brace alone, which closes a block.
    Close,
    /// The end of the file.
    Over,
}

pub struct Statement {
    pub words: Vec<Vec<u8>>,
    pub end: End,
}

/// A file, or the parameter of -g.
pub struct Source {
    /// The path, or nothing for the parameter.
    pub path: Option<String>,
    bytes: Vec<u8>,
    at: usize,
    line: usize,
}
impl Source {
    pub fn new(path: Option<String>, bytes: Vec<u8>) -> Self {
        Self {
            path,
            bytes,
            at: 0,
            line: 1,
        }
    }
    /// Where the reader is, for a message.
    pub fn place(&self) -> String {
        match &self.path {
            Some(path) => format!(" in {path}:{}", self.line),
            None => " in command line".into(),
        }
    }
    /// The complaint about an early end, in which WANTED is what should have come.
    pub fn early(&self, wanted: &str) -> String {
        match self.path {
            Some(_) => format!("unexpected end of file, expecting {wanted}"),
            None => "unexpected end of parameter, expecting \";\"".into(),
        }
    }
    fn take(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.at)?;
        self.at += 1;
        if byte == b'\n' {
            // The end of the last line is no line of its own in a message.
            self.line += usize::from(self.at < self.bytes.len());
        }
        Some(byte)
    }
    pub fn next(&mut self) -> Result<Statement, String> {
        let mut words = Vec::new();
        let early = |this: &Self| Err(this.early("\";\" or \"}\""));
        loop {
            let Some(byte) = self.take() else {
                return match words.is_empty() {
                    true => Ok(Statement {
                        words,
                        end: End::Over,
                    }),
                    false => early(self),
                };
            };
            let end = match byte {
                b' ' | b'\t' | b'\r' | b'\n' => continue,
                b'#' => {
                    while self.bytes.get(self.at).is_some_and(|byte| *byte != b'\n') {
                        self.at += 1;
                    }
                    continue;
                }
                b';' if !words.is_empty() => End::Simple,
                b'{' if !words.is_empty() => End::Open,
                b'}' if words.is_empty() => End::Close,
                b';' | b'{' | b'}' => return Err(format!("unexpected \"{}\"", byte as char)),
                b'"' | b'\'' => {
                    let Some(word) = self.quoted(byte) else {
                        return early(self);
                    };
                    words.push(word);
                    match self.bytes.get(self.at) {
                        None | Some(b' ' | b'\t' | b'\r' | b'\n' | b';' | b'{' | b')') => (),
                        Some(byte) => {
                            return Err(format!("unexpected \"{}\"", byte.escape_ascii()));
                        }
                    }
                    // A parenthesis goes on as a word of its own.
                    continue;
                }
                _ => {
                    self.at -= 1;
                    let Some(word) = self.bare() else {
                        return early(self);
                    };
                    words.push(word);
                    continue;
                }
            };
            return Ok(Statement { words, end });
        }
    }
    /// A word up to its closing quote.
    fn quoted(&mut self, quote: u8) -> Option<Vec<u8>> {
        let mut word = Vec::new();
        loop {
            match self.take()? {
                b'\\' => self.escape(&mut word)?,
                byte if byte == quote => return Some(word),
                byte => word.push(byte),
            }
        }
    }
    fn bare(&mut self) -> Option<Vec<u8>> {
        let mut word = Vec::new();
        loop {
            match *self.bytes.get(self.at)? {
                b' ' | b'\t' | b'\r' | b'\n' | b';' => return Some(word),
                // The brace of ${name} opens no block.
                b'{' if word.last() != Some(&b'$') => return Some(word),
                b'\\' => {
                    self.at += 1;
                    self.escape(&mut word)?;
                }
                byte => {
                    self.at += 1;
                    word.push(byte);
                }
            }
        }
    }
    /// What a backslash stands for with the byte behind it. A pattern keeps its own ones.
    fn escape(&mut self, word: &mut Vec<u8>) -> Option<()> {
        match self.take()? {
            byte @ (b'"' | b'\'' | b'\\') => word.push(byte),
            b't' => word.push(b'\t'),
            b'r' => word.push(b'\r'),
            b'n' => word.push(b'\n'),
            byte => word.extend([b'\\', byte]),
        }
        Some(())
    }
}
