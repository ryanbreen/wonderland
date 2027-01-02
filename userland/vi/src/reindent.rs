//! The operator =, and what cindent does to a line while it is typed: Vim's reference
//! manual, change.txt (=) and indent.txt (cinkeys-format).
use crate::cindent::{Reader, Rules};
use crate::edit::{control, word, Result, Text, Visual};
use crate::motion::{blank, first, Pos};
use crate::nesting::Nesting;
use crate::styles::{self, FARTHEST};
use crate::texts::{Ahead, Texts, LONGEST};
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
        // Measured: the last letter of a word is always typed.
        let only = only && !matches!(on, On::Word(..));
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

    /// The indent that C has for a line: cindent().
    pub(crate) fn code_indent(&self, row: usize) -> usize {
        let line = self.line(row);
        let text = &line[line.iter().take_while(|b| blank(b)).count()..];
        let indent = self.reader(row, None).indent(text, self.lines_below(row));
        indent.unwrap_or(0)
    }
    /// What the lines in front of a line leave open. `typed` is the line that is being typed.
    fn reader(&self, row: usize, typed: Option<usize>) -> Reader {
        let mut reader = Reader::new(self.rules());
        let start = Reader::start(row, |at| self.line(at));
        let ahead = Ahead::new(self, typed);
        let mut texts = self.texts(start, &ahead);
        for at in start..row {
            if bu_lines::interrupted() {
                break;
            }
            let line = texts.read(self.line(at), ahead.below(at));
            reader.read(&line, self.lines_below(at));
        }
        reader
    }
    /// The texts of a language that goes by the rules of C or Lisp, after the lines in front of
    /// a line.
    fn texts(&self, row: usize, ahead: &Ahead) -> Texts {
        let mut texts = Texts::new(match self.editor.is_lisp() {
            true => b"lisp",
            false => self.editor.value("filetype"),
        });
        for at in row.saturating_sub(FARTHEST).max(1)..row {
            if bu_lines::interrupted() {
                break;
            }
            texts.read(self.line(at), ahead.below(at));
        }
        texts
    }

    /// The same for Lisp, with these lines as its rules read them, and the first one.
    fn lisp_code(&self, row: usize, ahead: &Ahead) -> (usize, Texts, Vec<Text>) {
        let start = row.saturating_sub(FARTHEST).max(1);
        let (mut texts, mut code) = (Texts::new(b"lisp"), Vec::new());
        for at in start..row {
            if bu_lines::interrupted() {
                break;
            }
            code.push(texts.read(self.line(at), ahead.below(at)).as_ref().into());
        }
        (start, texts, code)
    }

    fn lines_below(&self, row: usize) -> impl Iterator<Item = &[u8]> {
        (row + 1..=self.end()).map(|row| self.line(row))
    }

    /// The rules of the option indentexpr, after the lines in front of a line.
    fn styled(&self, row: usize, ahead: &Ahead) -> Result<Option<styles::Reader>> {
        let kind = self.editor.value("indentexpr");
        if kind.is_empty() || self.editor.is_lisp() {
            return Ok(None);
        }
        let columns = self.rules().columns;
        let reader = styles::Reader::new(kind, columns, self.editor.shift_width());
        let Some(mut reader) = reader else {
            return Ok(None);
        };
        for at in row.saturating_sub(FARTHEST).max(1)..row {
            reader.read(self.line(at), None, ahead.below(at));
            if bu_lines::interrupted() {
                return Err("Interrupted");
            }
        }
        Ok(Some(reader))
    }

    /// Whether indentexpr has an expression of a script, and not the name of one of the rules
    /// here.
    fn asks_indent(&self) -> bool {
        let code = self.editor.value("indentexpr");
        let columns = self.rules().columns;
        let asks = !code.is_empty() && !self.editor.is_lisp();
        asks && styles::Reader::new(code, columns, self.editor.shift_width()).is_none()
    }
    /// The indent that this expression has for a line. The cursor stays where it is.
    fn asked_indent(&mut self, row: usize) -> Result<Option<usize>> {
        let place = self.keep_spot(self.pos);
        self.pos = self.clamp(Pos::new(row, self.pos.col), true);
        let mut indent = None;
        let result = self.run_unseen(|editor| {
            indent = editor.indent_asked(row, &mut std::io::sink())?;
            Ok(())
        });
        self.pos = self.find_spot(place);
        result.map(|()| indent)
    }
    /// Give each of some lines the indent that this expression says, one after the other: that
    /// of one line can go by the ones before it.
    fn reindent_asked(&mut self, from: usize, to: usize) -> Result<()> {
        for row in from..=to {
            if bu_lines::interrupted() {
                return Err("Interrupted");
            }
            let place = self.line_at(row);
            let indent = match self.line(row).is_empty() {
                true => None,
                false => self.asked_indent(row)?,
            };
            if self.editor.buffer.line_id(row) != place.id {
                return Err("The expression changed the text");
            }
            let line = self.line(row);
            let text = &line[line.iter().take_while(|b| blank(b)).count()..];
            let new = match indent {
                // Measured: a line without text has no indent then.
                _ if text.is_empty() => Vec::new(),
                Some(indent) => [self.editor.gap(0, indent).as_slice(), text].concat(),
                None => continue,
            };
            if new != line {
                self.editor.buffer.edit(row - 1, 1, vec![new.into()])?;
            }
        }
        self.end_reindent(from, to);
        Ok(())
    }

    /// Put lines through a program that an option names.
    pub(crate) fn send_lines(&mut self, program: &[u8], from: usize, to: usize) -> Result<()> {
        let line = [format!("{from},{to}!").as_bytes(), program].concat();
        let mut out = Vec::new();
        self.locate();
        self.run_command(|editor| editor.command(&line, &mut std::io::empty(), &mut out))?;
        self.keep_keys();
        self.pos = self.clamp(Pos::new(from, 0), false);
        self.pos.col = first(self.line(self.pos.row));
        let note = self.editor.take_note();
        if !note.is_empty() {
            self.tell(note);
        } else if from < to {
            self.tell([format!(":.,.+{}!", to - from).as_bytes(), program].concat());
        } else {
            self.tell([b":.!", program].concat());
        }
        Ok(())
    }

    /// Give lines the indent of Lisp. Measured: the first of several keeps the one it has.
    fn reindent_lisp(&mut self, from: usize, to: usize) -> Result<()> {
        let mut lines = Vec::with_capacity(to + 1 - from);
        let ahead = Ahead::new(self, None);
        let (start, mut texts, mut code) = self.lisp_code(from, &ahead);
        for row in from..=to {
            if bu_lines::interrupted() {
                return Err("Interrupted");
            }
            let line = self.line(row);
            let text = &line[line.iter().take_while(|b| blank(b)).count()..];
            let within = texts.in_text();
            let new = match text {
                _ if row == from && from < to => line.to_vec(),
                _ if within || line.len() > LONGEST => line.to_vec(),
                [] => Vec::new(),
                text => {
                    let indent = self.editor.lisp_indent(row, start, &code);
                    [self.editor.gap(0, indent).as_slice(), text].concat()
                }
            };
            code.push(texts.read(&new, ahead.below(row)).as_ref().into());
            lines.push(Text::from(new));
        }
        drop(ahead);
        self.put_reindented(from, to, lines)
    }

    /// The operator =: give lines the indent of the language, or that of C, or send them to the
    /// program of equalprg.
    pub(crate) fn reindent(&mut self, from: usize, to: usize) -> Result<()> {
        let program = self.editor.value("equalprg").to_vec();
        if !program.is_empty() {
            return self.send_lines(&program, from, to);
        }
        if self.asks_indent() {
            return self.reindent_asked(from, to);
        }
        if self.editor.is_lisp() {
            return self.reindent_lisp(from, to);
        }
        let ahead = Ahead::new(self, None);
        let mut styled = self.styled(from, &ahead)?;
        let start = if styled.is_some() { 1 } else { from };
        let mut reader = self.reader(start, None);
        let mut texts = self.texts(start, &ahead);
        let columns = self.columns();
        let mut lines = Vec::with_capacity(to + 1 - from);
        for row in from..=to {
            if bu_lines::interrupted() {
                return Err("Interrupted");
            }
            let line = self.line(row);
            let blanks = match &styled {
                Some(reader) => reader.blanks(line),
                None => line.iter().take_while(|b| blank(b)).count(),
            };
            let (blanks, text) = line.split_at(blanks);
            let indented = |indent| [self.editor.gap(0, indent).as_slice(), text].concat();
            let new = match &mut styled {
                Some(reader) => {
                    let was = columns.width(blanks);
                    let long = line.len() > LONGEST;
                    let new = match reader.indent(text, was, false) {
                        _ if long && reader.says_blocks() => line.to_vec(),
                        _ if text.is_empty() && !reader.in_text() => Vec::new(),
                        Some(indent) if !line.is_empty() => indented(indent),
                        _ => line.to_vec(),
                    };
                    reader.read(&new, Some(was), ahead.below(row));
                    // A line that is too long keeps its indent. Those after it get theirs.
                    if long {
                        line.to_vec()
                    } else {
                        new
                    }
                }
                None => {
                    let new = match texts.in_text() || line.len() > LONGEST {
                        true => line.to_vec(),
                        false => {
                            let indent = reader.indent(text, self.lines_below(row));
                            indented(indent.unwrap_or(0))
                        }
                    };
                    let code = texts.read(&new, ahead.below(row));
                    reader.read(&code, self.lines_below(row));
                    new
                }
            };
            lines.push(Text::from(new));
        }
        if matches!(styled, Some(styles::Reader::Yaml(_))) {
            self.keep_nesting(from, to, &mut lines, &ahead)?;
        }
        drop(ahead);
        self.put_reindented(from, to, lines)
    }
    fn put_reindented(&mut self, from: usize, to: usize, lines: Vec<Text>) -> Result<()> {
        if (from..)
            .zip(&lines)
            .all(|(row, new)| self.line(row) == &new[..])
        {
            self.editor.buffer.touch_lines(from, to);
        } else {
            self.editor.buffer.edit(from - 1, lines.len(), lines)?;
        }
        self.end_reindent(from, to);
        Ok(())
    }
    /// Go to the first of the lines that have a new indent, and say how many there are.
    fn end_reindent(&mut self, from: usize, to: usize) {
        self.editor.buffer.span_lines(from, to);
        self.pos = Pos::new(from, first(self.line(from)));
        let rows = to + 1 - from;
        if rows > self.editor.num("report") {
            let s = if rows == 1 { "" } else { "s" };
            self.tell(format!("{rows} line{s} indented "));
        }
    }

    /// Take back the new indents of each entry of a YAML text that would say something else with
    /// them, or whose lines are not certain.
    fn keep_nesting(
        &self,
        from: usize,
        to: usize,
        lines: &mut [Text],
        ahead: &Ahead,
    ) -> Result<()> {
        let start = from.saturating_sub(FARTHEST).max(1);
        let (mut old, mut new) = (Nesting::new(start == 1), Nesting::new(start == 1));
        for row in start..=self.end() {
            if bu_lines::interrupted() {
                return Err("Interrupted");
            }
            let line = self.line(row);
            old.read(line, ahead.below(row));
            if row > to && old.starts() {
                break;
            }
            if row > to + FARTHEST {
                old.doubt();
                break;
            }
            let there = row.checked_sub(from).and_then(|at| lines.get(at));
            new.read(there.map_or(line, |new| new), ahead.below(row));
        }
        old.end();
        for entry in old.changed(&new) {
            for row in (entry.start + start).max(from)..(entry.end + start).min(to + 1) {
                lines[row - from] = self.line(row).into();
            }
        }
        Ok(())
    }

    /// Whether cindent indents what is typed.
    pub(crate) fn indents_code(&self) -> bool {
        self.editor.flag("cindent") && !self.indents_own() && !self.editor.is_lisp()
    }
    /// Whether the rules of Lisp do.
    pub(crate) fn indents_lisp(&self) -> bool {
        self.editor.is_lisp() && self.editor.flag("autoindent")
    }
    /// Whether indentexpr does. With paste nothing changes what is typed.
    pub(crate) fn indents_own(&self) -> bool {
        let own = !self.editor.value("indentexpr").is_empty() && !self.editor.is_lisp();
        own && !self.editor.flag("paste")
    }

    /// The indent of the line with some text by the rules of indentexpr. Without one it keeps
    /// the bytes that it has.
    fn own_indent(&self, reader: &styles::Reader, text: &[u8]) -> Option<usize> {
        let line = self.line(self.pos.row);
        let blanks = line.iter().take_while(|b| blank(b)).count();
        let now = self.columns().width(&line[..blanks]);
        reader.indent(text, now, true)
    }

    /// Give the line that is typed the indent of C. The cursor stays at its character.
    pub(crate) fn indent_typed(&mut self) -> Result<()> {
        let Pos { row, col } = self.pos;
        let ahead = Ahead::new(self, Some(row));
        let within = || self.texts(row, &ahead).in_text();
        if self.line(row).len() > LONGEST || !self.indents_own() && within() {
            return Ok(());
        }
        drop(ahead);
        let asked = match self.asks_indent() {
            true => {
                let indent = self.asked_indent(row)?;
                // The indent stays as it is where the expression has none.
                let Some(indent) = indent else { return Ok(()) };
                Some(indent)
            }
            false => None,
        };
        let line = self.line(row).to_vec();
        let old = line.iter().take_while(|b| blank(b)).count();
        let text = &line[old..];
        let styled = match asked {
            Some(_) => None,
            None => self.styled(row, &Ahead::new(self, Some(row)))?,
        };
        let indent = match (styled, text) {
            _ if asked.is_some() => asked,
            _ if self.editor.is_lisp() => {
                let (start, _, code) = self.lisp_code(row, &Ahead::new(self, Some(row)));
                Some(self.editor.lisp_indent(row, start, &code))
            }
            (Some(reader), _) => match self.own_indent(&reader, text) {
                // A line that no rule moves keeps its blanks as they are.
                None => return Ok(()),
                indent => indent,
            },
            // A new line goes where a statement would.
            // Measured: an open line that is empty is no type of the function under it.
            (None, b"") => self.reader(row, Some(row)).indent(b"x", std::iter::empty()),
            _ => self
                .reader(row, Some(row))
                .indent(text, self.lines_below(row)),
        };
        if bu_lines::interrupted() {
            return Err("Interrupted");
        }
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

    /// A line that a command or Enter has opened gets its indent, if cinkeys says so: by o or
    /// O, or by the key itself, which has made the new line by then.
    pub(crate) fn indent_opened(&mut self, below: bool, entered: bool) -> Result<()> {
        self.insertion.own_indent = false;
        if self.indents_lisp() {
            return self.indent_typed();
        }
        let asks = self.asks_indent();
        let keys = self
            .editor
            .value(if asks { "indentkeys" } else { "cinkeys" })
            .to_vec();
        let mut keys = keys.split(|&b| b == b',').filter_map(Trigger::read);
        let opens = |key: &Trigger<'_>| match key.on {
            On::Below => below,
            On::Above => !below,
            On::Key(Key::Enter) => entered && !key.only && !key.early,
            _ => false,
        };
        let named = asks && !self.editor.flag("paste") || self.indents_code();
        match self.indents_own() && !asks || named && keys.any(|key| opens(&key)) {
            true => self.indent_typed(),
            false => Ok(()),
        }
    }

    /// Indent the line if its first word, with the key, goes elsewhere than without it. Ctrl-F
    /// indents it as it is.
    fn own_indent_for(&mut self, key: &Key, before: bool) -> Result<bool> {
        let asked = *key == Key::Byte(control(b'F'));
        if before || asked {
            if before && asked {
                self.indent_typed()?;
            }
            return Ok(asked);
        }
        let Pos { row, col } = self.pos;
        let typed = &self.line(row)[..col];
        let text = &typed[typed.iter().take_while(|b| blank(b)).count()..];
        let whole = matches!(key, Key::Byte(b':' | b'>' | b'='));
        // The longest word with an indent of its own has 11 letters.
        let short = (1..13).contains(&text.len());
        if self.insertion.own_indent || text.is_empty() || !short && !whole {
            return Ok(false);
        }
        let ahead = Ahead::new(self, Some(row));
        let Some(reader) = self.styled(row, &ahead)? else {
            return Ok(false);
        };
        let less = &text[..crate::motion::prev(text, text.len())];
        let indent = |text| self.own_indent(&reader, text);
        let moves = match (indent(text), indent(less)) {
            (None, _) => false,
            (new, None) => new != Some(self.columns().width(&typed[..col - text.len()])),
            (new, old) => new != old,
        };
        drop(ahead);
        if moves {
            self.indent_typed()?;
        }
        Ok(false)
    }

    /// Indent the line for a key that cinkeys names. Before the key is typed this says
    /// whether it is only for that.
    pub(crate) fn indent_for(&mut self, key: &Key, before: bool) -> Result<bool> {
        let asks = self.indents_own() && self.asks_indent();
        if self.indents_own() && !asks {
            return self.own_indent_for(key, before);
        }
        if !asks && !self.indents_code() {
            return Ok(false);
        }
        let own = self.insertion.own_indent;
        let line = self.line(self.pos.row);
        let typed = &line[..self.pos.col];
        let blanks = typed.iter().take_while(|b| blank(b)).count();
        let text = &typed[blanks..];
        let names = self
            .editor
            .value(if asks { "indentkeys" } else { "cinkeys" });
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
