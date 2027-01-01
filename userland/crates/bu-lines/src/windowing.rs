//! The functions of the script language for windows and tab pages other than the current one:
//! what they are, how they share the screen, and commands and options in them. Vim's reference
//! manual, builtin.txt; what they answer to what is not there is measured.
use super::{
    builtin::{number, numbers, FIRST_WINDOW},
    editing::{dictionary, item},
    locks::Changes,
    maps::WindowCommand,
    value::Value,
    Editor, Nest, Result, Shape,
};
use std::io::Write;
use Value::{Number, Text};

const NO_WINDOW: &str = "E957: Invalid window number";
const NO_ROW: &str = "E966: Invalid line number:";

/// The windows of a page as winlayout() has them.
fn laid_out(nest: &Nest) -> Value {
    let all = |name: &str, parts: &[Nest]| {
        let parts: Vec<Value> = parts.iter().map(laid_out).collect();
        vec![Text(name.into()), parts.into()].into()
    };
    match nest {
        Nest::Window(id) => vec![Text(b"leaf".to_vec()), number(*id)].into(),
        Nest::Row(parts) => all("row", parts),
        Nest::Column(parts) => all("col", parts),
    }
}

impl Editor {
    /// Make a window the current one.
    pub(crate) fn go_to_window(&mut self, shape: &Shape, out: &mut dyn Write) -> Result<()> {
        self.window_command(WindowCommand::Enter(shape.id), out)?;
        self.typed = true;
        Ok(())
    }
    /// Do something in a window, and come back to the one that is the current one now, whose
    /// cursor, mode, and selection stay as they are. No event comes from going there and back.
    /// Vim's reference manual, win_execute().
    pub(crate) fn in_window_do<T>(
        &mut self,
        shape: &Shape,
        out: &mut dyn Write,
        run: impl FnOnce(&mut Self, &mut dyn Write) -> Result<T>,
    ) -> Result<T> {
        let shapes = self.windows_now(out)?;
        let home = shapes
            .iter()
            .find(|shape| shape.current)
            .map(|shape| shape.id);
        let home = home.or(self.in_popup().then_some(self.window_id));
        let Some(home) = home else {
            return run(self, out);
        };
        if home == shape.id {
            return run(self, out);
        }
        let silent = std::mem::replace(&mut self.events.none, true);
        let within = std::mem::replace(&mut self.visiting, true);
        let went = self.window_command(WindowCommand::Visit(shape.id), out);
        self.visiting = within;
        self.events.none = silent;
        if !went? {
            return Err(NO_WINDOW);
        }
        let result = run(self, out);
        // What an error or an exception is about is still to be said.
        let detail = std::mem::take(&mut self.detail);
        let thrown = self.thrown.take();
        self.events.none = true;
        self.visiting = true;
        let back = self.window_command(WindowCommand::Return, out);
        self.visiting = within;
        self.events.none = silent;
        (self.detail, self.thrown) = (detail, thrown);
        let value = result?;
        back?;
        Ok(value)
    }
    /// An option as a window has it, whether that is the current one or not. This goes nowhere:
    /// a status line can ask while the windows are drawn.
    pub(crate) fn option_there(
        &mut self,
        shape: &Shape,
        option: &[u8],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        self.options_there = None;
        if !shape.current && self.typist.is_some() {
            self.window_command(WindowCommand::Options(shape.id), out)?;
        }
        let Some(there) = self.options_there.take() else {
            return Ok(self.option_in(b"", option));
        };
        let see = |editor: &mut Self| {
            editor.set_window_options(&there);
            editor.option_in(b"", option)
        };
        let own = self.window_options();
        let value = match shape.file == self.number {
            true => see(self),
            false => self.see_options_of(shape.file, see).flatten(),
        };
        self.set_window_options(&own);
        Ok(value)
    }
    pub(crate) fn set_option_there(
        &mut self,
        shape: &Shape,
        option: &[u8],
        value: &Value,
        out: &mut dyn Write,
    ) -> Result<()> {
        let name = [b"l:", option].concat();
        self.may(Changes::Windows)?;
        // Measured: no command waits for an option that is set in another window.
        let silent = self.events.none;
        self.events.none |= !shape.current;
        let done = self.in_window_do(shape, out, |editor, _| editor.set_value(&name, value));
        self.events.none = silent;
        done
    }

    /// Whether a file shows a list of errors, and whether that is a location list.
    pub(crate) fn shows_list(&self, file: usize) -> Option<bool> {
        let list = self.lists.shown_in(file);
        let shown = list.is_some() || self.kind_of(file, "buftype") == b"quickfix";
        shown.then(|| list.is_some_and(|key| key != super::lists::QUICKFIX))
    }
    /// What getwininfo() says of a window.
    fn window_known(&self, shape: &Shape) -> Value {
        dictionary([
            ("winid", number(shape.id)),
            ("winnr", number(shape.number)),
            ("tabnr", number(shape.page)),
            ("bufnr", number(shape.file)),
            (
                "winrow",
                number(shape.corner.0 + 1 - usize::from(shape.bar)),
            ),
            ("wincol", number(shape.corner.1 + 1)),
            ("height", number(shape.height)),
            ("width", number(shape.width)),
            ("topline", number(shape.top)),
            ("botline", number(shape.bottom)),
            ("leftcol", number(shape.left)),
            ("textoff", number(shape.margin)),
            ("winbar", number(usize::from(shape.bar))),
            ("terminal", self.phase_of(shape.file).is_some().into()),
            ("quickfix", self.shows_list(shape.file).is_some().into()),
            (
                "loclist",
                (self.shows_list(shape.file) == Some(true)).into(),
            ),
            ("variables", Value::Dict(self.scope_of(b'w', shape.id))),
        ])
    }
    /// Where a character is on the screen: its row, its first and its last column, and the one
    /// that the cursor has, all from 1.
    fn on_screen(
        &mut self,
        shape: &Shape,
        row: usize,
        col: usize,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let place = |row, col, end, cursor| {
            dictionary([
                ("row", number(row)),
                ("col", number(col)),
                ("endcol", number(end)),
                ("curscol", number(cursor)),
            ])
        };
        self.cells.clear();
        if self.ask && self.typist.is_some() && self.aside.is_none() {
            let find = WindowCommand::Cells {
                window: shape.id,
                row,
                col: col.max(1) - 1,
            };
            self.window_command(find, out)?;
        }
        let [at, first, last, cursor] = self.cells[..] else {
            return Ok(place(0, 0, 0, 0));
        };
        let (top, left) = shape.corner;
        let left = left + 1;
        Ok(place(
            top + at + 1,
            left + first,
            left + last,
            left + cursor,
        ))
    }

    /// The functions of this file.
    pub(crate) fn on_windowing(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        // The last argument can name a window for these, whose cursor it is about then.
        let window = match name {
            b"col" | b"charcol" => given.get(1),
            b"virtcol" => given.get(2),
            b"getcurpos" | b"getcursorcharpos" => given.first(),
            _ => None,
        };
        if let Some(window) = window {
            let nobody = || match name {
                b"getcurpos" | b"getcursorcharpos" => numbers(&[0; 5]),
                _ => Number(0),
            };
            let Some(shape) = self.window_named(window, out)? else {
                return Ok(Some(nobody()));
            };
            let own = given.len() - 1;
            let ask = |editor: &mut Self, out: &mut dyn Write| {
                // The last line of the window is that of its own shape.
                editor.windows_now(out)?;
                match editor.on_editing(name, &given[..own], out)? {
                    None => editor.on_text(name, &given[..own], out),
                    value => Ok(value),
                }
            };
            return self.in_window_do(&shape, out, ask);
        }
        let one = |given: &[Value], at: usize| given.get(at).cloned().unwrap_or(Number(0));
        Ok(Some(match name {
            b"win_execute" => {
                let Some(shape) = self.window_named(&given[0], out)? else {
                    return Ok(Some(Text(Vec::new())));
                };
                self.unlocked()?;
                self.may(Changes::Windows)?;
                let said =
                    |editor: &mut Self, out: &mut dyn Write| editor.said_by(&given[1..], out);
                Text(self.in_window_do(&shape, out, said)?)
            }
            b"win_findbuf" => {
                let file = given[0].number()?;
                let all = self.windows_now(out)?;
                let shows = all.iter().filter(|shape| shape.file as i64 == file);
                numbers(&shows.map(|shape| shape.id).collect::<Vec<_>>())
            }
            b"win_gettype" => {
                let shape = self.window_named(&one(given, 0), out)?;
                let kind = match shape {
                    None => "unknown",
                    Some(shape) if self.popup_for(super::Role::Preview) == Some(shape.id) => {
                        "preview"
                    }
                    Some(shape) if self.popup(shape.id).is_some() => "popup",
                    Some(shape) if shape.current && self.aside.is_some() => "command",
                    Some(shape) if self.is_preview(&shape, out)? => "preview",
                    Some(shape) => match self.shows_list(shape.file) {
                        Some(true) => "loclist",
                        Some(false) => "quickfix",
                        None => "",
                    },
                };
                Text(kind.into())
            }
            b"win_id2tabwin" => {
                let id = given[0].number()?;
                let all = self.windows_now(out)?;
                let found = all.iter().find(|shape| shape.id as i64 == id);
                numbers(&found.map_or([0, 0], |shape| [shape.page, shape.number]))
            }
            b"win_screenpos" => {
                let shape = self.window_named(&given[0], out)?;
                let place = shape.map_or([0, 0], |shape| [shape.corner.0 + 1, shape.corner.1 + 1]);
                numbers(&place)
            }
            b"getwininfo" => {
                let id = given.first().map(Value::number).transpose()?;
                let all = self.windows_now(out)?;
                let wanted = |shape: &&Shape| id.is_none_or(|id| shape.id as i64 == id);
                let popups = self.popup_shapes.iter().filter(|_| id.is_some());
                let known = all.iter().chain(popups).filter(wanted);
                let known: Vec<Value> = known.map(|shape| self.window_known(shape)).collect();
                known.into()
            }
            b"gettabinfo" => {
                let page = given.first().map(Value::number).transpose()?;
                let all = self.windows_now(out)?;
                let pages =
                    (1..=self.tabs.max(1)).filter(|&own| page.is_none_or(|n| n == own as i64));
                let known = pages.map(|page| {
                    let here = all.iter().filter(|shape| shape.page == page);
                    dictionary([
                        ("tabnr", number(page)),
                        (
                            "windows",
                            numbers(&here.map(|shape| shape.id).collect::<Vec<_>>()),
                        ),
                        ("variables", Value::Dict(self.scope_of(b't', page))),
                    ])
                });
                known.collect::<Vec<_>>().into()
            }
            // Vim's reference manual, getwinpos(): a terminal does not say it.
            b"getwinpos" => vec![Number(-1), Number(-1)].into(),
            b"getwinposx" | b"getwinposy" => Number(-1),
            b"winlayout" => {
                let page = match one(given, 0).number()? {
                    0 => self.tab.max(1),
                    page => usize::try_from(page).unwrap_or(0),
                };
                self.nests.clear();
                if self.ask && self.typist.is_some() && self.aside.is_none() {
                    self.window_command(WindowCommand::Nest, out)?;
                }
                if self.nests.is_empty() {
                    self.nests
                        .push(Nest::Window(self.window_id.max(FIRST_WINDOW)));
                }
                let nest = page.checked_sub(1).and_then(|at| self.nests.get(at));
                nest.map_or_else(|| Vec::new().into(), laid_out)
            }
            b"win_move_separator" | b"win_move_statusline" => {
                let by = given[1].number()?;
                let Some(shape) = self.window_named(&given[0], out)? else {
                    return Ok(Some(Number(0)));
                };
                if shape.page != self.tab.max(1) {
                    return Ok(Some(Number(0)));
                }
                let pull = WindowCommand::Pull {
                    window: shape.id,
                    across: name == b"win_move_separator",
                    by: isize::try_from(by).unwrap_or(0),
                };
                Value::from(self.window_command(pull, out)?)
            }
            b"win_splitmove" => {
                let (window, to) = (
                    self.window_named(&given[0], out)?,
                    self.window_named(&given[1], out)?,
                );
                let page = self.tab.max(1);
                let pair = window.zip(to);
                let pair = pair.filter(|(a, b)| a.id != b.id && a.page == page && b.page == page);
                let Some((window, to)) = pair else {
                    return Err(NO_WINDOW);
                };
                let how = one(given, 2);
                let on = |name: &str| item(&how, name).map_or(Ok(false), |on| on.is_true());
                let across = on("vertical")?;
                let below = item(&how, "rightbelow")
                    .map(|on| on.is_true())
                    .transpose()?;
                let usual = match across {
                    true => self.flag("splitright"),
                    false => self.flag("splitbelow"),
                };
                let size = item(&how, "size").map_or(Ok(0), |size| size.number())?;
                let join = WindowCommand::Join {
                    window: window.id,
                    to: to.id,
                    across,
                    after: below.unwrap_or(usual),
                    size: usize::try_from(size).ok().filter(|size| *size > 0),
                };
                self.window_command(join, out)?;
                Number(0)
            }
            b"screenrow" | b"screencol" => {
                let all = self.windows_now(out)?;
                let shape = all.iter().find(|shape| shape.current).cloned();
                let shape = shape.unwrap_or_default();
                number(match name {
                    b"screenrow" => shape.corner.0 + shape.cell.0 + 1,
                    _ => shape.corner.1 + shape.cell.1 + 1,
                })
            }
            b"screenstring" | b"screenchar" | b"screenchars" => {
                let (row, col) = (given[0].number()?, given[1].number()?);
                self.screen_row.clear();
                let before = |at: i64| usize::try_from(at).ok()?.checked_sub(1);
                let place = before(row).zip(before(col));
                if let Some((row, _)) = place.filter(|_| self.ask && self.typist.is_some()) {
                    self.window_command(WindowCommand::Screen(row), out)?;
                }
                let line = std::mem::take(&mut self.screen_row);
                let (width, _) = (self.cols.unwrap_or(80), ());
                let height = self.rows.unwrap_or(24);
                let cell = place.filter(|(row, col)| *row < height && *col < width);
                let cell = cell.map(|(_, col)| self.character_at_column(&line, col));
                let codes = cell
                    .as_ref()
                    .map(|cell| String::from_utf8_lossy(cell).into_owned());
                let codes = codes.map(|text| {
                    text.chars()
                        .map(|c| Number(i64::from(u32::from(c))))
                        .collect::<Vec<_>>()
                });
                match name {
                    b"screenstring" => Text(cell.unwrap_or_default()),
                    b"screenchars" => match codes {
                        Some(codes) if codes.is_empty() => vec![Number(0)].into(),
                        codes => codes.unwrap_or_default().into(),
                    },
                    _ => codes
                        .and_then(|codes| codes.into_iter().next())
                        .unwrap_or(match cell {
                            Some(_) => Number(0),
                            None => Number(-1),
                        }),
                }
            }
            b"screenattr" => {
                let cell = |at: usize| {
                    given[at]
                        .number()
                        .map(|n| usize::try_from(n.saturating_sub(1)).ok())
                };
                let place = cell(0)?.zip(cell(1)?);
                let within = |(row, col): &(usize, usize)| {
                    *row < self.rows.unwrap_or(24) && *col < self.cols.unwrap_or(80)
                };
                let Some((row, col)) = place.filter(within) else {
                    return Ok(Some(Number(-1)));
                };
                self.cells.clear();
                if self.ask && self.typist.is_some() {
                    self.window_command(WindowCommand::ScreenLook { row, col }, out)?;
                }
                number(self.cells.first().copied().unwrap_or(0))
            }
            b"getmousepos" => {
                self.cells.clear();
                if self.ask && self.typist.is_some() && self.aside.is_none() {
                    self.window_command(WindowCommand::Pointer, out)?;
                }
                let names = [
                    "screenrow",
                    "screencol",
                    "winid",
                    "winrow",
                    "wincol",
                    "line",
                    "column",
                    "coladd",
                ];
                let cells = self.cells.iter().copied().chain(std::iter::repeat(0));
                dictionary(names.into_iter().zip(cells.map(number)))
            }
            b"state" => {
                let wanted = given.first().map(Value::text).transpose()?;
                let on = [
                    (b'o', self.mode.starts_with("no")),
                    (b'a', self.menu),
                    (b'x', self.events.runs()),
                    (b'S', true),
                ];
                let on = on
                    .into_iter()
                    .filter(|(_, on)| *on)
                    .map(|(letter, _)| letter);
                let wants = |letter: &u8| wanted.as_ref().is_none_or(|all| all.contains(letter));
                Text(on.filter(wants).collect())
            }
            b"gettabwinvar" => {
                let usual = one(given, 3);
                let usual = if given.len() > 3 {
                    usual
                } else {
                    Text(Vec::new())
                };
                let page = given[0].number()?;
                let Some(shape) = self.window_on(page.max(-1), &given[1], out)? else {
                    return Ok(Some(usual));
                };
                let given = [number(shape.id), given[2].clone(), usual];
                return self.on_windows(b"getwinvar", &given, out);
            }
            b"settabwinvar" => {
                let page = given[0].number()?;
                let Some(shape) = self.window_on(page.max(-1), &given[1], out)? else {
                    return Ok(Some(Number(0)));
                };
                let given = [number(shape.id), given[2].clone(), given[3].clone()];
                return self.on_windows(b"setwinvar", &given, out);
            }
            b"screenpos" => {
                let (row, col) = (given[1].number()?, given[2].number()?);
                let Some(shape) = self.window_named(&given[0], out)? else {
                    return Ok(Some(dictionary([])));
                };
                let row = usize::try_from(row).unwrap_or(0);
                if !(1..=shape.lines.max(1)).contains(&row) {
                    return Err(self.blame(given[1].number()?.to_string().as_bytes(), NO_ROW));
                }
                let col = usize::try_from(col).unwrap_or(0);
                self.on_screen(&shape, row, col, out)?
            }
            _ => return Ok(None),
        }))
    }
}
