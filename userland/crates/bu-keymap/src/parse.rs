//! The text of keymaps(5).
use crate::{
    files,
    symbols::{symbols, Encoding, FUNCTION},
    Keymap, MODIFIERS,
};
use bu_sys::console::{ACCENTS_MAX, STRING_MAX};
use std::path::{Path, PathBuf};

/// How deep a file may include others, which stops one that includes itself.
const DEPTH: usize = 20;
/// How many files a keymap may include, since a few that include one another
/// several times over would never end.
const INCLUDES: usize = 256;

/// What is wrong with a text, and the line it is on.
#[derive(Debug, PartialEq, Eq)]
pub struct Fault {
    pub file: Option<PathBuf>,
    pub line: usize,
    pub message: Vec<u8>,
}

/// The text of a keymap that is built in, by its name, for a keyboard in
/// Unicode mode or not.
pub type Builtin = fn(&[u8], bool) -> Option<Vec<u8>>;

type Result<T> = std::result::Result<T, Fault>;

/// Reads texts into one keymap.
pub struct Reader<'a> {
    pub keymap: Keymap,
    encoding: Encoding,
    alt_is_meta: bool,
    includes: usize,
    /// Told of each file that a text includes.
    pub opened: &'a dyn Fn(&Path),
    /// Asked before an include file is looked for.
    pub builtin: Builtin,
}

fn quoted(before: &str, word: &[u8], after: &str) -> Vec<u8> {
    [before.as_bytes(), word, after.as_bytes()].concat()
}

/// One text, and how far it has been read.
struct Cursor<'a> {
    text: &'a [u8],
    at: usize,
    file: Option<&'a Path>,
}

impl<'a> Cursor<'a> {
    fn fault<T>(&self, message: impl Into<Vec<u8>>) -> Result<T> {
        let before = &self.text[..self.at];
        Err(Fault {
            file: self.file.map(Path::to_owned),
            line: 1 + before.iter().filter(|b| **b == b'\n').count(),
            message: message.into(),
        })
    }

    /// The next byte that is not a blank, a comment, or a joined line's end.
    fn peek(&mut self) -> Option<u8> {
        loop {
            let rest = &self.text[self.at..];
            match rest {
                [b' ' | b'\t', ..] => self.at += 1,
                [b'\r', b'\n', ..] => self.at += 1,
                [b'\\', b'\n', ..] => self.at += 2,
                [b'\\', b'\r', b'\n', ..] => self.at += 3,
                [b'!' | b'#', ..] => {
                    self.at += rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
                }
                _ => return rest.first().copied(),
            }
        }
    }

    fn take(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    fn need(&mut self, byte: u8, what: &str) -> Result<()> {
        if self.take(byte) {
            return Ok(());
        }
        self.unexpected(what)
    }

    /// Say what stands where something else belongs.
    fn unexpected<T>(&mut self, wanted: &str) -> Result<T> {
        let word = match self.peek() {
            None | Some(b'\n') => b"the end of the line".to_vec(),
            Some(_) => {
                let rest = &self.text[self.at..];
                let end = rest.iter().position(|b| b.is_ascii_whitespace());
                quoted("'", &rest[..end.unwrap_or(rest.len())], "'")
            }
        };
        self.fault(quoted(&format!("expected {wanted}, not "), &word, ""))
    }

    fn while_(&mut self, test: impl Fn(u8) -> bool) -> &'a [u8] {
        let rest = &self.text[self.at..];
        let end = rest.iter().position(|b| !test(*b)).unwrap_or(rest.len());
        self.at += end;
        &rest[..end]
    }

    /// The end of a line, or of the text.
    fn end(&mut self) -> Result<()> {
        match self.peek() {
            None => Ok(()),
            Some(b'\n') => {
                self.at += 1;
                Ok(())
            }
            Some(_) => self.unexpected("the end of the line"),
        }
    }

    /// A keyword, in lowercase. Its letters may be of either case.
    fn keyword(&mut self) -> Vec<u8> {
        self.peek();
        let start = self.at;
        let word = self
            .while_(|b| b.is_ascii_alphabetic() || b == b'_')
            .to_ascii_lowercase();
        if word.is_empty() {
            self.at = start;
        }
        word
    }

    fn need_keyword(&mut self, wanted: &str) -> Result<()> {
        let start = self.at;
        if self.keyword() == wanted.as_bytes() {
            return Ok(());
        }
        self.at = start;
        self.unexpected(&format!("'{wanted}'"))
    }

    /// A number in decimal, octal, or hexadecimal, or None if there is none.
    fn number(&mut self) -> Result<Option<u32>> {
        if !self.peek().is_some_and(|b| b.is_ascii_digit()) {
            return Ok(None);
        }
        let start = self.at;
        let word = self.while_(|b| b.is_ascii_alphanumeric());
        let text = String::from_utf8_lossy(word);
        let n = match word {
            [b'0', b'x' | b'X', ..] => u32::from_str_radix(&text[2..], 16),
            [b'0', _, ..] => u32::from_str_radix(&text[1..], 8),
            _ => text.parse(),
        };
        match n {
            Ok(n) => Ok(Some(n)),
            Err(_) => {
                self.at = start;
                self.unexpected("a number")
            }
        }
    }

    fn need_number(&mut self) -> Result<u32> {
        match self.number()? {
            Some(n) => Ok(n),
            None => self.unexpected("a number"),
        }
    }

    /// `U+` and four hexadecimal digits.
    fn unicode(&mut self) -> Option<u32> {
        self.peek();
        let word = self.text[self.at..].strip_prefix(b"U+")?;
        let end = word.iter().position(|b| !b.is_ascii_alphanumeric());
        let digits = std::str::from_utf8(&word[..end.unwrap_or(word.len())]).ok()?;
        let n = (digits.len() == 4).then(|| u32::from_str_radix(digits, 16).ok());
        self.at += n.flatten().map_or(0, |_| 6);
        n.flatten()
    }

    /// A character between single quotes, as the byte that the text holds.
    fn character(&mut self) -> Result<Option<u8>> {
        if !self.take(b'\'') {
            return Ok(None);
        }
        let rest = &self.text[self.at..];
        let (byte, length) = match rest {
            [b'\\', d, ..] if (b'0'..=b'7').contains(d) => {
                let (byte, length) = octal(&rest[1..]);
                (byte, 1 + length)
            }
            [b'\\', b, ..] => (*b, 2),
            [b, ..] => (*b, 1),
            [] => (0, 0),
        };
        if rest.get(length) != Some(&b'\'') || byte == b'\n' {
            return self.fault("expected one character between quotes");
        }
        self.at += length + 1;
        Ok(Some(byte))
    }

    /// A string between double quotes.
    fn string(&mut self) -> Result<Option<Vec<u8>>> {
        if !self.take(b'"') {
            return Ok(None);
        }
        let mut out = Vec::new();
        loop {
            let rest = &self.text[self.at..];
            let length = match rest {
                [] => return self.fault("a string has no closing quote"),
                [b'"', ..] => {
                    self.at += 1;
                    return Ok(Some(out));
                }
                [b'\\', d, ..] if (b'0'..=b'7').contains(d) => {
                    let (byte, length) = octal(&rest[1..]);
                    out.push(byte);
                    1 + length
                }
                [b'\\', b, ..] => {
                    out.push(if *b == b'n' { b'\n' } else { *b });
                    2
                }
                [b, ..] => {
                    out.push(*b);
                    1
                }
            };
            self.at += length;
        }
    }

    fn need_string(&mut self) -> Result<Vec<u8>> {
        match self.string()? {
            Some(text) => Ok(text),
            None => self.unexpected("a string between double quotes"),
        }
    }
}

/// Up to three octal digits, and how many there are.
fn octal(text: &[u8]) -> (u8, usize) {
    let digits = text
        .iter()
        .take(3)
        .take_while(|b| (b'0'..=b'7').contains(b));
    digits.fold((0, 0), |(n, length), b| {
        (n.wrapping_mul(8).wrapping_add(b - b'0'), length + 1)
    })
}

impl<'a> Reader<'a> {
    pub fn new(unicode: bool, opened: &'a dyn Fn(&Path)) -> Self {
        Self {
            keymap: Keymap::default(),
            encoding: Encoding::new(unicode),
            alt_is_meta: false,
            includes: 0,
            opened,
            builtin: |_, _| None,
        }
    }

    /// The keymap that the texts add up to.
    pub fn finish(mut self) -> Keymap {
        self.keymap.complete(self.alt_is_meta);
        self.keymap
    }

    /// Read one text, which came from `file`, if it came from one.
    pub fn read(&mut self, text: &[u8], file: Option<&Path>) -> Result<()> {
        self.text(text, file, 0)
    }

    fn text(&mut self, text: &[u8], file: Option<&Path>, depth: usize) -> Result<()> {
        let mut c = Cursor { text, at: 0, file };
        while let Some(byte) = c.peek() {
            if byte == b'\n' {
                c.at += 1;
                continue;
            }
            self.line(&mut c, depth)?;
        }
        Ok(())
    }

    fn line(&mut self, c: &mut Cursor<'_>, depth: usize) -> Result<()> {
        let start = c.at;
        match &c.keyword()[..] {
            b"charset" => {
                let name = c.need_string()?;
                if !self.encoding.set_charset(&name) {
                    return c.fault(quoted("unknown character set '", &name, "'"));
                }
                c.end()
            }
            b"keymaps" => self.list(c),
            b"alt_is_meta" => {
                self.alt_is_meta = true;
                c.end()
            }
            b"include" => {
                let name = c.need_string()?;
                if depth == DEPTH {
                    return c.fault("the include files are nested too deep");
                }
                self.includes += 1;
                if self.includes > INCLUDES {
                    return c.fault(format!("the keymap includes over {INCLUDES} files"));
                }
                if let Some(text) = (self.builtin)(&name, self.encoding.unicode) {
                    self.text(&text, None, depth + 1)?;
                    return c.end();
                }
                let Some(path) = files::include(&name, c.file) else {
                    return c.fault(quoted("cannot find the include file '", &name, "'"));
                };
                (self.opened)(&path);
                let text = files::read_found(&path).or_else(|e| {
                    c.fault(quoted(
                        "cannot read the include file '",
                        &name,
                        &format!("': {e}"),
                    ))
                })?;
                self.text(&text, Some(&path), depth + 1)?;
                c.end()
            }
            b"strings" => {
                c.need_keyword("as")?;
                c.need_keyword("usual")?;
                c.end()?;
                for (function, text) in usual_strings() {
                    self.keymap.strings.insert(function, text);
                }
                Ok(())
            }
            b"string" => self.string(c),
            b"compose" => self.compose(c),
            b"keycode" => self.keycode(c, None),
            _ => {
                c.at = start;
                self.modified(c)
            }
        }
    }

    /// `keymaps 0-2,4`: the maps there are.
    fn list(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        loop {
            let first = c.need_number()?;
            let last = if c.take(b'-') {
                c.need_number()?
            } else {
                first
            };
            // Without its maps, a list would take away the ones it was to keep.
            if last < first {
                return c.fault(format!("the range {first}-{last} runs backward"));
            }
            let known = first.min(256)..last.saturating_add(1).min(256);
            self.keymap.maps.extend(known.map(|map| map as u8));
            if !c.take(b',') {
                break;
            }
        }
        self.keymap.listed = true;
        c.end()
    }

    /// `shift alt keycode N = SYMBOL`: one map's action.
    fn modified(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        let mut map = 0;
        let mut any = false;
        loop {
            let start = c.at;
            let word = c.keyword();
            if word == b"keycode" && any {
                return self.keycode(c, Some(map));
            }
            if word == b"plain" && !any {
                c.need_keyword("keycode")?;
                return self.keycode(c, Some(0));
            }
            let Some((_, weight)) = MODIFIERS.iter().find(|m| m.0.as_bytes() == word) else {
                c.at = start;
                return c.unexpected(if any { "'keycode'" } else { "a keymap line" });
            };
            map |= weight;
            any = true;
        }
    }

    fn keycode(&mut self, c: &mut Cursor<'_>, map: Option<u16>) -> Result<()> {
        let key = c.need_number()?;
        c.need(b'=', "'='")?;
        let start = c.at;
        let mut codes = Vec::new();
        while let Some(code) = self.action(c)? {
            codes.push(code);
        }
        let key = u8::try_from(key).ok();
        let keymap = &mut self.keymap;
        if let Some(map) = map {
            let [code] = codes[..] else {
                c.at = start;
                return c.fault("a line with modifiers has one symbol");
            };
            // The kernel has no map for Caps Lock with Shift.
            let Ok(map) = u8::try_from(map) else {
                return c.end();
            };
            if keymap.listed && !keymap.maps.contains(&map) {
                c.at = start;
                return c.fault(format!("the keymaps line does not list map {map}"));
            }
            keymap.maps.insert(map);
            if let Some(key) = key {
                keymap.set(map, key, code, self.alt_is_meta);
            }
            return c.end();
        }
        let maps: Vec<u8> = if keymap.listed {
            keymap.maps.iter().copied().collect()
        } else {
            (0..=255).take(codes.len()).collect()
        };
        if codes.len() > maps.len() {
            c.at = start;
            return c.fault(format!(
                "the line has {} symbols for {} maps",
                codes.len(),
                maps.len()
            ));
        }
        if !keymap.listed {
            keymap.maps.extend(&maps);
        }
        let Some(key) = key else {
            return c.end();
        };
        match codes[..] {
            [code] => keymap.set_single(key, code, self.alt_is_meta),
            _ => {
                let codes: Vec<_> = maps.into_iter().zip(codes).collect();
                keymap.set_columns(key, &codes, self.alt_is_meta);
            }
        }
        c.end()
    }

    /// One symbol or number, or None at the end of the line.
    fn action(&self, c: &mut Cursor<'_>) -> Result<Option<u16>> {
        let letter = c.take(b'+');
        let start = c.at;
        let code = if let Some(character) = c.unicode() {
            match self.encoding.typing(character) {
                // Caps Lock acts on Latin-1's characters alone.
                Some(code) if character > 0xff => return Ok(Some(code)),
                Some(code) => code,
                None => {
                    c.at = start;
                    return c.unexpected("a character that this console has");
                }
            }
        } else if let Some(n) = c.number()? {
            match self.encoding.number(n) {
                // In Unicode mode a byte over 0x7f stands for its character,
                // and `+` changes nothing.
                Some(code) if self.encoding.reads_bytes() && n > 0x7f => return Ok(Some(code)),
                Some(code) => code,
                None => {
                    c.at = start;
                    return c.unexpected("an action that this console has");
                }
            }
        } else {
            let word = c.while_(|b| b.is_ascii_alphanumeric() || b == b'_');
            if word.is_empty() {
                if letter {
                    return c.unexpected("a symbol");
                }
                return Ok(None);
            }
            match self.encoding.action(word) {
                Some(code) => code,
                None => {
                    c.at -= word.len();
                    return c.fault(quoted("unknown symbol '", word, "'"));
                }
            }
        };
        Ok(Some(if letter {
            self.encoding.letter(code)
        } else {
            code
        }))
    }

    fn string(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        c.peek();
        let word = c.while_(|b| b.is_ascii_alphanumeric() || b == b'_');
        let code = self.encoding.action(word);
        let Some(function) = code.filter(|code| code & 0xff00 == FUNCTION) else {
            c.at -= word.len();
            return c.fault(quoted("'", word, "' is not a function key symbol"));
        };
        c.need(b'=', "'='")?;
        let mut text = c.need_string()?;
        // The kernel's strings end at a NUL.
        text.truncate(text.iter().position(|b| *b == 0).unwrap_or(text.len()));
        if text.len() > STRING_MAX {
            return c.fault("a string is over 511 bytes");
        }
        self.keymap.strings.insert(function as u8, text);
        c.end()
    }

    fn compose(&mut self, c: &mut Cursor<'_>) -> Result<()> {
        let start = c.at;
        if c.keyword() == b"as" {
            c.need_keyword("usual")?;
            if c.peek().is_some_and(|b| b != b'\n') {
                c.need_keyword("for")?;
                let set = c.need_string()?;
                if set != b"iso-8859-1" {
                    return c.fault(quoted("no usual compose lines for '", &set, "'"));
                }
            }
            self.composed(c, &symbols().compose)?;
            return c.end();
        }
        c.at = start;
        let accent = self.typed(c)?;
        let base = self.typed(c)?;
        c.need_keyword("to")?;
        c.peek();
        let at = c.at;
        let result = match self.quoted_or_unicode(c)? {
            Some(character) => Some(character),
            None => match self.action(c)? {
                Some(code) => self.encoding.typed(code),
                None => return c.unexpected("a character"),
            },
        };
        let Some(result) = result else {
            c.at = at;
            return c.unexpected("a character");
        };
        self.composed(c, &[[accent, base, result]])?;
        c.end()
    }

    /// Add to the compose table, up to what a console holds.
    fn composed(&mut self, c: &Cursor<'_>, lines: &[[u32; 3]]) -> Result<()> {
        let table = self.keymap.compose.get_or_insert_with(Vec::new);
        table.extend(lines);
        if table.len() > ACCENTS_MAX {
            return c.fault(format!(
                "the keymap has more than the {ACCENTS_MAX} compose lines that a console holds"
            ));
        }
        Ok(())
    }

    fn typed(&self, c: &mut Cursor<'_>) -> Result<u32> {
        match self.quoted_or_unicode(c)? {
            Some(character) => Ok(character),
            None => c.unexpected("a character between quotes or U+ and four digits"),
        }
    }

    /// `'x'` or `U+XXXX`, as this console's compose table holds it.
    fn quoted_or_unicode(&self, c: &mut Cursor<'_>) -> Result<Option<u32>> {
        if let Some(byte) = c.character()? {
            let code = self.encoding.number(byte.into());
            return Ok(code.and_then(|code| self.encoding.typed(code)));
        }
        let start = c.at;
        let Some(character) = c.unicode() else {
            return Ok(None);
        };
        let code = self.encoding.typing(character);
        match code.and_then(|code| self.encoding.typed(code)) {
            Some(character) => Ok(Some(character)),
            None => {
                c.at = start;
                c.unexpected("a character that this console has")
            }
        }
    }
}

/// `strings as usual`: what a VT100 and the Linux console send for the keys.
fn usual_strings() -> impl Iterator<Item = (u8, Vec<u8>)> {
    let numbers = [
        17, 18, 19, 20, 21, 23, 24, 25, 26, 28, 29, 31, 32, 33, 34, 1, 2, 3, 4, 5, 6,
    ];
    let first = (b'A'..=b'E').map(|letter| vec![0x1b, b'[', b'[', letter]);
    let rest = numbers.map(|n| format!("\x1b[{n}~").into_bytes());
    (0..).zip(first.chain(rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(unicode: bool, text: &str) -> Result<Keymap> {
        let mut reader = Reader::new(unicode, &|_| {});
        reader.read(text.as_bytes(), None)?;
        Ok(reader.finish())
    }

    fn row(keymap: &Keymap, key: u8) -> Vec<(u8, u16)> {
        let entries = keymap.keys.iter().filter(|((_, k), _)| *k == key);
        entries.map(|(&(map, _), &code)| (map, code)).collect()
    }

    // The rows are the ones that kbd 2.7.1's `loadkeys -b` gives for each text.
    #[test]
    fn one_symbol_fills_every_map() {
        let k = read(
            true,
            "keymaps 0-1,4,8-9,12\nkeycode 30 = a\nkeycode 2 = one\n",
        )
        .unwrap();
        let letter = [
            (0, 0x0b61),
            (1, 0x0b41),
            (4, 1),
            (8, 0x0861),
            (9, 0x0841),
            (12, 0x0801),
        ];
        assert_eq!(row(&k, 30), letter);
        assert!(row(&k, 2).iter().all(|(_, code)| *code == 0x31));
    }

    #[test]
    fn more_symbols_are_taken_as_they_are() {
        let text = "keymaps 0-2,8\nalt_is_meta\nkeycode 30 = a +A\n\
                    keycode 31 = eacute Escape\nalt keycode 32 = b\n";
        let k = read(true, text).unwrap();
        assert_eq!(
            row(&k, 30),
            [(0, 0x61), (1, 0x0b41), (2, 0x200), (8, 0x0861)]
        );
        assert_eq!(
            row(&k, 31),
            [(0, 0xf0e9), (1, 0x1b), (2, 0x200), (8, 0x200)]
        );
        assert_eq!(row(&k, 32), [(8, 0x62)]);
    }

    #[test]
    fn what_an_earlier_line_leaves() {
        let text = "keymaps 0-1,8-9\nalt_is_meta\nkeycode 2 = one exclam\n\
                    keycode 2 = two at\nkeycode 30 = a\nkeycode 30 = b B\n";
        let k = read(true, text).unwrap();
        assert_eq!(row(&k, 2), [(0, 0x32), (1, 0x40), (8, 0x0831), (9, 0x0821)]);
        assert_eq!(
            row(&k, 30),
            [(0, 0x0b62), (1, 0x42), (8, 0x0861), (9, 0x0842)]
        );
    }

    #[test]
    fn a_map_that_comes_later_has_no_meta_form() {
        let text = "alt_is_meta\nkeycode 2 = one\nalt keycode 3 = a\nkeycode 30 = a\n";
        let k = read(true, text).unwrap();
        assert_eq!(row(&k, 2), [(0, 0x31), (8, 0x31)]);
        assert_eq!(row(&k, 30), [(0, 0x0b61), (8, 0x0861)]);
    }

    #[test]
    fn a_wrong_line_is_named() {
        let wrong = |text: &str| {
            let fault = read(true, text).err().unwrap();
            (fault.line, String::from_utf8(fault.message).unwrap())
        };
        let text = "keymaps 0-1\n\n  keycode 30 = a \\\n nosuch\n";
        assert_eq!(wrong(text), (4, "unknown symbol 'nosuch'".into()));
        assert_eq!(
            wrong("keymaps 0\nshift keycode 30 = a\n"),
            (2, "the keymaps line does not list map 1".into())
        );
        assert_eq!(
            wrong("keymaps 0,4-1"),
            (1, "the range 4-1 runs backward".into())
        );
        assert_eq!(wrong(&"compose as usual\n".repeat(4)).0, 4);
        assert_eq!(
            wrong("keycode = a"),
            (1, "expected a number, not '='".into())
        );
        assert_eq!(wrong("string a = \"x\"").0, 1);
        assert_eq!(wrong("compose 'ab' 'c' to 'd'").0, 1);
        assert_eq!(wrong("string F1 = \"x\n\n").0, 3);
    }

    #[test]
    fn strings_and_compose_lines() {
        let text = "strings as usual\nstring F1 = \"\\033a\\n\\\"\"\n\
                    compose '\\'' 'e' to eacute\ncompose U+0061 '\\\\' to 0xe9\n";
        let k = read(true, text).unwrap();
        assert_eq!(k.strings[&0], b"\x1ba\n\"");
        assert_eq!(k.strings[&19], b"\x1b[34~");
        assert_eq!(k.strings[&25], b"\x1b[6~");
        let compose = [[0x27, 0x65, 0xe9], [0x61, 0x5c, 0xe9]];
        assert_eq!(k.compose.unwrap(), compose);
        assert_eq!(
            read(true, "compose as usual")
                .unwrap()
                .compose
                .unwrap()
                .len(),
            68
        );
    }
}
