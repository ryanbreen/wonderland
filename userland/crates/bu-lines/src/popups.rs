//! Pop-up windows, which show a text on top of the others: Vim's reference manual, popup.txt.
//! What each of them wants to be is here, and the screen works out where it is and draws it.
use super::{
    builtin::{number, one_line, FIRST_WINDOW},
    editing::{dictionary, item},
    locks::Changes,
    maps::WindowCommand,
    texts::about,
    value::Value,
    Editor, Result, Shape,
};
use std::{
    io::Write,
    time::{Duration, Instant},
};
use Value::{List, Number, Text};

pub const NOT_HERE: &str = "E994: Not allowed in a popup window";
const NO_POPUP: &str = "E993: Window %s is not a popup window";
const NO_TEXT: &str = "E450: Buffer number, text or a list required";
const NO_FILE: &str = "E86: Buffer %s does not exist";
const NO_PAGE: &str = "E997: Tabpage not found: %s";
const NO_LIST: &str = "E714: List required";
const NO_ITEM: &str = "E1284: Argument 1, list item %s: Dictionary required";
const NO_LINES: &str = "E1222: String or List required for argument 2";
const WRONG: &str = "E475: Invalid argument: %s";
const WRONG_VALUE: &str = "E475: Invalid value for argument %s";
const WRONG_PLACE: &str = "E15: Invalid expression: \"%s\"";
/// Vim's reference manual, popup-filter-errors.
const ERRORS: u32 = 3;
/// No pop-up window is as large as this, and no place is as far away.
const FAR: i64 = 32000;
/// Local bound for the lines that :echowindow keeps.
const MOST_MESSAGES: usize = 1000;
const USUAL_INDEX: i64 = 50;
const LINES: [&str; 8] = ["═", "║", "═", "║", "╔", "╗", "╝", "╚"];

/// The side of the place that a pop-up window is on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
}
const CORNERS: [(&str, Corner); 5] = [
    ("topleft", Corner::TopLeft),
    ("topright", Corner::TopRight),
    ("botleft", Corner::BottomLeft),
    ("botright", Corner::BottomRight),
    ("center", Corner::Center),
];

/// What closes a pop-up window with the mouse.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Closes {
    #[default]
    None,
    Button,
    Click,
}
const CLOSES: [(&str, Closes); 3] = [
    ("none", Closes::None),
    ("button", Closes::Button),
    ("click", Closes::Click),
];

/// What a pop-up window is for, if the editor made it itself.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Role {
    #[default]
    Own,
    Preview,
    Info,
    /// What :echowindow says.
    Messages,
}

/// A property of a text that a pop-up window stands beside.
#[derive(Clone, Debug, PartialEq)]
pub struct Beside {
    pub kind: Vec<u8>,
    pub id: i64,
    /// The identity of its window.
    pub window: usize,
}

/// A pop-up window. The sides of all lists are in the order top, right, bottom, and left.
#[derive(Clone, Debug)]
pub struct Popup {
    /// The identity of the window.
    pub id: usize,
    pub role: Role,
    /// The tab page that shows it, or all do.
    pub page: Option<usize>,
    pub hidden: bool,
    pub corner: Corner,
    /// From 1, or 0 for the middle. Beside a property these are added to its place.
    pub line: i64,
    pub col: i64,
    pub beside: Option<Beside>,
    pub inverts: bool,
    pub fixed: bool,
    /// The rows and the columns of the text, or 0.
    pub least: [usize; 2],
    pub most: [usize; 2],
    /// The first line that it shows, or 0 where commands scroll it.
    pub first: usize,
    /// Whether it shows the end of its text.
    pub to_end: bool,
    pub title: Vec<u8>,
    pub padding: [usize; 4],
    pub border: [bool; 4],
    /// The groups that the sides look as, and what is drawn there and at the corners.
    pub looks: [Vec<u8>; 4],
    pub signs: [Vec<u8>; 8],
    pub closes: Closes,
    pub drags: bool,
    pub drags_all: bool,
    pub resizes: bool,
    pub scrollbar: bool,
    pub bar_look: Vec<u8>,
    pub thumb_look: Vec<u8>,
    pub cursorline: bool,
    pub index: i64,
    /// Parts that are not drawn: the columns and the rows, each from one to another.
    pub mask: Vec<[i64; 4]>,
    maps: bool,
    /// The time as it was given, and when that is over.
    time: i64,
    until: Option<Instant>,
    /// The line and the first and the last column where the cursor, or the pointer, can move.
    pub moved: [usize; 3],
    pub mouse_moved: [usize; 3],
    /// The window that has the cursor for that.
    pub home: usize,
    filter: Option<Value>,
    modes: Vec<u8>,
    callback: Option<Value>,
    errors: u32,
    closing: bool,
    notifies: bool,
}

/// Where a pop-up window is on the screen, all from 1.
#[derive(Clone, Copy, Debug, Default)]
pub struct Placed {
    pub id: usize,
    pub corner: [usize; 2],
    pub size: [usize; 2],
    pub core: [usize; 2],
    pub room: [usize; 2],
    pub first: usize,
    pub last: usize,
    pub bar: bool,
    pub shown: bool,
    /// The number of its tab page, or 0 for all.
    pub page: usize,
}

/// A line or a column: a number, or one relative to the cursor.
fn place(value: &Value, cursor: usize) -> Result<i64> {
    let Text(text) = value else {
        return Ok(value.number()?.clamp(-FAR, FAR));
    };
    let Some(rest) = text.strip_prefix(b"cursor") else {
        return match value.number()? {
            0 if text != b"0" => Err(about(text, WRONG)),
            n => Ok(n.clamp(-FAR, FAR)),
        };
    };
    let digits = rest.get(1..).unwrap_or_default();
    let more = std::str::from_utf8(digits)
        .ok()
        .and_then(|text| text.parse::<i64>().ok());
    let sign = match rest.first() {
        None => return Ok(cursor as i64),
        Some(b'+') => 1,
        Some(b'-') => -1,
        Some(_) => 0,
    };
    let more = more.filter(|_| sign != 0 && digits[0].is_ascii_digit());
    let more = more.ok_or_else(|| about(text, WRONG_PLACE))?;
    Ok((cursor as i64 + sign * more.min(FAR)).max(1))
}
pub(crate) fn items(value: &Value) -> Result<Vec<Value>> {
    match value {
        List(list) => Ok(list.items.borrow().clone()),
        _ => Err(NO_LIST),
    }
}
/// The four sides, of which an empty list has 1 each. Those that a list does not say are 1 too.
fn sides(value: &Value) -> Result<[usize; 4]> {
    let mut all = [1; 4];
    for (side, own) in all.iter_mut().zip(items(value)?) {
        *side = usize::try_from(own.number()?.min(999)).unwrap_or(0);
    }
    Ok(all)
}
fn size(n: usize) -> Value {
    number(n)
}

impl Popup {
    fn new(id: usize, page: usize) -> Self {
        Self {
            id,
            role: Role::Own,
            page: Some(page),
            hidden: false,
            corner: Corner::default(),
            line: 0,
            col: 0,
            beside: None,
            inverts: true,
            fixed: false,
            least: [0; 2],
            most: [0; 2],
            first: 0,
            to_end: false,
            title: Vec::new(),
            padding: [0; 4],
            border: [false; 4],
            looks: Default::default(),
            signs: LINES.map(|sign| sign.as_bytes().to_vec()),
            closes: Closes::default(),
            drags: false,
            drags_all: false,
            resizes: false,
            scrollbar: true,
            bar_look: Vec::new(),
            thumb_look: Vec::new(),
            cursorline: false,
            index: USUAL_INDEX,
            mask: Vec::new(),
            maps: true,
            time: 0,
            until: None,
            moved: [0; 3],
            mouse_moved: [0; 3],
            home: 0,
            filter: None,
            modes: b"a".to_vec(),
            callback: None,
            errors: 0,
            closing: false,
            notifies: false,
        }
    }
    fn takes_keys(&self, page: usize) -> bool {
        self.is_on(page) && !self.hidden && !self.closing && self.filter.is_some()
    }
    pub fn is_on(&self, page: usize) -> bool {
        self.page.is_none_or(|own| own == page)
    }
    /// Whether the filter gets the keys of a mode as mode() names it.
    fn is_for(&self, mode: &str) -> bool {
        let letters: &[u8] = match mode.as_bytes() {
            [b'n', b'o', ..] => b"o",
            [b'n', ..] => b"n",
            [b'v' | b'V' | 0x16, ..] => b"vx",
            [b's' | b'S' | 0x13, ..] => b"vs",
            [b'i' | b'R', ..] => b"i",
            [b'c' | b'r', ..] => b"c",
            _ => b"",
        };
        self.modes
            .iter()
            .any(|mode| *mode == b'a' || letters.contains(mode))
    }
}

impl Editor {
    pub fn popups(&self) -> &[Popup] {
        &self.popups
    }
    /// One is gone with the window or the tab page that it was for.
    pub fn forget_popup(&mut self, id: usize) {
        self.popups.retain(|popup| popup.id != id);
    }
    pub fn popup(&self, id: usize) -> Option<&Popup> {
        self.popups.iter().find(|popup| popup.id == id)
    }
    pub fn popup_mut(&mut self, id: usize) -> Option<&mut Popup> {
        self.popups.iter_mut().find(|popup| popup.id == id)
    }
    /// The pop-up windows of a tab page and those of all, from the lowest one to the one on top.
    pub fn popups_on(&self, page: usize) -> Vec<usize> {
        let mut all: Vec<_> = self
            .popups
            .iter()
            .rev()
            .filter(|own| own.is_on(page))
            .collect();
        // Measured: of two with the same index the first one is on top.
        all.sort_by_key(|popup| popup.index);
        all.into_iter().map(|popup| popup.id).collect()
    }
    /// Whether the current window is a pop-up window.
    pub(crate) fn in_popup(&self) -> bool {
        !self.popups.is_empty() && self.popup(self.window_id).is_some()
    }
    pub(crate) fn not_in_popup(&self) -> Result<()> {
        match self.in_popup() {
            true => Err(NOT_HERE),
            false => Ok(()),
        }
    }

    /// Where the pop-up windows are now.
    fn placed_now(&mut self, out: &mut dyn Write) -> Result<Vec<Placed>> {
        if !self.popups.is_empty() {
            self.windows_now(out)?;
        }
        Ok(self.placed.clone())
    }
    /// The pop-up window that an argument names. Other windows are an error, and what is no
    /// window at all is none.
    fn popup_named(&mut self, value: &Value, out: &mut dyn Write) -> Result<Option<usize>> {
        let id = value.number()?;
        let known = usize::try_from(id)
            .ok()
            .filter(|id| self.popup(*id).is_some());
        if known.is_none() {
            let all = self.windows_now(out)?;
            if all.iter().any(|shape| shape.id as i64 == id) {
                return Err(about(id.to_string(), NO_POPUP));
            }
        }
        Ok(known)
    }

    /// The text that a function gives to a pop-up window, with the properties of each line.
    pub(crate) fn popup_text(&mut self, file: usize, value: &Value) -> Result<()> {
        let mut props = Vec::new();
        let mut lines = Vec::new();
        match value {
            List(list) => {
                let all = list.items.borrow().clone();
                let texts = matches!(all.first(), None | Some(Text(_)));
                for (at, own) in all.iter().enumerate() {
                    let line = match own {
                        Text(_) if texts => own.clone(),
                        Value::Dict(_) if !texts => {
                            let own_props =
                                item(own, "props").map(|own| items(&own)).transpose()?;
                            props.extend(own_props.into_iter().flatten().map(|own| (at + 1, own)));
                            item(own, "text").unwrap_or(Text(Vec::new()))
                        }
                        _ => return Err(about((at + 1).to_string(), NO_ITEM)),
                    };
                    lines.push(one_line(line.text()?));
                }
            }
            value => lines.push(one_line(value.text()?)),
        }
        if lines.is_empty() {
            lines.push(one_line(Vec::new()));
        }
        let fill = |editor: &mut Self| -> Result<()> {
            let rows = editor.buffer.rows();
            editor.buffer.replace(0, rows, lines);
            editor.buffer.saved();
            for (row, own) in props {
                let col = item(&own, "col").unwrap_or(Number(1));
                editor.place_property(&[number(row), col, own])?;
            }
            Ok(())
        };
        self.there_do(file, fill).unwrap_or(Ok(()))
    }
    /// Make a text for a pop-up window alone.
    pub(crate) fn new_popup_text(&mut self, kind: &[u8]) -> Result<usize> {
        let file = self.new_text(b"");
        let silent = std::mem::replace(&mut self.events.none, true);
        let set = self.there_do(file, |editor| -> Result<()> {
            for (name, value) in [
                (&b"l:buftype"[..], Text(kind.to_vec())),
                (b"l:bufhidden", Text(b"wipe".to_vec())),
                (b"l:swapfile", Number(0)),
                (b"l:buflisted", Number(0)),
                (b"l:undolevels", Number(-1)),
            ] {
                editor.set_value(name, &value)?;
            }
            Ok(())
        });
        self.events.none = silent;
        set.unwrap_or(Ok(()))?;
        Ok(file)
    }

    /// :echowindow, which adds a line to the window of messages, for some seconds.
    pub(crate) fn echo_in_window<'a>(
        &mut self,
        args: &'a [u8],
        seconds: Option<usize>,
        next: &mut Option<&'a [u8]>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let text = self.texts_joined(args, next, true, out)?;
        self.messages.push(text.clone());
        self.say_in_window(text, seconds, out)
    }
    /// Close that window. Returns whether there was one.
    pub fn hide_messages(&mut self, out: &mut dyn Write) -> bool {
        let id = self.popup_for(Role::Messages);
        id.is_some_and(|id| self.close_popup_with(id, None, out).is_ok())
    }
    pub(crate) fn say_in_window(
        &mut self,
        text: Vec<u8>,
        seconds: Option<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if self.typist.is_none() || !self.ask {
            return self.echo(&text, false, out);
        }
        let known = self.popup_for(Role::Messages);
        let shape = known.map(|id| self.popup_shape(id, out)).transpose()?;
        let mut lines: Vec<Value> = Vec::new();
        if let Some(file) = shape.flatten().map(|shape| shape.file) {
            self.there_do(file, |editor| {
                let from = editor.buffer.len().saturating_sub(MOST_MESSAGES) + 1;
                let rows = (from..=editor.buffer.len()).filter_map(|row| editor.buffer.line(row));
                lines.extend(rows.map(|line| Text(line.to_vec())));
            });
        }
        lines.extend(text.split(|&b| b == b'\n').map(|line| Text(line.to_vec())));
        let time = seconds.map_or(3000, |n| n.min(1_000_000) as i64 * 1000);
        if let Some(id) = known {
            let id = number(id);
            self.on_popups(b"popup_settext", &[id.clone(), lines.into()], out)?;
            self.on_popups(
                b"popup_setoptions",
                &[id, dictionary([("time", Number(time))])],
                out,
            )?;
            return Ok(());
        }
        let word = |text: &str| Text(text.into());
        let how = dictionary([
            ("line", number(self.window_limit())),
            ("col", Number(1)),
            ("pos", word("botleft")),
            ("tabpage", Number(-1)),
            ("minwidth", Number(9999)),
            ("border", [1, 0, 0, 0].map(Number).to_vec().into()),
            ("highlight", word("MessageWindow")),
            ("firstline", Number(-1)),
            ("time", Number(time)),
            ("scrollbar", Number(0)),
            ("close", word("click")),
            ("drag", Number(1)),
            ("zindex", Number(300)),
        ]);
        if let Number(id) = self.new_popup(b"popup_create", &[lines.into(), how], out)? {
            if let Some(popup) = self.popup_mut(id as usize) {
                popup.role = Role::Messages;
            }
        }
        Ok(())
    }

    /// popup_create() and those that only have other options at first.
    fn new_popup(&mut self, name: &[u8], given: &[Value], out: &mut dyn Write) -> Result<Value> {
        let (what, wanted) = (&given[0], &given[1]);
        self.unlocked()?;
        self.may(Changes::Windows)?;
        let file = match what {
            Number(file) => {
                let known = self.buffer_named(what)?;
                let known = known.ok_or_else(|| about(file.to_string(), NO_FILE))?;
                if !self.loaded().contains(&known) {
                    self.load_apart(known, out)?;
                }
                Some(known)
            }
            Text(_) | List(_) => None,
            _ => return Err(NO_TEXT),
        };
        if self.typist.is_none() || !self.ask {
            return Ok(Number(0));
        }
        let own = file.is_none();
        let file = match file {
            Some(file) => file,
            None => self.new_popup_text(b"popup")?,
        };
        self.popped = 0;
        self.window_command(WindowCommand::Pop(file), out)?;
        let id = self.popped;
        self.add_popup(id, Role::Own);
        let mut make = || -> Result<()> {
            if own {
                self.popup_text(file, what)?;
            }
            let usual = self.usual_options(name, wanted, out)?;
            self.take_popup_options(id, &usual, true, out)?;
            self.take_popup_options(id, wanted, true, out)?;
            if name == b"popup_notification" {
                self.stack_notification(id, wanted, out)?;
            }
            Ok(())
        };
        if let Err(error) = make() {
            let detail = std::mem::take(&mut self.detail);
            self.drop_popup(id, out)?;
            self.detail = detail;
            return Err(error);
        }
        Ok(number(id))
    }
    pub(crate) fn add_popup(&mut self, id: usize, role: Role) {
        let mut popup = Popup::new(id, self.page_id);
        (popup.home, popup.role) = (self.window_id.max(FIRST_WINDOW), role);
        self.popups.push(popup);
    }
    /// What the functions with a purpose have as options where nobody says otherwise.
    pub(crate) fn usual_options(
        &mut self,
        name: &[u8],
        wanted: &Value,
        out: &mut dyn Write,
    ) -> Result<Value> {
        let text = |text: &str| Text(text.into());
        let list = |all: &[i64]| Value::from(all.iter().map(|n| Number(*n)).collect::<Vec<_>>());
        let around = || ("padding", list(&[0, 1, 0, 1]));
        Ok(match name {
            b"popup_atcursor" | b"popup_beval" => {
                let above = item(wanted, "pos").and_then(|pos| pos.text().ok());
                self.cells.clear();
                self.windows_now(out)?;
                let shape = self.shapes.iter().find(|shape| shape.current);
                let top = shape.is_some_and(|shape| shape.corner.0 + shape.cell.0 == 0);
                let (line, pos) = match above.as_deref() {
                    Some(b"topleft") => ("cursor+1", "botleft"),
                    None if top && name == b"popup_atcursor" => ("cursor+1", "topleft"),
                    _ => ("cursor-1", "botleft"),
                };
                dictionary([
                    ("pos", text(pos)),
                    ("line", text(line)),
                    ("col", text("cursor")),
                    match name == b"popup_beval" {
                        true => ("mousemoved", text("WORD")),
                        false => ("moved", text("WORD")),
                    },
                ])
            }
            b"popup_notification" => {
                let look = match self.colors.knows(b"PopupNotification") {
                    true => "PopupNotification",
                    false => "WarningMsg",
                };
                dictionary([
                    ("line", Number(1)),
                    ("col", Number(10)),
                    ("minwidth", Number(20)),
                    ("time", Number(3000)),
                    ("tabpage", Number(-1)),
                    ("zindex", Number(300)),
                    ("drag", Number(1)),
                    ("highlight", text(look)),
                    ("border", list(&[])),
                    ("close", text("click")),
                    around(),
                ])
            }
            b"popup_dialog" => dictionary([
                ("pos", text("center")),
                ("zindex", Number(200)),
                ("drag", Number(1)),
                ("border", list(&[])),
                ("mapping", Number(0)),
                around(),
            ]),
            b"popup_menu" => dictionary([
                ("pos", text("center")),
                ("zindex", Number(200)),
                ("drag", Number(1)),
                ("wrap", Number(0)),
                ("border", list(&[])),
                ("cursorline", Number(1)),
                ("filter", text("popup_filter_menu")),
                ("mapping", Number(0)),
                around(),
            ]),
            _ => dictionary([]),
        })
    }
    /// Put a notification below those that are there.
    fn stack_notification(&mut self, id: usize, wanted: &Value, out: &mut dyn Write) -> Result<()> {
        if item(wanted, "line").is_some() {
            return Ok(());
        }
        let placed = self.placed_now(out)?;
        let height = placed
            .iter()
            .find(|own| own.id == id)
            .map_or(1, |own| own.size[0]);
        let others = placed.iter().filter(|own| {
            own.id != id && own.shown && self.popup(own.id).is_some_and(|popup| popup.notifies)
        });
        let mut taken: Vec<_> = others.map(|own| (own.corner[0], own.size[0])).collect();
        taken.sort_unstable();
        let mut line = 1;
        for (from, rows) in taken {
            if line < from + rows && from < line + height {
                line = from + rows;
            }
        }
        if let Some(popup) = self.popup_mut(id) {
            (popup.line, popup.notifies) = (line as i64, true);
        }
        Ok(())
    }

    /// Where the cursor is on the screen, from 1.
    fn cursor_on_screen(&mut self, out: &mut dyn Write) -> Result<(usize, usize)> {
        let all = self.windows_now(out)?;
        let own = all.iter().find(|shape| shape.current);
        Ok(own.map_or((1, 1), |own| {
            (own.corner.0 + own.cell.0 + 1, own.corner.1 + own.cell.1 + 1)
        }))
    }
    /// Take what is new of the options. Those for the place alone are for popup_move() too.
    pub(crate) fn take_popup_options(
        &mut self,
        id: usize,
        wanted: &Value,
        all: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let get = |name: &str| item(wanted, name);
        let flag = |name: &str| {
            get(name)
                .map(|own| own.number().map(|n| n != 0))
                .transpose()
        };
        let count = |name: &str| -> Result<Option<usize>> {
            let own = get(name).map(|own| own.number()).transpose()?;
            Ok(own.map(|n| usize::try_from(n.min(FAR)).unwrap_or(0)))
        };
        let text = |name: &str| get(name).map(|own| own.text()).transpose();
        let Some(mut own) = self.popup(id).cloned() else {
            return Ok(());
        };
        if let Some(line) = get("line") {
            let cursor = self.cursor_on_screen(out)?;
            own.line = place(&line, cursor.0)?;
        }
        if let Some(col) = get("col") {
            let cursor = self.cursor_on_screen(out)?;
            own.col = place(&col, cursor.1)?;
        }
        if let Some(name) = text("pos")? {
            let known = CORNERS.iter().find(|corner| corner.0.as_bytes() == name);
            own.corner = known.ok_or_else(|| about(&name, WRONG))?.1;
        }
        own.fixed = flag("fixed")?.unwrap_or(own.fixed);
        own.inverts = flag("posinvert")?.unwrap_or(own.inverts);
        for (at, names) in [["minheight", "maxheight"], ["minwidth", "maxwidth"]]
            .iter()
            .enumerate()
        {
            own.least[at] = count(names[0])?.unwrap_or(own.least[at]);
            own.most[at] = count(names[1])?.unwrap_or(own.most[at]);
        }
        let mut options = Vec::new();
        if all {
            self.take_beside(&mut own, wanted, out)?;
            own.hidden = flag("hidden")?.unwrap_or(own.hidden);
            own.drags = flag("drag")?.unwrap_or(own.drags);
            own.drags_all = flag("dragall")?.unwrap_or(own.drags_all);
            own.resizes = flag("resize")?.unwrap_or(own.resizes);
            own.scrollbar = flag("scrollbar")?.unwrap_or(own.scrollbar);
            own.cursorline = flag("cursorline")?.unwrap_or(own.cursorline);
            own.maps = flag("mapping")?.unwrap_or(own.maps);
            if let Some(first) = count("firstline")? {
                let sign = get("firstline").map_or(Ok(0), |own| own.number())?;
                (own.first, own.to_end) = (first, sign < 0);
            }
            own.title = text("title")?.unwrap_or(own.title);
            if let Some(name) = text("close")? {
                let known = CLOSES.iter().find(|own| own.0.as_bytes() == name);
                let wrong = || about([b"close: ", &name[..]].concat(), WRONG_VALUE);
                own.closes = known.ok_or_else(wrong)?.1;
            }
            if let Some(value) = get("padding") {
                own.padding = sides(&value)?;
            }
            if let Some(value) = get("border") {
                own.border = sides(&value)?.map(|side| side > 0);
            }
            if let Some(value) = get("borderhighlight") {
                let names: Vec<_> = items(&value)?
                    .iter()
                    .map(Value::text)
                    .collect::<Result<_>>()?;
                match &names[..] {
                    [] => {}
                    [one] => own.looks = std::array::from_fn(|_| one.clone()),
                    names => {
                        own.looks =
                            std::array::from_fn(|at| names.get(at).cloned().unwrap_or_default());
                    }
                }
            }
            if let Some(value) = get("borderchars") {
                let signs: Vec<_> = items(&value)?
                    .iter()
                    .map(Value::text)
                    .collect::<Result<_>>()?;
                let first = |at: usize| {
                    let text = String::from_utf8_lossy(&signs[at]).into_owned();
                    text.chars().next().unwrap_or(' ').to_string().into_bytes()
                };
                for at in 0..8 {
                    match signs.len() {
                        1 => own.signs[at] = first(0),
                        2 => own.signs[at] = first(at / 4),
                        n if at < n => own.signs[at] = first(at),
                        _ => {}
                    }
                }
            }
            if let Some(look) = text("scrollbarhighlight")?.filter(|look| !look.is_empty()) {
                own.bar_look = look;
            }
            if let Some(look) = text("thumbhighlight")?.filter(|look| !look.is_empty()) {
                own.thumb_look = look;
            }
            if let Some(index) = get("zindex") {
                own.index = match index.number()? {
                    n if n < 1 => USUAL_INDEX,
                    n => n.min(FAR),
                };
            }
            if let Some(mask) = get("mask") {
                own.mask = mask_of(&mask).ok_or_else(|| about("mask", WRONG_VALUE))?;
            }
            if let Some(time) = get("time") {
                let time = time.number()?;
                if time > 0 {
                    let wait = Duration::from_millis(time.min(i64::from(i32::MAX)) as u64);
                    (own.time, own.until) = (time, Some(Instant::now() + wait));
                }
            }
            if let Some(moved) = get("moved") {
                own.home = self.window_id.max(FIRST_WINDOW);
                let line = self
                    .buffer
                    .line(self.buffer.dot)
                    .unwrap_or_default()
                    .to_vec();
                own.moved = room_to_move(&moved, self.buffer.dot, &line, self.cursor)?;
            }
            if let Some(moved) = get("mousemoved") {
                self.cells.clear();
                self.window_command(WindowCommand::Pointer, out)?;
                let (row, col) = match self.cells[..] {
                    [row, col, window, ..] if window > 0 => (row, col),
                    _ => (0, 0),
                };
                let mut line = Vec::new();
                if row > 0 {
                    self.window_command(WindowCommand::Screen(row - 1), out)?;
                    line.clone_from(&self.screen_row);
                }
                own.mouse_moved = room_to_move(&moved, row, &line, col.max(1) - 1)?;
                if row == 0 {
                    own.mouse_moved = [0; 3];
                }
            }
            if let Some(filter) = get("filter") {
                own.filter = self.callee_or_none(&filter)?;
            }
            if let Some(callback) = get("callback") {
                own.callback = self.callee_or_none(&callback)?;
            }
            own.modes = text("filtermode")?.unwrap_or(own.modes);
            if let Some(page) = get("tabpage") {
                own.page = match page.number()? {
                    -1 => None,
                    0 => Some(self.page_id),
                    n => {
                        let id = usize::try_from(n)
                            .ok()
                            .and_then(|n| self.page_ids.get(n.max(1) - 1));
                        Some(*id.ok_or_else(|| about(n.to_string(), NO_PAGE))?)
                    }
                };
            }
            if let Some(look) = text("highlight")? {
                options.push((&b"wincolor"[..], Text(look)));
            }
            if let Some(wrap) = flag("wrap")? {
                options.push((b"wrap", Number(wrap.into())));
            }
        }
        if let Some(popup) = self.popup_mut(id) {
            *popup = own;
        }
        for (name, value) in options {
            if let Some(shape) = self.popup_shape(id, out)? {
                self.set_option_there(&shape, name, &value, out)?;
            }
        }
        Ok(())
    }
    fn take_beside(&mut self, own: &mut Popup, wanted: &Value, out: &mut dyn Write) -> Result<()> {
        if let Some(kind) = item(wanted, "textprop") {
            let kind = kind.text()?;
            if kind.is_empty() {
                own.beside = None;
            } else {
                let window = match item(wanted, "textpropwin") {
                    Some(window) => self
                        .window_named(&window, out)?
                        .map(|shape| (shape.id, shape.file)),
                    None => None,
                };
                let here = (self.window_id.max(FIRST_WINDOW), self.number);
                let (window, file) = window.unwrap_or(here);
                if !self.knows_property(&kind, file) {
                    return Err(about(kind, WRONG));
                }
                own.beside = Some(Beside {
                    kind,
                    id: 0,
                    window,
                });
            }
        }
        if let (Some(id), Some(beside)) = (item(wanted, "textpropid"), &mut own.beside) {
            beside.id = id.number()?;
        }
        Ok(())
    }
    /// A function for later, or the end of one.
    fn callee_or_none(&mut self, value: &Value) -> Result<Option<Value>> {
        match value {
            Text(name) if name.is_empty() => Ok(None),
            value => self.callback(value).map(Some),
        }
    }
    pub(crate) fn popup_shape(&mut self, id: usize, out: &mut dyn Write) -> Result<Option<Shape>> {
        self.windows_now(out)?;
        Ok(self
            .popup_shapes
            .iter()
            .find(|shape| shape.id == id)
            .cloned())
    }

    /// Take a pop-up window away, without a word to its callback.
    fn drop_popup(&mut self, id: usize, out: &mut dyn Write) -> Result<()> {
        self.popups.retain(|popup| popup.id != id);
        self.window_command(WindowCommand::Unpop(id), out).map(drop)
    }
    /// Close a pop-up window with what its callback gets.
    pub fn close_popup(&mut self, id: usize, result: i64, out: &mut dyn Write) -> Result<()> {
        self.close_popup_with(id, Some(Number(result)), out)
    }
    fn close_popup_with(
        &mut self,
        id: usize,
        value: Option<Value>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let Some(popup) = self.popup_mut(id).filter(|popup| !popup.closing) else {
            return Ok(());
        };
        popup.closing = true;
        let mut result = Ok(());
        if let Some((callback, value)) = popup.callback.clone().zip(value) {
            result = self
                .call_value(&callback, vec![number(id), value], out)
                .map(drop);
        }
        self.drop_popup(id, out)?;
        result
    }

    /// Whether a pop-up window looks at the keys before anything else does, and whether they are
    /// mapped for it.
    pub fn has_filters(&self) -> Option<bool> {
        let all = self
            .popups
            .iter()
            .filter(|popup| popup.takes_keys(self.page_id));
        all.map(|popup| popup.maps).reduce(|a, b| a && b)
    }
    /// Give a key to the filters. Returns whether one of them took it.
    pub fn filter_key(&mut self, key: &[u8], out: &mut dyn Write) -> Result<bool> {
        let takes = |popup: &&Popup| popup.takes_keys(self.page_id);
        // Measured: of two with the same index the last one is asked first.
        let mut all: Vec<_> = self.popups.iter().rev().filter(takes).collect();
        all.sort_by_key(|popup| -popup.index);
        let all: Vec<_> = all.into_iter().map(|popup| popup.id).collect();
        for id in all {
            let mode = self.mode;
            let ends = key == [3];
            let wants =
                |popup: &&Popup| popup.takes_keys(self.page_id) && (ends || popup.is_for(mode));
            let Some(popup) = self.popup(id).filter(wants) else {
                continue;
            };
            if ends {
                // Vim's reference manual, popup-filter: this one closes it and is not for it.
                self.close_popup(id, -1, out)?;
                return Ok(true);
            }
            let Some(filter) = popup.filter.clone() else {
                continue;
            };
            let given = vec![number(id), Text(key.to_vec())];
            let taken = self.call_value(&filter, given, out);
            let taken = taken.and_then(|value| value.number());
            let Err(error) = taken else {
                if let Some(popup) = self.popup_mut(id) {
                    popup.errors = 0;
                }
                if taken != Ok(0) {
                    return Ok(true);
                }
                continue;
            };
            let unknown = error.starts_with("E117");
            self.report(error, out)?;
            let Some(popup) = self.popup_mut(id) else {
                continue;
            };
            popup.errors += 1;
            if unknown || popup.errors >= ERRORS {
                self.close_popup(id, -1, out)?;
            }
        }
        Ok(false)
    }
    /// What popup_filter_menu() and popup_filter_yesno() do with a key.
    fn usual_filter(&mut self, name: &[u8], given: &[Value], out: &mut dyn Write) -> Result<Value> {
        let Some(id) = self.popup_named(&given[0], out)? else {
            return Ok(Number(0));
        };
        let key = given[1].text()?;
        if name == b"popup_filter_yesno" {
            let result = match &key[..] {
                b"y" | b"Y" => 1,
                b"n" | b"N" | b"x" | b"\x1b" => 0,
                [3] => -1,
                _ => return Ok(Value::from(true)),
            };
            self.close_popup(id, result, out)?;
            return Ok(Value::from(true));
        }
        let Some(shape) = self.popup_shape(id, out)? else {
            return Ok(Value::from(true));
        };
        let (row, last) = (shape.place.0, shape.lines.max(1));
        let to = match &key[..] {
            b"j" | b"\x0e" | b"\x80kd" => row % last + 1,
            b"k" | b"\x10" | b"\x80ku" => (row + last - 2) % last + 1,
            b" " | b"\r" => {
                self.close_popup(id, row as i64, out)?;
                return Ok(Value::from(true));
            }
            b"x" | b"\x1b" | [3] => {
                self.close_popup(id, -1, out)?;
                return Ok(Value::from(true));
            }
            _ => return Ok(Value::from(true)),
        };
        self.in_window_do(&shape, out, |editor, _| {
            editor.buffer.focus(to);
            editor.cursor = 0;
            Ok(())
        })?;
        Ok(Value::from(true))
    }

    /// The pop-up windows whose cursor, or whose pointer, went away from where they came.
    pub fn popups_left(&self, mouse: bool, place: (usize, usize)) -> Vec<usize> {
        let left = |popup: &&Popup| {
            let [row, from, to] = if mouse {
                popup.mouse_moved
            } else {
                popup.moved
            };
            let there = popup.home == self.window_id || mouse;
            row > 0 && !(there && row == place.0 && (from..=to).contains(&place.1))
        };
        self.popups
            .iter()
            .filter(left)
            .map(|popup| popup.id)
            .collect()
    }
    /// Whether one of them waits for that.
    pub fn popups_wait(&self, mouse: bool) -> bool {
        let waits = |popup: &Popup| if mouse { popup.mouse_moved } else { popup.moved }[0] > 0;
        self.popups.iter().any(waits)
    }
    /// How long it is until one of them closes by itself.
    pub(crate) fn next_popup(&self) -> Option<Duration> {
        let next = self.popups.iter().filter_map(|popup| popup.until).min()?;
        Some(next.saturating_duration_since(Instant::now()))
    }
    /// Close those whose time is over. Measured: their callbacks do not hear of it.
    pub(crate) fn end_popups(&mut self, out: &mut dyn Write) {
        let now = Instant::now();
        let over = |popup: &&Popup| popup.until.is_some_and(|until| until <= now);
        let all: Vec<_> = self
            .popups
            .iter()
            .filter(over)
            .map(|popup| popup.id)
            .collect();
        for id in all {
            let _ = self.close_popup_with(id, None, out);
        }
    }

    /// What popup_getoptions() says of a window.
    fn popup_options(&mut self, id: usize, out: &mut dyn Write) -> Result<Value> {
        let Some(shape) = self.popup_shape(id, out)? else {
            return Ok(dictionary([]));
        };
        let look = self.option_there(&shape, b"wincolor", out)?;
        let wraps = self.option_there(&shape, b"wrap", out)?;
        let Some(own) = self.popup(id).cloned() else {
            return Ok(dictionary([]));
        };
        let corner = CORNERS.iter().find(|known| known.1 == own.corner);
        let closes = CLOSES.iter().find(|known| known.1 == own.closes);
        let page = match own.page {
            None => -1,
            Some(page) if page == self.page_id => 0,
            Some(page) => {
                let at = self.page_ids.iter().position(|id| *id == page);
                at.map_or(0, |at| at as i64 + 1)
            }
        };
        let texts =
            |all: &[Vec<u8>]| Value::from(all.iter().cloned().map(Text).collect::<Vec<_>>());
        let sizes = |all: &[usize]| Value::from(all.iter().map(|n| number(*n)).collect::<Vec<_>>());
        let mut all = vec![
            ("line", Number(own.line)),
            ("col", Number(own.col)),
            ("pos", Text(corner.map_or("", |own| own.0).into())),
            ("posinvert", Number(own.inverts.into())),
            ("fixed", Number(own.fixed.into())),
            ("minheight", size(own.least[0])),
            ("minwidth", size(own.least[1])),
            ("maxheight", size(own.most[0])),
            ("maxwidth", size(own.most[1])),
            (
                "firstline",
                if own.to_end {
                    Number(-1)
                } else {
                    size(own.first)
                },
            ),
            ("title", Text(own.title)),
            ("drag", Number(own.drags.into())),
            ("dragall", Number(own.drags_all.into())),
            ("resize", Number(own.resizes.into())),
            ("scrollbar", Number(own.scrollbar.into())),
            ("cursorline", Number(own.cursorline.into())),
            ("mapping", Number(own.maps.into())),
            ("close", Text(closes.map_or("", |own| own.0).into())),
            ("zindex", Number(own.index)),
            ("time", Number(own.time)),
            ("moved", sizes(&own.moved)),
            ("mousemoved", sizes(&own.mouse_moved)),
            ("tabpage", Number(page)),
            ("highlight", look.unwrap_or(Text(Vec::new()))),
            ("wrap", Number(wraps.map_or(Ok(1), |wraps| wraps.number())?)),
        ];
        for (name, sides) in [
            ("padding", own.padding),
            ("border", own.border.map(usize::from)),
        ] {
            match sides {
                [0, 0, 0, 0] => {}
                [1, 1, 1, 1] => all.push((name, sizes(&[]))),
                sides => all.push((name, sizes(&sides))),
            }
        }
        if own.looks.iter().any(|look| !look.is_empty()) {
            all.push(("borderhighlight", texts(&own.looks)));
        }
        if own.signs != LINES.map(|sign| sign.as_bytes().to_vec()) {
            all.push(("borderchars", texts(&own.signs)));
        }
        for (name, look) in [
            ("scrollbarhighlight", own.bar_look),
            ("thumbhighlight", own.thumb_look),
        ] {
            if !look.is_empty() {
                all.push((name, Text(look)));
            }
        }
        if !own.mask.is_empty() {
            let part =
                |part: &[i64; 4]| Value::from(part.iter().map(|n| Number(*n)).collect::<Vec<_>>());
            all.push(("mask", own.mask.iter().map(part).collect::<Vec<_>>().into()));
        }
        if let Some(beside) = own.beside {
            all.push(("textprop", Text(beside.kind)));
            all.push(("textpropid", Number(beside.id)));
            all.push(("textpropwin", number(beside.window)));
        }
        if own.modes != b"a" {
            all.push(("filtermode", Text(own.modes)));
        }
        for (name, value) in [("filter", own.filter), ("callback", own.callback)] {
            if let Some(value) = value {
                // A name is shown as the function that it has.
                let whole = match &value {
                    Text(_) => self.builtin(b"function", vec![value.clone()], out).ok(),
                    _ => None,
                };
                all.push((name, whole.unwrap_or(value)));
            }
        }
        Ok(dictionary(all))
    }

    /// The functions whose names start with popup_.
    pub(crate) fn on_popups(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        if !name.starts_with(b"popup_") {
            return Ok(None);
        }
        Ok(Some(match name {
            b"popup_atcursor"
            | b"popup_beval"
            | b"popup_create"
            | b"popup_dialog"
            | b"popup_menu"
            | b"popup_notification" => self.new_popup(name, given, out)?,
            b"popup_clear" => {
                let force = given.first().map_or(Ok(0), Value::number)? != 0;
                if !force {
                    self.not_in_popup()?;
                }
                for id in self.popups_on(self.page_id) {
                    if id != self.window_id {
                        self.drop_popup(id, out)?;
                    }
                }
                Number(0)
            }
            b"popup_close" => {
                if let Some(id) = self.popup_named(&given[0], out)? {
                    if id == self.window_id {
                        return Err(NOT_HERE);
                    }
                    let result = given.get(1).cloned().unwrap_or(Number(0));
                    self.close_popup_with(id, Some(result), out)?;
                }
                Number(0)
            }
            b"popup_filter_menu" | b"popup_filter_yesno" => self.usual_filter(name, given, out)?,
            b"popup_findecho" => number(self.popup_for(Role::Messages).unwrap_or(0)),
            b"popup_findinfo" => number(self.popup_for(Role::Info).unwrap_or(0)),
            b"popup_findpreview" => number(self.popup_for(Role::Preview).unwrap_or(0)),
            b"popup_getoptions" => match self.popup_named(&given[0], out)? {
                Some(id) => self.popup_options(id, out)?,
                None => dictionary([]),
            },
            b"popup_getpos" => {
                let id = self.popup_named(&given[0], out)?;
                let placed = self.placed_now(out)?;
                let Some(own) = placed.iter().find(|own| Some(own.id) == id) else {
                    return Ok(Some(dictionary([])));
                };
                dictionary([
                    ("line", number(own.corner[0])),
                    ("col", number(own.corner[1])),
                    ("height", number(own.size[0])),
                    ("width", number(own.size[1])),
                    ("core_line", number(own.core[0])),
                    ("core_col", number(own.core[1])),
                    ("core_height", number(own.room[0])),
                    ("core_width", number(own.room[1])),
                    ("firstline", number(own.first)),
                    ("lastline", number(own.last)),
                    ("scrollbar", Number(own.bar.into())),
                    ("visible", Number(own.shown.into())),
                ])
            }
            b"popup_hide" | b"popup_show" => {
                if let Some(id) = self.popup_named(&given[0], out)? {
                    if let Some(popup) = self.popup_mut(id) {
                        popup.hidden = name == b"popup_hide";
                    }
                }
                Number(0)
            }
            b"popup_list" => {
                self.windows_now(out)?;
                let mut all: Vec<_> = self.popups.iter().rev().collect();
                let page = |popup: &Popup| match popup.page {
                    None => 0,
                    Some(id) => 1 + self.page_ids.iter().position(|own| *own == id).unwrap_or(0),
                };
                all.sort_by_key(|popup| page(popup));
                all.iter()
                    .map(|popup| number(popup.id))
                    .collect::<Vec<_>>()
                    .into()
            }
            b"popup_locate" => {
                let (row, col) = (given[0].number()?, given[1].number()?);
                let placed = self.placed_now(out)?;
                let has = |own: &&Placed| {
                    let within = |at: usize, n: i64| {
                        let from = own.corner[at] as i64;
                        (from..from + own.size[at] as i64 + i64::from(at == 1 && own.bar))
                            .contains(&n)
                    };
                    own.shown && within(0, row) && within(1, col)
                };
                let there: Vec<_> = placed.iter().filter(has).map(|own| own.id).collect();
                let all = self.popups_on(self.page_id);
                number(
                    all.into_iter()
                        .rev()
                        .find(|id| there.contains(id))
                        .unwrap_or(0),
                )
            }
            b"popup_move" | b"popup_setoptions" => {
                if let Some(id) = self.popup_named(&given[0], out)? {
                    let all = name == b"popup_setoptions";
                    self.take_popup_options(id, &given[1], all, out)?;
                }
                Number(0)
            }
            b"popup_setbuf" => {
                let Some(id) = self.popup_named(&given[0], out)? else {
                    return Ok(Some(Value::from(false)));
                };
                let Some(file) = self.buffer_named(&given[1])? else {
                    return Ok(Some(Value::from(false)));
                };
                if !self.loaded().contains(&file) {
                    self.load_apart(file, out)?;
                }
                self.window_command(WindowCommand::Fill { popup: id, file }, out)?;
                Value::from(true)
            }
            b"popup_settext" => {
                let Some(id) = self.popup_named(&given[0], out)? else {
                    return Ok(Some(Number(0)));
                };
                if !matches!(given[1], Text(_) | List(_)) {
                    return Err(NO_LINES);
                }
                if let Some(shape) = self.popup_shape(id, out)? {
                    self.popup_text(shape.file, &given[1])?;
                }
                Number(0)
            }
            _ => return Ok(None),
        }))
    }
}

fn mask_of(value: &Value) -> Option<Vec<[i64; 4]>> {
    let part = |own: &Value| {
        let own = items(own).ok()?;
        let own: Vec<_> = own.iter().map(|n| n.number().ok()).collect::<Option<_>>()?;
        <[i64; 4]>::try_from(own).ok()
    };
    items(value).ok()?.iter().map(part).collect()
}
/// The line and the columns, from 0, that the cursor can be in: Vim's reference manual,
/// popup_create-arguments (moved).
fn room_to_move(value: &Value, row: usize, line: &[u8], col: usize) -> Result<[usize; 3]> {
    if let List(_) = value {
        let all = items(value)?;
        let part =
            |at: usize| -> Result<usize> { Ok(usize::try_from(all[at].number()?).unwrap_or(0)) };
        return match all.len() {
            2 => Ok([row, part(0)?, part(1)?]),
            3 => Ok([part(0)?, part(1)?, part(2)?]),
            // It is no name either.
            _ => value.text().map(|_| [0; 3]),
        };
    }
    let name = value.text()?;
    let (from, to) = match &name[..] {
        b"any" => (col, col + 1),
        b"word" | b"WORD" | b"expr" => super::here::part_at(&name, line, col),
        _ => return Err(about(name, WRONG)),
    };
    Ok(match from < to {
        true => [row, from, to - 1],
        false => [row, col, col],
    })
}
