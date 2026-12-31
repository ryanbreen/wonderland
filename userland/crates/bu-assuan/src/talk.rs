//! The side that gets commands and answers them.
use crate::{
    fault::{self, Fault, Result},
    wire::{self, Lines},
};
use bu_secret::Secret;
use std::io::{self, Read, Write};

pub struct Talk<R, W> {
    lines: Lines<R>,
    to: W,
    /// The program that faults of the protocol come from.
    source: u32,
}
impl<R: Read, W: Write> Talk<R, W> {
    pub fn new(from: R, to: W, source: u32) -> Self {
        let lines = Lines::new(from);
        Self { lines, to, source }
    }
    pub fn from(&self) -> &R {
        self.lines.from()
    }
    pub fn has_line(&self) -> bool {
        self.lines.has_line()
    }
    /// The next command. None where the other side is gone.
    pub fn command(&mut self) -> io::Result<Option<Secret>> {
        loop {
            match self.lines.next()? {
                None => return Ok(None),
                // Lines for a person, and those without anything, ask for nothing.
                Some(own) if own.first().is_none_or(|b| *b == b'#') => {}
                Some(own) => return Ok(Some(Secret(own.to_vec()))),
            }
        }
    }
    fn send(&mut self, line: &str) -> io::Result<()> {
        self.send_all(&[line])
    }
    fn send_all(&mut self, parts: &[&str]) -> io::Result<()> {
        // An answer is one line, whatever is in it.
        let mut own = Secret::with_room(wire::LINE);
        let all = parts.iter().flat_map(|own| own.bytes());
        let all = all.filter(|b| !matches!(b, b'\n' | b'\r'));
        own.0.extend(all.take(wire::LINE - 1));
        own.0.push(b'\n');
        self.to.write_all(&own).and_then(|()| self.to.flush())
    }
    pub fn ok(&mut self, text: &str) -> io::Result<()> {
        match text {
            "" => self.send("OK"),
            _ => self.send(&format!("OK {text}")),
        }
    }
    pub fn error(&mut self, own: &Fault) -> io::Result<()> {
        let code = own.code;
        match &own.extra[..] {
            "" => self.send(&format!("ERR {code} {own}")),
            extra => self.send(&format!("ERR {code} {own} - {extra}")),
        }
    }
    /// The end of a command.
    pub fn ended(&mut self, own: Result<String>) -> io::Result<()> {
        match own {
            Ok(text) => self.ok(&text),
            Err(e) => self.error(&e),
        }
    }
    pub fn status(&mut self, word: &str, rest: &str) -> io::Result<()> {
        match rest {
            "" => self.send_all(&["S ", word]),
            _ => self.send_all(&["S ", word, " ", rest]),
        }
    }
    pub fn remark(&mut self, text: &str) -> io::Result<()> {
        self.send(&format!("# {text}"))
    }
    pub fn data(&mut self, raw: &[u8]) -> io::Result<()> {
        wire::data(&mut self.to, raw)?;
        self.to.flush()
    }
    /// Ask the other side for something, of at most so many bytes.
    pub fn inquire(&mut self, what: &str, most: usize) -> Result<Secret> {
        let source = self.source;
        let gone = |_| Fault::new(source, fault::READ);
        self.send(&format!("INQUIRE {what}")).map_err(gone)?;
        let mut all = Secret(Vec::with_capacity(most));
        let mut too_much = false;
        loop {
            let line = self.lines.next().map_err(gone)?;
            let line = line.ok_or(Fault::new(source, fault::READ))?;
            match line {
                b"END" => break,
                b"CAN" | b"CANCEL" => return Err(Fault::new(source, fault::CALL_CANCELLED)),
                b"D" | b"" => {}
                [b'#', ..] => {}
                [b'D', b' ', own @ ..] => {
                    // Escapes only make it shorter, so what fits here never lets it grow.
                    if own.len() > most - all.len() {
                        let mut some = Secret(Vec::with_capacity(own.len()));
                        wire::plain(own, &mut some.0);
                        too_much |= some.len() > most - all.len();
                        if !too_much {
                            all.0.extend(&some[..]);
                        }
                    } else if !too_much {
                        wire::plain(own, &mut all.0);
                    }
                }
                _ => return Err(Fault::new(source, fault::UNEXPECTED)),
            }
        }
        match too_much {
            true => Err(Fault::new(source, fault::TOO_MUCH)),
            false => Ok(all),
        }
    }
}
/// The first word of a command in large letters, and what is behind it.
pub fn split(line: &[u8]) -> (String, &[u8]) {
    let blank = |b: &u8| matches!(b, b' ' | b'\t');
    let end = line.iter().position(blank).unwrap_or(line.len());
    let (word, rest) = line.split_at(end);
    let word = String::from_utf8_lossy(word).to_ascii_uppercase();
    (word, rest.trim_ascii_start())
}
/// The options in front of the other words of a command, each as its name and its value.
pub fn options(rest: &[u8]) -> (Vec<(String, Option<String>)>, &[u8]) {
    let (mut all, mut rest) = (Vec::new(), rest.trim_ascii_start());
    while rest.starts_with(b"--") {
        let end = rest.iter().position(u8::is_ascii_whitespace);
        let (word, after) = rest.split_at(end.unwrap_or(rest.len()));
        rest = after.trim_ascii_start();
        if word == b"--" {
            break;
        }
        let word = String::from_utf8_lossy(&word[2..]);
        all.push(match word.split_once('=') {
            Some((name, value)) => (name.into(), Some(value.into())),
            None => (word.into_owned(), None),
        });
    }
    (all, rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_inquiry_has_a_limit() {
        let ask = |sent: &[u8], most: usize| {
            let mut out = Vec::new();
            let mut talk = Talk::new(sent, &mut out, fault::AGENT);
            talk.inquire("X", most).map(|own| own.to_vec())
        };
        assert_eq!(ask(b"D a%20b\nD c\nEND\n", 4).unwrap(), b"a bc");
        assert_eq!(
            ask(b"D a%20bc%64\nEND\n", 4).unwrap_err().kind(),
            fault::TOO_MUCH
        );
        assert_eq!(
            ask(b"D abc\nCAN\n", 4).unwrap_err().kind(),
            fault::CALL_CANCELLED
        );
        assert_eq!(ask(b"D abc\n", 4).unwrap_err().kind(), fault::READ);
        assert_eq!(ask(b"OK\n", 4).unwrap_err().kind(), fault::UNEXPECTED);
    }
    #[test]
    fn a_command_has_options() {
        let (name, rest) = split(b"setkey  --a=1 --b -- --c d");
        assert_eq!(name, "SETKEY");
        let (all, rest) = options(rest);
        assert_eq!(all, [("a".into(), Some("1".into())), ("b".into(), None)]);
        assert_eq!(rest, b"--c d");
    }
}
