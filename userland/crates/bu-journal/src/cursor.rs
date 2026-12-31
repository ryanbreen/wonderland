//! Cursors: a text that says where one message stands, so that a later call can begin there. As with systemd's, what is
//! in the text is nobody's business but ours: letters with values in hexadecimal, and `;` between them.
//!
//! A message of the journal is known by its number (`i`) and its boot (`b`). One of another log is known by the name of
//! the log (`l`), the boot, the time that the log has for it (`m` from the start of the system, `t` from 1970), the mark
//! of the time that it stands below (`f`) if the message has a time of its own, and its place below that mark (`n`). The
//! time helps when the message itself is gone.
use crate::Entry;
use std::fmt::Write;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cursor {
    number: Option<u64>,
    pub(crate) log: Option<Vec<u8>>,
    pub(crate) boot: Option<String>,
    pub(crate) since: Option<i64>,
    pub(crate) at: Option<i64>,
    mark: Option<i64>,
    nth: u32,
}

fn plain(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-_.@".contains(&byte)
}

impl Entry {
    /// Where this message stands.
    pub fn cursor(&self) -> String {
        let mut text = String::new();
        let mut add = |key: char, value: &str| {
            let _ = write!(
                text,
                "{}{key}={value}",
                if text.is_empty() { "" } else { ";" }
            );
        };
        match self.number {
            Some(number) => add('i', &format!("{number:x}")),
            None => {
                let mut log = String::new();
                for &byte in &*self.tag {
                    match plain(byte) {
                        true => log.push(char::from(byte)),
                        false => drop(write!(log, "%{byte:02x}")),
                    }
                }
                add('l', &log);
                add('n', &format!("{:x}", self.nth));
            }
        }
        if let Some(boot) = &self.boot {
            add('b', boot);
        }
        // A time before 1970 or before the start is one that somebody set wrongly.
        let mark = self.mark.filter(|_| self.mark != self.since);
        for (key, time) in [('m', self.since), ('t', self.at), ('f', mark)] {
            if let Some(time) = time.filter(|time| *time >= 0) {
                add(key, &format!("{time:x}"));
            }
        }
        text
    }
}

impl Cursor {
    /// The cursor that a text is. None if it is none.
    pub fn read(text: &str) -> Option<Self> {
        let mut cursor = Self::default();
        for part in text.split(';') {
            let (key, value) = part.split_once('=')?;
            let hex = || {
                let good = !value.is_empty() && value.bytes().all(|b| b.is_ascii_hexdigit());
                u64::from_str_radix(value, 16).ok().filter(|_| good)
            };
            let time = || i64::try_from(hex()?).ok();
            match key {
                "i" => cursor.number = Some(hex()?),
                "l" => cursor.log = Some(unescaped(value)?),
                "n" => cursor.nth = hex()?.try_into().ok()?,
                "b" => {
                    cursor.boot = Some(value.into()).filter(|id: &String| crate::line::is_id(id))
                }
                "m" => cursor.since = Some(time()?),
                "t" => cursor.at = Some(time()?),
                "f" => cursor.mark = Some(time()?),
                // One of systemd's journal has these too. Its time is of use here.
                "s" | "x" => {}
                _ => return None,
            }
        }
        let known = cursor.number.is_some() || cursor.log.is_some() || cursor.at.is_some();
        known.then_some(cursor)
    }

    /// The number of a message of the journal.
    pub(crate) fn number(&self) -> Option<u64> {
        self.number.filter(|_| self.log.is_none())
    }

    /// Whether this is the message of the cursor.
    pub(crate) fn is(&self, entry: &Entry) -> bool {
        let time = |time: Option<i64>| time.filter(|time| *time >= 0);
        entry.boot.as_deref() == self.boot.as_deref()
            && match &self.log {
                None => self.number.is_some() && entry.number == self.number,
                Some(log) => {
                    entry.number.is_none()
                        && *entry.tag == **log
                        && entry.nth == self.nth
                        && self.mark.is_none_or(|mark| entry.mark == Some(mark))
                        && (time(entry.since), time(entry.at)) == (self.since, self.at)
                }
            }
    }
}

fn unescaped(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        out.push(match byte {
            b'%' => {
                let hex = tail
                    .get(..2)
                    .filter(|hex| hex.iter().all(u8::is_ascii_hexdigit))?;
                rest = &tail[2..];
                u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?
            }
            byte => byte,
        });
    }
    (!out.is_empty()).then_some(out)
}
