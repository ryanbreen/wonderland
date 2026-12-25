//! The operator =, and what cindent does to a line while it is typed: Vim's reference
//! manual, change.txt (=) and indent.txt (cinkeys-format).
use crate::cindent::{Reader, Rules};
use crate::edit::{control, word, Result, Text, Visual};
use crate::motion::{blank, first, Pos};
use bu_lines::Columns;
use bu_screen::Key;

/// One of the keys of cinkeys.
struct Trigger<'a> {
    /// The key is not typed, and only indents the line.
    only: bool,
    /// The line is indented before the key.
    early: bool,
    /// Only blanks may be in front of it.
    first: bool,
    on: On<'a>,
}

enum On<'a> {
    Key(Key),
    /// A new line below, or above.
    Below,
    Above,
    Else,
    Label,
    /// The end of a word, and whether its case counts.
    Word(&'a [u8], bool),
}

impl<'a> Trigger<'a> {
    fn read(mut item: &'a [u8]) -> Option<Self> {
        let mut take = |mark: u8| {
            let there = item.first() == Some(&mark) && item.len() > 1;
            item = &item[usize::from(there)..];
            there
        };
        let (only, early, first) = (take(b'!'), take(b'*'), take(b'0'));
        let on = match item {
            b"o" => On::Below,
            b"O" => On::Above,
            b"e" => On::Else,
            b":" => On::Label,
            [b'=', b'~', word @ ..] if !word.is_empty() => On::Word(word, false),
            [b'=', word @ ..] if !word.is_empty() => On::Word(word, true),
            [b'^', key] => On::Key(Key::Byte(control(*key))),
            [b'<', name @ .., b'>'] if !name.is_empty() => On::Key(match name {
                [key] => Key::Byte(*key),
                _ if name.eq_ignore_ascii_case(b"return") || name.eq_ignore_ascii_case(b"cr") => {
                    Key::Enter
                }
                _ if name.eq_ignore_ascii_case(b"tab") => Key::Byte(b'\t'),
                _ => return None,
            }),
            [key] => On::Key(Key::Byte(*key)),
            _ => return None,
        };
        Some(Self {
            only,
            early,
            first,
            on,
        })
    }
}

impl Visual {
    fn rules(&self) -> Rules {
        let columns = Columns {
            list: false,
            ..self.columns()
        };
        let list = |name| self.editor.value(name).split(|&b| b == b',');
        let mut rules = Rules::new(columns, self.editor.shift_width());
        rules.words = list("cinwords").map(<[u8]>::to_vec).collect();
        rules.scopes = list("cinscopedecls").map(<[u8]>::to_vec).collect();
        rules.set_lengths(self.editor.value("cinoptions"));
        rules
    }

    /// What the lines in front of a line leave open.
    fn reader(&self, row: usize) -> Reader {
        let mut reader = Reader::new(self.rules());
        for at in Reader::start(row, |at| self.line(at))..row {
            reader.read(self.line(at), self.lines_below(at));
        }
        reader
    }

    fn lines_below(&self, row: usize) -> impl Iterator<Item = &[u8]> {
        (row + 1..=self.end()).map(|row| self.line(row))
    }

    /// The operator =: give lines the indent of C, or send them to the program of equalprg.
    pub(crate) fn reindent(&mut self, from: usize, to: usize) -> Result<()> {
        let program = self.editor.value("equalprg").to_vec();
        if !program.is_empty() {
            let line = [format!("{from},{to}!").as_bytes(), &program[..]].concat();
            let mut out = Vec::new();
            self.locate();
            self.run_command(|editor| editor.command(&line, &mut std::io::empty(), &mut out))?;
            self.pos = Pos::new(from, 0);
            self.pos.col = first(self.line(from));
            let note = self.editor.take_note();
            if !note.is_empty() {
                self.say(note);
            }
            return Ok(());
        }
        let mut reader = self.reader(from);
        let mut lines = Vec::with_capacity(to + 1 - from);
        let mut same = true;
        for row in from..=to {
            if bu_lines::interrupted() {
                return Err("Interrupted");
            }
            let line = self.line(row);
            let text = &line[line.iter().take_while(|b| blank(b)).count()..];
            let indent = reader.indent(text, self.lines_below(row)).unwrap_or(0);
            let new = [self.editor.gap(0, indent).as_slice(), text].concat();
            reader.read(&new, self.lines_below(row));
            same &= new == line;
            lines.push(Text::from(new));
        }
        if same {
            self.editor.buffer.touch_lines(from, to);
        } else {
            self.editor.buffer.edit(from - 1, lines.len(), lines)?;
        }
        self.editor.buffer.span_lines(from, to);
        self.pos = Pos::new(from, first(self.line(from)));
        let rows = to + 1 - from;
        if rows > self.editor.num("report") {
            let s = if rows == 1 { "" } else { "s" };
            self.say(format!("{rows} line{s} indented "));
        }
        Ok(())
    }

    /// Whether cindent indents what is typed.
    pub(crate) fn indents_code(&self) -> bool {
        self.editor.flag("cindent")
    }

    /// Give the line that is typed the indent of C. The cursor stays at its character.
    pub(crate) fn indent_typed(&mut self) -> Result<()> {
        let Pos { row, col } = self.pos;
        let line = self.line(row).to_vec();
        let old = line.iter().take_while(|b| blank(b)).count();
        let text = &line[old..];
        let reader = self.reader(row);
        let indent = match text {
            // A new line goes where a statement would.
            b"" => reader.indent(b"x", self.lines_below(row)),
            _ => reader.indent(text, self.lines_below(row)),
        };
        let blanks = self.editor.gap(0, indent.unwrap_or(0));
        let start = &mut self.insertion.start;
        if start.row == row {
            start.col = start.col.saturating_sub(old) + blanks.len();
        }
        let empty = text.is_empty();
        self.pos.col = col.saturating_sub(old) + blanks.len();
        if blanks != line[..old] {
            let new = [blanks.as_slice(), text].concat();
            self.editor.buffer.edit(row - 1, 1, vec![new.into()])?;
        }
        self.insertion.indented = empty && !blanks.is_empty();
        Ok(())
    }

    /// A line that a command or Enter has opened gets its indent, if cinkeys says so.
    pub(crate) fn indent_opened(&mut self, below: bool) -> Result<()> {
        self.insertion.own_indent = false;
        let keys = self.editor.value("cinkeys").to_vec();
        let mut keys = keys.split(|&b| b == b',').filter_map(Trigger::read);
        let opens = |on: &On<'_>| match below {
            true => matches!(on, On::Below),
            false => matches!(on, On::Above),
        };
        match self.indents_code() && keys.any(|key| opens(&key.on)) {
            true => self.indent_typed(),
            false => Ok(()),
        }
    }

    /// Indent the line for a key that cinkeys names. Before the key is typed this says
    /// whether it is only for that.
    pub(crate) fn indent_for(&mut self, key: &Key, before: bool) -> Result<bool> {
        if !self.indents_code() {
            return Ok(false);
        }
        let own = self.insertion.own_indent;
        let line = self.line(self.pos.row);
        let typed = &line[..self.pos.col];
        let blanks = typed.iter().take_while(|b| blank(b)).count();
        let text = &typed[blanks..];
        let names = self.editor.value("cinkeys");
        let mut only = false;
        let mut found = false;
        for trigger in names.split(|&b| b == b',').filter_map(Trigger::read) {
            if before != (trigger.only || trigger.early) {
                continue;
            }
            let alone = text.len() == usize::from(!before);
            let fits = match &trigger.on {
                On::Key(wanted) => wanted == key && (!trigger.first || alone),
                On::Else => *key == Key::Byte(b'e') && text == b"else",
                On::Label => {
                    // The second colon of a name such as a::b takes the label back.
                    let label = text.ends_with(b"::") || self.rules().is_label(text);
                    *key == Key::Byte(b':') && label
                }
                On::Word(wanted, exact) => {
                    let start = text.len().checked_sub(wanted.len());
                    start.is_some_and(|start| {
                        let end = &text[start..];
                        let same = match exact {
                            true => end == *wanted,
                            false => end.eq_ignore_ascii_case(wanted),
                        };
                        let whole = start == 0 || !trigger.first && !word(text[start - 1]);
                        same && whole && matches!(key, Key::Byte(b) if Some(b) == wanted.last())
                    })
                }
                On::Below | On::Above => false,
            };
            if fits {
                found = true;
                only |= trigger.only;
            }
        }
        if found && (!own || only) {
            self.indent_typed()?;
        }
        Ok(only)
    }
}
