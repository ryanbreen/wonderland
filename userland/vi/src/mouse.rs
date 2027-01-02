//! The mouse: Vim's reference manual, term.txt (mouse-using) and scroll.txt
//! (scroll-mouse-wheel). How a terminal tells of it is in XTerm Control Sequences, Mouse
//! Tracking.
use crate::edit::{control, Result, Visual};
use crate::layout::Place;
use crate::motion::{next, prev, Pos, Shape, BLANK};
use bu_lines::{RegisterShape, TabCommand, CLICK, MOUSE};
use bu_screen::Key;
use bu_sys::handlers::guard;
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

/// The keys that stand for what the mouse does, in the order of their names in `MOUSE`.
const FIRST: u8 = 220;
/// How many of those are for buttons, with three for each.
const BUTTONS: u8 = 15;

/// The two bytes of such a key in a register or a mapping.
pub(crate) fn name(key: &Key) -> Option<&'static [u8; 2]> {
    let Key::Function(n) = key else { return None };
    let at = usize::from(n.checked_sub(FIRST)?);
    MOUSE.get(at).map(|(_, name)| name)
}
/// The key that has these bytes.
pub(crate) fn named(name: [u8; 2]) -> Option<Key> {
    let at = MOUSE.iter().position(|(_, known)| *known == name)?;
    Some(Key::Function(FIRST + at as u8))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Button {
    Left,
    Middle,
    Right,
    Other,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Act {
    Press(Button),
    Drag(Button),
    Release(Button),
    /// The wheel turned: down or up, or to the right or the left.
    Wheel {
        across: bool,
        on: bool,
    },
}
/// What the mouse did, with the bits of Shift, Alt, and Control, and how many clicks this is
/// the last of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Event {
    pub act: Act,
    held: u8,
    clicks: u8,
}

const SHIFT: u8 = 1;
const ALT: u8 = 2;
const CONTROL: u8 = 4;

impl Event {
    pub fn of(key: &Key) -> Option<Self> {
        let (key, bits) = match key {
            Key::Modified(key, bits) => (&**key, *bits),
            key => (key, 0),
        };
        let Key::Function(n) = key else { return None };
        let n = n.checked_sub(FIRST)?;
        let button = match n / 3 {
            0 => Button::Left,
            1 => Button::Middle,
            2 => Button::Right,
            _ => Button::Other,
        };
        let act = match n {
            0..BUTTONS if n % 3 == 0 => Act::Press(button),
            0..BUTTONS if n % 3 == 1 => Act::Drag(button),
            0..BUTTONS => Act::Release(button),
            15..19 => Act::Wheel {
                across: n > 16,
                on: n % 2 == 0,
            },
            _ => return None,
        };
        Some(Self {
            act,
            held: bits & (SHIFT | ALT | CONTROL),
            clicks: 1 + bits / CLICK % 4,
        })
    }
}

/// A report of a terminal: the bits of what happened, the column and the row from 0, and
/// whether a button was released. Measured: a place before the first one is that.
fn report(bytes: &[u8]) -> Option<(u8, usize, usize, bool)> {
    if let Some([bits, col, row]) = bytes.strip_prefix(b"\x1b[M") {
        // Bytes above 223 columns do not fit, and are no place.
        let bits = bits.checked_sub(32)?;
        let place = |b: u8| usize::from(b).saturating_sub(33);
        let released = bits & 0xc3 == 3;
        return Some((bits, place(*col), place(*row), released));
    }
    let rest = bytes.strip_prefix(b"\x1b[")?;
    let (rest, own) = match rest.strip_prefix(b"<") {
        Some(rest) => (rest, true),
        None => (rest, false),
    };
    let (&last, rest) = rest.split_last()?;
    let mut numbers = std::str::from_utf8(rest).ok()?.split(';');
    let mut number = || {
        let digits = numbers
            .next()
            .filter(|text| text.bytes().all(|b| b.is_ascii_digit()))?;
        // One that is too large is only a large one.
        (!digits.is_empty()).then(|| digits.parse::<usize>().unwrap_or(usize::MAX))
    };
    let (bits, col, row) = (number()?, number()?, number()?);
    let bits = u8::try_from(bits).ok()?;
    let bits = if own { bits } else { bits.checked_sub(32)? };
    let released = match (own, last) {
        (true, b'M' | b'm') => last == b'm',
        (false, b'M') => bits & 0xc3 == 3,
        _ => return None,
    };
    Some((bits, col.saturating_sub(1), row.saturating_sub(1), released))
}

/// What a button that is held has taken hold of.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Grip {
    #[default]
    Nothing,
    /// Text: where it was pressed, whether clicks before the drag selected something, and the
    /// word if that is what they did.
    Text {
        from: Pos,
        selected: bool,
        word: Option<(Pos, Pos)>,
    },
    /// The line below a window, or the one beside it.
    Edge {
        id: usize,
        across: bool,
    },
    Page,
    /// The cursor of the command line.
    Typed,
    /// The top of the rows for messages: where it was pressed, and how many there were.
    Below {
        row: usize,
        rows: usize,
    },
}

#[derive(Default)]
pub(crate) struct Mouse {
    /// The row and the column of the pointer on the screen, from 0.
    pub cell: (usize, usize),
    /// The button that is held, and where it was pressed last, with which keys, how often, and
    /// when.
    button: Option<u8>,
    pressed: Option<(Instant, (u8, u8), (usize, usize), u8)>,
    /// How many rows for messages were asked for before a drag, and how many that made.
    asked: Option<(usize, usize)>,
    /// The window and its first line at that press: a click after it scrolled is the first.
    seen: (usize, usize),
    grip: Grip,
    /// Whether a selection was dragged since it began.
    pub pulled: bool,
    /// A window that gets the cursor when the button is released, unless its line was dragged.
    enters: Option<usize>,
    /// Where the grip saw the pointer last, and whether a line was dragged there.
    held: (usize, usize),
    dragged: bool,
}

impl Mouse {
    /// The key for a report. Presses in one place that follow each other within some time
    /// count as one double, triple, or quadruple click.
    pub fn key(
        &mut self,
        bytes: &[u8],
        (rows, cols): (usize, usize),
        within: Duration,
        seen: impl FnOnce((usize, usize), Event) -> (usize, usize),
    ) -> Option<Key> {
        let (bits, col, row, released) = report(bytes)?;
        // Measured: a place beyond the screen is at its edge.
        self.cell = (
            row.min(rows.saturating_sub(1)),
            col.min(cols.saturating_sub(1)),
        );
        let mut held = (bits >> 2) & 7;
        let which = bits & 0xc3;
        let n = match which {
            // Measured: the end of a turn of the wheel is nothing.
            64..=67 if released => return None,
            64..=67 => {
                // Measured: a click after a turn of the wheel is the first one again.
                self.pressed = None;
                BUTTONS + which - 64
            }
            _ => {
                let button = match which {
                    3 => self.button?,
                    0..=2 => which,
                    128 | 129 => which - 125,
                    _ => return None,
                };
                let part = match (released, bits & 32 != 0) {
                    (true, _) => 2,
                    (_, true) => 1,
                    _ => 0,
                };
                if part == 0 {
                    let event = Event::of(&Key::Modified(
                        Key::Function(FIRST + button * 3).into(),
                        held,
                    ));
                    let (now, seen) = (Instant::now(), seen(self.cell, event?));
                    let again = self.pressed.filter(|&(at, last, cell, _)| {
                        let same = (last, cell) == ((button, held), self.cell) && self.seen == seen;
                        same && now.duration_since(at) < within
                    });
                    self.seen = seen;
                    let clicks = again.map_or(1, |(.., clicks)| clicks % 4 + 1);
                    self.pressed = Some((now, (button, held), self.cell, clicks));
                }
                // One that was not pressed is not released.
                let button = if part == 2 {
                    self.button.and(Some(button))?
                } else {
                    button
                };
                self.button = (part < 2).then_some(button);
                let clicks = self.pressed.filter(|last| last.1 .0 == button);
                held |= clicks.map_or(0, |(.., clicks)| (clicks - 1) * CLICK);
                button * 3 + part
            }
        };
        let key = Key::Function(FIRST + n);
        Some(match held {
            0 => key,
            held => Key::Modified(key.into(), held),
        })
    }
}

/// How the terminal tells of the mouse now, which ends with this.
#[derive(Default)]
pub(crate) struct Reports(&'static [&'static str]);

impl Reports {
    /// Ask for the reports that a kind of terminal has, or for none.
    pub fn set(&mut self, kind: &[u8]) -> io::Result<()> {
        // Clicks, then also moves with a button held, and then how the numbers come.
        let modes: &[&str] = match kind {
            b"xterm" => &["1000"],
            b"xterm2" => &["1000", "1002"],
            b"urxvt" => &["1000", "1002", "1015"],
            b"sgr" => &["1000", "1002", "1006"],
            _ => &[],
        };
        if self.0 == modes {
            return Ok(());
        }
        let mut stdout = io::stdout().lock();
        for mode in self.0.iter().rev() {
            write!(stdout, "\x1b[?{mode}l")?;
        }
        self.0 = &[];
        guard::mouse(!modes.is_empty());
        for mode in modes {
            write!(stdout, "\x1b[?{mode}h")?;
        }
        self.0 = modes;
        stdout.flush()
    }
}

impl Drop for Reports {
    fn drop(&mut self) {
        let _ = self.set(b"");
    }
}

/// What is under the pointer.
enum Spot {
    Nothing,
    Tabs,
    Edge {
        id: usize,
        across: bool,
    },
    /// The row with the menus of a window, and the column there.
    Bar(Place, usize),
    /// The text of a window, and the row and the column in it.
    Text(Place, usize, usize),
}

impl Visual {
    /// Whether the option mouse has a letter for the mode.
    pub(crate) fn takes_mouse(&self) -> bool {
        let letter = match () {
            () if self.pager.is_some() => b'r',
            () if self.asking.is_some() => b'c',
            () if self.inserting => b'i',
            () if self.anchor.is_some() => b'v',
            () => b'n',
        };
        let value = self.editor.value("mouse");
        value.contains(&letter) || letter != b'r' && value.contains(&b'a')
    }

    /// The key for a report.
    pub(crate) fn mouse_key(&mut self, bytes: &[u8]) -> Option<Key> {
        // Nothing is on the screen yet to point at.
        if self.screen.0 == 0 {
            return None;
        }
        let within = Duration::from_millis(self.editor.num("mousetime") as u64);
        let mut mouse = std::mem::take(&mut self.mouse);
        let key = mouse.key(bytes, self.screen, within, |cell, event| {
            let here = (self.windows.current, self.top);
            let Act::Press(button) = event.act else {
                return here;
            };
            // A click in the text of another window goes there.
            let place = match self.spot_at(cell) {
                _ if event.held & SHIFT != 0 => return here,
                Spot::Tabs => return (0, 0),
                Spot::Text(place, ..) if !self.is_extending(button, event.held) => place,
                _ => return here,
            };
            let other = self.windows.others.get(&place.id);
            other.map_or(here, |window| (place.id, window.place().0))
        });
        self.mouse = mouse;
        // Moves count while there is a menu, also without a button.
        let moves = || {
            self.editor
                .pulled
                .is_some()
                .then(|| Key::Function(FIRST + 1))
        };
        key.or_else(moves)
    }

    /// What a program in the current window is told of the mouse, if it happened there: xterm's
    /// number for it, whether a button was released, and the row and the column.
    pub(crate) fn told_of_mouse(&mut self, key: &Key) -> Option<(u8, bool, (usize, usize))> {
        let event = Event::of(key)?;
        let Spot::Text(place, down, across) = self.spot() else {
            return None;
        };
        if place.id != self.windows.current {
            return None;
        }
        let number = |button| match button {
            Button::Left => 0,
            Button::Middle => 1,
            Button::Right => 2,
            Button::Other => 128,
        };
        let (number, released) = match event.act {
            Act::Press(button) => (number(button), false),
            Act::Drag(button) => (number(button) + 32, false),
            Act::Release(button) => (number(button), true),
            Act::Wheel { across, on } => (64 + 2 * u8::from(across) + u8::from(on), false),
        };
        Some((number + event.held * 4, released, (down, across)))
    }

    fn spot(&mut self) -> Spot {
        self.spot_at(self.mouse.cell)
    }
    fn spot_at(&mut self, (row, col): (usize, usize)) -> Spot {
        let tabs = self.tab_rows();
        if row + self.message_rows() >= self.screen.0 {
            return Spot::Nothing;
        }
        let Some(row) = row.checked_sub(tabs) else {
            return Spot::Tabs;
        };
        for place in self.places() {
            let (down, across) = (row.checked_sub(place.row), col.checked_sub(place.col));
            if let Some(across) =
                across.filter(|at| place.bar && row + 1 == place.row && *at < place.width)
            {
                return Spot::Bar(place, across);
            }
            let (Some(down), Some(across)) = (down, across) else {
                continue;
            };
            let id = place.id;
            if down < place.height && across < place.width {
                return Spot::Text(place, down, across);
            }
            if down == place.height && across <= place.width && place.status {
                return Spot::Edge { id, across: false };
            }
            if down < place.height && across == place.width {
                return Spot::Edge { id, across: true };
            }
        }
        Spot::Nothing
    }

    /// What a script can ask of the last place of the pointer: WindowCommand::Pointer.
    pub(crate) fn pointed(&mut self) -> Vec<usize> {
        let (row, col) = self.mouse.cell;
        if let Some(all) = self.popup_pointed() {
            return all;
        }
        let mut all = vec![row + 1, col + 1, 0, 0, 0, 0, 0, 0];
        let (id, down, across, there) = match self.spot() {
            Spot::Nothing | Spot::Tabs | Spot::Bar(..) => return all,
            Spot::Text(place, down, across) => {
                let there = self.in_window_of(&place, |vi| Some(vi.column_at(down, across)));
                (place.id, down, across, there)
            }
            Spot::Edge { id, .. } => {
                let place = self.places().into_iter().find(|place| place.id == id);
                let Some(place) = place else { return all };
                let row = row.saturating_sub(self.tab_rows() + place.row);
                (id, row, col.saturating_sub(place.col), None)
            }
        };
        let window = crate::scripted::FIRST_WINDOW + id;
        let rest = [window, down + 1, across + 1].into_iter();
        let rest = rest.chain(there.unwrap_or_default());
        for (cell, own) in all[2..].iter_mut().zip(rest) {
            *cell = own;
        }
        all
    }

    /// The cell of the screen where the mouse was last.
    pub(crate) fn pointer(&self) -> (usize, usize) {
        self.mouse.cell
    }
    /// The line and the column at a row and a column of the window, and the cells after that.
    pub(crate) fn column_at(&self, down: usize, across: usize) -> [usize; 3] {
        let (at, goal) = self.text_at(down, across);
        let line = self.line(at.row);
        let cell = self.rows_of(at.row).place(line, at.col);
        match goal >= cell.end {
            true => [at.row, line.len() + 1, 0],
            false => [at.row, at.col + 1, goal.saturating_sub(cell.start)],
        }
    }

    /// The character at a row and a column of the window, and the column of the text that is
    /// there. Below the text is its last line.
    fn text_at(&self, down: usize, across: usize) -> (Pos, usize) {
        let rows = self.rows();
        let (mut row, mut rest) = (self.top, down + self.skip);
        while self.line_below(row) <= self.end() && rest >= self.tall(row) {
            rest -= self.tall(row);
            row = self.line_below(row);
        }
        rest = rest.saturating_sub(self.missing_above(row));
        if rest < self.tall(row) {
            rest = rest.saturating_sub(self.texts_above(row));
        }
        if rest >= self.tall(row) {
            // Measured: below the text it is the first row of that line.
            rest = 0;
        }
        let across = across.saturating_sub(self.margin());
        let goal = match rows.wrap {
            true => rest * rows.width + across,
            false => self.left + across,
        };
        let (line, rows) = (self.line(row), self.rows_of(row));
        let past = rows.place(line, line.len()).start <= goal;
        let once = self.insertion.once.is_some();
        let ends = past && (self.inserting || self.anchor.is_some() || once);
        let col = match ends {
            true => line.len(),
            false => rows.at_column(line, goal),
        };
        (Pos::new(row, col), goal)
    }

    /// Whether a row of the window is below the text.
    fn is_below(&self, down: usize) -> bool {
        let tall = self
            .lines(self.top, self.end() + 1)
            .map(|row| self.tall(row));
        let rows = down + self.skip;
        tall.scan(0, |sum, tall| {
            *sum += tall;
            Some(*sum)
        })
        .take_while(|sum| *sum <= rows)
        .count()
            > self.end().saturating_sub(self.top)
    }

    /// How a click counts for what goes after the character there: one that is past the end
    /// of the line, or one that is not on the first cell.
    fn is_beyond(&self, at: Pos, goal: usize) -> (bool, bool) {
        let (line, place) = (
            self.line(at.row),
            self.rows_of(at.row).place(self.line(at.row), at.col),
        );
        (line.is_empty() || goal >= place.end, goal > place.start)
    }

    /// Put the cursor in the text of a window.
    fn point(
        &mut self,
        place: &Place,
        down: usize,
        across: usize,
        out: &mut dyn Write,
    ) -> Result<()> {
        if place.id == self.windows.current {
            self.follow(self.pos);
        }
        self.enter_from(place.id, out)?;
        let (pos, goal) = self.text_at(down, across);
        self.go_there(pos)?;
        self.goal = Some(goal);
        Ok(())
    }
    /// Take the cursor somewhere in the text of the window, and with it what is being typed.
    fn go_there(&mut self, there: Pos) -> Result<()> {
        if !self.inserting {
            self.pos = there;
        } else if self.pos != there {
            self.go_on_from(there)?;
        }
        Ok(())
    }
    pub(crate) fn enter_from(&mut self, id: usize, out: &mut dyn Write) -> Result<()> {
        if id == self.windows.current {
            return Ok(());
        }
        if self.line_window.is_some() {
            return Err(crate::line_window::OPEN);
        }
        // Past the end of the line is only for a selection, and for typing.
        let past = self.inserting || self.insertion.once.is_some();
        self.pos = self.clamp(self.pos, past);
        self.follow(self.pos);
        self.take_aim();
        let seen = self.windows.others.get(&id).map(|window| window.place().0);
        if self.inserting {
            self.leave_off();
        }
        let result = self.enter(id, out);
        if self.inserting {
            self.go_on_at(self.pos);
        }
        self.fit();
        if let Some(top) = seen.filter(|_| self.windows.current == id) {
            // What was there counts, and then scrolloff.
            (self.top, self.scrolled, self.settled) = (top, None, None);
        }
        result
    }

    /// Do what the mouse asks for.
    pub(crate) fn mouse_event(&mut self, event: Event, out: &mut dyn Write) -> Result<()> {
        if self.asking.is_some() {
            self.keys.pop();
            self.point_in_prompt(event);
            return Ok(());
        }
        if self.editor.question().is_some() || self.editor.picks() {
            self.keys.pop();
            return Ok(());
        }
        // Vim's reference manual, g<LeftMouse>: g is for a terminal that keeps Control.
        let goes = self.is_after(b'g');
        let waits = self.is_mid_command() && !self.is_operating() || self.is_operating() && goes;
        let cancels = self.is_taking_a_character() && !self.inserting;
        let mut event = event;
        if goes && matches!(event.act, Act::Press(Button::Left | Button::Right)) {
            event.held |= CONTROL;
            self.reset();
        } else if cancels || waits || !self.inserting && self.is_unknown(event) {
            self.reset();
            return Ok(());
        }
        if self.inserting && self.is_unknown(event) {
            self.keys.pop();
            return Ok(());
        }
        if self.inserting {
            // What it does with what is typed has keys of its own.
            self.keys.pop();
            return self.mouse_in_insertion(event, out);
        }
        // A dot repeats an operator with where the pointer is then, and the mouse as its motion.
        if !self.is_operating() {
            self.keys.clear();
        }
        let result = self.act(event, out);
        self.look_ahead();
        result
    }
    /// Whether a button extends the selection.
    fn is_extending(&self, button: Button, held: u8) -> bool {
        match self.editor.value("mousemodel") {
            b"extend" => button == Button::Right && held & (SHIFT | CONTROL) == 0,
            _ => button == Button::Left && held & ALT != 0 && held & CONTROL == 0,
        }
    }
    /// Measured: a second click with Shift, Alt, or Control does nothing, but for a selection.
    fn is_unknown(&self, event: Event) -> bool {
        let Act::Press(button) = event.act else {
            return false;
        };
        event.clicks > 1 && event.held != 0 && !self.is_extending(button, event.held)
    }

    fn act(&mut self, event: Event, out: &mut dyn Write) -> Result<()> {
        match event.act {
            Act::Wheel { across, on } => {
                if self.is_operating() {
                    // Measured: only a page is a motion then.
                    match event.held {
                        0 => self.reset(),
                        CONTROL if !across => return self.turn_page(on),
                        _ => return self.go_nowhere(),
                    }
                    return Ok(());
                }
                self.reset();
                self.turn_wheel(across, on, event.held);
                Ok(())
            }
            Act::Press(button) => match self.press(button, event, out) {
                // Measured: nothing is said of it.
                Err(crate::line_window::OPEN) => Ok(()),
                result => result,
            },
            Act::Drag(button) | Act::Release(button) => {
                let ends = matches!(event.act, Act::Release(_));
                self.pull(button, ends, out)
            }
        }
    }

    fn mouse_in_insertion(&mut self, event: Event, out: &mut dyn Write) -> Result<()> {
        if self.insertion.quoting() {
            // Measured: a key that asks for another one is forgotten, and the mouse does nothing.
            if matches!(event.act, Act::Press(_)) {
                self.stop_quoting();
            }
            return Ok(());
        }
        if self.completion_key(&Key::Function(FIRST), b"")? {
            return Ok(());
        }
        match event.act {
            Act::Wheel { across, on } => self.turn_in_insertion(across, on, event.held),
            Act::Press(Button::Middle) => self.put_in_insertion(event),
            Act::Press(Button::Left) if event.held == SHIFT => {
                self.turn_in_insertion(false, true, SHIFT)
            }
            Act::Press(button @ (Button::Left | Button::Right)) => {
                let spot = self.spot();
                let model = self.editor.value("mousemodel");
                let extends = button == Button::Right && self.selects() && model == b"extend";
                let commands = match button {
                    Button::Left => event.held & CONTROL != 0 && matches!(spot, Spot::Text(..)),
                    _ => event.held & (SHIFT | CONTROL) != 0,
                };
                if commands || extends && !matches!(spot, Spot::Tabs) {
                    let from = self.pos;
                    self.pause_for_command()?;
                    if extends {
                        // A selection can begin past the end of the line.
                        self.pos = from;
                    }
                }
                match self.press(button, event, out) {
                    Err(why) if self.inserting => self.refuse(why),
                    result => result,
                }
            }
            Act::Drag(button) | Act::Release(button) => {
                self.pull(button, matches!(event.act, Act::Release(_)), out)
            }
            Act::Press(Button::Other) => Ok(()),
        }
    }

    /// Vim's reference manual, i_CTRL-R_CTRL-O: the middle button does the same.
    fn put_in_insertion(&mut self, event: Event) -> Result<()> {
        if event.held != 0 {
            return Ok(());
        }
        for b in [control(b'R'), control(b'O'), b'"'] {
            self.keys.push(Key::Byte(b));
            self.input_key(Key::Byte(b), &[b])?;
        }
        Ok(())
    }

    fn turn_in_insertion(&mut self, across: bool, on: bool, held: u8) -> Result<()> {
        let before = self.pos;
        let other = self.above_other().is_some();
        self.turn_wheel(across, on, held);
        // The insertion goes on where the cursor had to go.
        let there = std::mem::replace(&mut self.pos, before);
        if other {
            // Measured: turning it over another window ends the insertion here all the same.
            return self.go_on_from(there);
        }
        self.go_there(there)
    }

    /// Vim's reference manual, fold-foldcolumn: a click there on a closed fold opens it, and
    /// one on an open fold closes that. Returns whether the pointer is on one.
    fn press_on_fold(&mut self, spot: &Spot, out: &mut dyn Write) -> Result<bool> {
        let Spot::Text(place, down, across) = spot else {
            return Ok(false);
        };
        let clicked = self.in_window_of(place, |vi| {
            let width = vi.fold_width();
            if *across >= width || vi.is_below(*down) {
                return None;
            }
            let row = vi.text_at(*down, 0).0.row;
            let fill = vi.fill_chars();
            let sign = vi.fold_column(row, width, &fill).chars().nth(*across);
            let closed = vi.editor.closed_fold(row).is_some();
            match sign {
                Some(c) if closed && c == fill.foldclose => Some((row, b'o')),
                Some(c) if c != ' ' => Some((row, if closed { 0 } else { b'c' })),
                _ => None,
            }
        });
        let Some((row, key)) = clicked else {
            return Ok(false);
        };
        self.take_back();
        if place.id != self.windows.current {
            self.unselect();
            self.enter_from(place.id, out)?;
        }
        if key != 0 {
            self.turn_folds(key, (row, row), 1)?;
        }
        Ok(true)
    }

    fn press(&mut self, button: Button, event: Event, out: &mut dyn Write) -> Result<()> {
        (self.mouse.grip, self.mouse.enters) = (Grip::Nothing, None);
        (self.mouse.held, self.mouse.dragged) = (self.mouse.cell, false);
        self.mouse.pulled &= button != Button::Left;
        if button == Button::Right && event.held & CONTROL != 0 && !self.is_operating() {
            self.take_back();
            return self.command((0, control(b'T')), out);
        }
        if button == Button::Left && event.held == SHIFT {
            // Measured: a page, and not the search that the manual has.
            return self.turn_page(true);
        }
        let spot = self.spot();
        let off_text = matches!(spot, Spot::Edge { .. } | Spot::Nothing);
        if button == Button::Left && self.press_on_fold(&spot, out)? {
            return Ok(());
        }
        let pops = self.editor.value("mousemodel").starts_with(b"popup");
        let beside = matches!(spot, Spot::Edge { .. } | Spot::Nothing | Spot::Bar(..));
        if self.is_operating() && button == Button::Right && event.held == 0 && pops {
            let result = self.open_menu(out);
            self.reset();
            return result;
        }
        if button == Button::Right && event.held & (SHIFT | CONTROL) == 0 && pops && beside {
            self.take_back();
            return self.open_menu(out);
        }
        if let Spot::Bar(place, across) = &spot {
            self.take_back();
            return match button {
                Button::Left => self.press_bar(place, *across, out),
                _ => Ok(()),
            };
        }
        let labels = button == Button::Left || button == Button::Right && event.held & CONTROL == 0;
        if self.is_operating() && !(matches!(spot, Spot::Tabs) && labels) {
            return self.press_as_motion(button, event, spot, out);
        }
        if button == Button::Right && event.held & SHIFT != 0 && off_text {
            // Measured: only what is under the cursor is there to search for.
            self.take_back();
            return self.command((0, b'#'), out);
        }
        if off_text && matches!(event.held, 0 | ALT) {
            // Measured: these act in the window that has the cursor.
            match button {
                Button::Middle if event.held == 0 => return self.put_from_mouse(None, out),
                _ if self.is_extending(button, event.held) => {
                    return self.extend(event.held == ALT, 1)
                }
                _ => {}
            }
        }
        let (place, down, across) = match spot {
            Spot::Text(place, down, across) => (place, down, across),
            Spot::Tabs => {
                self.take_back();
                if self.inserting {
                    self.leave_off();
                }
                if button == Button::Middle && event.held != 0 {
                    return Ok(());
                }
                if button == Button::Middle && self.anchor.is_some() {
                    self.operate_selection(b'y', out)?;
                }
                let result = self.press_tabs(button, event.clicks, out);
                let alone = match button {
                    Button::Left => event.held == 0,
                    _ => event.held != SHIFT,
                };
                if !alone {
                    // Measured: the tab does not follow the pointer then.
                    self.mouse.grip = Grip::Nothing;
                }
                if self.inserting {
                    self.go_on_at(self.pos);
                }
                return result;
            }
            Spot::Edge { id, across } => {
                self.take_back();
                if button == Button::Left && event.held == 0 {
                    if (across || id != self.windows.current) && !self.inserting {
                        // Measured: this ends a selection, and only the line below its own
                        // window does not.
                        self.unselect();
                        self.pos = self.clamp(self.pos, false);
                    }
                    self.mouse.grip = match across {
                        false if self.is_lowest(id) => self.below(),
                        _ => Grip::Edge { id, across },
                    };
                    self.mouse.enters = Some(id);
                }
                return Ok(());
            }
            Spot::Bar(..) | Spot::Nothing => {
                if button == Button::Left && event.held == 0 {
                    self.mouse.grip = self.below();
                    self.mouse.enters = self.window_above().map(|place| place.id);
                    let other = self
                        .mouse
                        .enters
                        .is_some_and(|id| id != self.windows.current);
                    if other && !self.inserting {
                        self.unselect();
                        self.pos = self.clamp(self.pos, false);
                    }
                }
                self.take_back();
                return Ok(());
            }
        };
        let here = place.id == self.windows.current;
        match button {
            Button::Left => {
                if self.is_extending(button, event.held) {
                    return self.extend(true, event.clicks);
                }
                self.take_back();
                if event.held & (SHIFT | CONTROL) == 0 || !here {
                    self.unselect();
                    if !here {
                        let once = self.insertion.once.is_some();
                        self.pos = self.clamp(self.pos, self.inserting || once);
                    }
                }
                self.point(&place, down, across, out)?;
                let key = match event.held {
                    held if held & CONTROL != 0 => 29,
                    held if held & SHIFT != 0 => b'*',
                    held => {
                        self.click(event.clicks, out)?;
                        if held == ALT {
                            // Measured: a drag selects nothing then.
                            self.mouse.grip = Grip::Nothing;
                        }
                        return Ok(());
                    }
                };
                if self.insertion.once.is_some()
                    && self.is_beyond(self.pos, self.goal.unwrap_or(0)).0
                {
                    // The insertion goes on after the end of the line.
                    self.goal = Some(usize::MAX);
                }
                self.pos = self.clamp(self.pos, false);
                self.command((0, key), out)
            }
            Button::Right if event.held & SHIFT != 0 => {
                self.take_back();
                if !here {
                    self.unselect();
                }
                self.point(&place, down, across, out)?;
                self.pos = self.clamp(self.pos, self.anchor.is_some());
                self.command((0, b'#'), out)
            }
            Button::Right => match self.editor.value("mousemodel") {
                b"extend" => self.extend(event.held & ALT != 0, event.clicks),
                b"popup_setpos" => {
                    self.take_back();
                    self.follow(self.pos);
                    let inside = here && self.is_selected(self.text_at(down, across).0);
                    if !inside {
                        self.unselect();
                        self.point(&place, down, across, out)?;
                    }
                    self.open_menu(out)
                }
                _ => {
                    self.take_back();
                    self.open_menu(out)
                }
            },
            Button::Middle if event.held == 0 => {
                self.put_from_mouse(Some((&place, down, across)), out)
            }
            Button::Middle | Button::Other => {
                self.take_back();
                Ok(())
            }
        }
    }

    /// A button after an operator: what the operator is for is up to the pointer.
    fn press_as_motion(
        &mut self,
        button: Button,
        event: Event,
        spot: Spot,
        out: &mut dyn Write,
    ) -> Result<()> {
        let held = event.held;
        let extends = self.editor.value("mousemodel") == b"extend";
        let selects = if extends { Button::Right } else { Button::Left };
        if held & (SHIFT | CONTROL) == 0 && button == selects && (extends || held == ALT) {
            // Measured: as with a selection up to the pointer, or up to the edge of the window.
            let (op, register) = (self.take_count()?.0, self.register);
            self.force = None;
            let shape = if held == ALT {
                Shape::Block
            } else {
                Shape::Inclusive
            };
            self.anchor = Some((self.pos, shape));
            self.pull_text();
            self.goal = None;
            self.register = register;
            return op.map_or(Ok(()), |op| self.operate_selection(op, out));
        }
        if button == Button::Middle && held == 0 {
            self.reset();
            return Ok(());
        }
        let goes = match button {
            Button::Left => true,
            Button::Right => {
                held & (SHIFT | CONTROL) == 0 && self.editor.value("mousemodel") == b"popup_setpos"
            }
            _ => false,
        };
        let Spot::Text(place, down, across) = spot else {
            return self.go_nowhere();
        };
        if !goes {
            return self.go_nowhere();
        }
        if place.id != self.windows.current {
            self.take_back();
            self.pos = self.clamp(self.pos, false);
            return self.point(&place, down, across, out);
        }
        let (op, _) = self.take_count()?;
        self.follow(self.pos);
        let (to, goal) = self.text_at(down, across);
        let to = self.clamp(to, false);
        if let Some(op) =
            op.filter(|_| button == Button::Left && event.clicks > 1 && self.selects())
        {
            // Measured: what these clicks select is what the operator is for.
            (self.pos, self.force) = (to, None);
            self.click(event.clicks, out)?;
            return self.operate_selection(op, out);
        }
        if button == Button::Right {
            return self.apply(op, to, Shape::Exclusive, false);
        }
        // Measured: the character there counts where the pointer is not on its first cell, so
        // also past the end of the line.
        let beyond = goal > self.rows_of(to.row).place(self.line(to.row), to.col).start;
        if beyond && self.line(to.row).is_empty() {
            self.goal = Some(usize::MAX);
        }
        self.apply(
            op,
            to,
            if beyond {
                Shape::Inclusive
            } else {
                Shape::Exclusive
            },
            false,
        )
    }
    /// Run an operator as with a motion that goes nowhere.
    fn go_nowhere(&mut self) -> Result<()> {
        let (op, _) = self.take_count()?;
        self.apply(op, self.pos, Shape::Exclusive, false)
    }

    /// Go a page on or back, also as the motion of an operator.
    fn turn_page(&mut self, on: bool) -> Result<()> {
        if !self.is_operating() {
            self.take_back();
            self.turn_wheel(false, on, SHIFT);
            return Ok(());
        }
        let (op, _) = self.take_count()?;
        let from = self.pos;
        self.turn_wheel(false, on, SHIFT);
        let to = std::mem::replace(&mut self.pos, from);
        self.apply(op, to, Shape::Exclusive, false)
    }

    /// Take back the command that was typed so far. An insertion goes on.
    fn take_back(&mut self) {
        if !self.inserting {
            self.reset();
        }
    }

    /// Whether the option mouse lets the mouse select.
    fn selects(&self) -> bool {
        self.editor.value("mouse").iter().any(|b| b"av".contains(b))
    }

    /// The left button was pressed in the text, where the cursor is now.
    fn click(&mut self, clicks: u8, out: &mut dyn Write) -> Result<()> {
        let from = self.pos;
        if clicks == 2 && !self.inserting && self.editor.is_list() {
            return self.enter_entry(false, out);
        }
        let mut word = None;
        let selected = clicks > 1 && self.selects();
        if selected {
            // Measured: in insert mode there is something past the end of a line.
            let inserting = self.inserting || self.insertion.once.is_some();
            let here = self.clamp(from, inserting);
            let (start, end, shape) = match clicks {
                2 => {
                    // Measured: a click while inserting finds no other bracket.
                    let pair = if inserting { None } else { self.pair_at(here) };
                    let whole = self.word_at(here);
                    // A drag then starts from the bracket alone.
                    word = Some(pair.map_or(whole, |_| (here, here)));
                    let (start, end) = pair.unwrap_or(whole);
                    (start, self.end_after(end), Shape::Inclusive)
                }
                3 => (here, here, Shape::Lines),
                _ => (here, here, Shape::Block),
            };
            self.select_from(start, shape)?;
            self.pos = end;
            if clicks == 2 {
                self.goal = None;
            }
        }
        (self.mouse.grip, self.mouse.pulled) = (
            Grip::Text {
                from,
                selected,
                word,
            },
            false,
        );
        Ok(())
    }

    /// Where the cursor is when a selection ends with a character.
    fn end_after(&self, last: Pos) -> Pos {
        match self.leaves_end() {
            true => Pos::new(last.row, next(self.line(last.row), last.col)),
            false => last,
        }
    }

    /// Start a selection. In insert mode it is as after Ctrl-O.
    fn select_from(&mut self, anchor: Pos, shape: Shape) -> Result<()> {
        if self.inserting {
            self.pause_for_command()?;
        }
        if self.anchor.is_none() {
            self.select_as_for(b"mouse");
        }
        self.anchor = Some((self.clamp(anchor, true), shape));
        self.show_selecting();
        Ok(())
    }

    /// A bracket at a place, and the one that matches it.
    fn pair_at(&mut self, at: Pos) -> Option<(Pos, Pos)> {
        self.line(at.row)
            .get(at.col)
            .filter(|b| b"()[]{}".contains(b))?;
        let before = std::mem::replace(&mut self.pos, at);
        let there = self.motion((0, b'%'), 0, None);
        self.pos = before;
        there.ok().map(|(there, _)| (at, there))
    }
    /// The first and the last character of the word at a place.
    fn word_at(&self, at: Pos) -> (Pos, Pos) {
        let line = self.line(at.row);
        // Measured: the end of a line is a blank.
        let ends = |col: usize| col >= line.len() && !line.is_empty();
        let kind = |col: usize| match ends(col) {
            true => BLANK,
            false => self.kind(Pos::new(at.row, col), false),
        };
        let same = |col: usize| kind(col) == kind(at.col);
        let (mut start, mut end) = (at.col, at.col);
        while start > 0 && same(prev(line, start)) {
            start = prev(line, start);
        }
        while end < line.len() && same(next(line, end)) {
            end = next(line, end);
        }
        (Pos::new(at.row, start), Pos::new(at.row, end))
    }

    fn is_selected(&self, at: Pos) -> bool {
        let Some((anchor, shape)) = self.anchor else {
            return false;
        };
        let (from, to) = self.taken(anchor, shape);
        match shape {
            Shape::Lines => (from.row..=to.row).contains(&at.row),
            Shape::Block => {
                let block = self.block_between(anchor, self.pos, false);
                let part = self.block_part(at.row, block);
                (block.top..=block.bottom).contains(&at.row) && part.contains(&at.col)
            }
            _ => (from..=to).contains(&at),
        }
    }

    /// Make the selection larger or smaller, at the end that is nearer to the pointer, or
    /// start one from the cursor. More clicks take whole words, lines, or a block.
    fn extend(&mut self, block: bool, clicks: u8) -> Result<()> {
        self.reset();
        if self.anchor.is_none() && !self.selects() {
            self.pull_text();
            return Ok(());
        }
        let shape = self.anchor.map_or(Shape::Inclusive, |(_, shape)| shape);
        let shape = if block { Shape::Block } else { shape };
        let before = self.pos;
        let selected = self.anchor;
        self.anchor.get_or_insert((before, shape));
        self.pull_text();
        let (to, goal) = (std::mem::replace(&mut self.pos, before), self.goal);
        self.anchor = selected;
        if !self.mouse.pulled {
            self.scrolled = None;
        }
        let mut other = before;
        if let Some((anchor, _)) = self.anchor {
            other = self.far_end(anchor, to, goal, shape);
        }
        let mut to = to;
        let shape = match clicks {
            2 => {
                let ((first, last), (start, end)) = (self.word_at(to), self.word_at(other));
                let (last, end) = (self.end_after(last), self.end_after(end));
                (other, to) = if to < other {
                    (end, first)
                } else {
                    (start, last)
                };
                if block {
                    Shape::Block
                } else {
                    Shape::Inclusive
                }
            }
            3 => Shape::Lines,
            4 => Shape::Block,
            _ => shape,
        };
        self.select_from(other, shape)?;
        (self.pos, self.goal) = (to, goal);
        self.mouse.grip = Grip::Text {
            from: other,
            selected: true,
            word: None,
        };
        Ok(())
    }

    /// The end of the selection that stays when the other one goes to a place.
    fn far_end(&self, anchor: Pos, at: Pos, goal: Option<usize>, shape: Shape) -> Pos {
        let (from, to) = (anchor.min(self.pos), anchor.max(self.pos));
        if shape == Shape::Block {
            let columns = self.columns();
            let at_col = goal.unwrap_or_else(|| columns.width(&self.line(at.row)[..at.col]));
            let block = self.block_between(anchor, self.pos, false);
            let mid = (
                (block.top + block.bottom) / 2,
                (block.left + block.right) / 2,
            );
            let row = if at.row < mid.0 {
                block.bottom
            } else {
                block.top
            };
            let col = if at_col < mid.1 {
                block.right
            } else {
                block.left
            };
            let line = self.line(row);
            let past = col >= columns.width(line);
            return Pos::new(
                row,
                if past {
                    line.len()
                } else {
                    columns.at_column(line, col)
                },
            );
        }
        if at <= from {
            return to;
        }
        if at >= to {
            return from;
        }
        let nearer_start = match (at.row - from.row, to.row - at.row) {
            (0, 0) => at.col - from.col < to.col - at.col,
            (above, below) if above == below => {
                let from_start = at.col as isize - from.col as isize;
                from_start < to.col as isize - at.col as isize
            }
            (above, below) => above < below,
        };
        if nearer_start {
            to
        } else {
            from
        }
    }

    /// The pointer moved with a button held, or the button is released.
    fn pull(&mut self, button: Button, ends: bool, out: &mut dyn Write) -> Result<()> {
        let grip = match ends {
            true => std::mem::take(&mut self.mouse.grip),
            false => self.mouse.grip,
        };
        let moved = self.mouse.cell != self.mouse.held;
        // Whether it is still on the line that it was pressed on.
        let level = match grip {
            Grip::Edge { across: true, .. } => self.mouse.cell.1 == self.mouse.held.1,
            _ => self.mouse.cell.0 == self.mouse.held.0,
        };
        let dragged = self.mouse.dragged;
        self.mouse.dragged |= !level;
        self.mouse.held = self.mouse.cell;
        if !matches!(button, Button::Left | Button::Right) {
            return Ok(());
        }
        self.mouse.enters = self.mouse.enters.filter(|_| level);
        if let Some(id) = self.mouse.enters.filter(|_| ends) {
            // Measured: the line can be that of another window by then.
            let id = match self.spot() {
                Spot::Edge { id, across: false } => id,
                Spot::Nothing => self.window_above().map_or(id, |place| place.id),
                _ => id,
            };
            let _ = self.enter_from(id, out);
        }
        match grip {
            Grip::Nothing | Grip::Typed => {}
            Grip::Edge { .. } | Grip::Below { .. } if !moved => {}
            // Measured: these go where a report of a move says. Where there was none, a release
            // takes the cursor along.
            Grip::Edge { .. } | Grip::Below { .. } if ends => {
                if let (Spot::Text(place, down, across), false) = (self.spot(), dragged) {
                    return self.point(&place, down, across, out);
                }
            }
            Grip::Edge { id, across } => self.pull_edge(id, across),
            // Measured: the labels of the tabs are no place for it.
            Grip::Below { .. } if self.mouse.cell.0 < self.tab_rows() => {}
            Grip::Below { row, rows } => {
                let rows = (rows + row).saturating_sub(self.mouse.cell.0);
                let before = self.message_rows();
                // Measured: not less than what was asked for in another way.
                let least = self
                    .mouse
                    .asked
                    .filter(|asked| asked.1 == before)
                    .map_or(before, |asked| asked.0);
                self.editor.set_message_rows(rows.max(least));
                // As far as the windows leave them.
                self.editor.set_message_rows(self.message_rows());
                self.mouse.asked = Some((least, self.message_rows()));
                self.windows.early &= self.message_rows() == before;
                self.follow(self.pos);
                self.take_aim();
                self.fit();
            }
            Grip::Page if ends || !moved => {}
            Grip::Page => self.pull_page(out),
            Grip::Text {
                from,
                selected,
                word,
            } => {
                let rests =
                    ends || self.anchor.is_none() || word.is_some_and(|word| word.0 == word.1);
                if rests && !moved {
                    return Ok(());
                }
                if self.anchor.is_none() && !self.selects() {
                    let before = self.pos;
                    self.pull_text();
                    let there = std::mem::replace(&mut self.pos, before);
                    return self.go_there(there);
                }
                // The text can be another one than when the button was pressed.
                let word =
                    word.map(|(start, end)| (self.clamp(start, true), self.clamp(end, true)));
                if self.anchor.is_none() {
                    if selected {
                        // Measured: nothing else is selected once a key has ended that.
                        return Ok(());
                    }
                    // Past the end of the line, or where a key took the cursor since.
                    let still = self.clamp(from, false) == self.clamp(self.pos, false);
                    self.select_from(if still { from } else { self.pos }, Shape::Inclusive)?;
                }
                self.pull_text();
                let tabs = self.tab_rows();
                let current = self.windows.current;
                let places = self.places();
                let place = places.iter().find(|place| place.id == current);
                let above = place.is_some_and(|place| self.mouse.cell.0 <= place.row + tabs);
                if above && self.top > 1 && self.editor.num("scrolloff") > 0 {
                    // Measured: scrolloff waits, but one row shows above the cursor.
                    if self.pos.row == self.top {
                        self.top -= 1;
                        self.scrolled = Some((self.top, self.pos.row));
                    }
                }
                self.mouse.pulled = true;
                if let (Some((start, end)), Some((_, shape))) = (word, self.anchor) {
                    // Whole words, on both sides of the first one.
                    let (first, last) = self.word_at(self.pos);
                    let back = self.pos < start;
                    // Measured: with "exclusive" the first word does not stay in it then.
                    let anchor = if back && !self.leaves_end() {
                        end
                    } else {
                        start
                    };
                    self.anchor = Some((anchor, shape));
                    let last = self.end_after(last);
                    (self.pos, self.goal) = (if back { first } else { last }, None);
                }
            }
        }
        Ok(())
    }

    /// Take the end of the selection to the pointer. Above or below the window the text
    /// scrolls, by as many rows as the pointer is away.
    fn pull_text(&mut self) {
        let (row, col) = self.mouse.cell;
        let tabs = self.tab_rows();
        let current = self.windows.current;
        let places = self.places();
        let Some(place) = places.iter().find(|place| place.id == current) else {
            return;
        };
        let (first, after) = (place.row + tabs, place.row + tabs + self.height);
        self.follow(self.pos);
        // As many rows as the pointer is away, but whole lines, and at least one.
        let (mut away, down) = match row >= after {
            true => (row - after + 1, true),
            false => (first.saturating_sub(row), false),
        };
        let mut moved = false;
        while away > 0
            && if down {
                self.line_below(self.top) <= self.end()
            } else {
                self.top > 1
            }
        {
            let line = if down {
                self.top
            } else {
                self.line_above(self.top)
            };
            let tall = self.tall(line).min(self.height);
            if moved && tall > away {
                break;
            }
            self.top = if down { self.line_below(line) } else { line };
            away = away.saturating_sub(tall);
            moved = true;
        }
        let down = row.clamp(first, after - 1) - first;
        let across = col.saturating_sub(place.col);
        let (pos, goal) = self.text_at(down, across);
        (self.pos, self.goal) = (pos, Some(goal));
        // Measured: scrolloff waits until something else moves the cursor.
        self.scrolled = Some((self.top, pos.row));
    }

    /// The lowest window over the pointer, for the rows of messages.
    fn window_above(&mut self) -> Option<Place> {
        let col = self.mouse.cell.1;
        let places = self.places().into_iter();
        let above = places.filter(|place| (place.col..=place.col + place.width).contains(&col));
        above.max_by_key(|place| (place.row, place.col))
    }
    fn below(&self) -> Grip {
        Grip::Below {
            row: self.mouse.cell.0,
            rows: self.message_rows(),
        }
    }
    /// Whether there is no window below one.
    fn is_lowest(&mut self, id: usize) -> bool {
        let places = self.places();
        let end = |place: &Place| place.row + place.height;
        let own = places.iter().find(|place| place.id == id).map(end);
        own == places.iter().map(end).max()
    }

    /// Drag the line below or beside a window to the pointer.
    fn pull_edge(&mut self, id: usize, across: bool) {
        let (row, col) = self.mouse.cell;
        let row = row.saturating_sub(self.tab_rows());
        let places = self.places();
        let Some(place) = places.iter().find(|place| place.id == id) else {
            return;
        };
        let by = match across {
            true => col as isize - (place.col + place.width) as isize,
            false => row as isize - (place.row + place.height) as isize,
        };
        if by == 0 || !self.windows.are_many() {
            return;
        }
        self.follow(self.pos);
        self.take_aim();
        self.layout().pull(id, across, by);
        self.fit();
    }

    fn press_tabs(&mut self, button: Button, clicks: u8, out: &mut dyn Write) -> Result<()> {
        let (page, closes) = self.label_at(self.mouse.cell.1);
        let count = self.page_count();
        let here = self.windows.page + 1;
        match button {
            Button::Left | Button::Middle | Button::Right if closes && page != Some(0) => {
                let page = page.unwrap_or(here);
                if count > 1 && page <= count {
                    self.on_pages(out, TabCommand::Close { page, force: false })?;
                }
            }
            Button::Left | Button::Middle | Button::Right if clicks == 2 => {
                // It goes to the left of the pointer, or after all others.
                let before = page.map_or(count, |page| page.saturating_sub(1).min(count));
                let said = std::mem::take(&mut self.message);
                self.run_quietly(format!("{before}tabnew").as_bytes(), out)?;
                self.say_again(said);
            }
            Button::Left | Button::Middle | Button::Right => {
                let to = page.unwrap_or(here % count + 1);
                if (1..=count).contains(&to) {
                    self.on_pages(out, TabCommand::Go(to))?;
                }
                self.mouse.grip = Grip::Page;
            }
            _ => {}
        }
        Ok(())
    }
    fn on_pages(&mut self, out: &mut dyn Write, command: TabCommand) -> Result<()> {
        if self.line_window.is_some() {
            return Err(crate::line_window::OPEN);
        }
        self.follow(self.pos);
        self.take_aim();
        let said = std::mem::take(&mut self.message);
        let result = self.tab_command(command, out);
        self.say_again(said);
        self.fit();
        result.map(drop)
    }
    /// What was said before stays, unless there is something new.
    fn say_again(&mut self, said: Vec<u8>) {
        if self.message.is_empty() && !said.is_empty() {
            self.message = said;
            self.said = true;
        }
    }
    /// Drag the page to where the pointer is.
    fn pull_page(&mut self, out: &mut dyn Write) {
        let (page, closes) = self.label_at(self.mouse.cell.1);
        let count = self.page_count();
        let here = self.windows.page + 1;
        let to = match page.filter(|_| !closes) {
            // Measured: below the row of the labels, it goes one less to the right.
            Some(page) if page > here && self.mouse.cell.0 > 0 => page - 1,
            page => page.unwrap_or(count),
        };
        if to != here {
            let after = if to > here { to } else { to - 1 };
            let _ = self.on_pages(out, TabCommand::Move(after.min(count)));
        }
    }

    /// Put the text of a register where the pointer is, as the command gP or gp does.
    fn put_from_mouse(
        &mut self,
        there: Option<(&Place, usize, usize)>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut count = std::mem::take(&mut self.count);
        let register = self.register;
        self.follow(self.pos);
        let seen = (self.top, self.skip);
        // Insert mode, which goes on after this, has a place past the end of the line.
        let past = there.is_none() && self.insertion.once.is_some();
        if self.anchor.is_some() {
            self.operate_selection(b'y', out)?;
            self.unsay();
            // Measured: the count was for the selection.
            count = 0;
            self.pos = self.clamp(self.pos, past);
        }
        let (mut after, mut below) = (false, false);
        if let Some((place, down, across)) = there {
            if place.id == self.windows.current {
                // The pointer is on what the screen showed.
                (self.top, self.skip) = seen;
                let (pos, goal) = self.text_at(down, across);
                (self.pos, self.goal) = (pos, Some(goal));
            } else {
                self.point(place, down, across, out)?;
            }
            after = self.is_beyond(self.pos, self.goal.unwrap_or(0)).1;
            below = self.is_below(down);
        }
        self.pos = self.clamp(self.pos, past);
        // Undoing it leaves the cursor here.
        self.place();
        self.watch_line();
        // Whole lines go above, but below the text after it.
        let lines = self.editor.buffer.register(register.unwrap_or(b'"'));
        let lines = lines.is_some_and(|(_, shape)| shape == RegisterShape::Lines);
        let key = if lines && below || after && !lines {
            b'p'
        } else {
            b'P'
        };
        self.reset();
        (self.count, self.register) = (count, register);
        let name = register.map_or(Vec::new(), |name| vec![b'"', name]);
        let number = if count > 0 {
            count.to_string()
        } else {
            String::new()
        };
        let keys = [&name, number.as_bytes(), &[b'g', key]].concat();
        // A dot repeats these.
        self.keys = keys.into_iter().map(Key::Byte).collect();
        self.command((b'g', key), out)
    }

    /// Scroll the window under the pointer by three lines or six columns, or by a page with
    /// Shift or Control.
    fn turn_wheel(&mut self, across: bool, on: bool, held: u8) {
        let page = held & (SHIFT | CONTROL) != 0;
        let turn = |vi: &mut Self| {
            if across {
                let count = if page { vi.rows().width } else { 6 };
                vi.shift_screen(if on { b'l' } else { b'h' }, count);
                return;
            }
            // Measured: a window that is not high scrolls by less.
            let lines = if vi.height < 6 {
                (vi.height / 2).max(1)
            } else {
                3
            };
            let (key, count) = match (page, on) {
                // Measured: insert mode has no lines in common for two pages.
                (true, true) if vi.inserting => {
                    (5, vi.over(vi.top, vi.height).max(vi.top + 1) - vi.top)
                }
                (true, false) if vi.inserting => (
                    25,
                    vi.top - vi.under(vi.top, vi.height).min(vi.top - 1).max(1),
                ),
                (true, true) => (6, 1),
                (true, false) => (2, 1),
                (_, true) => (5, lines),
                _ => (25, lines),
            };
            // At an end of the text there is nothing more.
            if let Ok(pos) = vi.scroll_screen(key, count) {
                vi.pos = pos;
            }
        };
        match self.above_other() {
            Some(place) => {
                let before = self
                    .windows
                    .others
                    .get(&place.id)
                    .map(|window| window.place().0);
                self.in_window(&place, turn);
                let after = self
                    .windows
                    .others
                    .get(&place.id)
                    .map(|window| window.place().0);
                if before != after {
                    self.unsay();
                }
            }
            None => turn(self),
        }
    }

    /// The window that the pointer is on or below, where another one has the cursor.
    fn above_other(&mut self) -> Option<Place> {
        let place = match self.spot() {
            Spot::Text(place, ..) | Spot::Bar(place, _) => Some(place),
            Spot::Edge { id, .. } => self.places().into_iter().find(|place| place.id == id),
            Spot::Nothing => self.window_above(),
            Spot::Tabs => None,
        };
        place.filter(|place| place.id != self.windows.current)
    }

    /// The mouse on the command line: a click or a drag puts its cursor there. The middle button
    /// is for the clipboard of a desktop in Vim's reference manual, c_<MiddleMouse>, and there is
    /// none.
    fn point_in_prompt(&mut self, event: Event) {
        match event.act {
            Act::Press(button) => {
                let waited = self.prompt.stops_waiting();
                let points = match button {
                    Button::Left => event.held != SHIFT,
                    other => other == Button::Right,
                };
                self.mouse.grip = if points && !waited {
                    Grip::Typed
                } else {
                    Grip::Nothing
                };
            }
            Act::Drag(_) | Act::Release(_) => {}
            _ => return,
        }
        if matches!(self.mouse.grip, Grip::Typed) {
            let (row, col) = self.mouse.cell;
            self.prompt.point(self.typed_at(row, col));
        }
        if matches!(event.act, Act::Release(_)) {
            self.mouse.grip = Grip::Nothing;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_kinds_of_reports_name_the_same_keys() {
        let mut mouse = Mouse::default();
        let mut key = |bytes: &[u8]| {
            let key = mouse.key(bytes, (500, 500), Duration::ZERO, |_, _| (0, 1));
            (
                key.as_ref()
                    .and_then(Event::of)
                    .map(|event| (event.act, event.held)),
                mouse.cell,
            )
        };
        let press = Some((Act::Press(Button::Left), 0));
        for bytes in [&b"\x1b[<0;5;3M"[..], b"\x1b[M %#", b"\x1b[32;5;3M"] {
            assert_eq!(key(bytes), (press, (2, 4)));
        }
        // The old reports do not say which button was released.
        assert_eq!(key(b"\x1b[M##$").0, Some((Act::Release(Button::Left), 0)));
        // One that nothing pressed is no release.
        assert_eq!(key(b"\x1b[<2;300;400m"), (None, (399, 299)));
        assert_eq!(
            key(b"\x1b[<46;1;1M").0,
            Some((Act::Drag(Button::Right), SHIFT | ALT))
        );
        let up = Act::Wheel {
            across: false,
            on: false,
        };
        assert_eq!(key(b"\x1b[<80;1;1M").0, Some((up, CONTROL)));
        assert_eq!(
            key(b"\x1b[Ma##").0,
            Some((
                Act::Wheel {
                    across: false,
                    on: true
                },
                0
            ))
        );
        for bytes in [&b"\x1b[<0;1M"[..], b"\x1b[I", b"\x1b[<0;5;3X"] {
            assert_eq!(key(bytes).0, None);
        }
    }

    #[test]
    fn a_place_beyond_the_screen_is_at_its_edge() {
        let mut mouse = Mouse::default();
        for (bytes, cell) in [
            (&b"\x1b[<0;81;25M"[..], (23, 79)),
            (b"\x1b[<0;0;0M", (0, 0)),
            (b"\x1b[M \x20#", (2, 0)),
            (b"\x1b[<0;1;18446744073709551616M", (23, 0)),
            (b"\x1b[32;99999999999999999999999;2M", (1, 79)),
        ] {
            assert!(mouse
                .key(bytes, (24, 80), Duration::ZERO, |_, _| (0, 1))
                .is_some());
            assert_eq!(mouse.cell, cell);
        }
    }

    #[test]
    fn clicks_in_one_place_count_up_to_four() {
        let mut mouse = Mouse::default();
        let mut clicks = |bytes: &[u8]| {
            let key = mouse
                .key(bytes, (24, 80), Duration::from_secs(60), |_, _| (0, 1))
                .unwrap();
            Event::of(&key).unwrap().clicks
        };
        let own: Vec<_> = (0..5).map(|_| clicks(b"\x1b[<0;5;3M")).collect();
        assert_eq!(own, [1, 2, 3, 4, 1]);
        assert_eq!(clicks(b"\x1b[<0;5;3M"), 2);
        assert_eq!(clicks(b"\x1b[<0;6;3M"), 1);
        assert_eq!(clicks(b"\x1b[<2;6;3M"), 1);
    }
}
