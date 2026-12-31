//! The names of Rust: the v0 format, which <https://doc.rust-lang.org/rustc/symbol-mangling/v0.html>
//! describes, and the older one, which looks like a nested C++ name that ends in a hash.

/// A back reference can be used many times, so a short name can describe a very long one.
const MOST: usize = 1 << 20;

/// The older format: `_ZN`, words with their lengths, a hash, and `E`.
pub fn legacy(name: &[u8], verbose: bool) -> Option<Vec<u8>> {
    let mut rest = name.strip_prefix(b"_ZN")?;
    let mut words = vec![];
    while !rest.starts_with(b"E") {
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let (size, more) = rest.split_at(digits);
        let size = std::str::from_utf8(size).ok()?.parse::<usize>().ok()?;
        let (word, more) = more.split_at_checked(size).filter(|w| !w.0.is_empty())?;
        words.push(word);
        rest = more;
    }
    let after = &rest[1..];
    if !(after.is_empty() || after.starts_with(b".")) {
        return None;
    }
    let hash = words.pop()?.strip_prefix(b"h")?;
    if hash.len() != 16 || !hash.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    if words.is_empty() {
        return None;
    }
    let mut out = vec![];
    for word in &words {
        if !out.is_empty() {
            out.extend(b"::")
        }
        unescape(word, &mut out)?
    }
    if verbose {
        out.extend(b"::h");
        out.extend(hash)
    }
    Some(out)
}
fn unescape(word: &[u8], out: &mut Vec<u8>) -> Option<()> {
    let mut rest = match word {
        [b'_', b'$', ..] => &word[1..],
        _ => word,
    };
    while let Some((&byte, more)) = rest.split_first() {
        rest = more;
        match byte {
            b'$' => {
                let end = rest.iter().position(|b| *b == b'$')?;
                let (code, more) = rest.split_at(end);
                rest = &more[1..];
                match code {
                    b"SP" => out.push(b'@'),
                    b"BP" => out.push(b'*'),
                    b"RF" => out.push(b'&'),
                    b"LT" => out.push(b'<'),
                    b"GT" => out.push(b'>'),
                    b"LP" => out.push(b'('),
                    b"RP" => out.push(b')'),
                    b"C" => out.push(b','),
                    [b'u', hex @ ..] => {
                        let hex = std::str::from_utf8(hex).ok()?;
                        let c = char::from_u32(u32::from_str_radix(hex, 16).ok()?)?;
                        out.extend(c.encode_utf8(&mut [0; 4]).as_bytes())
                    }
                    _ => return None,
                }
            }
            b'.' if rest.starts_with(b".") => {
                rest = &rest[1..];
                out.extend(b"::")
            }
            b'_' | b'.' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => out.push(byte),
            _ => return None,
        }
    }
    Some(())
}

pub fn v0(name: &[u8], verbose: bool, depth: usize) -> Option<Vec<u8>> {
    let whole = name.strip_prefix(b"_R")?;
    // What the linker or the compiler put behind the name has no part in it.
    let size = whole.iter().position(|b| matches!(b, b'.' | b'$'));
    let input = &whole[..size.unwrap_or(whole.len())];
    if !input.first()?.is_ascii_uppercase() {
        return None;
    }
    let mut p = Printer {
        input,
        at: 0,
        out: vec![],
        left: MOST,
        silent: false,
        verbose,
        depth,
        bound: 0,
    };
    p.path(true)?;
    if p.at < input.len() {
        // The crate that made the copy.
        p.silent = true;
        p.path(false)?;
    }
    (p.at == input.len()).then_some(p.out)
}

struct Printer<'a> {
    input: &'a [u8],
    at: usize,
    out: Vec<u8>,
    left: usize,
    silent: bool,
    verbose: bool,
    depth: usize,
    /// How many lifetimes the binders around have named.
    bound: u64,
}
struct Identifier<'a> {
    text: &'a [u8],
    punycode: &'a [u8],
}

impl<'a> Printer<'a> {
    fn put(&mut self, text: &[u8]) -> Option<()> {
        self.left = self.left.checked_sub(text.len() + 1)?;
        if !self.silent {
            self.out.extend(text)
        }
        Some(())
    }
    fn peek(&self) -> u8 {
        self.input.get(self.at).copied().unwrap_or(0)
    }
    fn next(&mut self) -> Option<u8> {
        let byte = *self.input.get(self.at)?;
        self.at += 1;
        Some(byte)
    }
    fn eat(&mut self, byte: u8) -> bool {
        let found = self.peek() == byte;
        self.at += usize::from(found);
        found
    }
    fn deeper(&mut self, print: impl FnOnce(&mut Self) -> Option<()>) -> Option<()> {
        self.depth = self.depth.checked_sub(1)?;
        self.left = self.left.checked_sub(1)?;
        print(self)?;
        self.depth += 1;
        Some(())
    }
    fn base62(&mut self) -> Option<u64> {
        if self.eat(b'_') {
            return Some(0);
        }
        let mut n = 0u64;
        while !self.eat(b'_') {
            let digit = match self.next()? {
                b @ b'0'..=b'9' => b - b'0',
                b @ b'a'..=b'z' => b - b'a' + 10,
                b @ b'A'..=b'Z' => b - b'A' + 36,
                _ => return None,
            };
            n = n.checked_mul(62)?.checked_add(u64::from(digit))?
        }
        n.checked_add(1)
    }
    /// A number after a letter, or 0 without it.
    fn tagged(&mut self, letter: u8) -> Option<u64> {
        if self.eat(letter) {
            self.base62()?.checked_add(1)
        } else {
            Some(0)
        }
    }
    fn decimal(&mut self) -> Option<usize> {
        let mut n = usize::from(self.next()?.checked_sub(b'0').filter(|d| *d < 10)?);
        if n > 0 {
            while self.peek().is_ascii_digit() {
                n = n
                    .checked_mul(10)?
                    .checked_add(usize::from(self.next()? - b'0'))?
            }
        }
        Some(n)
    }
    fn identifier(&mut self) -> Option<Identifier<'a>> {
        let coded = self.eat(b'u');
        let size = self.decimal()?;
        self.eat(b'_');
        let word = self.input.get(self.at..self.at.checked_add(size)?)?;
        self.at += size;
        if !coded {
            return Some(Identifier {
                text: word,
                punycode: b"",
            });
        }
        let cut = word.iter().rposition(|b| *b == b'_');
        let (text, punycode) = match cut {
            Some(cut) => (&word[..cut], &word[cut + 1..]),
            None => (&b""[..], word),
        };
        (!punycode.is_empty()).then_some(Identifier { text, punycode })
    }
    fn word(&mut self, id: &Identifier) -> Option<()> {
        if id.punycode.is_empty() {
            return self.put(id.text);
        }
        match punycode(id) {
            Some(text) => self.put(text.as_bytes()),
            None => {
                self.put(b"punycode{")?;
                if !id.text.is_empty() {
                    self.put(id.text)?;
                    self.put(b"-")?;
                }
                self.put(id.punycode)?;
                self.put(b"}")
            }
        }
    }
    /// Print what an earlier part of the name says, again.
    fn back(&mut self, print: impl FnOnce(&mut Self) -> Option<()>) -> Option<()> {
        let here = self.at - 1;
        let to = usize::try_from(self.base62()?).ok()?;
        if to >= here {
            return None;
        }
        if self.silent {
            return Some(());
        }
        let after = std::mem::replace(&mut self.at, to);
        self.deeper(print)?;
        self.at = after;
        Some(())
    }

    fn path(&mut self, value: bool) -> Option<()> {
        self.deeper(|p| p.path_here(value))
    }
    fn path_here(&mut self, value: bool) -> Option<()> {
        match self.next()? {
            b'C' => {
                let mark = self.tagged(b's')?;
                let id = self.identifier()?;
                self.word(&id)?;
                if self.verbose && mark != 0 {
                    self.put(format!("[{mark:x}]").as_bytes())?;
                }
                Some(())
            }
            b'N' => {
                let space = self.next().filter(u8::is_ascii_alphabetic)?;
                self.path(value)?;
                let mark = self.tagged(b's')?;
                let id = self.identifier()?;
                let empty = id.text.is_empty() && id.punycode.is_empty();
                if space.is_ascii_uppercase() {
                    self.put(b"::{")?;
                    match space {
                        b'C' => self.put(b"closure")?,
                        b'S' => self.put(b"shim")?,
                        _ => self.put(&[space])?,
                    }
                    if !empty {
                        self.put(b":")?;
                        self.word(&id)?;
                    }
                    self.put(format!("#{mark}}}").as_bytes())
                } else if empty {
                    Some(())
                } else {
                    self.put(b"::")?;
                    self.word(&id)
                }
            }
            tag @ (b'M' | b'X' | b'Y') => {
                if tag != b'Y' {
                    // Where the implementation is.
                    self.tagged(b's')?;
                    let before = std::mem::replace(&mut self.silent, true);
                    self.path(false)?;
                    self.silent = before;
                }
                self.put(b"<")?;
                self.ty()?;
                if tag != b'M' {
                    self.put(b" as ")?;
                    self.path(false)?;
                }
                self.put(b">")
            }
            b'I' => {
                self.path(value)?;
                self.put(if value { b"::<" } else { b"<" })?;
                self.list(Self::generic)?;
                self.put(b">")
            }
            b'B' => self.back(|p| p.path(value)),
            _ => None,
        }
    }
    /// Parts up to an `E`, with commas. The number of them.
    fn list(&mut self, mut print: impl FnMut(&mut Self) -> Option<()>) -> Option<usize> {
        let mut many = 0;
        while !self.eat(b'E') {
            if many > 0 {
                self.put(b", ")?;
            }
            print(self)?;
            many += 1
        }
        Some(many)
    }
    fn generic(&mut self) -> Option<()> {
        if self.eat(b'L') {
            let n = self.base62()?;
            return self.lifetime(n);
        }
        if self.eat(b'K') {
            return self.constant();
        }
        self.ty()
    }
    fn lifetime(&mut self, n: u64) -> Option<()> {
        if n == 0 {
            return self.put(b"'_");
        }
        let level = self.bound.checked_sub(n)?;
        match u8::try_from(level) {
            Ok(level @ 0..26) => self.put(&[b'\'', b'a' + level]),
            _ => self.put(format!("'_{level}").as_bytes()),
        }
    }
    /// What the lifetimes of a binder are known in.
    fn binder(&mut self, print: impl FnOnce(&mut Self) -> Option<()>) -> Option<()> {
        let many = self.tagged(b'G')?;
        let before = self.bound;
        if many > 0 {
            self.put(b"for<")?;
            for i in 0..many {
                if i > 0 {
                    self.put(b", ")?;
                }
                self.bound = self.bound.checked_add(1)?;
                self.lifetime(1)?;
            }
            self.put(b"> ")?;
        }
        print(self)?;
        self.bound = before;
        Some(())
    }

    fn ty(&mut self) -> Option<()> {
        self.deeper(Self::type_here)
    }
    fn type_here(&mut self) -> Option<()> {
        let tag = self.next()?;
        if let Some(name) = basic(tag) {
            return self.put(name.as_bytes());
        }
        match tag {
            b'R' | b'Q' => {
                self.put(b"&")?;
                if self.eat(b'L') {
                    let n = self.base62()?;
                    if n != 0 {
                        self.lifetime(n)?;
                        self.put(b" ")?;
                    }
                }
                if tag == b'Q' {
                    self.put(b"mut ")?;
                }
                self.ty()
            }
            b'P' | b'O' => {
                self.put(if tag == b'P' { b"*const " } else { b"*mut " })?;
                self.ty()
            }
            b'A' | b'S' => {
                self.put(b"[")?;
                self.ty()?;
                if tag == b'A' {
                    self.put(b"; ")?;
                    self.constant()?;
                }
                self.put(b"]")
            }
            b'T' => {
                self.put(b"(")?;
                if self.list(Self::ty)? == 1 {
                    self.put(b",")?;
                }
                self.put(b")")
            }
            b'F' => self.binder(Self::function),
            b'D' => {
                self.put(b"dyn ")?;
                self.binder(|p| {
                    let mut many = 0;
                    while !p.eat(b'E') {
                        if many > 0 {
                            p.put(b" + ")?;
                        }
                        p.bound_trait()?;
                        many += 1
                    }
                    Some(())
                })?;
                if !self.eat(b'L') {
                    return None;
                }
                let n = self.base62()?;
                if n == 0 {
                    return Some(());
                }
                self.put(b" + ")?;
                self.lifetime(n)
            }
            b'B' => self.back(Self::ty),
            _ => {
                self.at -= 1;
                self.path(false)
            }
        }
    }
    fn function(&mut self) -> Option<()> {
        if self.eat(b'U') {
            self.put(b"unsafe ")?;
        }
        if self.eat(b'K') {
            self.put(b"extern \"")?;
            if self.eat(b'C') {
                self.put(b"C")?;
            } else {
                let abi = self.identifier().filter(|id| id.punycode.is_empty())?;
                let name = abi.text.iter().map(|b| if *b == b'_' { b'-' } else { *b });
                self.put(&name.collect::<Vec<u8>>())?;
            }
            self.put(b"\" ")?;
        }
        self.put(b"fn(")?;
        self.list(Self::ty)?;
        self.put(b")")?;
        if self.eat(b'u') {
            return Some(());
        }
        self.put(b" -> ")?;
        self.ty()
    }
    /// A trait of a trait object. Its associated types go into its own brackets.
    fn bound_trait(&mut self) -> Option<()> {
        let mut open = self.open_path()?;
        while self.eat(b'p') {
            self.put(if open { b", " } else { b"<" })?;
            open = true;
            let name = self.identifier()?;
            self.word(&name)?;
            self.put(b" = ")?;
            if self.eat(b'K') {
                self.constant()?
            } else {
                self.ty()?
            }
        }
        if open {
            self.put(b">")?;
        }
        Some(())
    }
    /// A path whose last bracket is still open, if it has one.
    fn open_path(&mut self) -> Option<bool> {
        let mut open = false;
        if self.eat(b'B') {
            self.back(|p| {
                open = p.open_path()?;
                Some(())
            })?
        } else if self.eat(b'I') {
            self.path(false)?;
            self.put(b"<")?;
            self.list(Self::generic)?;
            open = true
        } else {
            self.path(false)?
        }
        Some(open)
    }
    fn constant(&mut self) -> Option<()> {
        self.deeper(Self::constant_here)
    }
    fn constant_here(&mut self) -> Option<()> {
        let tag = self.next()?;
        match tag {
            b'p' => return self.put(b"_"),
            b'B' => return self.back(Self::constant),
            _ => (),
        }
        let signed = matches!(tag, b'a' | b's' | b'l' | b'x' | b'n' | b'i');
        let negative = signed && self.eat(b'n');
        let start = self.at;
        while matches!(self.peek(), b'0'..=b'9' | b'a'..=b'f') {
            self.at += 1
        }
        let hex = std::str::from_utf8(&self.input[start..self.at]).ok()?;
        if !self.eat(b'_') {
            return None;
        }
        let digits = hex.trim_start_matches('0');
        let value = if digits.is_empty() {
            Some(0)
        } else {
            u64::from_str_radix(digits, 16).ok()
        };
        match tag {
            b'b' => {
                self.put(match value? {
                    0 => b"false",
                    1 => b"true",
                    _ => return None,
                })?;
                self.of(tag)
            }
            b'c' => {
                let c = char::from_u32(u32::try_from(value?).ok()?)?;
                self.put(b"'")?;
                match c {
                    '\'' | '"' => self.put(&[c as u8])?,
                    _ => self.put(c.escape_default().to_string().as_bytes())?,
                }
                self.put(b"'")?;
                self.of(tag)
            }
            b'h' | b't' | b'm' | b'y' | b'o' | b'j' | b'a' | b's' | b'l' | b'x' | b'n' | b'i' => {
                if negative {
                    self.put(b"-")?;
                }
                match value {
                    Some(n) => self.put(n.to_string().as_bytes())?,
                    None => self.put(format!("0x{digits}").as_bytes())?,
                }
                self.of(tag)
            }
            _ => None,
        }
    }
    /// The type of a constant.
    fn of(&mut self, tag: u8) -> Option<()> {
        if self.verbose {
            self.put(b": ")?;
            self.put(basic(tag)?.as_bytes())?;
        }
        Some(())
    }
}

fn basic(tag: u8) -> Option<&'static str> {
    Some(match tag {
        b'a' => "i8",
        b'b' => "bool",
        b'c' => "char",
        b'd' => "f64",
        b'e' => "str",
        b'f' => "f32",
        b'h' => "u8",
        b'i' => "isize",
        b'j' => "usize",
        b'l' => "i32",
        b'm' => "u32",
        b'n' => "i128",
        b'o' => "u128",
        b's' => "i16",
        b't' => "u16",
        b'u' => "()",
        b'v' => "...",
        b'x' => "i64",
        b'y' => "u64",
        b'z' => "!",
        b'p' => "_",
        _ => return None,
    })
}

/// RFC 3492, with `_` for the last `-`.
fn punycode(id: &Identifier) -> Option<String> {
    let mut out: Vec<char> = std::str::from_utf8(id.text).ok()?.chars().collect();
    let mut code = 128u32;
    let mut place = 0u32;
    let mut bias = 72;
    let mut rest = id.punycode.iter();
    let mut first = true;
    while !rest.as_slice().is_empty() {
        let before = place;
        let mut weight = 1u32;
        for k in (36u32..).step_by(36) {
            let digit = match *rest.next()? {
                b @ b'a'..=b'z' => b - b'a',
                b @ b'0'..=b'9' => b - b'0' + 26,
                _ => return None,
            };
            let digit = u32::from(digit);
            place = place.checked_add(digit.checked_mul(weight)?)?;
            let threshold = k.saturating_sub(bias).clamp(1, 26);
            if digit < threshold {
                break;
            }
            weight = weight.checked_mul(36 - threshold)?
        }
        let size = u32::try_from(out.len()).ok()? + 1;
        // The bias for the next number.
        let mut delta = (place - before) / if first { 700 } else { 2 };
        first = false;
        delta += delta / size;
        let mut k = 0;
        while delta > 455 {
            delta /= 35;
            k += 36
        }
        bias = k + 36 * delta / (delta + 38);
        code = code.checked_add(place / size)?;
        place %= size;
        out.insert(place as usize, char::from_u32(code)?);
        place += 1
    }
    Some(out.into_iter().collect())
}
