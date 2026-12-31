//! The settings of nginx ("Configuration file's structure" in its documentation), with the
//! place of each word, so that an edit leaves all the rest as it is.

/// How deep blocks can be inside of each other.
const DEEP: usize = 64;

#[derive(Debug)]
pub struct Directive {
    /// Its name and its parameters, without their quotes.
    pub words: Vec<Vec<u8>>,
    /// Its first byte.
    pub from: usize,
    /// The byte behind its semicolon or its brace.
    pub to: usize,
    pub block: Option<Block>,
}
#[derive(Debug)]
pub struct Block {
    /// The byte behind the opening brace.
    pub from: usize,
    /// The closing brace.
    pub to: usize,
    pub inner: Vec<Directive>,
}
impl Directive {
    pub fn is(&self, name: &str) -> bool {
        self.words[0] == name.as_bytes()
    }
}
impl Block {
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Directive> {
        self.inner.iter().filter(move |own| own.is(name))
    }
}

/// Read a whole file. An error says the line, and what is wrong there.
pub fn read(text: &[u8]) -> Result<Vec<Directive>, String> {
    let mut reader = Reader { text, at: 0 };
    let all = reader.all(0);
    all.map_err(|why| {
        let before = &text[..reader.at.min(text.len())];
        let line = 1 + before.iter().filter(|byte| **byte == b'\n').count();
        format!("line {line}: {why}")
    })
}

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
}
impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }
    /// The directives up to the brace that closes the block, or up to the end.
    fn all(&mut self, deep: usize) -> Result<Vec<Directive>, &'static str> {
        const EARLY: &str = "the file ends inside of a directive or a block";
        if deep > DEEP {
            return Err("too many blocks inside of each other");
        }
        let mut all = Vec::new();
        let mut words: Vec<Vec<u8>> = Vec::new();
        let mut from = 0;
        loop {
            let Some(byte) = self.peek() else {
                return if deep == 0 && words.is_empty() {
                    Ok(all)
                } else {
                    Err(EARLY)
                };
            };
            let start = self.at;
            let block = match byte {
                b' ' | b'\t' | b'\r' | b'\n' => {
                    self.at += 1;
                    continue;
                }
                b'#' => {
                    while self.peek().is_some_and(|byte| byte != b'\n') {
                        self.at += 1;
                    }
                    continue;
                }
                // The caller takes the brace.
                b'}' if words.is_empty() && deep > 0 => return Ok(all),
                b';' if !words.is_empty() => {
                    self.at += 1;
                    None
                }
                b'{' if !words.is_empty() => {
                    self.at += 1;
                    let from = self.at;
                    let inner = if words[0].ends_with(b"_by_lua_block") {
                        self.lua().ok_or(EARLY)?;
                        Vec::new()
                    } else {
                        self.all(deep + 1)?
                    };
                    let to = self.at;
                    self.at += 1;
                    Some(Block { from, to, inner })
                }
                b';' | b'{' | b'}' => return Err("a semicolon or a brace has nothing before it"),
                b'"' | b'\'' => {
                    self.at += 1;
                    words.push(self.word(Some(byte)).ok_or(EARLY)?);
                    let next = self.peek();
                    if next.is_some_and(|next| !b" \t\r\n;{)".contains(&next)) {
                        return Err("a quoted word goes on behind its quote");
                    }
                    if words.len() == 1 {
                        from = start;
                    }
                    continue;
                }
                _ => {
                    words.push(self.word(None).ok_or(EARLY)?);
                    if words.len() == 1 {
                        from = start;
                    }
                    continue;
                }
            };
            all.push(Directive {
                words: std::mem::take(&mut words),
                from,
                to: self.at,
                block,
            });
        }
    }
    /// A word up to its closing quote, or up to a space, a semicolon, or a brace.
    fn word(&mut self, quote: Option<u8>) -> Option<Vec<u8>> {
        let mut word = Vec::new();
        loop {
            let byte = self.peek()?;
            match (byte, quote) {
                (b'\\', _) => {
                    self.at += 1;
                    match self.peek()? {
                        byte @ (b'"' | b'\'' | b'\\') => word.push(byte),
                        b't' => word.push(b'\t'),
                        b'r' => word.push(b'\r'),
                        b'n' => word.push(b'\n'),
                        // A pattern keeps its own ones.
                        byte => word.extend([b'\\', byte]),
                    }
                }
                (_, Some(quote)) if byte == quote => {
                    self.at += 1;
                    return Some(word);
                }
                (b' ' | b'\t' | b'\r' | b'\n' | b';', None) => return Some(word),
                // The brace of ${name} opens no block.
                (b'{', None) if word.last() != Some(&b'$') => return Some(word),
                _ => word.push(byte),
            }
            self.at += 1;
        }
    }
    /// Go to the brace that ends a block with a program in Lua, whose own braces come in pairs
    /// outside of its texts and comments (chapter 3.1 of its manual).
    fn lua(&mut self) -> Option<()> {
        let mut open = 0;
        loop {
            let rest = &self.text[self.at..];
            match *rest.first()? {
                b'}' if open == 0 => return Some(()),
                b'}' => open -= 1,
                b'{' => open += 1,
                b'-' if rest.starts_with(b"--") => {
                    self.at += 2;
                    if long(&self.text[self.at..]).is_none() {
                        while self.peek()? != b'\n' {
                            self.at += 1;
                        }
                    }
                    continue;
                }
                b'[' => {
                    if let Some(level) = long(rest) {
                        let end = [b"]", &rest[1..=level], b"]"].concat();
                        self.at += rest.windows(end.len()).position(|part| part == end)?;
                        self.at += end.len();
                        continue;
                    }
                }
                quote @ (b'"' | b'\'') => {
                    self.at += 1;
                    while self.peek()? != quote {
                        self.at += if self.peek() == Some(b'\\') { 2 } else { 1 };
                    }
                }
                _ => {}
            }
            self.at += 1;
        }
    }
}
/// The number of equals signs in the brackets that begin a long text.
fn long(text: &[u8]) -> Option<usize> {
    let rest = text.strip_prefix(b"[")?;
    let level = rest.iter().take_while(|byte| **byte == b'=').count();
    (rest.get(level) == Some(&b'[')).then_some(level)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &[u8] = b"# a { note\nuser www;\nhttp {\n  map $a $b { default \"x; } y\"; \"~^/a{2}\" 1; }\n  \
        server { # here\n    listen 80; server_name a.test\n b.test;\n    root /x${y}z;\n    \
        content_by_lua_block { local s = \"}\" -- }\n      local t = {[[ } ]], [=[ ]] } ]=]} }\n  }\n}\n";

    #[test]
    fn places_of_words() {
        let all = read(GOOD).unwrap();
        assert_eq!(all[0].words, [&b"user"[..], b"www"]);
        assert_eq!(&GOOD[all[0].from..all[0].to], b"user www;");
        let http = all[1].block.as_ref().unwrap();
        let map = http.inner[0].block.as_ref().unwrap();
        assert_eq!(map.inner[0].words[1], b"x; } y");
        assert_eq!(map.inner[1].words[0], b"~^/a{2}");
        let server = http.all("server").next().unwrap().block.as_ref().unwrap();
        let names: Vec<_> = server.inner.iter().map(|own| &own.words[0][..]).collect();
        assert_eq!(
            names,
            [
                &b"listen"[..],
                b"server_name",
                b"root",
                b"content_by_lua_block"
            ]
        );
        assert_eq!(server.inner[1].words[2], b"b.test");
        assert_eq!(server.inner[2].words[1], b"/x${y}z");
        assert_eq!(&GOOD[server.to..], b"}\n}\n");
    }
    #[test]
    fn what_is_wrong() {
        for (text, line) in [
            ("a b;\nc {\n", 3),
            ("a b\n", 2),
            ("}\n", 1),
            ("\n;", 2),
            ("a \"b\"c;", 1),
            ("a \"b", 1),
        ] {
            let why = read(text.as_bytes()).unwrap_err();
            assert!(
                why.starts_with(&format!("line {line}: ")),
                "{text:?}: {why}"
            );
        }
        assert!(read("a {".repeat(100_000).as_bytes()).is_err());
    }
    #[test]
    fn damaged() {
        bu_damage::run("nginx", 20_000, 1 << 20, &[GOOD.to_vec()], |text| {
            let _ = read(text);
        });
    }
}
