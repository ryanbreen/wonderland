//! The commands and the functions of spelling: Vim's reference manual, spell.txt and builtin.txt.
use super::{Say, OFF};
use crate::{more::More, value::Value, Editor, Input, Result};
use std::io::Write;

/// The commands about words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spell {
    Say(Say),
    Everywhere,
    Dump,
    Info,
    Make,
}

impl Editor {
    pub(crate) fn spell_commands(
        &mut self,
        what: Spell,
        bang: bool,
        count: Option<usize>,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        match what {
            Spell::Say(say) => self.spell_command(args, say, bang, count),
            Spell::Everywhere => self.replace_everywhere().map(drop),
            Spell::Info => self.tell_words(out),
            Spell::Make => self.make_words(args, bang, out),
            Spell::Dump => {
                let lines = self.all_words(bang)?;
                let language = self.value("spelllang").to_vec();
                self.more(
                    More::SplitNew { across: false },
                    false,
                    None,
                    b"",
                    input,
                    out,
                )?;
                let lines = lines.into_iter().map(Into::into).collect();
                self.change(0, self.buffer.len(), lines)?;
                self.set_flag("modified", false);
                self.set_flag("spell", true);
                self.set_text_here("spelllang", language);
                self.stand_at(1, 0);
                Ok(())
            }
        }
    }
    pub(crate) fn on_spelling(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        Ok(Some(match name {
            b"spellbadword" => {
                let found = match given.first() {
                    Some(text) => self.first_mistake(&text.text()?),
                    None => {
                        let (row, col) = (self.buffer.current(), self.cursor);
                        let all = self.mistakes_told(row);
                        let next = all.iter().find(|found| found.to > col);
                        let line = self.buffer.line(row).unwrap_or_default();
                        let next =
                            next.map(|one| (line[one.from..one.to].to_vec(), one.kind, one.from));
                        next.map(|(word, kind, from)| {
                            self.stand_at(row, from);
                            (word, kind)
                        })
                    }
                };
                let (word, kind) =
                    found.map_or_else(Default::default, |(word, kind)| (word, kind.name()));
                vec![Value::Text(word), Value::from(kind.as_bytes())].into()
            }
            b"spellsuggest" => {
                let text = given[0].text()?;
                let most = given.get(1).map(Value::number).transpose()?;
                let capital = given.get(2).map(Value::number).transpose()?.unwrap_or(0) != 0;
                let most = most.map_or(25, |most| usize::try_from(most).unwrap_or(0));
                if !self.checks_spelling() && !self.flag("spell") {
                    return Err(OFF);
                }
                let end = self.end_of_word(&text);
                let hints = self.spell_hints(&text, end, capital, Some(most), out)?;
                let hints = hints.into_iter().map(|hint| {
                    let rest = text.get(hint.len..).unwrap_or_default();
                    Value::Text([hint.text.as_bytes(), rest].concat())
                });
                hints.collect::<Vec<_>>().into()
            }
            b"soundfold" => Value::Text(self.sound_of(&given[0].text()?)),
            _ => return Ok(None),
        }))
    }
}
