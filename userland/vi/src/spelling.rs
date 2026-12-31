//! The keys for spelling: Vim's reference manual, spell.txt.
use crate::edit::{Change, Result, Visual};
use crate::motion::{Keys, Pos};
use bu_lines::spell::{Hint, Kind, Mistake, Say};
use bu_screen::Key;
use std::{io, rc::Rc};

impl Visual {
    /// ]s and those like it: the next mistake, or the one before.
    pub(crate) fn mistake(&mut self, keys: Keys, n: usize) -> Result<Pos> {
        let counts: fn(Kind) -> bool = match keys.1 {
            b's' => |_| true,
            b'S' => |kind| kind == Kind::Bad,
            _ => |kind| kind == Kind::Rare,
        };
        let forward = keys.0 == b']';
        let mut p = self.pos;
        for _ in 0..n {
            let Some((row, found, wrapped)) =
                self.editor.next_mistake((p.row, p.col), forward, counts)?
            else {
                return Err("No more mistakes");
            };
            if wrapped {
                self.say(match forward {
                    true => "search hit BOTTOM, continuing at TOP",
                    false => "search hit TOP, continuing at BOTTOM",
                });
            }
            p = Pos::new(row, found.from);
        }
        Ok(p)
    }
    /// The word that a key is for, by its place in a line: what is selected, or the word there.
    fn word_for_key(&mut self) -> Result<(usize, usize, usize)> {
        if let Some((from, to)) = self.selected_in_line()? {
            return Ok((from.row, from.col, to));
        }
        let (from, to) = self.editor.word_to_spell((self.pos.row, self.pos.col))?;
        Ok((self.pos.row, from, to))
    }
    /// zg, zw, and those like them.
    pub(crate) fn say_word(&mut self, key: u8, undo: bool, count: usize) -> Result<()> {
        let (row, from, to) = self.word_for_key()?;
        let word = self.line(row)[from..to].to_vec();
        let say = match key {
            _ if undo => Say::Nothing,
            b'g' | b'G' => Say::Good,
            _ => Say::Wrong,
        };
        let entry = key.is_ascii_lowercase().then_some(count.max(1));
        self.editor.say_of_word(&word, say, entry)
    }
    /// z=: words that can take the place of a wrong one.
    pub(crate) fn suggest_words(&mut self, count: usize, out: &mut dyn io::Write) -> Result<()> {
        let selected = self.anchor.is_some();
        let (row, from, to) = match selected {
            true => self.word_for_key()?,
            false => {
                // Measured: without a word nothing is said.
                let word = self.editor.word_to_spell((self.pos.row, self.pos.col));
                let (from, to) = word.map_err(|_| "No word here")?;
                (self.pos.row, from, to)
            }
        };
        let line = self.line(row).to_vec();
        let capital = !selected && self.editor.wants_capital(row, from);
        let end = to - from;
        let most = None;
        let hints = self
            .editor
            .spell_hints(&line[from..], end, capital, most, out)?;
        if hints.is_empty() {
            self.say("Sorry, no suggestions");
            return Ok(());
        }
        let place = (row, from);
        if count == 0 {
            let table = self.table_of_hints(&line[from..], end, &hints);
            self.run_command(|editor| editor.ask_for_word(place, hints, &table, out))?;
            return Ok(());
        }
        let Some(hint) = hints.get(count - 1) else {
            self.say(format!("Sorry, only {} suggestions", hints.len()));
            return Ok(());
        };
        self.pos = Pos::new(row, from);
        self.enter_change(self.pos);
        self.editor.put_hint(place, hint)?;
        self.note_hint();
        Ok(())
    }
    /// Vim's reference manual, z=: the dot puts it over the word there, as ciw does.
    pub(crate) fn note_hint(&mut self) {
        if let Some(new) = self.editor.hint_put() {
            self.keys.clear();
            let keys = b"ciw".iter().chain(&new).map(|key| Key::Byte(*key));
            self.last = Rc::new(Change {
                keys: keys.chain([Key::Escape]).collect(),
                ..Change::default()
            });
        }
    }
    fn table_of_hints(&self, text: &[u8], end: usize, hints: &[Hint]) -> Vec<u8> {
        let tells = self.editor.num("verbose") > 0;
        let word = String::from_utf8_lossy(&text[..end]);
        let mut table = format!("Change \"{word}\" to:\n");
        for (at, hint) in hints.iter().enumerate() {
            let mut line = format!("{:2} \"{}\"", at + 1, hint.text);
            if hint.len != end {
                let more = String::from_utf8_lossy(&text[..hint.len]);
                line += &format!(" < \"{more}\"");
            }
            if tells {
                let wide = line.chars().count();
                line += &" ".repeat(30_usize.saturating_sub(wide));
                line += &match hint.sound {
                    Some(sound) => format!(" ({} - {sound})", hint.score),
                    None => format!(" ({} - 0)", hint.score),
                };
            }
            table += &line;
            table.push('\n');
        }
        table.into_bytes()
    }
    /// The parts of a row that are spelled wrong, as they show.
    pub(crate) fn mistakes_shown(&self, row: usize) -> Vec<Mistake> {
        let mut found = self.editor.mistakes(row);
        // Measured: a word that is typed right now can still get better.
        if row == self.pos.row && self.inserting && self.has_typed() {
            let col = self.pos.col;
            found.retain(|wrong| !(wrong.from + 1..=wrong.to).contains(&col));
        }
        found
    }
}
