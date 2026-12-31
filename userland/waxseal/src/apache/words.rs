//! The settings of Apache ("Configuration Files" in its documentation), with the place of each
//! directive, so that an edit leaves all the rest as it is.

/// How deep sections can be inside of each other.
const DEEP: usize = 64;

#[derive(Clone, Debug)]
pub struct Directive {
    /// Its name in small letters, or that of its section.
    pub name: String,
    /// What follows the name, without quotes.
    pub words: Vec<String>,
    /// Its first byte, behind the blanks of its line.
    pub from: usize,
    /// The end of its last line.
    pub to: usize,
    pub block: Option<Block>,
}
#[derive(Clone, Debug)]
pub struct Block {
    /// The line behind the one that opens it.
    pub from: usize,
    /// The line that closes it.
    pub to: usize,
    pub inner: Vec<Directive>,
}
impl Directive {
    pub fn word(&self, index: usize) -> &str {
        self.words.get(index).map_or("", String::as_str)
    }
}

/// Read a whole file. An error says the line, and what is wrong there.
pub fn read(text: &[u8]) -> Result<Vec<Directive>, String> {
    let mut open: Vec<(Directive, usize, Vec<Directive>)> = Vec::new();
    let mut all: Vec<Directive> = Vec::new();
    let mut at = 0;
    let mut line = 0;
    while at < text.len() {
        let first = line + 1;
        let wrong = |why: String| format!("line {first}: {why}");
        // A backslash at its end takes the next line into this one.
        let begin = at;
        let mut whole = Vec::new();
        let end = loop {
            let rest = &text[at..];
            let size = rest.iter().position(|byte| *byte == b'\n');
            let end = at + size.unwrap_or(rest.len());
            line += 1;
            let part = &text[at..end];
            let part = part.strip_suffix(b"\r").unwrap_or(part);
            at = (end + 1).min(text.len());
            match part.strip_suffix(b"\\") {
                Some(part) if end < text.len() => whole.extend_from_slice(part),
                _ => {
                    whole.extend_from_slice(part);
                    break end;
                }
            }
        };
        let trimmed = whole.trim_ascii();
        if trimmed.is_empty() || trimmed[0] == b'#' {
            continue;
        }
        let from = begin
            + text[begin..]
                .iter()
                .take_while(|c| c.is_ascii_whitespace())
                .count();
        let trimmed = String::from_utf8_lossy(trimmed);
        if let Some(name) = trimmed.strip_prefix("</") {
            let name = name.trim_end_matches('>').trim().to_ascii_lowercase();
            let Some((mut own, start, outer)) = open.pop().filter(|(own, ..)| own.name == name)
            else {
                return Err(wrong(format!("</{name}> closes no section")));
            };
            own.block = Some(Block {
                from: start,
                to: begin,
                inner: std::mem::replace(&mut all, outer),
            });
            own.to = end;
            all.push(own);
            continue;
        }
        let section = trimmed.strip_prefix('<');
        let inside = match section {
            Some(inside) => inside
                .trim_end()
                .strip_suffix('>')
                .ok_or_else(|| wrong("a section without its >".into()))?,
            None => &trimmed,
        };
        let mut words = split(inside);
        if words.is_empty() {
            return Err(wrong("a section without a name".into()));
        }
        let own = Directive {
            name: words.remove(0).to_ascii_lowercase(),
            words,
            from,
            to: end,
            block: None,
        };
        if section.is_none() {
            all.push(own);
            continue;
        }
        if open.len() == DEEP {
            return Err(wrong("too many sections inside of each other".into()));
        }
        open.push((own, at, std::mem::take(&mut all)));
    }
    match open.pop() {
        Some((own, ..)) => Err(format!("line {line}: <{}> has no end", own.name)),
        None => Ok(all),
    }
}

/// The words of a line. A quote at the start of one goes on up to the next.
fn split(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut rest = line.trim_start();
    while let Some(first) = rest.chars().next() {
        let quote = Some(first).filter(|c| matches!(c, '"' | '\''));
        let mut word = String::new();
        let mut chars = rest
            .char_indices()
            .skip(usize::from(quote.is_some()))
            .peekable();
        let mut end = rest.len();
        while let Some((at, c)) = chars.next() {
            let next = chars.peek().map(|(_, c)| *c);
            match quote {
                Some(quote) if c == '\\' && next.is_some_and(|c| c == quote || c == '\\') => {
                    word.extend(chars.next().map(|(_, c)| c));
                    continue;
                }
                Some(quote) if c == quote => {}
                None if c.is_whitespace() => {}
                _ => {
                    word.push(c);
                    continue;
                }
            }
            end = at + c.len_utf8();
            break;
        }
        words.push(word);
        rest = rest[end..].trim_start();
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &[u8] = b"# <a>\nDefine N a.test\n<IfModule mod_x.c>\n  <VirtualHost *:80 [::]:80>\n    \
        servername \"a \\\"b\"  c\r\n    ServerAlias b.test \\\n       c.test\n  </VirtualHost>\n</IfModule>\n";

    #[test]
    fn places_of_words() {
        let all = read(GOOD).unwrap();
        assert_eq!((&*all[0].name, all[0].word(1)), ("define", "a.test"));
        let host = &all[1].block.as_ref().unwrap().inner[0];
        assert_eq!(host.words, ["*:80", "[::]:80"]);
        assert!(GOOD[host.from..host.to].ends_with(b"  </VirtualHost>"));
        let block = host.block.as_ref().unwrap();
        assert_eq!(block.inner[0].words, ["a \"b", "c"]);
        assert_eq!(block.inner[1].words, ["b.test", "c.test"]);
        assert!(GOOD[block.from..].starts_with(b"    servername"));
        assert!(GOOD[block.to..].starts_with(b"  </VirtualHost>"));
    }
    #[test]
    fn what_is_wrong() {
        for text in ["<a>\n", "</a>\n", "<a>\n</b>", "<a\n", "<>\n"] {
            assert!(read(text.as_bytes()).is_err(), "{text:?}");
        }
        assert!(read("<a>\n".repeat(100_000).as_bytes()).is_err());
    }
    #[test]
    fn damaged() {
        bu_damage::run("apache", 20_000, 1 << 20, &[GOOD.to_vec()], |text| {
            let _ = read(text);
        });
    }
}
