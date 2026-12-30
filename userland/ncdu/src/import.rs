//! Reads an export, one item after the other, so that a file of any length takes no memory of its
//! own. The format is on <https://dev.yorhel.nl/ncdu/jsonfmt>, and JSON itself is RFC 8259.
use crate::{
    item::{
        Extended, Item, Sink, DIRECTORY, ERROR, EXCLUDED, KERNEL_SYSTEM, OTHER_SYSTEM, SPECIAL,
    },
    watch::{Stop, Watch},
};
use std::io::Read;

const ROOM: usize = 1 << 16;

struct Reader<R: Read> {
    input: R,
    room: Vec<u8>,
    at: usize,
    end: usize,
    line: u64,
    byte: u64,
}

impl<R: Read> Reader<R> {
    fn fail<T>(&self, what: &str) -> Result<T, Stop> {
        let (line, byte) = (self.line, self.byte);
        Err(Stop::Said(format!("Line {line} byte {byte}: {what}.")))
    }
    /// The next byte, which stays. At the end of the file there is none.
    fn peek(&mut self) -> Result<Option<u8>, Stop> {
        while self.at == self.end {
            self.end = match self.input.read(&mut self.room) {
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return self.fail(&format!("Read error: {}", bu_diag::file_error(&e))),
                Ok(0) => return Ok(None),
                Ok(n) => n,
            };
            self.at = 0;
        }
        Ok(Some(self.room[self.at]))
    }
    fn skip(&mut self) {
        self.at += 1;
        self.byte += 1;
    }
    fn next(&mut self) -> Result<u8, Stop> {
        let Some(byte) = self.peek()? else {
            return self.fail("Unexpected EOF");
        };
        self.skip();
        Ok(byte)
    }
    fn blanks(&mut self) -> Result<Option<u8>, Stop> {
        loop {
            match self.peek()? {
                Some(b' ' | b'\t' | b'\r') => self.skip(),
                Some(b'\n') => {
                    self.skip();
                    self.line += 1;
                    self.byte = 0;
                }
                other => return Ok(other),
            }
        }
    }
    /// Blanks, and then this byte.
    fn expect(&mut self, byte: u8, what: &str) -> Result<(), Stop> {
        match self.blanks()? {
            Some(b) if b == byte => {
                self.skip();
                Ok(())
            }
            _ => self.fail(what),
        }
    }
    /// After a value: true if there is another one, and false at the end.
    fn more(&mut self, end: u8, what: &str) -> Result<bool, Stop> {
        let byte = self.blanks()?;
        if byte != Some(b',') && byte != Some(end) {
            return self.fail(what);
        }
        self.skip();
        Ok(byte == Some(b','))
    }

    fn hex(&mut self) -> Result<u32, Stop> {
        let mut value = 0;
        for _ in 0..4 {
            let Some(digit) = self.peek()?.and_then(|b| char::from(b).to_digit(16)) else {
                return self.fail("Invalid escape sequence");
            };
            self.skip();
            value = value * 16 + digit;
        }
        Ok(value)
    }
    /// The rest of `\u`. Two halves of a surrogate pair are one character.
    fn unicode(&mut self) -> Result<char, Stop> {
        let mut value = self.hex()?;
        if (0xd800..0xdc00).contains(&value) {
            let marked = self.next()? == b'\\' && self.next()? == b'u';
            let low = if marked { self.hex()? } else { 0 };
            if !(0xdc00..0xe000).contains(&low) {
                return self.fail("Invalid surrogate pair");
            }
            value = 0x10000 + ((value - 0xd800) << 10) + (low - 0xdc00);
        }
        match char::from_u32(value) {
            Some(c) => Ok(c),
            None => self.fail("Invalid surrogate pair"),
        }
    }
    /// A string. What comes after a NUL in it does not count, because no name can have one.
    fn string(&mut self, text: &mut Vec<u8>) -> Result<(), Stop> {
        text.clear();
        self.expect(b'"', "Expected string")?;
        loop {
            // Most strings have nothing to unpack.
            let there = &self.room[self.at..self.end];
            let plain = |b: &&u8| !matches!(b, 0..=31 | b'"' | b'\\' | 127);
            let run = there.iter().take_while(plain).count();
            text.extend_from_slice(&there[..run]);
            self.at += run;
            self.byte += run as u64;
            match self.peek()? {
                None => return self.fail("Unexpected EOF"),
                Some(b'"') => {
                    self.skip();
                    break;
                }
                Some(0..=31 | 127) => return self.fail("Invalid character"),
                Some(b'\\') => {
                    self.skip();
                    let c = match self.peek()? {
                        Some(b'n') => '\n',
                        Some(b'r') => '\r',
                        Some(b't') => '\t',
                        Some(b'b') => '\x08',
                        Some(b'f') => '\x0c',
                        Some(b @ (b'"' | b'\\' | b'/')) => b.into(),
                        Some(b'u') => {
                            self.skip();
                            let c = self.unicode()?;
                            text.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                            continue;
                        }
                        _ => return self.fail("Invalid escape sequence"),
                    };
                    self.skip();
                    text.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
                Some(_) => {}
            }
        }
        if let Some(end) = text.iter().position(|&b| b == 0) {
            text.truncate(end);
        }
        Ok(())
    }

    fn number(&mut self, most: u64) -> Result<u64, Stop> {
        self.blanks()?;
        let mut value: Option<u64> = None;
        while let Some(digit @ b'0'..=b'9') = self.peek()? {
            let digit = u64::from(digit - b'0');
            // JSON has no zeros in front.
            if value == Some(0) {
                break;
            }
            self.skip();
            let next = value
                .unwrap_or(0)
                .checked_mul(10)
                .and_then(|v| v.checked_add(digit));
            match next.filter(|&v| v <= most) {
                Some(next) => value = Some(next),
                None => return self.fail("Integer out of range"),
            }
        }
        match value {
            Some(value) => Ok(value),
            None => self.fail("Invalid (positive) integer"),
        }
    }
    /// Seconds since 1970, which can lie before it, without the fraction that newer files have.
    fn time(&mut self) -> Result<i64, Stop> {
        let before = self.blanks()? == Some(b'-');
        if before {
            self.skip();
        }
        let seconds = self.number(i64::MAX as u64)? as i64;
        if self.peek()? == Some(b'.') {
            self.skip();
            while let Some(b'0'..=b'9') = self.peek()? {
                self.skip();
            }
        }
        Ok(if before { -seconds } else { seconds })
    }
    fn word(&mut self, word: &str) -> Result<(), Stop> {
        for byte in word.bytes() {
            if self.peek()? != Some(byte) {
                return self.fail("Invalid value");
            }
            self.skip();
        }
        Ok(())
    }
    fn truth(&mut self) -> Result<bool, Stop> {
        let is = self.blanks()? == Some(b't');
        self.word(if is { "true" } else { "false" })?;
        Ok(is)
    }
    /// A value that nobody asked for, of any kind and depth.
    fn pass(&mut self, text: &mut Vec<u8>) -> Result<(), Stop> {
        // Whether each array or object that is open is an object.
        let mut open: Vec<bool> = Vec::new();
        loop {
            match self.blanks()? {
                Some(b'"') => self.string(text)?,
                Some(b'-' | b'0'..=b'9') => {
                    while let Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') = self.peek()? {
                        self.skip();
                    }
                }
                Some(b't' | b'f') => drop(self.truth()?),
                Some(b'n') => self.word("null")?,
                Some(byte @ (b'[' | b'{')) => {
                    self.skip();
                    let object = byte == b'{';
                    if self.blanks()? == Some(byte + 2) {
                        self.skip();
                    } else {
                        open.push(object);
                        if object {
                            self.key(text)?;
                        }
                        continue;
                    }
                }
                None => return self.fail("Unexpected EOF"),
                _ => return self.fail("Invalid value"),
            }
            loop {
                let Some(&object) = open.last() else {
                    return Ok(());
                };
                let (end, what) = match object {
                    true => (b'}', "Expected ',' or '}'"),
                    false => (b']', "Expected ',' or ']'"),
                };
                if self.more(end, what)? {
                    if object {
                        self.key(text)?;
                    }
                    break;
                }
                open.pop();
            }
        }
    }
    fn key(&mut self, text: &mut Vec<u8>) -> Result<(), Stop> {
        self.string(text)?;
        self.expect(b':', "Expected ':'")
    }
}

/// The strings of an item, which the next one uses again.
#[derive(Default)]
struct Texts {
    name: Vec<u8>,
    key: Vec<u8>,
    other: Vec<u8>,
}

fn object<'a, R: Read>(
    reader: &mut Reader<R>,
    texts: &'a mut Texts,
    folder: bool,
    device: u64,
) -> Result<Item<'a>, Stop> {
    let Texts { name, key, other } = texts;
    name.clear();
    reader.expect(b'{', "Expected JSON object")?;
    let mut item = Item {
        device,
        flags: if folder { DIRECTORY } else { 0 },
        ..Item::default()
    };
    loop {
        reader.key(key)?;
        let size = i64::MAX as u64;
        let id = u64::from(u32::MAX);
        let more = &mut item.extended;
        match &key[..] {
            b"name" => reader.string(name)?,
            b"asize" => item.size = reader.number(size)?,
            b"dsize" => item.disk = reader.number(size)?,
            b"dev" => item.device = reader.number(u64::MAX)?,
            b"ino" => item.inode = reader.number(u64::MAX)?,
            b"nlink" => item.links = reader.number(u64::MAX)?,
            b"hlnkc" => item.known_link = reader.truth()?,
            b"uid" => more.get_or_insert_with(Extended::default).uid = reader.number(id)? as u32,
            b"gid" => more.get_or_insert_with(Extended::default).gid = reader.number(id)? as u32,
            b"mode" => {
                more.get_or_insert_with(Extended::default).mode = reader.number(0xffff)? as u32
            }
            b"mtime" => more.get_or_insert_with(Extended::default).mtime = reader.time()?,
            b"read_error" => item.flags |= if reader.truth()? { ERROR } else { 0 },
            b"notreg" => item.flags |= if reader.truth()? { SPECIAL } else { 0 },
            b"excluded" => {
                reader.string(other)?;
                item.flags |= match &other[..] {
                    b"otherfs" | b"othfs" => OTHER_SYSTEM,
                    b"kernfs" => KERNEL_SYSTEM,
                    // Whatever else kept it out.
                    _ => EXCLUDED,
                };
            }
            _ => reader.pass(other)?,
        }
        if !reader.more(b'}', "Expected ',' or '}'")? {
            break;
        }
    }
    if name.is_empty() {
        return reader.fail("No name field present in item information object");
    }
    item.name = name;
    Ok(item)
}

/// Read a whole file into the sink.
pub fn import(input: impl Read, sink: &mut dyn Sink, watch: &mut dyn Watch) -> Result<(), Stop> {
    let mut reader = Reader {
        input,
        room: vec![0; ROOM],
        at: 0,
        end: 0,
        line: 1,
        byte: 0,
    };
    let mut texts = Texts::default();
    reader.expect(b'[', "Expected JSON array")?;
    if reader.number(10_000)? != 1 {
        return reader.fail("Incompatible major format version");
    }
    reader.expect(b',', "Expected ','")?;
    // A higher minor version only adds what an older program can pass over.
    reader.number(10_000)?;
    reader.expect(b',', "Expected ','")?;
    if reader.blanks()? != Some(b'{') {
        return reader.fail("Expected JSON object");
    }
    reader.pass(&mut texts.other)?;
    reader.expect(b',', "Expected ','")?;
    // The folders that are open, by their devices, and how long the path of each is.
    let mut open: Vec<(u64, usize)> = Vec::new();
    let mut path = Vec::new();
    loop {
        let folder = reader.blanks()? == Some(b'[');
        if folder {
            reader.skip();
        } else if open.is_empty() {
            return reader.fail("Top-level item must be a directory");
        }
        let device = open.last().map_or(0, |o| o.0);
        let item = object(&mut reader, &mut texts, folder, device)?;
        let len = path.len();
        if !path.is_empty() && !path.ends_with(b"/") {
            path.push(b'/');
        }
        path.extend_from_slice(item.name);
        watch.found(&path, item.disk)?;
        sink.item(&item).map_err(Stop::Output)?;
        match folder {
            true => open.push((item.device, len)),
            false => path.truncate(len),
        }
        // An object that has ended, or a folder with nothing in it, can end other ones.
        while let Some(&(_, len)) = open.last() {
            if reader.more(b']', "Expected ',' or ']'")? {
                break;
            }
            sink.leave().map_err(Stop::Output)?;
            path.truncate(len);
            open.pop();
        }
        if open.is_empty() {
            break;
        }
    }
    // Newer versions can have more here.
    while reader.more(b']', "Expected ',' or ']'")? {
        reader.pass(&mut texts.other)?;
    }
    match reader.blanks()? {
        Some(_) => reader.fail("Trailing garbage"),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{export::Exporter, watch::Quiet};

    /// What an export of the import has, and how it ended.
    fn again(text: &[u8]) -> (String, Result<(), String>) {
        let mut out = Vec::new();
        let mut exporter = Exporter::new(&mut out, 7, true);
        let result = import(text, &mut exporter, &mut Quiet).map_err(|stop| match stop {
            Stop::Said(text) => text,
            _ => "stopped".into(),
        });
        match result {
            Ok(()) => exporter.finish().unwrap(),
            Err(_) => exporter.stop().unwrap(),
        }
        (String::from_utf8_lossy(&out).into_owned(), result)
    }

    #[test]
    fn an_export_comes_back_as_it_was() {
        let head = r#"[1,2,{"progname":"ncdu","progver":"1.22","timestamp":7}"#;
        let body = r#",
[{"name":"/top","asize":4096,"dsize":512,"dev":5,"uid":1,"gid":2,"mode":16877,"mtime":-3},
{"name":"tab\t nl\n q\" b\\ x\u0001 é","dsize":7,"ino":9,"hlnkc":true,"nlink":3},
[{"name":"in","dev":6},
{"name":"same"}],
[{"name":"none","dev":0,"excluded":"kernfs"}],
{"name":"last","read_error":true,"notreg":true}]]"#;
        let text = format!("{head}{body}");
        assert_eq!(again(text.as_bytes()), (text.clone(), Ok(())));
        // Fields that nobody knows, blanks, and more after the folder.
        let odd = br#" [ 1 , 99, {"a":[{},[],{"b":[1,-2.5e+7,null]}]} ,
            [ {"new" : [true,{"x":"\u00e9\ud83d\ude00"}] , "name":"/a", "mtime":5.75} ], [3], "x" ]
        "#;
        let (out, result) = again(odd);
        assert_eq!(result, Ok(()));
        assert!(out.ends_with(",\n[{\"name\":\"/a\",\"uid\":0,\"gid\":0,\"mode\":0,\"mtime\":5}]]"));
    }

    #[test]
    fn mistakes_have_a_place() {
        for (text, says) in [
            ("", "Line 1 byte 0: Expected JSON array."),
            (
                "[2,0,{},[]]",
                "Line 1 byte 2: Incompatible major format version.",
            ),
            (
                "[1,2,{},{\"name\":\"/a\"}]",
                "Line 1 byte 8: Top-level item must be a directory.",
            ),
            (
                "[1,2,{},\n[{\"name\":\"/a\"},\n 5]]",
                "Line 3 byte 1: Expected JSON object.",
            ),
            (
                "[1,2,{},[{\"asize\":1}]]",
                "Line 1 byte 20: No name field present in item information object.",
            ),
            (
                "[1,2,{},[{\"name\":\"/a\",\"asize\":9223372036854775808}]]",
                "Line 1 byte 49: Integer out of range.",
            ),
            (
                "[1,2,{},[{\"name\":\"/a\"",
                "Line 1 byte 21: Expected ',' or '}'.",
            ),
            ("[1,2,{},[{\"name\":\"/a", "Line 1 byte 20: Unexpected EOF."),
            (
                "[1,2,{},[{\"name\":\"\\ud83d\"}]]",
                "Line 1 byte 25: Invalid surrogate pair.",
            ),
            (
                "[1,2,{},[{\"name\":\"/a\"}]] x",
                "Line 1 byte 25: Trailing garbage.",
            ),
        ] {
            assert_eq!(again(text.as_bytes()).1, Err(says.to_owned()), "{text}");
        }
        // Depth takes memory, and no stack.
        let deep = format!(
            "[1,2,{{\"a\":{}{}}},[{{\"name\":\"/a\"}}]]",
            "[".repeat(200_000),
            "]".repeat(200_000)
        );
        assert_eq!(again(deep.as_bytes()).1, Ok(()));
    }
}
