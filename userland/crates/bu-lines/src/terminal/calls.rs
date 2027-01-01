//! The functions for terminals: Vim's reference manual, terminal-function-details.
use super::{command::colors_in, dump::bits_of, value_of, Editor, Phase, Terminal};
use crate::{
    builtin::{number, numbers, of_line},
    editing::dictionary,
    texts::about,
    value::{Special, Value},
    Result,
};
use bu_mux::{cell::Look, history};
use std::{
    io::Write,
    time::{Duration, Instant},
};
use Value::{Number, Text};

const NO_TERMINAL: &str = "E955: Not a terminal buffer";
const NO_COLORS: &str = "E475: Invalid value for argument \"colors\"";
const NO_LIST: &str = "E1211: List required for argument 2";

fn color_text(value: u32) -> Value {
    Text(format!("#{value:06x}").into_bytes())
}

impl Editor {
    /// The colors that a terminal has where its program names none: of the text, and behind it.
    pub(super) fn ground_values(&mut self, file: usize) -> [u32; 2] {
        let dark = self.value("background") == b"dark";
        let usual = if dark {
            [0xff_ff_ff, 0]
        } else {
            [0, 0xff_ff_ff]
        };
        let Some(terminal) = self.terminals.get(&file) else {
            return usual;
        };
        let group = match &terminal.group[..] {
            b"" => b"Terminal",
            group => group,
        };
        let own = self.colors.for_program(group);
        let palette = terminal.palette();
        [0, 1].map(|at| value_of(own[at], palette).unwrap_or(usual[at]))
    }
    /// The cells of a row, each with its text, its look, and its width.
    fn scraped(terminal: &Terminal, row: usize) -> Vec<(String, Look, u8)> {
        let glyph = |glyph: &bu_mux::cell::Glyph, written: bool| {
            let mut text = String::new();
            if written {
                glyph.push_to(&mut text);
            }
            (text, glyph.look, glyph.width)
        };
        if let Some(dump) = &terminal.dump {
            let row = dump.rows.get(row).into_iter().flatten();
            return row.map(|own| glyph(own, true)).collect();
        }
        if row >= terminal.size().0 {
            return Vec::new();
        }
        let cells = terminal.vt.row(row);
        let glyphs = history::glyphs(&terminal.vt, cells);
        let all = glyphs.iter().zip(cells).filter(|(own, _)| own.width > 0);
        all.map(|(own, cell)| glyph(own, cell.is_written()))
            .collect()
    }
    /// The row that an argument means, from 0: a number, or a dot for the one with the cursor.
    fn row_in(terminal: &Terminal, value: &Value) -> Result<Option<usize>> {
        let number = match value {
            Text(text) if text == b"." => return Ok(Some(terminal.vt.cursor().1)),
            value => value.number()?,
        };
        Ok(usize::try_from(number)
            .ok()
            .and_then(|row| row.checked_sub(1)))
    }

    /// The functions of this file.
    pub(crate) fn on_terminals(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let Some(what) = name.strip_prefix(b"term_") else {
            return Ok(None);
        };
        // Those that are about no terminal that is there.
        match what {
            b"start" => return self.start_terminal(&given[0], given.get(1), out).map(Some),
            b"dumpload" => {
                let name = given[0].text()?;
                return self.show_dump(&name, None, given.get(1), out).map(Some);
            }
            b"dumpdiff" => {
                let (one, two) = (given[0].text()?, given[1].text()?);
                return self
                    .show_dump(&one, Some(&two), given.get(2), out)
                    .map(Some);
            }
            b"list" => {
                let files: Vec<_> = self.terminals.keys().rev().copied().collect();
                return Ok(Some(numbers(&files)));
            }
            b"getattr" => {
                let bits = given[0].number()?;
                let bit = match &given[1].text()?[..] {
                    b"reverse" => 1,
                    b"bold" => 2,
                    b"italic" => 4,
                    b"underline" => 8,
                    b"strike" => 1024,
                    _ => 0,
                };
                return Ok(Some(Number((bits & bit != 0).into())));
            }
            _ => {}
        }
        let file = self.buffer_named(&given[0])?;
        let Some((file, terminal)) =
            file.and_then(|file| Some((file, self.terminals.get_mut(&file)?)))
        else {
            return Ok(Some(match what {
                b"setsize" => return Err(NO_TERMINAL),
                b"setansicolors" if !matches!(given[1], Value::List(_)) => return Err(NO_LIST),
                b"getansicolors" | b"getcursor" | b"getsize" | b"scrape" => Vec::new().into(),
                b"getjob" => Value::Special(Special::Null),
                b"getline" | b"getstatus" | b"gettitle" | b"gettty" => Text(Vec::new()),
                _ => Number(0),
            }));
        };
        Ok(Some(match what {
            b"dumpwrite" => {
                let name = given[1].text()?;
                self.write_dump(file, &name, given.get(2))?;
                Number(0)
            }
            b"getaltscreen" => Number(terminal.vt.alternate_screen().into()),
            b"getansicolors" => {
                let colors = terminal.palette().iter().map(|color| color_text(*color));
                colors.collect::<Vec<_>>().into()
            }
            b"setansicolors" => {
                if !matches!(given[1], Value::List(_)) {
                    return Err(NO_LIST);
                }
                terminal.colors = Some(colors_in(&given[1]).ok_or(NO_COLORS)?);
                self.redrawn = true;
                Number(0)
            }
            b"getcursor" => {
                let vt = &terminal.vt;
                let over = terminal.is_over();
                let (x, y) = vt.cursor();
                let color = match vt.cursor_color() {
                    _ if !terminal.cursor_color.is_empty() => terminal.cursor_color.clone(),
                    Some(color) => {
                        let [r, g, b] = [color.r, color.g, color.b];
                        format!("#{r:02x}{g:02x}{b:02x}").into_bytes()
                    }
                    None => Vec::new(),
                };
                let state = dictionary([
                    ("visible", Number((vt.cursor_visible() || over).into())),
                    ("blink", Number(vt.cursor_blinks().into())),
                    ("shape", Number(vt.cursor_shape().max(1).into())),
                    ("color", Text(color)),
                ]);
                vec![number(y + 1), number(x + 1), state].into()
            }
            b"getjob" => Value::Job(terminal.job.clone()),
            b"getline" => {
                let row = Self::row_in(terminal, &given[1])?;
                let cells = row
                    .map(|row| Self::scraped(terminal, row))
                    .unwrap_or_default();
                let written = cells.iter().rposition(|(text, ..)| !text.is_empty());
                let mut line = String::new();
                for (text, _, width) in &cells[..written.map_or(0, |last| last + 1)] {
                    match text.is_empty() {
                        true => line.extend(std::iter::repeat_n(' ', usize::from(*width))),
                        false => line += text,
                    }
                }
                Text(of_line(line.as_bytes()))
            }
            b"getscrolled" => number(terminal.scrolled()),
            b"getsize" => {
                let (rows, cols) = terminal.size();
                numbers(&[rows, cols])
            }
            b"getstatus" => Text(
                match terminal.phase {
                    Phase::Runs => "running",
                    Phase::Rests => "running,normal",
                    Phase::Over => "finished",
                }
                .into(),
            ),
            b"gettitle" => Text(terminal.title.clone()),
            b"gettty" => {
                if let Some(input) = given.get(1) {
                    let input = input.number()?;
                    if !(0..=1).contains(&input) {
                        return Err(about(input.to_string(), "E475: Invalid argument:"));
                    }
                }
                let job = terminal.job.as_ref();
                Text(job.map_or(Vec::new(), |job| job.tty.clone()))
            }
            b"scrape" => {
                let row = Self::row_in(terminal, &given[1])?;
                let cells = row
                    .map(|row| Self::scraped(terminal, row))
                    .unwrap_or_default();
                let palette = *terminal.palette();
                let ground = self.ground_values(file);
                let cell = |(text, look, width): (String, Look, u8)| {
                    let color =
                        |own, at: usize| color_text(value_of(own, &palette).unwrap_or(ground[at]));
                    dictionary([
                        ("chars", Text(text.into_bytes())),
                        ("fg", color(look.fg, 0)),
                        ("bg", color(look.bg, 1)),
                        ("attr", Number(bits_of(look.attrs).into())),
                        ("width", Number(width.into())),
                    ])
                };
                cells.into_iter().map(cell).collect::<Vec<_>>().into()
            }
            b"sendkeys" => {
                let keys = given[1].text()?;
                self.type_to(file, &keys);
                Number(0)
            }
            b"setapi" => {
                terminal.api = given[1].text()?;
                Number(0)
            }
            b"setkill" => {
                terminal.kill = given[1].text()?;
                Number(0)
            }
            b"setrestore" => {
                let command = given[1].text()?;
                terminal.restore = Some(command).filter(|command| command != b"NONE");
                Number(0)
            }
            b"setsize" => {
                let (rows, cols) = (given[1].number()?, given[2].number()?);
                let old = terminal.size();
                let wanted = |size: i64| usize::try_from(size).ok().filter(|size| *size > 0);
                let (rows, cols) = (wanted(rows), wanted(cols));
                let size = (rows.unwrap_or(old.0), cols.unwrap_or(old.1));
                let size = (size.0.min(super::MOST), size.1.min(super::MOST));
                self.size_terminal(file, size);
                self.fit_windows(file, (rows, cols), out)?;
                if let Some(terminal) = self.terminals.get_mut(&file) {
                    terminal.fixed = Some((size, None));
                }
                Number(0)
            }
            b"wait" => {
                let time = given.get(1).map_or(Ok(10), Value::number)?;
                let end = Instant::now() + Duration::from_millis(time.clamp(0, 600_000) as u64);
                loop {
                    let left = end.saturating_duration_since(Instant::now());
                    if crate::interrupted() || !self.may_run_jobs() {
                        break;
                    }
                    self.rest_with_jobs(left, out);
                    if left.is_zero() {
                        break;
                    }
                }
                Number(0)
            }
            _ => return Ok(None),
        }))
    }
}
