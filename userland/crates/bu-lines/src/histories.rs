//! The lines that were typed after each sign, and the functions of scripts for them. Vim's
//! reference manual, builtin.txt, histadd() to histnr(); what they answer to what is not there
//! is measured.
use super::{builtin::number, maps::WindowCommand, value::Value, Editor, Result};
use std::io::Write;
use Value::{Number, Text};

/// The signs that have a history, with their names.
const KINDS: [(&[u8], &str); 5] = [
    (b":", "cmd"),
    (b"/?", "search"),
    (b"=", "expr"),
    (b"@", "input"),
    (b">", "debug"),
];
/// The history of what is typed for input().
pub(crate) const INPUT: usize = 3;

/// The lines that were typed after a sign, the last one at the end.
#[derive(Clone, Debug, Default)]
pub struct History {
    pub lines: Vec<Vec<u8>>,
    /// The number of each: how many there were ever up to it.
    pub numbers: Vec<usize>,
    pub made: usize,
}

impl History {
    /// Add a line, or give one that is there already the last place.
    pub fn add(&mut self, line: &[u8]) {
        if let Some(at) = self.lines.iter().position(|old| old == line) {
            self.remove(at);
        }
        self.made += 1;
        self.lines.push(line.to_vec());
        self.numbers.push(self.made);
    }
    /// Keep that many lines.
    pub fn keep(&mut self, most: usize) {
        let over = self.lines.len().saturating_sub(most);
        self.lines.drain(..over);
        self.numbers.drain(..over);
    }
    fn remove(&mut self, at: usize) {
        self.lines.remove(at);
        self.numbers.remove(at);
    }
    /// The number of the last line. Measured: 0 if all are gone, and -1 if there were none.
    fn last(&self) -> i64 {
        let none = if self.made == 0 { -1 } else { 0 };
        self.numbers.last().map_or(none, |n| *n as i64)
    }
    /// The place of the line with a number, or with one below 0 that counts from the end.
    fn at(&self, number: i64) -> Option<usize> {
        match usize::try_from(number) {
            Ok(number) => self.numbers.binary_search(&number).ok(),
            Err(_) => {
                let back = usize::try_from(number.unsigned_abs()).ok()?;
                self.lines.len().checked_sub(back)
            }
        }
    }
}

/// Which history a name or a sign means.
fn kind_of(name: &[u8]) -> Option<usize> {
    let is = |(signs, whole): &(&[u8], &str)| match name {
        [sign] => signs.contains(sign),
        name => whole.as_bytes() == name,
    };
    KINDS.iter().position(is)
}
/// The histories by the sign in front of the line.
pub fn history_of(sign: u8) -> usize {
    let has = |(signs, _): &(&[u8], &str)| signs.contains(&sign);
    KINDS.iter().position(has).unwrap_or(INPUT)
}

impl Editor {
    /// Do something with the histories, which the screen has if there is one.
    pub(crate) fn with_histories<T>(
        &mut self,
        out: &mut dyn Write,
        run: impl FnOnce(&mut [History; 5]) -> T,
    ) -> Result<T> {
        let lent = self.ask && self.typist.is_some();
        if lent {
            self.window_command(WindowCommand::Histories, out)?;
        }
        let result = run(&mut self.histories);
        let most = self.num("history");
        self.histories.iter_mut().for_each(|own| own.keep(most));
        if lent {
            self.window_command(WindowCommand::Histories, out)?;
        }
        Ok(result)
    }

    /// The functions of this file.
    pub(crate) fn on_histories(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        if !matches!(name, b"histadd" | b"histdel" | b"histget" | b"histnr") {
            return Ok(None);
        }
        let kind = given[0].text()?;
        let kind = match (&kind[..], &self.typing) {
            // Vim's reference manual, histget(): an empty name is that of the line that is typed.
            (b"", Some(typing)) => Some(history_of(typing.0)),
            (b"", None) => Some(0),
            (kind, _) => kind_of(kind),
        };
        let Some(kind) = kind else {
            return Ok(Some(match name {
                b"histget" => Text(Vec::new()),
                b"histnr" => Number(-1),
                _ => Number(0),
            }));
        };
        Ok(Some(match name {
            b"histadd" => {
                let line = given[1].text()?;
                if line.is_empty() {
                    return Ok(Some(Number(0)));
                }
                self.with_histories(out, |all| all[kind].add(&line))?;
                Number(1)
            }
            b"histnr" => self.with_histories(out, |all| Number(all[kind].last()))?,
            b"histget" => {
                let number = given.get(1).map_or(Ok(-1), Value::number)?;
                let line = self.with_histories(out, |all| {
                    let at = all[kind].at(number)?;
                    all[kind].lines.get(at).cloned()
                })?;
                Text(line.unwrap_or_default())
            }
            _ => match given.get(1) {
                None => {
                    self.with_histories(out, |all| all[kind] = History::default())?;
                    Number(1)
                }
                Some(Text(pattern)) => {
                    let pattern = self.script_pattern(pattern, false)?;
                    let lines = self.with_histories(out, |all| all[kind].lines.clone())?;
                    let mut gone = Vec::new();
                    for (at, line) in lines.iter().enumerate() {
                        self.checkpoint()?;
                        if pattern.find_text(line, 0)?.is_some() {
                            gone.push(at);
                        }
                    }
                    let any = !gone.is_empty();
                    self.with_histories(out, |all| {
                        gone.iter().rev().for_each(|&at| all[kind].remove(at));
                    })?;
                    Value::from(any)
                }
                Some(which) => {
                    let which = which.number()?;
                    let gone = self.with_histories(out, |all| {
                        let at = all[kind].at(which)?;
                        all[kind].remove(at);
                        Some(())
                    })?;
                    number(usize::from(gone.is_some()))
                }
            },
        }))
    }
}
