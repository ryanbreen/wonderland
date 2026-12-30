//! The screen under a box, the window and the buttons that every box has, and its keys.
use crate::{
    config::{Config, Does, Part},
    options::{Code, Common, Flag},
    text::{Line, Text},
    texts::{File, Tail},
};
use bu_boxes::{
    feed::Load,
    grid::{CORNERS, HORIZONTAL, TEE_LEFT, TEE_RIGHT, VERTICAL},
    text::{cut, visible, width},
    Area, Got, Grid, Key, Stage, Style,
};
use std::{
    ffi::OsStr,
    io,
    time::{Duration, Instant},
};

/// How a box ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum End {
    Button(Code),
    Escape,
    Timeout,
    /// The terminal is gone, or a signal asks for the end.
    Gone(Option<i32>),
}

/// What became of a file for a box.
pub enum Loaded {
    Text(Vec<u8>),
    Failed(io::Error),
    /// Nobody waited for its end.
    Ended(End),
}

/// How long a file can take before the box looks at the keys.
const PATIENCE: Duration = Duration::from_millis(200);

pub struct View<'a> {
    pub stage: &'a mut Stage,
    /// What lies under the box: the backdrop, and the boxes before it.
    pub base: Grid,
    pub config: &'a Config,
    pub common: &'a Common,
    /// Boxes that go on beside the one that has the keys.
    pub behind: &'a mut Vec<Tail>,
    pub last_key: Option<Key>,
    /// Whether the box is one of help, over the box that it explains.
    pub is_help: bool,
}

pub trait Widget {
    /// The name that bindkey has for it.
    fn name(&self) -> &'static str;
    /// Find a place on a screen of this size.
    fn arrange(&mut self, view: &View);
    fn draw(&mut self, view: &View, grid: &mut Grid);
    fn press(&mut self, view: &View, key: &Key) -> Option<End>;
    fn click(&mut self, _view: &View, _row: usize, _column: usize) -> Option<End> {
        None
    }
    /// Whether only a key ends the box. Else it goes on when the keys of `--input-fd` are over.
    fn needs_keys(&self) -> bool {
        true
    }
    /// How long to wait for a key until `tick`.
    fn pace(&self) -> Option<Duration> {
        None
    }
    /// Time went by. Say whether the box looks different, and whether it is over.
    fn tick(&mut self, _view: &View) -> (bool, Option<End>) {
        (false, None)
    }
    /// Whether the box takes Escape for something of its own.
    fn takes_escape(&self) -> bool {
        false
    }
    fn area(&self) -> Area;
}

impl View<'_> {
    pub fn style(&self, part: Part) -> Style {
        self.config.style(part)
    }

    pub fn is(&self, flag: Flag) -> bool {
        self.common.is(flag)
    }

    pub fn has_shadow(&self) -> bool {
        self.config.shadow && !self.is(Flag::NoShadow)
    }

    /// The screen without boxes.
    pub fn backdrop(&self) -> Grid {
        let style = self.style(Part::Screen);
        let mut grid = Grid::new(self.stage.rows, self.stage.columns, style);
        self.draw_backtitle(&mut grid);
        grid
    }

    pub fn draw_backtitle(&self, grid: &mut Grid) {
        let title = Line::one(&self.common.backtitle, self.common);
        if title.width() == 0 || grid.rows < 2 {
            return;
        }
        let style = self.style(Part::Screen);
        grid.fill(Area::new(0, 0, 2, grid.columns), style);
        let end = grid.columns.saturating_sub(1);
        title.draw(grid, 0, 1, end, style);
        grid.fill_with(
            Area::new(1, 1, 1, end.saturating_sub(1)),
            style,
            self.line(HORIZONTAL),
        );
    }

    /// The shadow of a box, to the right and below. It covers the boxes before this one, and
    /// what is in it stays if both belong together.
    pub fn draw_shadow(&self, grid: &mut Grid, area: Area, columns: usize, keeps: bool) {
        if self.has_shadow() {
            let shadow = self.style(Part::Shadow);
            let right = Area::new(area.top + 1, area.right(), area.rows, columns);
            let below = Area::new(area.bottom(), area.left + columns, 1, area.columns);
            for area in [right, below] {
                match keeps {
                    true => grid.restyle(area, |_| shadow),
                    false => grid.fill(area, shadow),
                }
            }
        }
    }

    /// A character of a frame, as the options want it.
    pub fn line(&self, text: &'static str) -> &'static str {
        match text {
            _ if self.is(Flag::NoLines) => " ",
            HORIZONTAL if self.is(Flag::AsciiLines) => "-",
            VERTICAL if self.is(Flag::AsciiLines) => "|",
            _ if self.is(Flag::AsciiLines) => "+",
            text => text,
        }
    }

    pub fn frame(&self, grid: &mut Grid, area: Area, upper: Part, lower: Part) {
        grid.frame_of(
            area,
            self.style(upper),
            self.style(lower),
            self.line(HORIZONTAL),
            self.line(VERTICAL),
            CORNERS.map(|corner| self.line(corner)),
        );
    }

    /// Draw the box again.
    pub fn show(&mut self, widget: &mut dyn Widget) -> io::Result<()> {
        let grid = self.over(widget);
        self.stage.show(&grid)
    }

    /// The screen has another size, or was not ours for a while.
    fn fit(&mut self, widget: &mut dyn Widget) {
        self.base = self.backdrop();
        let mut behind = std::mem::take(self.behind);
        behind.iter_mut().for_each(|tail| tail.arrange(self));
        *self.behind = behind;
        widget.arrange(self);
    }

    fn limit(&self) -> Option<Duration> {
        let seconds = self.common.timeout;
        (seconds > 0).then(|| Duration::from_secs(seconds))
    }

    /// Show a box over the others until it ends. Each time around, this looks at the keys, the
    /// signals, and the size, at the deadline, and at what goes on in the boxes, so that none of
    /// them keeps the others waiting.
    pub fn run(&mut self, widget: &mut dyn Widget) -> io::Result<End> {
        widget.arrange(self);
        let limit = self.limit().filter(|_| widget.name() != "pause");
        let (mut since, mut ticked) = (Instant::now(), Instant::now());
        // Whether the box looks different, and whether more of its job may wait already.
        let (mut is_new, mut is_busy) = (true, false);
        loop {
            if is_new {
                self.show(widget)?;
            }
            is_new = true;
            let left = limit.map(|limit| limit.saturating_sub(since.elapsed()));
            if left == Some(Duration::ZERO) {
                return Ok(End::Timeout);
            }
            let paces = self.behind.iter().filter_map(Tail::pace);
            let pace = paces.chain(widget.pace()).min();
            let pace = pace.map(|pace| if is_busy { Duration::ZERO } else { pace });
            let tick = pace.map(|pace| pace.saturating_sub(ticked.elapsed()));
            let wait = tick.into_iter().chain(left).min();
            let wait = wait.unwrap_or(Duration::MAX);
            let goes_on = self.stage.is_over && !widget.needs_keys();
            let got = match goes_on {
                true => self.stage.rest(wait)?,
                false => self.stage.read(wait)?,
            };
            match got {
                Got::Timeout => is_new = false,
                Got::End(None) if self.stage.is_over && !widget.needs_keys() => is_new = false,
                Got::Resize => self.fit(widget),
                Got::End(signal) => return Ok(End::Gone(signal)),
                Got::Click(row, column) => {
                    since = Instant::now();
                    if let Some(end) = widget.click(self, row, column) {
                        return Ok(end);
                    }
                }
                Got::Key(key) => {
                    since = Instant::now();
                    if let Some(end) = self.press(widget, key)? {
                        return Ok(end);
                    }
                }
            }
            if pace.is_some_and(|pace| ticked.elapsed() >= pace) {
                ticked = Instant::now();
                let mut behind = std::mem::take(self.behind);
                is_busy = behind
                    .iter_mut()
                    .fold(false, |new, tail| new | tail.tick(self).0);
                *self.behind = behind;
                let (changed, end) = widget.tick(self);
                is_busy |= changed;
                is_new |= is_busy;
                if let Some(end) = end {
                    self.show(widget)?;
                    return Ok(end);
                }
            }
        }
    }

    /// Wait behind a box that ended, as `--sleep` wants it.
    pub fn sleep(&mut self, widget: &mut dyn Widget, end: End) -> io::Result<End> {
        let (start, time) = (Instant::now(), Duration::from_secs(self.common.sleep));
        loop {
            let left = time.saturating_sub(start.elapsed());
            if left.is_zero() || matches!(end, End::Gone(_)) {
                return Ok(end);
            }
            match self.stage.rest(left)? {
                Got::End(signal) => return Ok(End::Gone(signal)),
                Got::Resize => {
                    self.fit(widget);
                    self.show(widget)?;
                }
                _ => {}
            }
        }
    }

    /// Read a file for a box. While it goes on, Escape, a signal, and the deadline end this, and
    /// what is typed waits for the box.
    pub fn load(&mut self, name: &OsStr) -> io::Result<Loaded> {
        let (start, limit) = (Instant::now(), self.limit());
        let mut load = Load::new(name.into());
        let mut wait = PATIENCE;
        loop {
            match load.text(wait) {
                Ok(Some(text)) => return Ok(Loaded::Text(text)),
                Ok(None) if wait == PATIENCE => self.stage.show(&self.base)?,
                Ok(None) => {}
                Err(e) => return Ok(Loaded::Failed(e)),
            }
            wait = Duration::from_millis(20);
            if limit.is_some_and(|limit| start.elapsed() >= limit) {
                return Ok(Loaded::Ended(End::Timeout));
            }
            match self.stage.glance()? {
                Got::Key(Key::Escape) => return Ok(Loaded::Ended(End::Escape)),
                Got::End(signal) => return Ok(Loaded::Ended(End::Gone(signal))),
                Got::Resize => {
                    self.base = self.backdrop();
                    self.stage.show(&self.base)?;
                }
                _ => {}
            }
        }
    }

    fn press(&mut self, widget: &mut dyn Widget, key: Key) -> io::Result<Option<End>> {
        // A terminal in raw mode sends both for the same key.
        let key = if key == Key::Byte(b'\n') {
            Key::Enter
        } else {
            key
        };
        self.last_key = Some(key.clone());
        let key = match self.config.bound(widget.name(), &key) {
            Some(Does::Leave) => Key::Byte(4),
            Some(Does::HelpFile) => Key::Function(1),
            Some(Does::Like(like)) => like.clone(),
            Some(Does::FormNext) => Key::Down,
            Some(Does::FormPrevious) => Key::Up,
            None => key,
        };
        match key {
            Key::Byte(12) => self.stage.refresh(),
            Key::Function(1) if self.common.hfile.is_some() && widget.name() != "help" => {
                return self.show_help(widget);
            }
            Key::Escape if !widget.takes_escape() => return Ok(Some(End::Escape)),
            key => return Ok(widget.press(self, &key)),
        }
        Ok(None)
    }

    /// What the screen shows with a box on it.
    pub fn over(&mut self, widget: &mut dyn Widget) -> Grid {
        let mut grid = self.base.clone();
        grid.cursor_shown = false;
        let mut behind = std::mem::take(self.behind);
        behind
            .iter_mut()
            .for_each(|tail| tail.draw(self, &mut grid));
        *self.behind = behind;
        let under = grid.clone();
        widget.draw(self, &mut grid);
        // The parts of a box that is too small for them never reach over it. Only the help of an
        // item is elsewhere, in the last row.
        let (area, shadow) = (widget.area(), usize::from(self.has_shadow()));
        let own = Area {
            rows: area.rows + shadow,
            columns: area.columns + 2 * shadow,
            ..area
        };
        grid.restore_around(own, usize::from(self.is(Flag::ItemHelp)), &under);
        grid
    }

    fn show_help(&mut self, widget: &mut dyn Widget) -> io::Result<Option<End>> {
        let Some(name) = self.common.hfile.clone() else {
            return Ok(None);
        };
        let base = self.over(widget);
        let base = std::mem::replace(&mut self.base, base);
        let text = match self.load(&name)? {
            Loaded::Text(text) => Ok(text),
            Loaded::Failed(e) => {
                let name = name.to_string_lossy();
                Ok(format!("{name}: {}", bu_diag::file_error(&e)).into_bytes())
            }
            Loaded::Ended(end) => Err(end),
        };
        self.is_help = true;
        let end = match text {
            Ok(text) => self.run(&mut File::for_help(&text, self.common))?,
            Err(end) => end,
        };
        self.is_help = false;
        self.base = base;
        // A new size came to the help alone.
        if (self.base.rows, self.base.columns) != (self.stage.rows, self.stage.columns) {
            self.base = self.backdrop();
            widget.arrange(self);
        }
        Ok(matches!(end, End::Gone(_) | End::Timeout).then_some(end))
    }
}

/// Which buttons a box has.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Set {
    None,
    Ok,
    Exit,
    YesNo,
    OkCancel,
    OkRenameCancel,
}

#[derive(Clone, Default, Debug)]
pub struct Buttons {
    list: Vec<(Code, String)>,
    /// The letter of each, by which it can be chosen.
    letters: Vec<Option<char>>,
    /// Whether the letters are marked.
    pub shows_letters: bool,
    pub at: usize,
    /// Where they were drawn.
    places: Vec<Area>,
    /// `--no-ok`: Enter, and no other key, still means OK, whichever button is active.
    means_ok: bool,
}

/// What a pressed button means is said here alone, for all boxes and all options.
impl Buttons {
    pub fn new(common: &Common, set: Set) -> Self {
        let label = |own: &Option<Vec<u8>>, otherwise: &str| match own {
            Some(own) => visible(own),
            None => otherwise.to_owned(),
        };
        let mut list = Vec::new();
        let (is_yes_no, is_rename) = (set == Set::YesNo, set == Set::OkRenameCancel);
        let has_two = matches!(set, Set::OkCancel | Set::OkRenameCancel);
        let cancels = is_yes_no || has_two && !common.is(Flag::NoCancel);
        // A question always has both of its buttons.
        let means_ok = common.is(Flag::NoOk) && !is_yes_no;
        let ok = match set {
            Set::None => return Self::default(),
            Set::YesNo => label(&common.yes, "Yes"),
            Set::Exit => label(&common.exit, "EXIT"),
            _ => label(&common.ok, "OK"),
        };
        if !means_ok {
            list.push((Code::Ok, ok.clone()));
        }
        if is_rename || common.is(Flag::ExtraButton) {
            let name = if is_rename { "Rename" } else { "Extra" };
            list.push((Code::Extra, label(&common.extra, name)));
        }
        if cancels {
            let own = if is_yes_no {
                &common.no
            } else {
                &common.cancel
            };
            let name = if is_yes_no { "No" } else { "Cancel" };
            list.push((Code::Cancel, label(own, name)));
        }
        if common.is(Flag::HelpButton) {
            list.push((Code::Help, label(&common.help, "Help")));
        }
        // One button is always left.
        if list.is_empty() {
            list.push((Code::Ok, ok));
        }
        let mut letters: Vec<Option<char>> = Vec::new();
        for (_, label) in &list {
            let is_free = |c: &char| c.is_uppercase() && !letters.contains(&Some(*c));
            letters.push(label.chars().find(is_free));
        }
        let first = common.default_button;
        let at = list.iter().position(|b| Some(b.0) == first).unwrap_or(0);
        Self {
            list,
            letters,
            shows_letters: true,
            at,
            places: Vec::new(),
            means_ok,
        }
    }

    /// Whether a list has the keys at first. Then Tab leads to the first button, and no other
    /// one is the default.
    pub fn visits_list(&mut self, common: &Common) -> bool {
        let visits = common.is(Flag::VisitItems);
        if visits {
            self.at = 0;
        }
        visits
    }

    /// Whether a field has the keys at first. A default button takes them.
    pub fn visits_field(&self, common: &Common) -> bool {
        common.default_button.is_none()
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// The end by this button, with a click or its letter.
    pub fn choose(&mut self, button: usize) -> End {
        self.at = button;
        self.end()
    }

    /// The end by the button that is active.
    pub fn end(&self) -> End {
        End::Button(self.list.get(self.at).map_or(Code::Ok, |b| b.0))
    }

    /// The end by a key that presses a button.
    pub fn pressed(&self, key: &Key) -> Option<End> {
        match key {
            Key::Enter if self.means_ok => Some(End::Button(Code::Ok)),
            Key::Enter | Key::Byte(b' ' | 4) => Some(self.end()),
            _ => None,
        }
    }

    /// The columns inside each of them.
    fn inner(&self) -> usize {
        let mut inner = self.list.iter().map(|b| width(&b.1)).max().unwrap_or(0);
        while inner < 5 {
            inner += 2;
        }
        inner
    }

    /// The columns of all of them.
    pub fn columns(&self) -> usize {
        self.len() * (self.inner() + 2)
    }

    pub fn step(&mut self, forward: bool) {
        let count = self.len().max(1);
        self.at = (self.at + if forward { 1 } else { count - 1 }) % count;
    }

    /// The button with this letter.
    pub fn of_letter(&self, key: &Key) -> Option<usize> {
        let &Key::Byte(byte @ 0x21..=0x7e) = key else {
            return None;
        };
        let letter = char::from(byte).to_ascii_uppercase();
        self.letters.iter().position(|l| *l == Some(letter))
    }

    pub fn of_place(&self, row: usize, column: usize) -> Option<usize> {
        self.places.iter().position(|p| p.contains(row, column))
    }

    /// Draw them in the row above the lower line of a window, with one active or none.
    pub fn draw(&mut self, view: &View, grid: &mut Grid, area: Area, active: bool, cursor: bool) {
        self.places.clear();
        let count = self.len();
        if count == 0 || area.rows < 3 {
            return;
        }
        let style = view.style(Part::Dialog);
        let row = area.bottom() - 2;
        // Long ones give way until all of them have a place.
        let most = (area.columns.saturating_sub(count + 1) / count)
            .saturating_sub(2)
            .max(1);
        let inner = self.inner().min(most);
        let free = area.columns.saturating_sub(count * (inner + 2));
        let gap = free / (count + 3);
        let mut left = area.left + (2 * gap).max(1);
        let right = area.right() - 1;
        for (i, (_, label)) in self.list.iter().enumerate() {
            let is_active = active && i == self.at;
            let part = |active, inactive| view.style(if is_active { active } else { inactive });
            let bracket = part(Part::ButtonActive, Part::ButtonInactive);
            let key = part(Part::ButtonKeyActive, Part::ButtonKeyInactive);
            let text = part(Part::ButtonLabelActive, Part::ButtonLabelInactive);
            let label = cut(label, inner);
            let before = (inner - width(label)) / 2;
            grid.put_within(row, left, right, style, " ");
            let mut at = grid.put_within(row, left, right, bracket, "<");
            let blank = " ".repeat(inner);
            at = grid.put_within(row, at, right, bracket, &blank[..before]);
            let first = at;
            let letter = self.letters[i]
                .filter(|_| self.shows_letters)
                .and_then(|c| label.find(c).map(|at| (at, c.len_utf8())));
            let (from, long) = letter.unwrap_or((label.len(), 0));
            at = grid.put_within(row, at, right, text, &label[..from]);
            at = grid.put_within(row, at, right, key, &label[from..from + long]);
            at = grid.put_within(row, at, right, text, &label[from + long..]);
            let rest = (left + 1 + inner).saturating_sub(at);
            at = grid.put_within(row, at, right, text, &blank[..rest.min(inner)]);
            grid.put_within(row, at, right, bracket, ">");
            self.places.push(Area::new(row, left, 1, inner + 2));
            if is_active && cursor {
                let column = if view.is(Flag::CursorOffLabel) {
                    at + 1
                } else {
                    first
                };
                grid.cursor = (row, column.min(right));
                grid.cursor_shown = true;
            }
            left += inner + 2 + gap.max(1);
        }
    }
}

/// The window that all boxes have: its text, its place, and its buttons.
#[derive(Clone)]
pub struct Pane {
    /// As on the command line: 0 is the size that fits, and less than 0 that of the screen.
    height: i64,
    width: i64,
    /// Rows that are added to a height of the command line.
    pub added: usize,
    pub text: Text,
    pub area: Area,
    pub lines: Vec<Line>,
    pub buttons: Buttons,
    /// The first line of the text that is seen.
    pub top: usize,
    /// How many of them are seen.
    pub text_rows: usize,
}

/// What a box has besides its text.
#[derive(Clone, Copy, Debug)]
pub struct Needs {
    /// Rows in a box that finds its own height.
    pub rows: usize,
    /// Columns in a box that finds its own width.
    pub columns: usize,
    /// Rows that the text can never have.
    pub kept: usize,
    /// Whether the text keeps to its own columns in a box that is wider.
    pub snug: bool,
}

impl Pane {
    pub fn new(common: &Common, text: &[u8], height: i64, width: i64, set: Set) -> Self {
        Self {
            height,
            width,
            added: 0,
            text: Text::new(text, common),
            area: Area::new(0, 0, 0, 0),
            lines: Vec::new(),
            buttons: Buttons::new(common, set),
            top: 0,
            text_rows: 0,
        }
    }

    /// Whether the command line leaves the size open: the height, and the width.
    pub fn is_auto(&self) -> (bool, bool) {
        (self.height == 0, self.width == 0)
    }

    /// The columns that a box can have on this screen, and the rows.
    pub fn room(view: &View) -> (usize, usize) {
        let shadow = view.has_shadow();
        let (rows, columns) = (view.stage.rows, view.stage.columns);
        (
            columns.saturating_sub(if shadow { 2 } else { 0 }).max(1),
            rows.saturating_sub(usize::from(shadow)).max(1),
        )
    }

    pub fn arrange(&mut self, view: &View, needs: Needs) {
        let (most_columns, most_rows) = Self::room(view);
        let (columns, least) = match self.width {
            0 => self.fitting_columns(view, needs, most_columns),
            width => (
                usize::try_from(width)
                    .unwrap_or(most_columns)
                    .min(most_columns),
                0,
            ),
        };
        self.lines = self.text.wrap(columns.saturating_sub(4));
        // An empty text takes no row.
        if self.lines.iter().all(|l| l.width() == 0) && self.lines.len() == 1 {
            self.lines.clear();
        }
        let rows = match self.height {
            // The width can have grown for something else than the text.
            0 => (self.lines.len().max(least) + needs.rows).min(most_rows),
            height => {
                let height = usize::try_from(height).unwrap_or(most_rows);
                height.saturating_add(self.added).min(most_rows)
            }
        };
        let room = rows.saturating_sub(needs.kept);
        self.text_rows = self.lines.len().min(room);
        self.scroll_to(self.top);
        let (row, column) = match view.common.begin {
            Some((row, column)) => (
                row.min(view.stage.rows.saturating_sub(1)),
                column.min(view.stage.columns.saturating_sub(1)),
            ),
            None => {
                let shadow = usize::from(view.has_shadow());
                (
                    view.stage.rows.saturating_sub(rows + shadow) / 2,
                    view.stage.columns.saturating_sub(columns + 2 * shadow) / 2,
                )
            }
        };
        self.area = Area::new(row, column, rows, columns);
    }

    /// The columns that go well with the text: about as wide as the aspect ratio wants, and
    /// wide enough for its longest word, the title, and what else is in the box. Also the rows
    /// that the text has in the columns that are its own.
    fn fitting_columns(&self, view: &View, needs: Needs, most: usize) -> (usize, usize) {
        let title = Line::one(&view.common.title, view.common).width();
        let (all, word) = self.text.measure();
        let limit = (all * view.common.aspect).isqrt().max(10).max(word);
        let limit = match needs.snug {
            true => limit,
            false => limit.max(needs.columns.saturating_sub(4)),
        };
        let longest = self.text.0.iter().map(Line::width).max().unwrap_or(0);
        let most_text = most.saturating_sub(4);
        // Text that has to be broken gets two columns more than its longest line then.
        let (text, rows) = if longest > limit && limit <= most_text {
            let lines = self.text.wrap(limit - 2);
            let longest = lines.iter().map(Line::width).max().unwrap_or(0);
            (longest + 2, lines.len())
        } else if longest > 0 {
            let text = longest.min(most_text);
            (text, self.text.wrap(text).len())
        } else {
            (0, 0)
        };
        let buttons = self.buttons.columns() + self.buttons.len().max(3) + 1;
        let columns = (text + 4).max(needs.columns).max(buttons).max(title + 4);
        (columns.min(most), rows)
    }

    pub fn scroll_to(&mut self, top: usize) {
        self.top = top.min(self.lines.len().saturating_sub(self.text_rows));
    }

    /// The window with its text, and the line over its buttons.
    pub fn draw(&self, view: &View, grid: &mut Grid) {
        self.draw_window(view, grid);
        let area = self.area;
        let style = view.style(Part::Dialog);
        let shown = self.lines.iter().skip(self.top).take(self.text_rows);
        for (i, line) in shown.enumerate() {
            let end = area.right().saturating_sub(1);
            line.draw(grid, area.top + 1 + i, area.left + 2, end, style);
        }
    }

    pub fn draw_window(&self, view: &View, grid: &mut Grid) {
        let area = self.area;
        view.draw_shadow(grid, area, 2, view.is_help);
        grid.fill(area, view.style(Part::Dialog));
        view.frame(grid, area, Part::Border, Part::Border2);
        let (title, hline) = (&view.common.title, &view.common.hline);
        let hline = match hline.is_empty() {
            true => Vec::new(),
            false => [b"[", &hline[..], b"]"].concat(),
        };
        let last = area.bottom().saturating_sub(1);
        for (text, row, part) in [
            (title, area.top, Part::Title),
            (&hline, last, Part::Border2),
        ] {
            let line = Line::one(text, view.common);
            let place = area.left + (area.columns.saturating_sub(line.width()) / 2).max(2) - 1;
            line.draw(
                grid,
                row,
                place,
                area.right().saturating_sub(1),
                view.style(part),
            );
        }
        if self.buttons.len() > 0 && area.rows > 3 {
            self.draw_line(view, grid, area.bottom() - 3);
        }
    }

    /// A line across the window.
    pub fn draw_line(&self, view: &View, grid: &mut Grid, row: usize) {
        let area = self.area;
        let line = view.style(Part::Border);
        grid.put(row, area.left, line, view.line(TEE_LEFT));
        let inside = Area::new(row, area.left + 1, 1, area.columns.saturating_sub(2));
        grid.fill_with(inside, line, view.line(HORIZONTAL));
        grid.put(
            row,
            area.right() - 1,
            view.style(Part::Border2),
            view.line(TEE_RIGHT),
        );
    }

    pub fn draw_buttons(&mut self, view: &View, grid: &mut Grid, active: bool, cursor: bool) {
        let area = self.area;
        self.buttons.draw(view, grid, area, active, cursor);
    }
}

/// The mark that there is more, on a frame, whose background it keeps.
pub fn draw_arrow(view: &View, grid: &mut Grid, place: (usize, usize, usize), up: bool) {
    let (row, left, right) = place;
    let (part, mark) = match up {
        true => (Part::UpArrow, "\u{2191}(-)"),
        false => (Part::DownArrow, "\u{2193}(+)"),
    };
    let arrow = view.style(part);
    let style = |frame: Style| Style {
        back: frame.back,
        ..arrow
    };
    let frame = grid.style_at(row, left);
    grid.put_within(row, left, right, style(frame), mark);
}

/// How far a part that scrolls is, on the frame around it.
pub struct Scroll {
    pub top: usize,
    pub seen: usize,
    pub all: usize,
}

impl Scroll {
    fn percent(&self) -> usize {
        match self.all {
            0 => 100,
            all => (self.top + self.seen).min(all) * 100 / all,
        }
    }

    /// The arrows, and the percentage, if not all is seen.
    pub fn draw(&self, view: &View, grid: &mut Grid, area: Area, arrows: usize) {
        self.draw_with(view, grid, area, arrows, self.percent());
    }

    /// The same with another percentage.
    pub fn draw_with(
        &self,
        view: &View,
        grid: &mut Grid,
        area: Area,
        arrows: usize,
        percent: usize,
    ) {
        if self.all <= self.seen || area.rows < 2 {
            return;
        }
        let right = area.right().saturating_sub(1);
        let bottom = area.bottom() - 1;
        let left = area.left + arrows;
        if self.top > 0 {
            draw_arrow(view, grid, (area.top, left, right), true);
        }
        if self.top + self.seen < self.all {
            draw_arrow(view, grid, (bottom, left, right), false);
        }
        let left = area.right().saturating_sub(9).max(area.left + 1);
        let style = view.style(Part::PositionIndicator);
        grid.put_within(bottom, left, right, style, &format!("{percent}%"));
    }

    pub fn draw_percent(&self, view: &View, grid: &mut Grid, row: usize, left: usize, end: usize) {
        let text = format!("{}%", self.percent());
        grid.put_within(row, left, end, view.style(Part::PositionIndicator), &text);
    }

    /// The bar of `--scrollbar`, in the last column inside a frame.
    pub fn draw_bar(&self, view: &View, grid: &mut Grid, area: Area) {
        if !view.is(Flag::Scrollbar) || self.all <= self.seen || self.seen == 0 {
            return;
        }
        let style = view.style(Part::PositionIndicator).reversed();
        let rows = area.rows;
        let thumb = (rows * self.seen).div_ceil(self.all).clamp(1, rows);
        let hidden = self.all - self.seen;
        let first = (rows - thumb) * self.top / hidden;
        for i in 0..rows {
            let is_thumb = (first..first + thumb).contains(&i);
            let mark = if is_thumb { "\u{25ae}" } else { VERTICAL };
            let style = if is_thumb {
                style
            } else {
                view.style(Part::Dialog).reversed()
            };
            grid.put(area.top + i, area.right().saturating_sub(1), style, mark);
        }
    }
}
