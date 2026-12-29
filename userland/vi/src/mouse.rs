//! The mouse: Vim's reference manual, term.txt (mouse-using) and scroll.txt
//! (scroll-mouse-wheel). How a terminal tells of it is in XTerm Control Sequences, Mouse
//! Tracking.
use crate::edit::{control, Result, Visual};
use crate::layout::Place;
use crate::motion::{next, prev, Pos, Shape};
use crate::windows::Leave;
use bu_lines::{RegisterShape, TabCommand, CLICK, MOUSE};
use bu_screen::Key;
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
    Wheel { across: bool, on: bool },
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
/// whether a button was released.
fn report(bytes: &[u8]) -> Option<(u8, usize, usize, bool)> {
    if let Some([bits, col, row]) = bytes.strip_prefix(b"\x1b[M") {
        // Bytes above 223 columns do not fit, and are no place.
        let bits = bits.checked_sub(32)?;
        let place = |b: u8| usize::from(b).checked_sub(33);
        let released = bits & 0xc3 == 3;
        return Some((bits, place(*col)?, place(*row)?, released));
    }
    let rest = bytes.strip_prefix(b"\x1b[")?;
    let (rest, own) = match rest.strip_prefix(b"<") {
        Some(rest) => (rest, true),
        None => (rest, false),
    };
    let (&last, rest) = rest.split_last()?;
    let mut numbers = std::str::from_utf8(rest).ok()?.split(';');
    let mut number = || numbers.next()?.parse::<usize>().ok();
    let (bits, col, row) = (number()?, number()?, number()?);
    let bits = u8::try_from(bits).ok()?;
    let bits = if own { bits } else { bits.checked_sub(32)? };
    let released = match (own, last) {
        (true, b'M' | b'm') => last == b'm',
        (false, b'M') => bits & 0xc3 == 3,
        _ => return None,
    };
    Some((bits, col.checked_sub(1)?, row.checked_sub(1)?, released))
}

/// What a button that is held has taken hold of.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Grip {
    #[default]
    Nothing,
    /// Text: where it was pressed, and what the clicks before the drag selected.
    Text { from: Pos, word: Option<(Pos, Pos)> },
    /// The line below a window, or the one beside it.
    Edge { id: usize, across: bool },
    Page,
    /// The top of the rows for messages: where it was pressed, and how many there were.
    Below { row: usize, rows: usize },
}

#[derive(Default)]
pub(crate) struct Mouse {
    /// The row and the column of the pointer on the screen, from 0.
    pub cell: (usize, usize),
    /// The button that is held, and where it was pressed last, how often, and when.
    button: Option<u8>,
    pressed: Option<(Instant, u8, (usize, usize), u8)>,
    /// The window and its first line at that press: a click after it scrolled is the first.
    seen: (usize, usize),
    grip: Grip,
    /// Whether a selection was dragged since it began.
    pub pulled: bool,
    /// A window that gets the cursor when the button is released, unless its line was dragged.
    enters: Option<usize>,
    /// Where the grip saw the pointer last.
    held: (usize, usize),
}

impl Mouse {
    /// The key for a report. Presses in one place that follow each other within some time
    /// count as one double, triple, or quadruple click.
    pub fn key(
        &mut self,
        bytes: &[u8],
        within: Duration,
        seen: impl FnOnce((usize, usize)) -> (usize, usize),
    ) -> Option<Key> {
        let (bits, col, row, released) = report(bytes)?;
        self.cell = (row, col);
        let mut held = (bits >> 2) & 7;
        let which = bits & 0xc3;
        let n = match which {
            64..=67 => BUTTONS + which - 64,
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
                    let (now, seen) = (Instant::now(), seen(self.cell));
                    let again = self.pressed.filter(|&(at, last, cell, _)| {
                        let same = (last, cell) == (button, self.cell) && self.seen == seen;
                        same && now.duration_since(at) < within
                    });
                    self.seen = seen;
                    let clicks = again.map_or(1, |(.., clicks)| clicks % 4 + 1);
                    self.pressed = Some((now, button, self.cell, clicks));
                }
                self.button = (part < 2).then_some(button);
                let clicks = self.pressed.filter(|last| last.1 == button);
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
    Edge { id: usize, across: bool },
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
        let within = Duration::from_millis(self.editor.num("mousetime") as u64);
        let mut mouse = std::mem::take(&mut self.mouse);
        let key = mouse.key(bytes, within, |cell| match self.spot_at(cell) {
            Spot::Text(place, ..) if place.id == self.windows.current => (place.id, self.top),
            Spot::Text(place, ..) => {
                let other = self.windows.others.get(&place.id);
                (place.id, other.map_or(0, |window| window.place().0))
            }
            _ => (0, 0),
        });
        self.mouse = mouse;
        key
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

    /// The character at a row and a column of the window, and the column of the text that is
    /// there. Below the text is its last line.
    fn text_at(&self, down: usize, across: usize) -> (Pos, usize) {
        let rows = self.rows();
        let (mut row, mut rest) = (self.top, down + self.skip);
        while row < self.end() && rest >= self.tall(row) {
            rest -= self.tall(row);
            row += 1;
        }
        let across = across.saturating_sub(self.margin());
        let goal = match rows.wrap {
            true => rest.min(self.tall(row) - 1) * rows.width + across,
            false => self.left + across,
        };
        let line = self.line(row);
        let past = rows.place(line, line.len()).start <= goal;
        let once = self.insertion.once.is_some();
        let ends = past && (self.inserting || self.anchor.is_some() || once);
        let col = match ends {
            true => line.len(),
            false => rows.at_column(line, goal),
        };
        (Pos::new(row, col), goal)
    }

    /// How a click counts for what goes after the character there: one that is past the end
    /// of the line, or one that is not on the first cell.
    fn is_beyond(&self, at: Pos, goal: usize) -> (bool, bool) {
        let (line, place) = (self.line(at.row), self.rows().place(self.line(at.row), at.col));
        (line.is_empty() || goal >= place.end, goal > place.start)
    }

    /// Put the cursor in the text of a window.
    fn point(&mut self, place: &Place, down: usize, across: usize, out: &mut dyn Write) -> Result<()> {
        if place.id == self.windows.current {
            self.follow(self.pos);
        }
        self.enter_from(place.id, out)?;
        let (pos, goal) = self.text_at(down, across);
        (self.pos, self.goal) = (pos, Some(goal));
        Ok(())
    }
    fn enter_from(&mut self, id: usize, out: &mut dyn Write) -> Result<()> {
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
        let result = self.enter(id, Leave::Open, out);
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
            self.point_in_prompt(event.act);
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
        } else if cancels || waits {
            self.reset();
            return Ok(());
        }
        if self.inserting {
            return self.mouse_in_insertion(event, out);
        }
        let result = self.act(event, out);
        if !self.is_operating() {
            self.keys.clear();
        }
        self.look_ahead();
        result
    }
    fn act(&mut self, event: Event, out: &mut dyn Write) -> Result<()> {
        match event.act {
            Act::Wheel { across, on } => {
                // Measured: after an operator it only takes that back.
                if !self.is_operating() {
                    self.reset();
                    self.turn_wheel(across, on, event.held);
                }
                self.reset();
                Ok(())
            }
            Act::Press(button) => match self.press(button, event, out) {
                // Measured: nothing is said of it.
                Err(crate::line_window::OPEN) => Ok(()),
                result => result,
            },
            Act::Drag(button) | Act::Release(button) => {
                let ends = matches!(event.act, Act::Release(_));
                self.pull(button, ends, out);
                Ok(())
            }
        }
    }

    fn mouse_in_insertion(&mut self, event: Event, out: &mut dyn Write) -> Result<()> {
        if self.insertion.quoting() || self.completion_key(&Key::Function(FIRST), b"")? {
            return Ok(());
        }
        match event.act {
            Act::Wheel { across, on } => {
                self.keys.pop();
                self.turn_in_insertion(across, on, event.held);
                Ok(())
            }
            Act::Press(Button::Middle) => self.put_in_insertion(event),
            Act::Press(button @ (Button::Left | Button::Right)) => {
                if event.held == SHIFT && button == Button::Left {
                    self.keys.pop();
                    self.turn_in_insertion(false, true, SHIFT);
                    return Ok(());
                }
                let extends = button == Button::Right && self.selects();
                if event.held & (SHIFT | CONTROL) != 0 || extends {
                    // As after Ctrl-O.
                    self.input_key(Key::Byte(control(b'O')), &[])?;
                    return self.press(button, event, out);
                }
                self.insert_from(self.pos);
                let keys = std::mem::take(&mut self.keys);
                let result = self.press(button, event, out);
                if self.inserting {
                    self.keys = keys;
                    self.insertion.moved_to(self.pos);
                    self.place();
                }
                result
            }
            Act::Drag(button) | Act::Release(button) => {
                self.keys.pop();
                self.pull(button, matches!(event.act, Act::Release(_)), out);
                Ok(())
            }
            Act::Press(Button::Other) => {
                self.keys.pop();
                Ok(())
            }
        }
    }

    /// The register goes in at the cursor, and whole lines and blocks as P puts them.
    fn put_in_insertion(&mut self, event: Event) -> Result<()> {
        self.keys.pop();
        let register = self.editor.buffer.register(b'"');
        if register.is_none_or(|(_, shape)| shape == RegisterShape::Chars) {
            self.keys.push(Key::Function(FIRST + 3));
            return self.insert_register(b'"');
        }
        if event.held != 0 {
            return Ok(());
        }
        self.put(false, 1, true)?;
        self.insertion.moved_to(self.pos);
        Ok(())
    }

    fn turn_in_insertion(&mut self, across: bool, on: bool, held: u8) {
        let before = self.pos;
        self.turn_wheel(across, on, held);
        if self.pos != before {
            // The insertion goes on where the cursor had to go.
            self.insert_from(self.pos);
        }
    }

    fn press(&mut self, button: Button, event: Event, out: &mut dyn Write) -> Result<()> {
        (self.mouse.grip, self.mouse.enters) = (Grip::Nothing, None);
        self.mouse.held = self.mouse.cell;
        self.mouse.pulled &= button != Button::Left;
        if button == Button::Right && event.held & CONTROL != 0 {
            self.reset();
            return self.command((0, control(b'T')), out);
        }
        let spot = self.spot();
        let off_text = matches!(spot, Spot::Edge { .. } | Spot::Nothing);
        if self.is_operating() && event.held == 0 && !matches!(spot, Spot::Tabs) {
            // Measured: as with a selection up to the pointer, or up to the edge of the window.
            if button == Button::Right {
                let (op, _) = self.take_count()?;
                let before = self.pos;
                self.anchor = Some((before, Shape::Inclusive));
                self.pull_text();
                (self.anchor, self.goal) = (None, None);
                let to = std::mem::replace(&mut self.pos, before);
                return self.apply(op, to, Shape::Inclusive, false);
            }
            // And here as with a motion that goes nowhere.
            if button == Button::Left && off_text {
                let (op, _) = self.take_count()?;
                return self.apply(op, self.pos, Shape::Exclusive, false);
            }
        }
        if off_text && matches!(event.held, 0 | ALT) && !self.is_operating() {
            // Measured: these act in the window that has the cursor.
            match button {
                Button::Middle if event.held == 0 => return self.put_from_mouse(None, out),
                Button::Right if self.editor.value("mousemodel") == b"extend" => {
                    return self.extend(event.held == ALT);
                }
                _ => {}
            }
        }
        let (place, down, across) = match spot {
            Spot::Text(place, down, across) => (place, down, across),
            Spot::Tabs => {
                self.reset();
                return self.press_tabs(button, event.clicks, out);
            }
            Spot::Edge { id, across } => {
                let operates = self.is_operating();
                self.reset();
                if button == Button::Left && !operates {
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
                    self.mouse.enters = (!across).then_some(id);
                }
                return Ok(());
            }
            Spot::Nothing => {
                if button == Button::Left && !self.is_operating() {
                    self.mouse.grip = self.below();
                    self.mouse.enters = self.window_above().map(|place| place.id);
                    let other = self.mouse.enters.is_some_and(|id| id != self.windows.current);
                    if other && !self.inserting {
                        self.unselect();
                        self.pos = self.clamp(self.pos, false);
                    }
                }
                self.reset();
                return Ok(());
            }
        };
        let here = place.id == self.windows.current;
        if self.is_operating() && button != Button::Left {
            self.reset();
            return Ok(());
        }
        match button {
            Button::Left => {
                if self.is_operating() && event.held == SHIFT {
                    self.reset();
                    return Ok(());
                }
                if self.is_operating() && here && event.held == 0 {
                    let (op, _) = self.take_count()?;
                    self.follow(self.pos);
                    let (to, goal) = self.text_at(down, across);
                    // Measured: a click on the cursor takes the character there, or the
                    // empty line.
                    let here = to == self.pos;
                    let shape = match self.is_beyond(to, goal).0 {
                        _ if here && self.line(to.row).is_empty() => Shape::Lines,
                        beyond if beyond || here => Shape::Inclusive,
                        _ => Shape::Exclusive,
                    };
                    return self.apply(op, to, shape, false);
                }
                if event.held == SHIFT {
                    // Measured: a page, and not the search that the manual has.
                    self.reset();
                    self.turn_wheel(false, true, SHIFT);
                    return Ok(());
                }
                let extends = self.editor.value("mousemodel") == b"extend";
                if event.held & ALT != 0 && event.held & CONTROL == 0 && !extends {
                    return self.extend(true);
                }
                self.reset();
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
                        self.click(event.clicks);
                        if held == ALT {
                            // Measured: a drag selects nothing then.
                            self.mouse.grip = Grip::Nothing;
                        }
                        return Ok(());
                    }
                };
                self.pos = self.clamp(self.pos, false);
                self.command((0, key), out)
            }
            Button::Right if event.held & SHIFT != 0 => {
                self.reset();
                if !here {
                    self.unselect();
                }
                self.point(&place, down, across, out)?;
                self.pos = self.clamp(self.pos, false);
                self.command((0, b'#'), out)
            }
            Button::Right => match self.editor.value("mousemodel") {
                b"extend" => self.extend(event.held & ALT != 0),
                // There is no menu, but the cursor goes to where it would be.
                b"popup_setpos" => {
                    self.reset();
                    self.follow(self.pos);
                    let inside = here && self.is_selected(self.text_at(down, across).0);
                    if !inside {
                        self.unselect();
                        self.point(&place, down, across, out)?;
                    }
                    Ok(())
                }
                _ => {
                    self.reset();
                    Ok(())
                }
            },
            Button::Middle if event.held == 0 => {
                self.put_from_mouse(Some((&place, down, across)), out)
            }
            Button::Middle | Button::Other => {
                self.reset();
                Ok(())
            }
        }
    }

    /// Whether the option mouse lets the mouse select.
    fn selects(&self) -> bool {
        self.editor.value("mouse").iter().any(|b| b"av".contains(b))
    }

    /// The left button was pressed in the text, where the cursor is now.
    fn click(&mut self, clicks: u8) {
        let from = self.pos;
        let mut word = None;
        if clicks > 1 && self.selects() {
            // Measured: in insert mode there is something past the end of a line.
            let inserting = self.inserting || self.insertion.once.is_some();
            let here = self.clamp(from, inserting);
            let (start, end, shape) = match clicks {
                2 => {
                    let (start, end) = self.clicked_word(here);
                    word = Some((start, end));
                    (start, end, Shape::Inclusive)
                }
                3 => (here, here, Shape::Lines),
                _ => (here, here, Shape::Block),
            };
            self.select_from(start, shape);
            self.pos = end;
            if clicks == 2 {
                self.goal = None;
            }
        }
        (self.mouse.grip, self.mouse.pulled) = (Grip::Text { from, word }, false);
    }

    /// Start a selection. In insert mode it is as after Ctrl-O.
    fn select_from(&mut self, anchor: Pos, shape: Shape) {
        if self.inserting && self.input_key(Key::Byte(control(b'O')), &[]).is_err() {
            return;
        }
        self.anchor = Some((self.clamp(anchor, true), shape));
        self.show_selecting();
    }

    /// The word at a place, or the text from a bracket up to the one that matches it.
    fn clicked_word(&mut self, at: Pos) -> (Pos, Pos) {
        let line = self.line(at.row);
        if line.get(at.col).is_some_and(|b| b"()[]{}".contains(b)) {
            let before = std::mem::replace(&mut self.pos, at);
            let there = self.motion((0, b'%'), 0, None);
            self.pos = before;
            if let Ok((there, _)) = there {
                return (at, there);
            }
        }
        self.word_at(at)
    }
    fn word_at(&self, at: Pos) -> (Pos, Pos) {
        let (line, kind) = (self.line(at.row), self.kind(at, false));
        let same = |col: usize| self.kind(Pos::new(at.row, col), false) == kind;
        let (mut start, mut end) = (at.col, at.col);
        while start > 0 && same(prev(line, start)) {
            start = prev(line, start);
        }
        while next(line, end) < line.len() && same(next(line, end)) {
            end = next(line, end);
        }
        (Pos::new(at.row, start), Pos::new(at.row, end))
    }

    fn is_selected(&self, at: Pos) -> bool {
        let Some((anchor, shape)) = self.anchor else {
            return false;
        };
        let (from, to) = (anchor.min(self.pos), anchor.max(self.pos));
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
    /// start one from the cursor.
    fn extend(&mut self, block: bool) -> Result<()> {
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
            other = self.far_end(anchor, to, shape);
        }
        self.select_from(other, shape);
        (self.pos, self.goal) = (to, goal);
        self.mouse.grip = Grip::Text {
            from: other,
            word: None,
        };
        Ok(())
    }

    /// The end of the selection that stays when the other one goes to a place.
    fn far_end(&self, anchor: Pos, at: Pos, shape: Shape) -> Pos {
        let (from, to) = (anchor.min(self.pos), anchor.max(self.pos));
        if shape == Shape::Block {
            let columns = self.columns();
            let col = |p: Pos| columns.width(&self.line(p.row)[..p.col]);
            let block = self.block_between(anchor, self.pos, false);
            let (mid_row, mid_col) = (block.top + block.bottom, block.left + block.right);
            let row = if 2 * at.row < mid_row { block.bottom } else { block.top };
            let col = if 2 * col(at) < mid_col { block.right } else { block.left };
            let line = self.line(row);
            let past = col >= columns.width(line);
            return Pos::new(row, if past { line.len() } else { columns.at_column(line, col) });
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
    fn pull(&mut self, button: Button, ends: bool, out: &mut dyn Write) {
        let grip = match ends {
            true => std::mem::take(&mut self.mouse.grip),
            false => self.mouse.grip,
        };
        let moved = self.mouse.cell != self.mouse.held;
        let level = self.mouse.cell.0 == self.mouse.held.0;
        self.mouse.held = self.mouse.cell;
        if !matches!(button, Button::Left | Button::Right) {
            return;
        }
        self.mouse.enters = self.mouse.enters.filter(|_| level);
        if let Some(id) = self.mouse.enters.filter(|_| ends) {
            if self.enter_from(id, out).is_ok() && self.inserting {
                self.insertion.moved_to(self.pos);
                self.place();
            }
        }
        match grip {
            Grip::Nothing => {}
            Grip::Edge { id, across } => self.pull_edge(id, across),
            Grip::Below { .. } if self.mouse.cell.0 >= self.screen.0 => {}
            Grip::Below { row, rows } => {
                let rows = (rows + row).saturating_sub(self.mouse.cell.0).max(1);
                let before = self.message_rows();
                self.editor.set_message_rows(rows);
                // As far as the windows leave them.
                self.editor.set_message_rows(self.message_rows());
                self.windows.early &= self.message_rows() == before;
                self.follow(self.pos);
                self.take_aim();
                self.fit();
            }
            Grip::Page if !moved => {}
            Grip::Page => self.pull_page(out),
            Grip::Text { from, word } => {
                if ends && !moved || self.anchor.is_none() && !moved {
                    return;
                }
                if self.anchor.is_none() && !self.selects() {
                    self.pull_text();
                    if self.inserting {
                        self.insertion.moved_to(self.pos);
                        self.place();
                    }
                    return;
                }
                if self.anchor.is_none() {
                    self.select_from(from, Shape::Inclusive);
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
                    let anchor = if back { end } else { start };
                    self.anchor = Some((anchor, shape));
                    (self.pos, self.goal) = (if back { first } else { last }, None);
                }
            }
        }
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
        while away > 0 && if down { self.top < self.end() } else { self.top > 1 } {
            let line = if down { self.top } else { self.top - 1 };
            let tall = self.tall(line).min(self.height);
            if moved && tall > away {
                break;
            }
            self.top = if down { line + 1 } else { line };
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
            _ if closes => {
                let page = page.filter(|&page| page <= count).unwrap_or(here);
                if count > 1 && button == Button::Left {
                    self.on_pages(out, TabCommand::Close { page, force: false })?;
                }
            }
            Button::Left | Button::Middle if clicks % 2 == 0 => {
                // It goes to the left of the pointer, or after all others.
                let before = page.map_or(count, |page| page - 1);
                let said = std::mem::take(&mut self.message);
                self.run_quietly(format!("{before}tabnew").as_bytes(), out)?;
                self.say_again(said);
            }
            Button::Left | Button::Middle => {
                let to = page.unwrap_or(here % count + 1);
                self.on_pages(out, TabCommand::Go(to))?;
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
        let (row, col) = self.mouse.cell;
        if row >= self.tab_rows() {
            return;
        }
        let (page, closes) = self.label_at(col);
        let count = self.page_count();
        let to = page.filter(|_| !closes).unwrap_or(count);
        let here = self.windows.page + 1;
        if to != here {
            let after = if to > here { to } else { to - 1 };
            let _ = self.on_pages(out, TabCommand::Move(after));
        }
    }

    fn put_from_mouse(
        &mut self,
        there: Option<(&Place, usize, usize)>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let count = self.take_count()?.1.max(1);
        let register = self.register;
        if self.anchor.is_some() {
            self.operate_selection(b'y', out)?;
            self.unsay();
            self.pos = self.clamp(self.pos, false);
        }
        let mut after = false;
        if let Some((place, down, across)) = there {
            self.point(place, down, across, out)?;
            after = self.is_beyond(self.pos, self.goal.unwrap_or(0)).1;
        }
        self.pos = self.clamp(self.pos, false);
        // Undoing it leaves the cursor here.
        self.place();
        self.register = register;
        // Whole lines go above.
        let lines = self.editor.buffer.register(register.unwrap_or(b'"'));
        let lines = lines.is_some_and(|(_, shape)| shape == RegisterShape::Lines);
        let result = self.put(after && !lines, count, true);
        self.reset();
        result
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
            let lines = if vi.height < 6 { (vi.height / 2).max(1) } else { 3 };
            let (key, count) = match (page, on) {
                // Measured: insert mode has no lines in common for two pages.
                (true, true) if vi.inserting => (5, vi.over(vi.top, vi.height).max(vi.top + 1) - vi.top),
                (true, false) if vi.inserting => (25, vi.top - vi.under(vi.top, vi.height).min(vi.top - 1).max(1)),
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
        let place = match self.spot() {
            Spot::Text(place, ..) => Some(place),
            Spot::Edge { id, .. } => self.places().into_iter().find(|place| place.id == id),
            Spot::Nothing => self.window_above(),
            Spot::Tabs => None,
        };
        match place {
            Some(place) if place.id != self.windows.current => {
                let before = self.windows.others.get(&place.id).map(|window| window.place().0);
                self.in_window(&place, turn);
                let after = self.windows.others.get(&place.id).map(|window| window.place().0);
                if before != after {
                    self.unsay();
                }
            }
            _ => turn(self),
        }
    }

    /// The mouse on the command line: a click puts its cursor there, and the middle button
    /// puts the text of the register in.
    fn point_in_prompt(&mut self, act: Act) {
        let kind = self.asking.unwrap_or(b':');
        match act {
            Act::Press(Button::Left) => {
                let cell = self.mouse.cell.1 + self.prompt_column(self.screen.1).1;
                self.prompt.point(cell.saturating_sub(1));
            }
            Act::Press(Button::Middle) => {
                self.prompt_register(kind, &Key::Byte(b'"'));
            }
            _ => {}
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
            let key = mouse.key(bytes, Duration::ZERO, |_| (0, 1));
            (key.as_ref().and_then(Event::of).map(|event| (event.act, event.held)), mouse.cell)
        };
        let press = Some((Act::Press(Button::Left), 0));
        for bytes in [&b"\x1b[<0;5;3M"[..], b"\x1b[M %#", b"\x1b[32;5;3M"] {
            assert_eq!(key(bytes), (press, (2, 4)));
        }
        // The old reports do not say which button was released.
        assert_eq!(key(b"\x1b[M##$").0, Some((Act::Release(Button::Left), 0)));
        assert_eq!(key(b"\x1b[<2;300;400m").1, (399, 299));
        assert_eq!(key(b"\x1b[<46;1;1M").0, Some((Act::Drag(Button::Right), SHIFT | ALT)));
        let up = Act::Wheel { across: false, on: false };
        assert_eq!(key(b"\x1b[<80;1;1M").0, Some((up, CONTROL)));
        assert_eq!(key(b"\x1b[Ma##").0, Some((Act::Wheel { across: false, on: true }, 0)));
        for bytes in [&b"\x1b[<0;0;3M"[..], b"\x1b[M \x20#", b"\x1b[<0;1M", b"\x1b[I", b"\x1b[<0;5;3X"] {
            assert_eq!(key(bytes).0, None);
        }
    }

    #[test]
    fn clicks_in_one_place_count_up_to_four() {
        let mut mouse = Mouse::default();
        let mut clicks = |bytes: &[u8]| {
            let key = mouse.key(bytes, Duration::from_secs(60), |_| (0, 1)).unwrap();
            Event::of(&key).unwrap().clicks
        };
        let own: Vec<_> = (0..5).map(|_| clicks(b"\x1b[<0;5;3M")).collect();
        assert_eq!(own, [1, 2, 3, 4, 1]);
        assert_eq!(clicks(b"\x1b[<0;5;3M"), 2);
        assert_eq!(clicks(b"\x1b[<0;6;3M"), 1);
        assert_eq!(clicks(b"\x1b[<2;6;3M"), 1);
    }
}
