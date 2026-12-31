//! The side that sends commands.
use crate::{
    fault::{self, Fault, Result},
    wire::{self, Lines, LINE, MOST},
};
use bu_secret::Secret;
use std::io::{Read, Write};

pub struct Client<R, W> {
    lines: Lines<R>,
    to: W,
    /// What the other side said first.
    pub hello: String,
}
/// What comes in the middle of an answer.
pub enum Heard<'a> {
    Status(&'a str, &'a str),
    /// A question, with its first word and the others.
    Inquire(&'a str, &'a str),
}
/// What a question gets. After a status it means nothing.
pub enum Reply {
    Data(Secret),
    Nothing,
    Cancel,
}
/// What a command gave.
pub struct Answer {
    pub data: Secret,
    /// What stands behind the OK.
    pub text: Secret,
}
fn lost(code: u32) -> impl Fn(std::io::Error) -> Fault {
    move |_| Fault::new(fault::ASSUAN, code)
}

impl<R: Read, W: Write> Client<R, W> {
    /// Hear what the other side says first.
    pub fn new(from: R, to: W) -> Result<Self> {
        let mut own = Self {
            lines: Lines::new(from),
            to,
            hello: String::new(),
        };
        let answer = own.answer(&mut |_| Ok(Reply::Nothing))?;
        own.hello = String::from_utf8_lossy(&answer.text).into();
        Ok(own)
    }
    /// Send a command that asks for nothing.
    pub fn ask(&mut self, line: impl AsRef<[u8]>) -> Result<Answer> {
        self.talk(line, &mut |_| Ok(Reply::Nothing))
    }
    /// Send a command, and hear what comes before its end.
    pub fn talk(
        &mut self,
        line: impl AsRef<[u8]>,
        hear: &mut dyn FnMut(Heard<'_>) -> Result<Reply>,
    ) -> Result<Answer> {
        let line = line.as_ref();
        if line.len() >= LINE {
            return Err(Fault::new(fault::ASSUAN, fault::LINE_TOO_LONG));
        }
        if line.contains(&b'\n') {
            return Err(Fault::new(fault::ASSUAN, fault::SYNTAX));
        }
        let mut own = Secret(Vec::with_capacity(LINE));
        own.0.extend(line);
        own.0.push(b'\n');
        self.send(&own)?;
        self.answer(hear)
    }
    /// Say goodbye, and close the way there without waiting for an answer. What the other side
    /// still says can go to the way back.
    pub fn leave(mut self) -> R {
        let _ = self.send(b"BYE\n");
        self.lines.into_from()
    }
    fn send(&mut self, raw: &[u8]) -> Result<()> {
        let done = self.to.write_all(raw).and_then(|()| self.to.flush());
        done.map_err(lost(fault::WRITE))
    }
    fn answer(&mut self, hear: &mut dyn FnMut(Heard<'_>) -> Result<Reply>) -> Result<Answer> {
        let mut data = Secret(Vec::new());
        // What the one who hears it could not do ends the command, whose end is still to come.
        let mut own_fault = None;
        loop {
            let line = self.lines.next().map_err(lost(fault::READ))?;
            let line = line.ok_or(Fault::new(fault::ASSUAN, fault::READ))?;
            let end = line.iter().position(|b| *b == b' ');
            let (word, rest) = line.split_at(end.unwrap_or(line.len()));
            let rest = rest.strip_prefix(b" ").unwrap_or_default();
            match word {
                b"OK" => {
                    let text = Secret(rest.to_vec());
                    return own_fault.map_or(Ok(Answer { data, text }), Err);
                }
                b"ERR" => {
                    let there = Fault::read(rest);
                    return Err(own_fault.unwrap_or(there));
                }
                b"D" => {
                    if data.len() + rest.len() > MOST {
                        return Err(Fault::new(fault::ASSUAN, fault::TOO_MUCH));
                    }
                    // A copy that grows would leave the old one behind.
                    if data.0.capacity() - data.len() < rest.len() {
                        let size = (data.len() + rest.len()) * 2 + LINE;
                        let mut more = Secret(Vec::with_capacity(size));
                        more.0.extend(&data[..]);
                        data = more;
                    }
                    wire::plain(rest, &mut data.0);
                }
                b"S" | b"INQUIRE" => {
                    let is_status = word == b"S";
                    let rest = readable(rest);
                    let (word, rest) = rest.split_once(' ').unwrap_or((&rest, ""));
                    let heard = match is_status {
                        true => Heard::Status(word, rest),
                        false => Heard::Inquire(word, rest),
                    };
                    let reply = match own_fault {
                        None => hear(heard),
                        Some(_) => Ok(Reply::Cancel),
                    };
                    let reply = reply.unwrap_or_else(|e| {
                        own_fault = Some(e);
                        Reply::Cancel
                    });
                    if is_status {
                        continue;
                    }
                    match reply {
                        Reply::Data(own) => {
                            wire::data(&mut self.to, &own).map_err(lost(fault::WRITE))?;
                            self.send(b"END\n")?;
                        }
                        Reply::Nothing => self.send(b"END\n")?,
                        Reply::Cancel => self.send(b"CAN\n")?,
                    }
                }
                _ if word.first().is_none_or(|b| *b == b'#') => {}
                _ => return Err(Fault::new(fault::ASSUAN, fault::INVALID_RESPONSE)),
            }
        }
    }
}

/// A line as a text. What is none in it is written with a percent sign, so that nothing is lost.
fn readable(raw: &[u8]) -> String {
    let mut own = String::with_capacity(raw.len());
    for part in raw.utf8_chunks() {
        own.push_str(part.valid());
        for byte in part.invalid() {
            own.push_str(&format!("%{byte:02X}"));
        }
    }
    own
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(sent: &[u8]) -> (Result<String>, String) {
        let mut out = Vec::new();
        let mut client = Client::new(sent, &mut out).unwrap();
        let mut heard = String::new();
        let done = client.talk("GO", &mut |own| {
            match own {
                Heard::Status(word, rest) => heard += &format!("[{word}|{rest}]"),
                Heard::Inquire("NO", _) => return Err(Fault::new(1, 1)),
                Heard::Inquire(..) => return Ok(Reply::Data(Secret(b"a\n".into()))),
            }
            Ok(Reply::Nothing)
        });
        let done = done.map(|own| heard + &String::from_utf8_lossy(&own.data));
        (done, String::from_utf8(out).unwrap())
    }
    #[test]
    fn an_answer_has_parts() {
        let (told, sent) = run(b"OK hello\n# x\nS A b c\nD x%25\nINQUIRE Q\nD y\nOK\n");
        assert_eq!(told.unwrap(), "[A|b c]x%y");
        assert_eq!(sent, "GO\nD a%0A\nEND\n");
        let (told, sent) = run(b"OK\nINQUIRE NO\nERR 67109141 x\n");
        assert_eq!(
            (told.unwrap_err().code, &sent[..]),
            (1 << 24 | 1, "GO\nCAN\n")
        );
        assert_eq!(run(b"OK\nERR 67108881 x\n").0.unwrap_err().code, 67_108_881);
        assert_eq!(run(b"OK\nD x\n").0.unwrap_err().kind(), fault::READ);
        assert_eq!(
            run(b"OK\nHI\n").0.unwrap_err().kind(),
            fault::INVALID_RESPONSE
        );
    }
    /// Whatever the other side sends, there is an end.
    #[test]
    fn a_damaged_answer_ends() {
        let whole = b"OK hello\nS A b c\nD x%25\nINQUIRE Q more\nD y\nOK done\n";
        bu_damage::run("answers", 20_000, 1 << 20, &[whole.to_vec()], |raw| {
            let mut out = Vec::new();
            if let Ok(mut client) = Client::new(raw, &mut out) {
                let _ = client.ask("GO");
            }
        });
    }
}
