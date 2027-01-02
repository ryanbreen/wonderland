//! What scripts want of the screen: where its windows are, the keys and the command of a
//! mapping, the lines that expressions make, and what the user says to them.
use crate::complete::Prefix;
use crate::select::Select;
use crate::{
    edit::{Result, Visual, EXPRESSION},
    layout::Place,
    motion::{Pos, Shape},
    terminal::Step,
    windows::Window,
};
use bu_lines::{colors::Look, status::Item, Editor, RegisterShape, Shape as Described};
use bu_screen::Key;
use std::io;

/// The key that <Plug> is, the one in front of the number of a script, and <Cmd>. No terminal
/// sends them.
pub(crate) const PLUG: Key = Key::Function(200);
pub(crate) const SCRIPT: Key = Key::Function(201);
pub(crate) const COMMAND: Key = Key::Function(202);

const NO_END: &str = "E1255: <Cmd> mapping must end with <CR>";
/// The identity of the first window, as scripts see it.
pub(crate) const FIRST_WINDOW: usize = 1000;
/// The options whose values are formats.
const FORMATS: [&str; 4] = ["statusline", "rulerformat", "tabline", "titlestring"];

impl Visual {
    /// The mode as mode() names it.
    pub(crate) fn mode_name(&self) -> &'static str {
        match (self.asking, self.inserting, self.anchor) {
            (Some(_), ..) => "c",
            (_, true, _) => {
                let names = match () {
                    () if self.insertion.over_cells() => ["Rv", "Rvx", "Rvc"],
                    () if self.insertion.replacing() => ["R", "Rx", "Rc"],
                    () => ["i", "ix", "ic"],
                };
                let kind = match &self.insertion {
                    insertion if insertion.prefix == Some(Prefix::Any) => 1,
                    insertion if insertion.prefix.is_some() => 0,
                    insertion => usize::from(insertion.completion.is_some()) * 2,
                };
                names[kind]
            }
            (_, _, Some((_, shape))) => {
                let names = match shape {
                    Shape::Lines => ["V", "S", "Vs"],
                    Shape::Block => ["\x16", "\x13", "\x16s"],
                    _ => ["v", "s", "vs"],
                };
                names[match self.select {
                    Select::No => 0,
                    Select::Yes => 1,
                    Select::Once(_) => 2,
                }]
            }
            _ if self.is_operating() => "no",
            // Ctrl-O runs one command from there.
            _ if self.insertion.once.is_some() => match () {
                () if self.insertion.over_cells() => "niV",
                () if self.insertion.replacing() => "niR",
                () => "niI",
            },
            _ => match self.editor.phase() {
                Some(bu_lines::Phase::Runs) => "t",
                Some(bu_lines::Phase::Rests) => "nt",
                _ => "n",
            },
        }
    }

    /// Tell the editor what functions can ask about.
    pub(crate) fn inform(&mut self) {
        self.number_window();
        self.editor.mode = self.drawing.unwrap_or_else(|| self.mode_name());
        self.editor.selected_from = self.anchor.map(|(from, _)| (from.row, from.col));
        let marks = self
            .selected
            .as_ref()
            .map(crate::operate::Selection::past_marks);
        let marks = marks.unwrap_or_default();
        let corners = self.outside.map(|known| known.filter(|_| self.is_free()));
        let [here, start] = corners.map(Option::unwrap_or_default);
        self.editor.beyond =
            [here, start, marks[0], marks[1]].map(|(p, past)| ((p.row, p.col), past));
        let last = self.selected.as_ref().map(|last| last.shape);
        let shape = self.anchor.map(|(_, shape)| shape).or(last);
        self.editor.last_selection = match shape {
            None => "",
            Some(Shape::Lines) => "V",
            Some(Shape::Block) => "\x16",
            Some(_) => "v",
        };
        self.inform_completion();
        self.editor.wild = self.prompt.listing.is_some();
        self.editor.macros[0] = self.recording.as_ref().map(|(name, _)| *name);
        self.editor.typing = self.asking.map(|kind| {
            let at = self.prompt.before_cursor().len();
            (kind, self.prompt.line().to_vec(), at)
        });
    }

    /// The number of the current window that stays its own: win_getid().
    pub(crate) fn window_id(&self) -> usize {
        FIRST_WINDOW + self.windows.current
    }

    /// Do what a function wanted of the window, once the cursor is in its place.
    pub(crate) fn restore_view(&mut self) {
        if let Some((top, fill, left)) = self.editor.view.take() {
            // The window can have another size since it was drawn.
            self.fit();
            self.top = top.clamp(1, self.end());
            self.filled = Some((self.top, fill));
            (self.skip, self.left) = (0, left);
            self.scrolled = Some((self.top, self.pos.row));
            self.aim.resized = false;
            self.aim.part = (0, 0);
            self.take_aim();
        }
    }

    /// Type the keys of feedkeys(), when the keys that called it are done.
    pub(crate) fn type_waiting(&mut self, out: &mut dyn io::Write) {
        // Those that they call for in their turn come after them.
        let mut left = self.editor.keys_to_type.len() + 10_000;
        while self.expansion == 0 && !self.editor.keys_to_type.is_empty() && left > 0 {
            left -= 1;
            let feed = self.editor.keys_to_type.remove(0);
            self.type_fed(feed, out);
        }
        self.editor.keys_to_type.clear();
    }

    /// Whether a key belongs to the command of a mapping with <Cmd>, or stands for a part of a
    /// mapping.
    pub(crate) fn in_command_key(&self, key: &Key) -> bool {
        self.commanding.is_some() || [PLUG, SCRIPT, COMMAND].contains(key)
    }
    /// Take a key of the command of a mapping with <Cmd>. Returns whether it was one.
    pub(crate) fn command_key(&mut self, key: &Key, out: &mut dyn io::Write) -> bool {
        let Some(mut line) = self.commanding.take() else {
            if *key == COMMAND {
                if !self.inserting && self.asking.is_none() && !self.is_operating() {
                    // It is a command like others, which takes the count and the register.
                    self.start_count();
                    (self.count, self.register) = (0, None);
                }
                self.commanding = Some(Vec::new());
            }
            return *key == COMMAND;
        };
        match key {
            Key::Enter => {
                self.run_inside(&line, out);
                return true;
            }
            key if *key == SCRIPT => line.extend_from_slice(b"<SNR>"),
            key => crate::typing::encode(key, &mut line),
        }
        self.commanding = Some(line);
        true
    }
    /// Whether the keys of a mapping ended within its command, which is an error.
    pub(crate) fn end_command_key(&mut self) {
        if self.commanding.take().is_some() {
            self.fail(NO_END);
        }
    }

    /// Run a command without leaving the mode: Vim's reference manual, <Cmd>.
    fn run_inside(&mut self, line: &[u8], out: &mut dyn io::Write) {
        let (start, file) = (self.keep_spot(self.pos), self.editor.number());
        let selecting = self.anchor.is_some();
        let run = |editor: &mut Editor| editor.mapped_command(line, &mut io::empty(), out);
        if let Err(error) = self.run_unseen(run) {
            // Insert mode goes on.
            self.complain(error);
            self.failed = true;
            return;
        }
        self.take_prompt();
        let selected = self.anchor.is_some() && !selecting;
        let start = self.find_spot(start);
        // Measured: one that moves nothing leaves the operator without text, and ends it too.
        if self.is_operating() && self.editor.number() == file {
            let to = self.pos;
            if !selected {
                self.pos = self.clamp(start, false);
            }
            if let Err(error) = self.operate_to(to, out) {
                self.fail(error);
            }
        }
    }

    /// An expression was typed after Ctrl-R or a quotation mark, and =.
    pub(crate) fn take_expression(&mut self, line: Vec<u8>, out: &mut dyn io::Write) -> Result<()> {
        let line_typed = line.clone();
        if !line.is_empty() {
            self.expression = (line, self.editor.is_boxed());
        }
        self.leave_prompt(EXPRESSION, Some(&line_typed), out);
        let rewrites = self.rewrites;
        self.leave_expression();
        self.return_prompt();
        self.watch_mode(out);
        let types = std::mem::take(&mut self.step) == Step::Expression;
        let (line, boxed) = std::mem::take(&mut self.expression);
        let mut text = Vec::new();
        // Vim's reference manual, c_CTRL-R_=: the text cannot change meanwhile.
        let stays = self.asking.is_some();
        // Measured: what is typed goes on as one change, unless the expression changes the text.
        // Then that starts the next one.
        let inserts = self.inserting && !stays;
        let held = inserts && self.editor.buffer.hold(true);
        self.editor.buffer.set_apart(inserts);
        if inserts {
            self.place();
        }
        let result = self.run_unseen(|editor| {
            // Without a new one the last one runs again, maybe outside of the sandbox.
            text = editor.run_stored(boxed, |editor| editor.text_made(&line, stays, out))?;
            Ok(())
        });
        self.editor.buffer.set_apart(false);
        if inserts {
            self.editor.buffer.hold(held);
        }
        self.expression = (line, boxed);
        if let Err(error) = result {
            if self.asking.is_none() && !self.inserting {
                return Err(error);
            }
            // What was typed so far stays.
            self.complain(error);
            return Ok(());
        }
        if rewrites && self.asking.is_some() {
            let at = self.editor.typing.as_ref().filter(|_| self.editor.retyped);
            let at = at.map_or(text.len(), |(_, _, at)| *at);
            self.editor.retyped = false;
            self.take_offers();
            self.prompt.start(text, at);
            return Ok(());
        }
        self.take_prompt();
        self.take_offers();
        if types && self.asking.is_none() {
            self.paste_to_program(&text);
            return Ok(());
        }
        if self.asking.is_some() {
            let mark = |b| if b == b'\n' { b'\r' } else { b };
            self.prompt
                .insert(&text.into_iter().map(mark).collect::<Vec<_>>());
            return Ok(());
        }
        if self.inserting {
            let keys = |b: &u8| *b < b' ' && *b != b'\n' || matches!(b, 127 | 0x80);
            if !self.insertion.plain && text.iter().any(keys) {
                // Vim's reference manual, i_CTRL-R: the text is taken as it would be typed.
                self.following = text;
                return Ok(());
            }
            if !text.is_empty() {
                self.stop_completing();
            }
            return self.type_text(&text);
        }
        let shape = match text.strip_suffix(b"\n") {
            Some(whole) => {
                text = whole.to_vec();
                RegisterShape::Lines
            }
            None => RegisterShape::Chars,
        };
        let lines = text.split(|&b| b == b'\n').map(Into::into).collect();
        self.editor.buffer.set_register(EXPRESSION, lines, shape);
        self.name_register(EXPRESSION);
        Ok(())
    }
    /// Go back to the command line that an expression was typed for, if there was one.
    pub(crate) fn leave_expression(&mut self) {
        (self.asking, self.rewrites) = (None, false);
        if let Some((kind, line, col)) = self.outer.take() {
            self.asking = Some(kind);
            self.prompt.start(line, col);
            self.prompt.language = self.outer_language;
        }
    }

    /// Do something as if another window were the current one, which it is not when that is
    /// done.
    pub(crate) fn in_window<T>(
        &mut self,
        place: &Place,
        act: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        self.in_other(place.id, |vi| {
            vi.resized(place.height, place.width);
            act(vi)
        })
    }
    /// The same for a pop-up window too, whose size is not known yet.
    pub(crate) fn in_other<T>(&mut self, id: usize, act: impl FnOnce(&mut Self) -> T) -> Option<T> {
        self.windows.window(id)?;
        let (current, under) = (self.windows.current, self.windows.under);
        let inserting = std::mem::take(&mut self.inserting);
        let fired = std::mem::take(&mut self.fired);
        let own = self.parked();
        self.windows.put(current, own);
        let window = self.windows.take(id).unwrap_or_default();
        let home = self.editor.swap_text(window.file());
        self.take_place(&window);
        let result = act(self);
        let parked = self.parked();
        self.windows.put(id, parked);
        let own = self.windows.take(current).unwrap_or_default();
        self.windows.under = under;
        self.editor.swap_text(home);
        (self.inserting, self.fired) = (inserting, fired);
        self.take_place(&own);
        Some(result)
    }

    /// The same, also for the current window.
    pub(crate) fn in_window_of<T>(
        &mut self,
        place: &Place,
        act: impl FnOnce(&mut Self) -> Option<T>,
    ) -> Option<T> {
        match place.id == self.windows.current {
            true => act(self),
            false => self.in_window(place, act).flatten(),
        }
    }

    /// Where all windows are, for functions.
    pub(crate) fn describe(&mut self) -> Vec<Described> {
        let ids = self.layout().ids();
        let places = self.places();
        let mut all = Vec::new();
        for (n, id) in ids.into_iter().enumerate() {
            let Some(place) = places.iter().find(|place| place.id == id) else {
                continue;
            };
            let shape = if id == self.windows.current {
                let before = (self.top, self.skip, self.left, self.aim);
                let height = std::mem::replace(&mut self.height, place.height);
                self.editor.update_folds();
                self.follow(self.pos);
                let shape = self.shape(place);
                (self.top, self.skip, self.left, self.aim) = before;
                self.height = height;
                Some(Described {
                    current: true,
                    waits: true,
                    ..shape
                })
            } else {
                self.in_window(place, |vi| {
                    vi.editor.update_folds();
                    vi.shape(place)
                })
            };
            all.extend(shape.map(|shape| Described {
                number: n + 1,
                last: id == self.windows.before,
                ..shape
            }));
        }
        all.extend(self.page_windows());
        all
    }
    fn shape(&self, place: &Place) -> Described {
        Described {
            id: self.window_id(),
            page: self.windows.page + 1,
            file: self.editor.number(),
            height: place.height,
            width: place.width,
            top: self.top,
            fill: self.missing_above(self.top),
            bottom: self.last_shown().min(self.end()),
            left: self.left,
            skip: self.skip,
            lines: self.end(),
            place: (self.pos.row, self.pos.col),
            cell: self.cursor_cell(),
            corner: (place.row + self.tab_rows(), place.col),
            bar: place.bar,
            margin: self.margin(),
            arguments: self.editor.argument_at(),
            folder: self.editor.folder.clone(),
            page_folder: self.editor.page_folder.clone(),
            ..Default::default()
        }
    }
    /// How the windows share each page.
    pub(crate) fn nests(&mut self) -> Vec<bu_lines::Nest> {
        let own = self.layout().nest(FIRST_WINDOW);
        let mut all = self.page_nests();
        match all.get_mut(self.windows.page) {
            Some(page) => *page = own,
            None => all.push(own),
        }
        all
    }
    /// A window of another page.
    pub(crate) fn far_shape(id: usize, page: usize, number: usize, window: &Window) -> Described {
        let (top, row, col) = window.place();
        let (height, width) = window.size();
        Described {
            id: FIRST_WINDOW + id,
            page,
            number,
            file: window.file(),
            height,
            width,
            top,
            bottom: top + height.max(1) - 1,
            place: (row, col),
            arguments: window.arguments(),
            folder: window.folder().clone(),
            ..Default::default()
        }
    }

    /// Work out the lines that options have formats for, with the values of the expressions in
    /// them. What is wrong with one empties its option, as in Vim.
    pub(crate) fn work_out(&mut self, options: &[usize]) {
        if bu_lines::interrupted() {
            // Ctrl-C ended a command, and no expression here. The next screen has new ones.
            return;
        }
        for &which in options {
            let option = FORMATS[which];
            let format = self.editor.value(option);
            if format.is_empty() {
                self.formats[which].clear();
                continue;
            }
            let plain = !format.starts_with(b"%!") && !format.contains(&b'{');
            let mut items = Vec::new();
            let mut result = Ok(());
            let mut make = |editor: &mut Editor| {
                items = editor.format_now(option)?;
                Ok(())
            };
            if plain {
                result = make(&mut self.editor);
            } else {
                self.locate();
                result = result.and_then(|()| self.run_command(make));
                crate::typing::stay(&mut self.editor);
            }
            if let Err(error) = result {
                if option == "titlestring" {
                    // Vim's reference manual, titlestring: it is as it is then.
                    self.formats[which] = vec![Item::Text(self.editor.value(option).to_vec())];
                    continue;
                }
                self.complain(error);
                self.editor.drop_format(option);
            }
            self.formats[which] = items;
        }
    }
    /// The items of such a line.
    pub(crate) fn line_format(&self, option: &str) -> &[Item] {
        let at = FORMATS.iter().position(|name| *name == option);
        at.map_or(&[], |at| &self.formats[at])
    }

    /// The looks that :echohl gave to the parts of the message, each with where it starts.
    pub(crate) fn echoed_looks(&self) -> Option<Vec<(usize, Look)>> {
        let (text, marks) = &self.editor.echoed;
        if *text != self.message || marks.iter().all(|(_, name)| name.is_empty()) {
            return None;
        }
        let look = |name: &Vec<u8>| match &name[..] {
            b"" => Look::NONE,
            name => self.editor.colors.named(name),
        };
        Some(marks.iter().map(|(at, name)| (*at, look(name))).collect())
    }
}

/// The place of a cursor that a command of a motion went to.
impl Visual {
    /// Do what the operator that waits does, up to a place or with a new selection.
    pub(crate) fn operate_to(&mut self, to: Pos, out: &mut dyn io::Write) -> Result<()> {
        if self.anchor.is_some() {
            let (op, _) = self.take_count()?;
            let Some(op) = op else {
                return Ok(());
            };
            return self.operate_selection(op, out);
        }
        let (op, _) = self.take_count()?;
        self.operate_after_search(op, to, Shape::Exclusive)
    }
}
