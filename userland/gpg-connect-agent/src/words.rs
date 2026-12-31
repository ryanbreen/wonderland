//! Variables, and what stands for them in a line.
use bu_assuan::{
    fault::{source, Fault},
    place::folder,
    wire,
};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path};

/// How deep functions can stand in one another.
const DEEPEST: usize = 32;
/// The longest line that can come of one with variables.
const LONGEST: usize = 1 << 20;

#[derive(Default)]
pub struct Words {
    /// In the order in which they came.
    all: Vec<(Vec<u8>, Vec<u8>)>,
    home: Vec<u8>,
    /// The process of the server, once it was asked.
    pub server: Option<i64>,
    /// What is wrong with the lines so far.
    pub faults: Vec<String>,
}
fn shown(raw: &[u8]) -> String {
    bu_pgp::say::shown(raw)
}
/// The first word of a text, and what follows it and the blanks after it.
pub fn first(text: &[u8]) -> (&[u8], &[u8]) {
    let end = text.iter().position(u8::is_ascii_whitespace);
    let (word, rest) = text.split_at(end.unwrap_or(text.len()));
    (word, rest.trim_ascii_start())
}
/// A number as C reads it: with a sign, in tens, or in another base that its start tells.
pub fn number(text: &[u8]) -> i64 {
    let text = text.trim_ascii_start();
    let (sign, text) = match text.first() {
        Some(b'-') => (-1, &text[1..]),
        Some(b'+') => (1, &text[1..]),
        _ => (1, text),
    };
    let (base, text) = match text {
        [b'0', b'x' | b'X', rest @ ..] if rest.first().is_some_and(u8::is_ascii_hexdigit) => {
            (16, rest)
        }
        [b'0', ..] => (8, text),
        _ => (10, text),
    };
    let digits = text.iter().map_while(|b| char::from(*b).to_digit(base));
    digits.fold(0i64, |all, own| {
        all.saturating_mul(base.into())
            .saturating_add(sign * i64::from(own))
    })
}
/// Whether a condition holds.
pub fn is_so(text: &[u8]) -> bool {
    let text = text.trim_ascii();
    [&b"true"[..], b"yes"].contains(&text) || number(text) != 0
}
/// A text without the escapes of C, and without zeros.
fn unescaped(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = raw;
    while let Some((own, after)) = rest.split_first() {
        rest = after;
        let mut own = *own;
        if own == b'\\' && !rest.is_empty() {
            let (base, start, most) = match rest[0] {
                b'x' => (16, 1, 2),
                b'0'..=b'7' => (8, 0, 3),
                _ => (0, 0, 0),
            };
            let digits = rest[start..].iter().take(most);
            let digits = digits.map_while(|b| char::from(*b).to_digit(base.max(2)));
            let digits: Vec<u32> = digits.collect();
            if digits.is_empty() {
                own = match rest[0] {
                    b'a' => 7,
                    b'b' => 8,
                    b't' => b'\t',
                    b'n' => b'\n',
                    b'v' => 11,
                    b'f' => 12,
                    b'r' => b'\r',
                    b @ (b'\\' | b'"' | b'\'' | b'?') => b,
                    b => {
                        out.push(b'\\');
                        b
                    }
                };
                rest = &rest[1..];
            } else {
                own = digits.iter().fold(0, |all, own| all * base + own) as u8;
                rest = &rest[start + digits.len()..];
            }
        }
        if own != 0 {
            out.push(own);
        }
    }
    out
}
fn unpercent(raw: &[u8], plus: bool) -> Vec<u8> {
    let mut out = match plus {
        true => wire::word(raw),
        false => {
            let mut out = Vec::new();
            wire::plain(raw, &mut out);
            out
        }
    };
    let end = out.iter().position(|b| *b == 0);
    out.truncate(end.unwrap_or(out.len()));
    out
}
fn percent(raw: &[u8], plus: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for b in raw {
        match b {
            b' ' if plus => out.push(b'+'),
            b'%' | b':' | b'+' | 0..=31 => out.extend(format!("%{b:02x}").bytes()),
            b => out.push(*b),
        }
    }
    out
}
fn calculated(sign: u8, all: &[i64]) -> Option<i64> {
    let (start, rest) = all.split_first()?;
    let mut rest = rest.iter();
    Some(match sign {
        b'+' => rest.fold(*start, |all, own| all.wrapping_add(*own)),
        b'-' => rest.fold(*start, |all, own| all.wrapping_sub(*own)),
        b'*' => rest.fold(*start, |all, own| all.wrapping_mul(*own)),
        b'/' | b'%' => rest.try_fold(*start, |all, own| match (sign, own) {
            (_, 0) => None,
            (b'/', own) => Some(all.wrapping_div(*own)),
            (_, own) => Some(all.wrapping_rem(*own)),
        })?,
        b'!' => i64::from(*all.last()? == 0),
        b'|' => i64::from(all.iter().any(|own| *own != 0)),
        _ => i64::from(all.iter().all(|own| *own != 0)),
    })
}
/// Where the brace ends whose text begins here.
fn closing(text: &[u8]) -> Option<usize> {
    let mut open = 0;
    let mut at = 0;
    while let Some(b) = text.get(at) {
        match b {
            b'$' if text.get(at + 1) == Some(&b'{') => {
                open += 1;
                at += 1;
            }
            b'}' if open == 0 => return Some(at),
            b'}' => open -= 1,
            _ => {}
        }
        at += 1;
    }
    None
}

impl Words {
    pub fn new(home: &OsStr) -> Self {
        Self {
            home: home.as_bytes().to_vec(),
            ..Self::default()
        }
    }
    pub fn set(&mut self, name: &[u8], value: Vec<u8>) {
        match self.all.iter_mut().find(|own| own.0 == name) {
            Some(own) => own.1 = value,
            None => self.all.push((name.to_vec(), value)),
        }
    }
    pub fn get(&self, name: &[u8]) -> Option<&[u8]> {
        let own = self.all.iter().find(|own| own.0 == name);
        own.map(|own| &own.1[..])
    }
    /// The newest one first.
    pub fn list(&self) -> impl Iterator<Item = (&[u8], &[u8])> {
        self.all.iter().rev().map(|own| (&own.0[..], &own.1[..]))
    }
    fn of(&mut self, name: &[u8]) -> Vec<u8> {
        if let Some(own) = self.get(name) {
            return own.to_vec();
        }
        // No variable of the environment has such a name, which would end the program.
        if name.is_empty() || name.contains(&b'=') || name.contains(&0) {
            return Vec::new();
        }
        let own = std::env::var_os(OsStr::from_bytes(name));
        let own = own.map(|own| own.as_bytes().to_vec());
        if let Some(own) = &own {
            self.set(name, own.clone());
        }
        own.unwrap_or_default()
    }
    /// A line with its variables and functions replaced.
    pub fn replaced(&mut self, line: &[u8]) -> Vec<u8> {
        self.within(line, DEEPEST)
    }
    fn within(&mut self, line: &[u8], deep: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(line.len());
        let mut rest = line;
        while let Some(at) = rest.iter().position(|b| *b == b'$') {
            out.extend(&rest[..at]);
            rest = &rest[at + 1..];
            if out.len() > LONGEST {
                self.faults.push("line is too long".into());
                return Vec::new();
            }
            match rest.first() {
                Some(b'$') => {
                    out.push(b'$');
                    rest = &rest[1..];
                }
                Some(b'{') => match closing(&rest[1..]).filter(|_| deep > 0) {
                    Some(end) => {
                        let text = &rest[1..=end];
                        rest = &rest[end + 2..];
                        let own = match text.iter().position(u8::is_ascii_whitespace) {
                            Some(at) => {
                                let args = self.within(&text[at + 1..], deep - 1);
                                self.function(&text[..at], &args)
                            }
                            None => self.of(text),
                        };
                        out.extend(own);
                    }
                    None => out.push(b'$'),
                },
                _ => {
                    let ends = |b: &u8| b.is_ascii_whitespace() || *b == b'$';
                    let end = rest.iter().position(ends).unwrap_or(rest.len());
                    out.extend(self.of(&rest[..end]));
                    rest = &rest[end..];
                }
            }
        }
        out.extend(rest);
        out
    }
    fn function(&mut self, name: &[u8], args: &[u8]) -> Vec<u8> {
        let code = || number(args) as u32;
        match name {
            b"get" => self.about(args.trim_ascii_start()),
            b"unescape" => unescaped(args),
            b"unpercent" => unpercent(args, false),
            b"unpercent+" => unpercent(args, true),
            b"percent" => percent(args, false),
            b"percent+" => percent(args, true),
            b"errcode" => (code() & 0xffff).to_string().into(),
            b"errsource" => (code() >> 24 & 0x7f).to_string().into(),
            b"errstring" => {
                let own = Fault::new(code() >> 24 & 0x7f, code() & 0xffff);
                format!("{} <{}>", own.text(), source(own.code)).into()
            }
            [sign @ (b'+' | b'-' | b'*' | b'/' | b'%' | b'!' | b'|' | b'&')] => {
                let all = args.split(u8::is_ascii_whitespace);
                let all: Vec<i64> = all.filter(|own| !own.is_empty()).map(number).collect();
                let own = calculated(*sign, &all);
                own.map_or(Vec::new(), |own| own.to_string().into())
            }
            _ => {
                let name = shown(name);
                self.faults
                    .push(format!("unknown variable function '{name}'"));
                Vec::new()
            }
        }
    }
    fn about(&mut self, what: &[u8]) -> Vec<u8> {
        let raw = |own: &Path| own.as_os_str().as_bytes().to_vec();
        let name = String::from_utf8_lossy(what);
        match &*name {
            "cwd" => std::env::current_dir().map_or(Vec::new(), |own| raw(&own)),
            "homedir" => self.home.clone(),
            "serverpid" => self.server.unwrap_or(-1).to_string().into(),
            name => match folder(name) {
                Some(own) => raw(&own),
                None => {
                    let what = shown(what);
                    self.faults.push(format!(
                        "invalid argument '{what}' for variable function 'get'"
                    ));
                    let all = "valid are: cwd, {home,bin,lib,libexec,data}dir, serverpid";
                    self.faults.push(all.into());
                    Vec::new()
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_gets_its_words() {
        let mut own = Words::default();
        own.set(b"a", b"b  c".into());
        own.set(b"i", b"3".into());
        own.set(b"a.b", b"1".into());
        // Each of these pairs is what Debian's program gave.
        for (line, wanted) in [
            (&b"$a|${a}|$nope|$$"[..], &b"b  c|$"[..]),
            (b"$a.b ${a.b}", b"1 1"),
            (b"$i$i x${- $i 1}${foo", b"33 x2${foo"),
            (b"'$i' $", b"' "),
            (
                b"${+ 1 2 3}|${- 9 2 3}|${* 2 3 4}|${/ 17 5}|${/ 17 0}|${% 17 5}",
                b"6|4|24|3||2",
            ),
            (
                b"${! 0}${! 1 0}${! 7}|${| 0 0}${| 0 2}${& 1 2}${& 1 0}",
                b"110|0110",
            ),
            (b"${+ a 2}|${- 5}|${+}|${+ 0x10 1}|${- 1 2}", b"2|5||17|-1"),
            (b"${unescape a\\tb\\x41\\101\\0z}|", b"a\tbAAz|"),
            (
                b"${unescape a%20b%41}|${unpercent a%20b+c}",
                b"a%20b%41|a b+c",
            ),
            (b"${unpercent+ a%20b+c}|${unpercent %41%00z}", b"a b c|A"),
            (
                b"${percent a:b\tc%d+e f}|${percent+ a:b c+}",
                b"a%3ab%09c%25d%2be f|a%3ab+c%2b",
            ),
            (
                b"${errcode 67108881} ${errsource 67108881} ${errcode xx}",
                b"17 4 0",
            ),
            (
                b"${errstring 67108881}|${errstring 1}",
                b"No secret key <GPG Agent>|General error <Unspecified source>",
            ),
        ] {
            let got = own.replaced(line);
            assert_eq!(
                String::from_utf8_lossy(&got),
                String::from_utf8_lossy(wanted)
            );
        }
        assert!(own.faults.is_empty());
        assert_eq!(own.replaced(b"${foo 1}|${get x}|"), b"||");
        // The second one comes with a line about what is valid, as Debian's program has it.
        assert_eq!(own.faults.len(), 3);
        assert_eq!(number(b" -0x1fz"), -31);
        assert_eq!(number(b"99999999999999999999"), i64::MAX);
        assert!(is_so(b"2x") && is_so(b"yes") && !is_so(b"foo") && !is_so(b"0"));
    }
    #[test]
    fn a_damaged_line_ends() {
        let whole =
            b"$a${b}${- $i ${* 2 $i}}$$${unescape \\x41\\101}${percent+ a:b}${get cwd}${/ 1 0}";
        bu_damage::run("lines", 20_000, 1 << 21, &[whole.to_vec()], |raw| {
            Words::default().replaced(raw);
        });
    }
}
